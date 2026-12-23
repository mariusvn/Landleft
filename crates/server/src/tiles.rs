//! The map as pictures: its tiles, for browsers and map programs, and what tells a page that some of them changed.
//!
//! - `/tiles/{style}/{zoom}/{x}/{y}.png`, or `{y}@2x.png` for fine screens; `/{zoom}/{x}/{y}.png` for the usual style.
//! - `/tiles/{style}/draft/{zoom}/{x}/{y}.png`: what is being made of a style, for those who are logged in; what was published of it while
//!   nothing is.
//! - `/tiles/{zoom}/{x}/{y}.mvt`: the same place as a vector tile, for programs that draw by themselves; `/tiles.json` tells them so.
//! - `/tiles/shortbread/{zoom}/{x}/{y}.mvt` and `/tiles/shortbread.json`: the same in the Shortbread schema.
//! - `/tiles/{style}/style.json`: a style for MapLibre, made from ours. It names the others: `/tiles/shapes/{zoom}/{x}/{y}.mvt`, and
//!   `/tiles/{style}/sprite.json` and `.png`, with their `@2x`.
//! - `/live`: server-sent events. The first one gives the revision of the world, `{"now": 5}`; the others each change,
//!   `{"revision": 6, "areas": [[left, top, right, bottom, first zoom, last zoom]]}` in units of `store::Place`. `null` instead
//!   of areas is everywhere.
//! - Who may read the world may see its map, also through a personal address (`/k/<key>/tiles/…`): map programs cannot log in.

use crate::access::{self, Action};
use crate::activity::Deed;
use crate::api;
use crate::request::{answer, decoded, Answer, Call, Refusal};
use crate::{page, work, Shared};
use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, Method, Response, StatusCode};
use http_body::Frame;
use http_body_util::channel::{Channel, Sender};
use map::{Asked, MapLibre, Png, TileLayers, Tiles, WorldChange};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use store::xml::escaped;
use store::{Redrawn, Revision, Snapshot, User, LAST_ZOOM};
use tokio::sync::oneshot;

/// Pages told of changes at once; the others only see them when they are loaded again.
const MOST_PAGES: usize = 200;
/// Changes a page may be late by; beyond, it is let go, and asks again.
const LATE: usize = 32;
/// A page is asked who it is again after this long: its reader may have lost the right to look.
const LONGEST: Duration = Duration::from_secs(10 * 60);
/// Between two signs of life, in seconds: a page that left is noticed, and relays do not cut the line.
const BEAT: u64 = 15;

/// What an address asks for.
#[derive(PartialEq, Debug)]
pub struct Address {
    /// None: the usual one.
    style: Option<String>,
    is_draft: bool,
    zoom: u8,
    x: u32,
    y: u32,
    scale: u32,
}

/// None: not the address of a tile. Whether there is such a tile is for `Address::is_in_world`.
pub fn address(path: &[String]) -> Option<Address> {
    let (style, is_draft, [zoom, x, file]) = match path {
        [word, style, draft, rest @ ..] if word == "tiles" && draft == "draft" => (Some(decoded(style)), true, <&[String; 3]>::try_from(rest).ok()?),
        [word, style, rest @ ..] if word == "tiles" => (Some(decoded(style)), false, <&[String; 3]>::try_from(rest).ok()?),
        path => (None, false, <&[String; 3]>::try_from(path).ok()?),
    };
    let file = file.strip_suffix(".png")?;
    let (y, scale) = file.strip_suffix("@2x").map_or((file, 1), |y| (y, 2));
    // "+1" and "01" are numbers for Rust: one tile, one address
    let number = |text: &str| text.parse::<u32>().ok().filter(|number| number.to_string() == text);
    Some(Address { style, is_draft, zoom: number(zoom)?.try_into().ok()?, x: number(x)?, y: number(y)?, scale })
}

impl Address {
    /// Map programs enlarge the tiles of the last zoom by themselves, once told where to stop.
    fn is_in_world(&self) -> bool {
        self.zoom <= LAST_ZOOM && self.x < 1 << self.zoom && self.y < 1 << self.zoom
    }
}

/// The user, if they may look; the world as they will see it is the one of `snapshot`.
fn reader(shared: &Shared, call: &Call, snapshot: &Snapshot, action: Action) -> Result<Option<User>, Refusal> {
    let user = access::identify(shared, call, snapshot)?;
    access::check(shared, call, user.as_ref(), action)?;
    shared.activity.record(call, user.as_ref(), Deed::LookedAtMap);
    Ok(user)
}

/// Makes the tiles follow what another program did to the world.
fn follow(tiles: &Tiles, revision: Revision) -> Result<(), Refusal> {
    if revision > tiles.revision() {
        tiles.world_changed()?;
    }
    Ok(())
}

