//! Writes the documents of the API: `<osm>` and `<osmChange>`, or the same in JSON as iD reads it.
//!
//! A document is built whole before it is sent, compressed on the way: 270,000 nodes are 40 MB of XML, of which 4 MB
//! remain. It cannot stop halfway, the world is not held open for a slow network, and an error still gets its status.

use crate::request::{answer, Answer, Call, Format};
use crate::VERSION;
use axum::http::{header, HeaderValue};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use store::xml::{self, Degrees};
use store::{time, Area, Data, Db, Object, Revision};

/// Compressed by pieces of this size; an answer smaller than a network packet stays as it is.
const PIECE: usize = 64 * 1024;
const SMALLEST_COMPRESSED: usize = 1_000;

fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The body of an answer: text goes in, compressed bytes come out if the program reads them.
pub struct Output {
    pub text: String,
    compressed: Option<GzEncoder<Vec<u8>>>,
}

impl Output {
    pub fn new(call: &Call) -> Output {
        Output { text: String::new(), compressed: call.accepts_gzip().then(|| GzEncoder::new(Vec::new(), Compression::fast())) }
    }

    fn compress(&mut self) {
        if let Some(encoder) = &mut self.compressed {
            encoder.write_all(self.text.as_bytes()).expect("writes to memory");
            self.text.clear();
        }
    }

    /// Call it now and then while writing a long text.
    pub fn flush(&mut self) {
        if self.text.len() >= PIECE {
            self.compress();
        }
    }

    pub fn answer(mut self, content_type: &'static str) -> Answer {
        let is_small = self.text.len() < SMALLEST_COMPRESSED && self.compressed.as_ref().is_none_or(|encoder| encoder.get_ref().is_empty());
        self.compressed = self.compressed.filter(|_| !is_small);
        self.compress();
        let is_compressed = self.compressed.is_some();
        let body = match self.compressed {
            Some(encoder) => encoder.finish().expect("writes to memory"),
            None => self.text.into_bytes(),
        };
        let mut answer = answer(content_type, body);
        if is_compressed {
            answer.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        answer.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept, Accept-Encoding"));
        answer
    }
}

pub fn content_type(format: Format) -> &'static str {
    match format {
        Format::Xml => "application/xml; charset=utf-8",
        Format::Json => "application/json; charset=utf-8",
    }
}

/// A short document around what `content` writes inside `<osm>`.
pub fn xml_answer(call: &Call, content: impl FnOnce(&mut String)) -> Answer {
    let mut output = Output::new(call);
    let _ = write!(output.text, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<osm version=\"0.6\" generator=\"landleft {VERSION}\">\n");
    content(&mut output.text);
    output.text.push_str("</osm>\n");
    output.answer(content_type(Format::Xml))
}

/// The same in JSON; `content` is an object.
pub fn json_answer(call: &Call, mut content: serde_json::Value) -> Answer {
    content["version"] = "0.6".into();
    content["generator"] = format!("landleft {VERSION}").into();
    let mut output = Output::new(call);
    output.text = content.to_string();
    output.answer(content_type(Format::Json))
}

/// A list of objects.
pub struct Document<'a> {
    db: &'a Db,
    format: Format,
    output: Output,
    root: &'static str,
    has_elements: bool,
    /// Changeset, date and user of each revision met, already written.
    origins: HashMap<Revision, String>,
}

