//! A request as the rest of this crate sees it, and the answers that refuse it.

use axum::body::Bytes;
use axum::http::uri::Authority;
use axum::http::{header, request::Parts, HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode};
use flate2::read::{MultiGzDecoder, ZlibDecoder};
use std::borrow::Cow;
use std::io::Read;
use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use store::Kind;

/// Largest upload, uncompressed too: cgimap's. 10,000 changes are 2 MB, or 20 MB of long ways.
pub const MAX_UPLOAD: usize = 50_000_000;

pub type Answer = Response<Vec<u8>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Xml,
    Json,
}

pub struct Call {
    pub method: Method,
    /// Without the key and the extension: `/k/<key>/api/0.6/way/7/full.json` is api, 0.6, way, 7, full.
    pub path: Vec<String>,
    /// Of a personal address.
    pub key: Option<String>,
    pub format: Format,
    pub query: Vec<(String, String)>,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub peer: IpAddr,
    /// The name of whoever sent it, once known.
    pub user: Arc<OnceLock<String>>,
}

fn pairs(encoded: &[u8]) -> Vec<(String, String)> {
    form_urlencoded::parse(encoded).into_owned().collect()
}

/// A part of an address as it was before it was encoded: `%C3%AEle` is `île`. One that makes no sense stays as it is.
pub fn decoded(part: &str) -> String {
    let digit = |at: usize| part.as_bytes().get(at).and_then(|&byte| (byte as char).to_digit(16)).map(|digit| digit as u8);
    let (mut bytes, mut at) = (Vec::with_capacity(part.len()), 0);
    while let Some(&byte) = part.as_bytes().get(at) {
        let escaped = if byte == b'%' { digit(at + 1).zip(digit(at + 2)) } else { None };
        bytes.push(escaped.map_or(byte, |(high, low)| high * 16 + low));
        at += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8(bytes).unwrap_or_else(|_| part.to_string())
}

pub fn value<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|pair| pair.0 == name).map(|pair| pair.1.as_str())
}

impl Call {
    /// The body comes later.
    pub fn new(head: &Parts, peer: IpAddr) -> Call {
        let mut path: Vec<String> = head.uri.path().trim_start_matches('/').split('/').map(str::to_string).collect();
        let key = (path.len() > 2 && path[0] == "k").then(|| path.drain(..2).nth(1)).flatten();
        let mut asked = None;
        if let Some(last) = path.last_mut() {
            for (extension, format) in [(".json", Format::Json), (".xml", Format::Xml)] {
                if let Some(name) = last.strip_suffix(extension) {
                    asked = Some(format);
                    *last = name.to_string();
                    break;
                }
            }
        }
        let format = asked.unwrap_or_else(|| accepted_format(text_of(&head.headers, header::ACCEPT).unwrap_or_default()));
        let query = pairs(head.uri.query().unwrap_or_default().as_bytes());
        Call { method: head.method.clone(), path, key, format, query, headers: head.headers.clone(), body: Bytes::new(), peer: peer.to_canonical(), user: Arc::default() }
    }

    pub fn is_reading(&self) -> bool {
        matches!(self.method, Method::GET | Method::HEAD)
    }

    /// What an editor sends to change the world, as opposed to a login form: it may be long.
    pub fn is_upload(&self) -> bool {
        !self.is_reading() && self.method != Method::OPTIONS && self.path[0] == "api" && !matches!(self.path[1..], [ref last] if last == "authorize" || last == "token")
    }

    /// The body, uncompressed: iD sends gzip.
    pub fn text(&self) -> Result<Cow<'_, str>, Refusal> {
        let unpack = |reader: &mut dyn Read| -> Result<Cow<'_, str>, Refusal> {
            let mut bytes = Vec::new();
            // one more byte than allowed, to know that there was more
            reader.take(MAX_UPLOAD as u64 + 1).read_to_end(&mut bytes).map_err(|_| Refusal::bad_request("The compressed body is damaged"))?;
            if bytes.len() > MAX_UPLOAD {
                return Err(Refusal::too_large(MAX_UPLOAD));
            }
            String::from_utf8(bytes).map(Cow::Owned).map_err(|_| Refusal::bad_request("The body is not UTF-8 text"))
        };
        match self.header(header::CONTENT_ENCODING).map(str::to_ascii_lowercase).as_deref() {
            None | Some("identity" | "") => std::str::from_utf8(&self.body).map(Cow::Borrowed).map_err(|_| Refusal::bad_request("The body is not UTF-8 text")),
            Some("gzip" | "x-gzip") => unpack(&mut MultiGzDecoder::new(&self.body[..])),
            Some("deflate") => unpack(&mut ZlibDecoder::new(&self.body[..])),
            Some(other) => Err(Refusal::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("Unknown content encoding {other}, choices are gzip, deflate"))),
        }
    }

    pub fn parameter(&self, name: &str) -> Option<&str> {
        value(&self.query, name)
    }

    /// The fields of a form, then the parameters of the address: OAuth programs use either.
    pub fn form(&self) -> Vec<(String, String)> {
        let mut form = pairs(&self.body);
        form.extend(self.query.iter().cloned());
        form
    }

    pub fn header(&self, name: HeaderName) -> Option<&str> {
        text_of(&self.headers, name)
    }

    /// Host and port, as the program wrote them.
    pub fn host(&self) -> Option<Authority> {
        self.header(header::HOST)?.parse().ok()
    }

    pub fn accepts_gzip(&self) -> bool {
        self.header(header::ACCEPT_ENCODING).is_some_and(|accepted| {
            accepted.split(',').any(|coding| {
                let (name, quality) = coding.split_once(';').unwrap_or((coding, "q=1"));
                name.trim().eq_ignore_ascii_case("gzip") && quality.trim().trim_start_matches("q=").parse::<f32>().is_ok_and(|quality| quality > 0.0)
            })
        })
    }

    fn origin(&self) -> Option<Option<Authority>> {
        let origin = self.header(header::ORIGIN).or(self.headers.get(header::ORIGIN).map(|_| ""))?;
        // "null", for a page that hides where it comes from, has no host
        Some(origin.split_once("://").and_then(|(_, host)| host.parse().ok()))
    }

    /// Sent by a page of this very server, or not by a page.
    pub fn is_same_origin(&self) -> bool {
        self.origin().is_none_or(|origin| origin.is_some() && origin == self.host())
    }

    /// Sent by a page of another site, open in a browser. A page served by this computer is not another site: the
    /// programs that run here are trusted.
    pub fn is_foreign(&self) -> bool {
        !self.is_same_origin() && !self.origin().flatten().is_some_and(|origin| is_this_computer(origin.host()))
    }

    /// Made on this computer by one of its programs: what may be trusted without a login. A loopback peer is not enough:
    /// - a page of any site can send requests here, but it names itself (`is_foreign`);
    /// - its site's name can be made to lead here, but the request then carries that name as its host;
    /// - a relay on this computer speaks for others, and usually says so.
    pub fn is_local(&self) -> bool {
        let is_relayed = ["forwarded", "x-forwarded-for", "x-forwarded-host", "x-real-ip", "via"].iter().any(|name| self.headers.contains_key(*name));
        self.peer.is_loopback() && self.host().is_some_and(|host| is_this_computer(host.host())) && !self.is_foreign() && !is_relayed
    }
}