/// A tile on its way, and the one the browser has.
type Waiting = (Asked, oneshot::Receiver<Png>, Option<String>);

/// Waits for a tile without holding a thread: dozens can be drawn for one browser. When it leaves, what it asked for is
/// dropped with this future.
pub async fn tile(shared: Arc<Shared>, call: Call, address: Address) -> Response<Body> {
    let ask = {
        let shared = shared.clone();
        move || -> Result<Result<Waiting, Answer>, Refusal> {
            let nothing = || Refusal::not_found("There is no such tile");
            let tiles = shared.tiles.as_ref().ok_or_else(nothing)?;
            match call.method {
                Method::OPTIONS => return Ok(Err(api::preflight(&call))),
                Method::GET | Method::HEAD => {}
                _ => return Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "Tiles can only be read")),
            }
            let revision = {
                let snapshot = shared.world.read()?;
                reader(&shared, &call, &snapshot, if address.is_draft { Action::LookAtDraft } else { Action::Read })?;
                snapshot.revision
            };
            if !address.is_in_world() {
                return Err(nothing());
            }
            follow(tiles, revision)?;
            let (tell, told) = oneshot::channel();
            let Address { style, is_draft, zoom, x, y, scale } = address;
            let style = style.unwrap_or_else(|| tiles.styles().swap_remove(0).0);
            let give = move |png| drop(tell.send(png));
            let asked = if is_draft { tiles.ask_draft_png(&style, zoom, x, y, scale, give)? } else { tiles.ask_png(&style, zoom, x, y, scale, give) };
            let asked = asked.ok_or_else(nothing)?;
            Ok(Ok((asked, told, call.header(header::IF_NONE_MATCH).map(str::to_string))))
        }
    };
    let result = match work(ask).await.and_then(|result| result) {
        Ok(Ok((_asked, told, known))) => match told.await {
            Ok(Ok(png)) => Ok(tile_answer("image/png", &png, known.as_deref())),
            Ok(Err(e)) => Err(Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, format!("This tile cannot be drawn: {e}"))),
            // the world is being closed
            Err(_) => Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "The server is stopping")),
        },
        Ok(Err(answer)) => Ok(answer),
        Err(refusal) => Err(refusal),
    };
    api::open_to_sites(result.unwrap_or_else(Answer::from)).map(Body::from)
}

/// The address of a vector tile, and what its layers are; None: it is not one.
fn vector_address(path: &[String]) -> Option<(TileLayers, Address)> {
    let (layers, zoom, x, file) = match path {
        [_, zoom, x, file] => (TileLayers::Subjects, zoom, x, file),
        [_, word, zoom, x, file] => (if word == "shapes" { TileLayers::Shapes } else if word == "shortbread" { TileLayers::Shortbread } else { return None }, zoom, x, file),
        _ => return None,
    };
    let address = address(&[zoom.clone(), x.clone(), format!("{}.png", file.strip_suffix(".mvt")?)])?;
    (address.scale == 1 && address.is_in_world() && address.zoom <= layers.last_zoom()).then_some((layers, address))
}

/// Compressed for whoever can read it.
fn packed_answer(call: &Call, content_type: &'static str, content: Vec<u8>) -> Result<Answer, Refusal> {
    let is_packed = call.accepts_gzip() && !content.is_empty();
    let content = if is_packed { map::packed(&content)? } else { content };
    let mut answer = tile_answer(content_type, &content, call.header(header::IF_NONE_MATCH));
    if is_packed && answer.status() == StatusCode::OK {
        answer.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    answer.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    Ok(answer)
}

/// For what can only be read: the answer to the other methods.
fn not_a_reading(call: &Call) -> Result<Answer, Refusal> {
    if call.method == Method::OPTIONS { Ok(api::preflight(call)) } else { Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "Tiles can only be read")) }
}

/// Made for each request: it takes a few milliseconds, and a map program keeps it until it changes.
pub fn vector_tile(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    if !call.is_reading() {
        return not_a_reading(call);
    }
    let snapshot = shared.world.read()?;
    reader(shared, call, &snapshot, Action::Read)?;
    let (layers, Address { zoom, x, y, .. }) = vector_address(&call.path).ok_or_else(|| Refusal::not_found("There is no such tile"))?;
    packed_answer(call, "application/vnd.mapbox-vector-tile", map::vector_tile(&snapshot, layers, zoom, x, y)?)
}

/// What comes before the path in the addresses given to a program: this server as it reached it, and its key.
fn root(shared: &Shared, call: &Call) -> Result<String, Refusal> {
    let host = call.host().ok_or_else(|| Refusal::bad_request("The Host header is required"))?;
    let key = call.key.as_ref().map_or(String::new(), |key| format!("/k/{key}"));
    Ok(format!("{}://{host}{key}", shared.scheme()))
}