impl<'a> Document<'a> {
    pub fn new(db: &'a Db, call: &Call, area: Option<Area>) -> Document<'a> {
        let mut document = Document::start(db, call, call.format, "osm");
        let text = &mut document.output.text;
        if let Some(area) = area {
            match call.format {
                Format::Xml => xml::write_bounds(text, area),
                Format::Json => {
                    let [min_lat, min_lon, max_lat, max_lon] = [area.min_lat, area.min_lon, area.max_lat, area.max_lon].map(Degrees);
                    let _ = write!(text, "\"bounds\":{{\"minlat\":{min_lat},\"minlon\":{min_lon},\"maxlat\":{max_lat},\"maxlon\":{max_lon}}},");
                }
            }
        }
        if call.format == Format::Json {
            text.push_str("\"elements\":[");
        }
        document
    }

    /// An osmChange, which only exists in XML.
    pub fn changes(db: &'a Db, call: &Call) -> Document<'a> {
        Document::start(db, call, Format::Xml, "osmChange")
    }

    fn start(db: &'a Db, call: &Call, format: Format, root: &'static str) -> Document<'a> {
        let mut output = Output::new(call);
        let _ = match format {
            Format::Xml => write!(output.text, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root} version=\"0.6\" generator=\"landleft {VERSION}\">\n"),
            Format::Json => write!(output.text, "{{\"version\":\"0.6\",\"generator\":\"landleft {VERSION}\","),
        };
        Document { db, format, output, root, has_elements: false, origins: HashMap::new() }
    }

    pub fn objects(&mut self, objects: &[Object]) -> store::Result<()> {
        objects.iter().try_for_each(|object| self.object(object))
    }

    /// An object and what happened to it.
    pub fn change(&mut self, object: &Object) -> store::Result<()> {
        // as the website tells them apart, without looking at the version before
        let action = match object {
            Object { version: 1, .. } => "create",
            Object { visible: true, .. } => "modify",
            _ => "delete",
        };
        let _ = writeln!(self.output.text, "<{action}>");
        self.object(object)?;
        let _ = writeln!(self.output.text, "</{action}>");
        Ok(())
    }

    pub fn object(&mut self, object: &Object) -> store::Result<()> {
        let origin = match self.origins.entry(object.revision) {
            std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::hash_map::Entry::Vacant(new) => {
                let info = self.db.revision_info(object.revision)?;
                new.insert(match self.format {
                    Format::Xml => xml::origin(&info),
                    Format::Json => format!("\"changeset\":{},\"timestamp\":\"{}\",\"user\":{},\"uid\":{}", info.changeset, time::format(info.at), quoted(&info.user_name), info.user),
                })
            }
        };
        let text = &mut self.output.text;
        match self.format {
            Format::Xml => xml::write_object(text, object, origin),
            Format::Json => {
                if self.has_elements {
                    text.push(',');
                }
                write_json(text, object, origin);
            }
        }
        self.has_elements = true;
        self.output.flush();
        Ok(())
    }

    pub fn answer(mut self) -> Answer {
        match self.format {
            Format::Xml => {
                let _ = writeln!(self.output.text, "</{}>", self.root);
            }
            Format::Json => self.output.text.push_str("]}"),
        }
        self.output.answer(content_type(self.format))
    }
}

/// `items` between commas.
fn write_json_list<T>(text: &mut String, items: &[T], write: impl Fn(&mut String, &T)) {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        write(text, item);
    }
}

fn write_json(text: &mut String, object: &Object, origin: &str) {
    let _ = write!(text, "{{\"type\":\"{}\",\"id\":{},\"version\":{},{origin}", object.kind().name(), object.id, object.version);
    // only written when it is false
    if !object.visible {
        text.push_str(",\"visible\":false");
    }
    match &object.data {
        Data::Node { lat, lon } if object.visible => {
            let _ = write!(text, ",\"lat\":{},\"lon\":{}", Degrees(*lat), Degrees(*lon));
        }
        Data::Way(nodes) if !nodes.is_empty() => {
            text.push_str(",\"nodes\":[");
            write_json_list(text, nodes, |text, node| {
                let _ = write!(text, "{node}");
            });
            text.push(']');
        }
        Data::Relation(members) if !members.is_empty() => {
            text.push_str(",\"members\":[");
            write_json_list(text, members, |text, member| {
                let _ = write!(text, "{{\"type\":\"{}\",\"ref\":{},\"role\":{}}}", member.kind.name(), member.id, quoted(&member.role));
            });
            text.push(']');
        }
        _ => {}
    }
    if !object.tags.is_empty() {
        text.push_str(",\"tags\":{");
        write_json_list(text, &object.tags, |text, (key, value)| {
            let _ = write!(text, "{}:{}", quoted(key), quoted(value));
        });
        text.push('}');
    }
    text.push('}');
}
