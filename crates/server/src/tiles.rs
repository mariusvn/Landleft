//! The map as pictures: its tiles, for browsers and map programs.
//!
//! - `/tiles/{style}/{zoom}/{x}/{y}.png`, or `{y}@2x.png` for fine screens; `/{zoom}/{x}/{y}.png` for the usual style.
//! - Who may read the world may see its map, also through a personal address (`/k/<key>/tiles/…`): map programs cannot log in.

use crate::access::{self, Action};
use crate::activity::Deed;
use crate::api;
use crate::request::{answer, Answer, Call, Refusal};
use crate::{work, Shared};
use axum::body::Body;
use axum::http::{header, HeaderValue, Method, Response, StatusCode};
use map::{Asked, Png, Tiles};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use store::{Revision, Snapshot, User, LAST_ZOOM};
use tokio::sync::oneshot;

/// What an address asks for.
#[derive(PartialEq, Debug)]
pub struct Address {
    /// None: the usual one.
    style: Option<String>,
    zoom: u8,
    x: u32,
    y: u32,
    scale: u32,
}

/// None: not the address of a tile. Whether there is such a tile is for `Address::is_in_world`.
pub fn address(path: &[String]) -> Option<Address> {
    let (style, [zoom, x, file]) = match path {
        [word, style, rest @ ..] if word == "tiles" => (Some(style.clone()), <&[String; 3]>::try_from(rest).ok()?),
        path => (None, <&[String; 3]>::try_from(path).ok()?),
    };
    let file = file.strip_suffix(".png")?;
    let (y, scale) = file.strip_suffix("@2x").map_or((file, 1), |y| (y, 2));
    // "+1" and "01" are numbers for Rust: one tile, one address
    let number = |text: &str| text.parse::<u32>().ok().filter(|number| number.to_string() == text);
    Some(Address { style, zoom: number(zoom)?.try_into().ok()?, x: number(x)?, y: number(y)?, scale })
}

impl Address {
    /// Map programs enlarge the tiles of the last zoom by themselves, once told where to stop.
    fn is_in_world(&self) -> bool {
        self.zoom <= LAST_ZOOM && self.x < 1 << self.zoom && self.y < 1 << self.zoom
    }
}

/// The user, if they may look; the world as they will see it is the one of `snapshot`.
fn reader(shared: &Shared, call: &Call, snapshot: &Snapshot) -> Result<Option<User>, Refusal> {
    let user = access::identify(shared, call, snapshot)?;
    access::check(shared, call, user.as_ref(), Action::Read)?;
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
                reader(&shared, &call, &snapshot)?;
                snapshot.revision
            };
            if !address.is_in_world() {
                return Err(nothing());
            }
            follow(tiles, revision)?;
            let (tell, told) = oneshot::channel();
            let style = address.style.unwrap_or_else(|| tiles.styles().swap_remove(0).0);
            let asked = tiles.ask_png(&style, address.zoom, address.x, address.y, address.scale, move |png| drop(tell.send(png))).ok_or_else(nothing)?;
            Ok(Ok((asked, told, call.header(header::IF_NONE_MATCH).map(str::to_string))))
        }
    };
    let result = match work(ask).await.and_then(|result| result) {
        Ok(Ok((_asked, told, known))) => match told.await {
            Ok(Ok(png)) => Ok(tile_answer(&png, known.as_deref())),
            Ok(Err(e)) => Err(Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, format!("This tile cannot be drawn: {e}"))),
            // the world is being closed
            Err(_) => Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "The server is stopping")),
        },
        Ok(Err(answer)) => Ok(answer),
        Err(refusal) => Err(refusal),
    };
    api::open_to_sites(result.unwrap_or_else(Answer::from)).map(Body::from)
}

fn tile_answer(png: &[u8], known: Option<&str>) -> Answer {
    let mut hasher = DefaultHasher::new();
    png.hash(&mut hasher);
    let tag = format!("\"{:016x}\"", hasher.finish());
    let is_known = known.is_some_and(|known| known.split(',').any(|known| known.trim().trim_start_matches("W/") == tag));
    let mut answer = answer("image/png", if is_known { Vec::new() } else { png.to_vec() });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_tiles() {
        let read = |path: &str| address(&path.split('/').map(str::to_string).collect::<Vec<_>>());
        let tile = |style: Option<&str>, zoom, x, y, scale| Some(Address { style: style.map(str::to_string), zoom, x, y, scale });
        assert_eq!(read("tiles/atlas/3/7/0.png"), tile(Some("atlas"), 3, 7, 0, 1));
        assert_eq!(read("20/1048575/5@2x.png"), tile(None, 20, 1048575, 5, 2));
        for none in ["", "tiles", "tiles/atlas/3/7", "tiles/atlas/3/7/0", "3/7/0.jpg", "3/7/x.png", "3/7/01.png", "3/-7/1.png", "3/+7/1.png", "300/7/1.png", "a/3/7/1.png", "3/7/1@3x.png"] {
            assert_eq!(read(none), None, "{none}");
        }
        for (path, is_there) in [("0/0/0.png", true), ("0/1/0.png", false), ("3/7/8.png", false), ("20/0/0.png", true), ("21/0/0.png", false)] {
            assert_eq!(read(path).unwrap().is_in_world(), is_there, "{path}");
        }
    }

    #[test]
    fn a_known_tile_is_not_sent_again() {
        let first = tile_answer(b"png", None);
        let tag = first.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!((first.status(), first.body().as_slice()), (StatusCode::OK, &b"png"[..]));
        for known in [tag.clone(), format!("W/{tag}"), format!("\"x\", {tag}")] {
            let again = tile_answer(b"png", Some(&known));
            assert!(again.status() == StatusCode::NOT_MODIFIED && again.body().is_empty() && again.headers()[header::ETAG] == tag);
        }
        assert_eq!(tile_answer(b"other", Some(&tag)).status(), StatusCode::OK);
    }
}