/// TileJSON: where the vector tiles are, and what they hold.
pub fn description(shared: &Shared, call: &Call, layers: TileLayers) -> Result<Answer, Refusal> {
    let snapshot = shared.world.read()?;
    reader(shared, call, &snapshot, Action::Read)?;
    let folder = if layers == TileLayers::Shortbread { "/shortbread" } else { "" };
    let mut description = json!({
        "tilejson": "3.0.0",
        "name": snapshot.settings()?.name,
        "tiles": [format!("{}/tiles{folder}/{{z}}/{{x}}/{{y}}.mvt", root(shared, call)?)],
        "minzoom": 0,
        "maxzoom": layers.last_zoom(),
        "vector_layers": map::vector_layers(layers),
    });
    let credit = snapshot.credit()?;
    if !credit.is_empty() {
        // programs show it as HTML
        description["attribution"] = escaped(&credit).to_string().into();
    }
    Ok(answer("application/json; charset=utf-8", description.to_string().into_bytes()))
}

/// The files of a style for MapLibre.
#[derive(Clone, Copy, PartialEq)]
pub enum StyleFile {
    Style,
    /// Where each symbol is in the picture that has them all. 2: for fine screens.
    SpriteIndex(u32),
    Sprite(u32),
}

/// Made for each request: a few milliseconds, once for each page that opens.
pub fn style_file(shared: &Shared, call: &Call, word: &str, file: StyleFile) -> Result<Answer, Refusal> {
    let nothing = || Refusal::not_found("There is no such style");
    let tiles = shared.tiles.as_ref().ok_or_else(nothing)?;
    if !call.is_reading() {
        return not_a_reading(call);
    }
    let snapshot = shared.world.read()?;
    reader(shared, call, &snapshot, Action::Read)?;
    follow(tiles, snapshot.revision)?;
    let style = tiles.style(&decoded(word)).ok_or_else(nothing)?;
    let settings = snapshot.settings()?;
    let view = match settings.first_view {
        Some(view) => view,
        None => page::whole_view(&snapshot)?,
    };
    let degrees = |degrees: f64| (degrees * 1e7) as i32;
    let made = MapLibre::new(&style, settings.base, tiles.icons(), &snapshot.dictionary()?, store::project(degrees(view[1]), degrees(view[2]))[1]);
    let index = match file {
        StyleFile::Sprite(scale) => return Ok(tile_answer("image/png", &made.sprite_png(scale), call.header(header::IF_NONE_MATCH))),
        StyleFile::SpriteIndex(scale) => made.sprite_index(scale),
        StyleFile::Style => {
            let root = root(shared, call)?;
            made.style(&style.name, &format!("{root}/tiles/shapes/{{z}}/{{x}}/{{y}}.mvt"), &format!("{root}/tiles/{word}/sprite"), view, &escaped(&snapshot.credit()?))
        }
    };
    packed_answer(call, "application/json; charset=utf-8", index.to_string().into_bytes())
}

fn tile_answer(content_type: &'static str, png: &[u8], known: Option<&str>) -> Answer {
    let mut hasher = DefaultHasher::new();
    png.hash(&mut hasher);
    let tag = format!("\"{:016x}\"", hasher.finish());
    let is_known = known.is_some_and(|known| known.split(',').any(|known| known.trim().trim_start_matches("W/") == tag));
    let mut answer = answer(content_type, if is_known { Vec::new() } else { png.to_vec() });
    if is_known {
        *answer.status_mut() = StatusCode::NOT_MODIFIED;
        answer.headers_mut().remove(header::CONTENT_TYPE);
    }
    let headers = answer.headers_mut();
    // kept, but asked about each time: the world may have changed a second ago. "private": relays keep nothing
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.insert(header::ETAG, HeaderValue::from_str(&tag).expect("plain text"));
    answer
}

// ---------------- pages that follow the changes ----------------

struct Page {
    events: Sender<Bytes, Infallible>,
    since: Instant,
}

/// Pages that are open now.
#[derive(Default)]
pub struct Live(Mutex<Vec<Page>>);

impl Live {
    fn pages(&self) -> MutexGuard<'_, Vec<Page>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, text: &Bytes) {
        // one that left, or that does not read, is forgotten; a browser asks again by itself
        self.pages().retain_mut(|page| page.since.elapsed() < LONGEST && page.events.try_send(Frame::data(text.clone())).is_ok());
    }

    pub fn tell(&self, change: &WorldChange) {
        let place = |area: &Redrawn| [area.frame.min[0], area.frame.min[1], area.frame.max[0], area.frame.max[1], area.first_zoom.into(), area.last_zoom.into()];
        let areas = change.areas.as_ref().map(|areas| areas.iter().map(place).collect::<Vec<[u32; 6]>>());
        self.send(&event(json!({ "revision": change.revision, "areas": areas })));
    }

    /// Lets every page go, so that the server can stop.
    pub fn close(&self) {
        self.pages().clear();
    }
}