fn text_of(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

fn is_this_computer(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// XML unless JSON is preferred. The website answers 406 when neither is accepted; there is no harm in sending XML.
fn accepted_format(accept: &str) -> Format {
    let quality = |wanted: &[&str]| {
        accept
            .split(',')
            .filter_map(|item| {
                let mut parts = item.split(';').map(str::trim);
                let is_wanted = wanted.contains(&parts.next()?);
                let quality = parts.find_map(|part| part.strip_prefix("q=")).map_or(1.0, |quality| quality.parse().unwrap_or(0.0));
                is_wanted.then_some(quality)
            })
            .fold(0.0_f32, f32::max)
    };
    if quality(&["application/json", "text/json"]) > quality(&["application/xml", "text/xml", "*/*"]) { Format::Json } else { Format::Xml }
}

/// Why a request gets no answer, in the words editors know.
#[derive(Debug)]
pub struct Refusal {
    pub status: StatusCode,
    pub text: String,
    /// Seconds before trying again.
    pub wait: Option<u64>,
}

impl Refusal {
    pub fn new(status: StatusCode, text: impl Into<String>) -> Refusal {
        Refusal { status, text: text.into(), wait: None }
    }

    pub fn not_found(text: impl Into<String>) -> Refusal {
        Refusal::new(StatusCode::NOT_FOUND, text)
    }

    pub fn conflict(text: impl Into<String>) -> Refusal {
        Refusal::new(StatusCode::CONFLICT, text)
    }

    /// JOSM takes the object out of this text.
    pub fn gone(kind: Kind, id: i64) -> Refusal {
        Refusal::new(StatusCode::GONE, format!("The {} with the id {id} has already been deleted", kind.name()))
    }

    pub fn too_large(limit: usize) -> Refusal {
        Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, format!("Payload exceeds limit of {limit} bytes"))
    }

    pub fn bad_request(text: impl Into<String>) -> Refusal {
        Refusal::new(StatusCode::BAD_REQUEST, text)
    }
}

impl From<store::Error> for Refusal {
    fn from(e: store::Error) -> Refusal {
        log::error!("world file: {e}");
        Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, "The world file cannot be read")
    }
}

impl From<Refusal> for Answer {
    fn from(refusal: Refusal) -> Answer {
        // JOSM reads the header, other programs the body
        let header_text: String = refusal.text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(250).collect();
        let mut answer = answer("text/plain; charset=utf-8", refusal.text.into_bytes());
        *answer.status_mut() = refusal.status;
        let headers = answer.headers_mut();
        if let Ok(text) = HeaderValue::from_bytes(header_text.as_bytes()) {
            headers.insert("error", text);
        }
        if let Some(seconds) = refusal.wait {
            headers.insert(header::RETRY_AFTER, seconds.into());
        }
        match refusal.status {
            StatusCode::UNAUTHORIZED => {
                headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"landleft\""));
            }
            StatusCode::UPGRADE_REQUIRED => {
                // a guest of another version learns from it which of the two must be updated
                if let Ok(protocol) = HeaderValue::from_str(&session::protocol()) {
                    headers.insert(header::UPGRADE, protocol);
                }
            }
            StatusCode::METHOD_NOT_ALLOWED => {
                headers.insert(header::ALLOW, HeaderValue::from_static("GET, HEAD, OPTIONS"));
            }
            _ => {}
        }
        answer
    }
}

/// Status 200. Nothing is kept by browsers and relays: the world changes, and may be private.
pub fn answer(content_type: &'static str, body: Vec<u8>) -> Answer {
    let mut answer = Response::new(body);
    answer.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    answer.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    answer
}
