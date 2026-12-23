//! The page that shows the map in a browser, for whoever has no editor. All of it comes from here.

use crate::access::{self, Action};
use crate::activity::Deed;
use crate::request::{answer, Answer, Call, Refusal};
use crate::{oauth, Shared};
use axum::http::{header, HeaderValue, StatusCode};
use base64::prelude::*;
use i18n::tr;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use store::xml::escaped;
use store::{Db, Frame, Geometry};

/// Git may give these files the line ends of Windows; browsers undo them before they check that a text is the one announced.
static STYLE: LazyLock<String> = LazyLock::new(|| include_str!("page/map.css").replace("\r\n", "\n"));
static SCRIPT: LazyLock<String> = LazyLock::new(|| include_str!("page/map.js").replace("\r\n", "\n"));

pub fn page(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    let tiles = shared.tiles.as_ref().ok_or_else(|| Refusal::not_found("There is nothing at this address"))?;
    if !call.is_reading() {
        return Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "This page can only be read"));
    }
    let db = shared.world.read()?;
    let user = access::identify(shared, call, &db)?;
    if access::check(shared, call, user.as_ref(), Action::Read).is_err() {
        return Ok(oauth::message_page(StatusCode::UNAUTHORIZED, tr!("Map"), tr!("This map is private. Ask whoever runs this server to let it be seen without logging in.")));
    }
    shared.activity.record(call, user.as_ref(), Deed::LookedAtMap);
    let (settings, credit) = (db.settings()?, db.credit()?);
    let styles = tiles.styles();
    let options: String = styles
        .iter()
        .map(|(address, name)| {
            // what is under everything, so that nothing flashes before the tiles come
            let [r, g, b, _] = tiles.style(address).map_or([128; 4], |style| style.rgba(style.background(settings.base)));
            format!("<option value=\"{}\" data-ground=\"#{r:02x}{g:02x}{b:02x}\">{}</option>", escaped(address), escaped(name))
        })
        .collect();
    let frame = extent(&db)?.map_or(String::new(), |Frame { min, max }| format!("{} {} {} {}", min[0], min[1], max[0], max[1]));
    let html = format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{world}</title><style>{css}</style></head>\
        <body data-frame=\"{frame}\" data-view=\"{first_view}\" data-revision=\"{revision}\">\
        <div id=\"map\" tabindex=\"0\" role=\"application\" aria-label=\"{map}\"></div>\
        <header><h1>{world}</h1><span id=\"live\" role=\"status\" data-on=\"{live}\" data-off=\"{lost}\"></span><select id=\"style\" aria-label=\"{style}\">{options}</select></header>\
        <div id=\"zoom\"><button id=\"in\" aria-label=\"{zoom_in}\" title=\"{zoom_in}\">+</button><button id=\"out\" aria-label=\"{zoom_out}\" title=\"{zoom_out}\">\u{2212}</button></div>\
        <div id=\"scale\"><span></span></div>{credit}\
        <script>{js}</script></body></html>",
        css = *STYLE,
        js = *SCRIPT,
        language = i18n::language().code(),
        world = escaped(&settings.name),
        revision = db.revision,
        first_view = settings.first_view.map_or(String::new(), |[zoom, lat, lon]| format!("{zoom}/{lat}/{lon}")),
        credit = if credit.is_empty() { String::new() } else { format!("<div id=\"credit\">{}</div>", escaped(&credit)) },
        map = escaped(tr!("Map")),
        live = escaped(tr!("Live")),
        lost = escaped(tr!("Connecting…")),
        style = escaped(tr!("Style")),
        zoom_in = escaped(tr!("Zoom In")),
        zoom_out = escaped(tr!("Zoom Out")),
    );
    let of = |text: &str| BASE64_STANDARD.encode(Sha256::digest(text));
    // the script moves its pictures by their style, which this allows
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{}'; script-src 'sha256-{}'; img-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        of(&STYLE),
        of(&SCRIPT)
    );
    let mut answer = answer("text/html; charset=utf-8", html.into_bytes());
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&policy).expect("plain text"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // the address may hold a key
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    Ok(answer)
}

/// Sends a personal address, `/k/<key>`, to its page.
pub fn add_slash(call: &Call) -> Answer {
    let mut answer = answer("text/plain; charset=utf-8", Vec::new());
    *answer.status_mut() = StatusCode::PERMANENT_REDIRECT;
    if let Ok(place) = HeaderValue::from_str(&format!("{}/", call.path[1])) {
        answer.headers_mut().insert(header::LOCATION, place);
    }
    answer
}

/// Our zoom, the latitude and the longitude that show all there is to see in a small window. For programs that need numbers, where the page
/// finds them by itself.
pub fn whole_view(db: &Db) -> store::Result<[f64; 3]> {
    let Frame { min, max } = extent(db)?.unwrap_or(Frame { min: [0; 2], max: [u32::MAX; 2] });
    let world = 4_294_967_296.0;
    let largest = (max[0] - min[0]).max(max[1] - min[1]).max(1) as f64;
    let zoom = (world / largest * 600.0 / 256.0).log2().floor().clamp(0.0, 18.0);
    let [x, y] = [0, 1].map(|axis| (min[axis] as f64 + max[axis] as f64) / 2.0 / world);
    Ok([zoom, (std::f64::consts::PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees(), x * 360.0 - 180.0])
}

/// Where there is something to see, for the first view; None in an empty world. The seas are everywhere.
fn extent(db: &Db) -> store::Result<Option<Frame>> {
    // a large world shows at the first zooms, where it has few shapes; a village only later
    for zoom in [5, 9, 13, store::LAST_ZOOM] {
        let mut frame: Option<Frame> = None;
        db.shapes(Frame { min: [0; 2], max: [u32::MAX; 2] }, zoom, None, &mut |shape| {
            if shape.geometry != Geometry::Area || shape.tag("natural") != Some("sea") {
                for &[x, y] in shape.parts.iter().flatten() {
                    let frame = frame.get_or_insert(Frame { min: [x, y], max: [x, y] });
                    (frame.min, frame.max) = ([frame.min[0].min(x), frame.min[1].min(y)], [frame.max[0].max(x), frame.max[1].max(y)]);
                }
            }
            Ok(())
        })?;
        if frame.is_some() {
            return Ok(frame);
        }
    }
    Ok(None)
}