fn event(data: Value) -> Bytes {
    format!("data: {data}\n\n").into()
}

pub async fn live(shared: Arc<Shared>, call: Call) -> Response<Body> {
    let enter = {
        let shared = shared.clone();
        move || -> Result<Channel<Bytes, Infallible>, Refusal> {
            let tiles = shared.tiles.as_ref().ok_or_else(|| Refusal::not_found("There is nothing at this address"))?;
            if !call.is_reading() {
                return Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "Changes can only be read"));
            }
            let snapshot = shared.world.read()?;
            reader(&shared, &call, &snapshot, Action::Read)?;
            follow(tiles, snapshot.revision)?;
            let (mut events, body) = Channel::new(LATE);
            let mut pages = shared.live.pages();
            if pages.len() >= MOST_PAGES {
                return Err(Refusal { wait: Some(60), ..Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "Too many pages follow the changes of this world") });
            }
            // where the world is now: a page that was away compares it with the last one it saw
            let _ = events.try_send(Frame::data(event(json!({ "now": tiles.revision() }))));
            pages.push(Page { events, since: Instant::now() });
            Ok(body)
        }
    };
    match work(enter).await.and_then(|result| result) {
        Ok(events) => {
            api::open_to_sites(answer("text/event-stream", Vec::new())).map(|_| Body::new(events))
        }
        Err(refusal) => api::open_to_sites(refusal.into()).map(Body::from),
    }
}

/// Runs as long as the server. While someone has the page open, changes made by another program are looked for.
pub async fn keep_pages_alive(shared: Arc<Shared>) {
    let mut seconds = 0u64;
    loop {
        // a little more than what `Tiles::look` waits between two looks
        tokio::time::sleep(Duration::from_millis(1050)).await;
        seconds += 1;
        if shared.live.pages().is_empty() {
            continue;
        }
        if let Some(tiles) = &shared.tiles {
            tiles.look();
        }
        if seconds.is_multiple_of(BEAT) {
            shared.live.send(&Bytes::from_static(b":\n\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_tiles() {
        let read = |path: &str| address(&path.split('/').map(str::to_string).collect::<Vec<_>>());
        let tile = |style: Option<&str>, zoom, x, y, scale| Some(Address { style: style.map(str::to_string), is_draft: false, zoom, x, y, scale });
        assert_eq!(read("tiles/atlas/3/7/0.png"), tile(Some("atlas"), 3, 7, 0, 1));
        assert_eq!(read("tiles/atlas/draft/3/7/0.png"), tile(Some("atlas"), 3, 7, 0, 1).map(|address| Address { is_draft: true, ..address }));
        // programs encode what is not ASCII; what makes no sense is a style that does not exist
        for (written, style) in [("%C3%AEle-d-ys", "île-d-ys"), ("%c3%aele-d-ys", "île-d-ys"), ("île-d-ys", "île-d-ys"), ("%C3", "%C3"), ("a%2", "a%2"), ("%+1", "%+1"), ("%", "%")] {
            assert_eq!(read(&format!("tiles/{written}/3/7/0.png")), tile(Some(style), 3, 7, 0, 1), "{written}");
        }
        assert_eq!(read("20/1048575/5@2x.png"), tile(None, 20, 1048575, 5, 2));
        for none in ["", "tiles", "tiles/atlas/3/7", "tiles/atlas/3/7/0", "tiles/draft/3/7/0.png/x", "tiles/atlas/other/3/7/0.png", "3/7/0.jpg", "3/7/x.png", "3/7/01.png", "3/-7/1.png", "3/+7/1.png", "300/7/1.png", "a/3/7/1.png", "3/7/1@3x.png"] {
            assert_eq!(read(none), None, "{none}");
        }
        for (path, is_there) in [("0/0/0.png", true), ("0/1/0.png", false), ("3/7/8.png", false), ("20/0/0.png", true), ("21/0/0.png", false)] {
            assert_eq!(read(path).unwrap().is_in_world(), is_there, "{path}");
        }
    }

    #[test]
    fn a_known_tile_is_not_sent_again() {
        let first = tile_answer("image/png", b"png", None);
        let tag = first.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!((first.status(), first.body().as_slice()), (StatusCode::OK, &b"png"[..]));
        for known in [tag.clone(), format!("W/{tag}"), format!("\"x\", {tag}")] {
            let again = tile_answer("image/png", b"png", Some(&known));
            assert!(again.status() == StatusCode::NOT_MODIFIED && again.body().is_empty() && again.headers()[header::ETAG] == tag);
        }
        assert_eq!(tile_answer("image/png", b"other", Some(&tag)).status(), StatusCode::OK);
    }
}
