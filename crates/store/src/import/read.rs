//! Reading OpenStreetMap files, a little at a time.

use crate::types::*;
use crate::{Error, Result};
use i18n::tr;
use osmpbf::{BlobDecode, BlobReader, BlobType, Element, RelMemberType};
use quick_xml::events::{BytesStart, Event};
use rayon::prelude::*;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::str::FromStr;

/// Objects of an XML file given at once.
const XML_BATCH: usize = 10_000;
/// Blobs of a PBF file decoded at once, of about 8,000 objects each.
const PBF_BATCH: usize = 32;
/// What a PBF file may demand of its reader. History is not refused here but at the first object that has two versions.
const KNOWN_FEATURES: [&str; 3] = ["OsmSchema-V0.6", "DenseNodes", "HistoricalInformation"];

fn unreadable(what: impl std::fmt::Display) -> Error {
    Error::Unreadable(what.to_string())
}

/// Gives the objects of a file to `take`, some thousands at a time and in the order of the file, with the part of the file
/// read so far, from 0 to 1. Their ids are those of the file, possibly negative. A deleted object only has an id.
/// The start of the file tells its format, not its name: browsers and other programs change names.
pub fn read(path: &Path, take: &mut dyn FnMut(Vec<Object>, f32) -> Result<()>) -> Result<()> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len().max(1);
    let mut start = Vec::new();
    file.by_ref().take(3).read_to_end(&mut start)?;
    file.rewind()?;
    // both handles share one position
    let mut position = file.try_clone()?;
    let take = &mut |objects| take(objects, (position.stream_position()? as f32 / length as f32).min(1.0));
    let file = BufReader::with_capacity(1 << 18, file);
    match start[..] {
        [0x1f, 0x8b, ..] => read_xml(BufReader::new(flate2::bufread::MultiGzDecoder::new(file)), take),
        [b'B', b'Z', b'h'] => read_xml(BufReader::new(bzip2::bufread::MultiBzDecoder::new(file)), take),
        // the length of the first header, under 64 KB, in four bytes
        [0, 0, ..] => read_pbf(file, take),
        _ => read_xml(file, take),
    }
}

/// Missing or meaningless: 1.
fn version(version: Option<i64>) -> u32 {
    version.unwrap_or(1).clamp(1, u32::MAX as i64) as u32
}

/// From coordinates in 1e-7 degree.
fn place(id: i64, lat: f64, lon: f64) -> Result<Data> {
    // written so that NaN is outside too
    if lat.abs() <= 90.0 * DEGREE && lon.abs() <= 180.0 * DEGREE {
        Ok(Data::Node { lat: lat.round() as i32, lon: lon.round() as i32 })
    } else {
        Err(unreadable(tr!("node {id} is outside the world", id = id)))
    }
}

fn deleted(kind: Kind, id: i64) -> Object {
    let data = match kind {
        Kind::Node => Data::Node { lat: 0, lon: 0 },
        Kind::Way => Data::Way(Vec::new()),
        Kind::Relation => Data::Relation(Vec::new()),
    };
    Object { id, version: 1, revision: 0, visible: false, tags: Vec::new(), data }
}

// ---------------- XML ----------------

fn attribute(element: &BytesStart, name: &str) -> Result<Option<String>> {
    let Some(attribute) = element.try_get_attribute(name).map_err(unreadable)? else { return Ok(None) };
    Ok(Some(attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(unreadable)?.into_owned()))
}

fn wrong(element: &BytesStart, name: &str) -> Error {
    unreadable(tr!("wrong or missing {attribute} in a {element}", attribute = name, element = element.name().as_ref()))
}

fn text(element: &BytesStart, name: &str) -> Result<String> {
    attribute(element, name)?.ok_or_else(|| wrong(element, name))
}

fn number<T: FromStr>(element: &BytesStart, name: &str) -> Result<T> {
    text(element, name)?.trim().parse().map_err(|_| wrong(element, name))
}

fn object_of(kind: Kind, element: &BytesStart) -> Result<Object> {
    let id = number(element, "id")?;
    if attribute(element, "visible")?.as_deref() == Some("false") || attribute(element, "action")?.as_deref() == Some("delete") {
        return Ok(deleted(kind, id));
    }
    let version = version(attribute(element, "version")?.map(|text| text.parse().map_err(|_| wrong(element, "version"))).transpose()?);
    let data = match kind {
        Kind::Node => place(id, number::<f64>(element, "lat")? * DEGREE, number::<f64>(element, "lon")? * DEGREE)?,
        Kind::Way => Data::Way(Vec::new()),
        Kind::Relation => Data::Relation(Vec::new()),
    };
    Ok(Object { id, version, revision: 0, visible: true, tags: Vec::new(), data })
}

fn read_xml(source: impl BufRead, take: &mut dyn FnMut(Vec<Object>) -> Result<()>) -> Result<()> {
    let mut reader = quick_xml::Reader::from_reader(source);
    // <node/> is read as <node></node>
    reader.config_mut().expand_empty_elements = true;
    let mut buffer = Vec::new();
    let mut objects: Vec<Object> = Vec::new();
    // the object whose tags, nodes or members are being read
    let mut open: Option<Object> = None;
    let mut inside = false;
    loop {
        buffer.clear();
        match reader.read_event_into(&mut buffer).map_err(unreadable)? {
            Event::Start(element) => {
                let name = element.name();
                if !inside {
                    if name.as_ref() != "osm" {
                        return Err(unreadable(tr!("it is not OpenStreetMap data")));
                    }
                    inside = true;
                } else if let Some(kind) = Kind::from_name(name.as_ref()) {
                    open = Some(object_of(kind, &element)?);
                } else if let Some(object) = open.as_mut().filter(|object| object.visible) {
                    match (name.as_ref(), &mut object.data) {
                        ("tag", _) => object.tags.push((text(&element, "k")?, text(&element, "v")?)),
                        ("nd", Data::Way(nodes)) => nodes.push(number(&element, "ref")?),
                        ("member", Data::Relation(members)) => {
                            let kind = Kind::from_name(&text(&element, "type")?).ok_or_else(|| wrong(&element, "type"))?;
                            members.push(Member { kind, id: number(&element, "ref")?, role: attribute(&element, "role")?.unwrap_or_default() });
                        }
                        _ => {}
                    }
                }
            }
            Event::End(element) => match element.name().as_ref() {
                "node" | "way" | "relation" => {
                    objects.extend(open.take());
                    if objects.len() == XML_BATCH {
                        take(std::mem::take(&mut objects))?;
                    }
                }
                "osm" => return take(objects),
                _ => {}
            },
            Event::Eof if inside => return Err(unreadable(tr!("it ends too early"))),
            Event::Eof => return Err(unreadable(tr!("it is not OpenStreetMap data"))),
            _ => {}
        }
    }
}

// ---------------- PBF ----------------

fn read_pbf(source: impl Read + Send, take: &mut dyn FnMut(Vec<Object>) -> Result<()>) -> Result<()> {
    let mut blobs = BlobReader::new(source);
    let first = blobs.next().ok_or_else(|| unreadable(tr!("it ends too early")))?.map_err(unreadable)?;
    if first.get_type() != BlobType::OsmHeader {
        return Err(unreadable(tr!("it is not OpenStreetMap data")));
    }
    if let Some(feature) = first.to_headerblock().map_err(unreadable)?.required_features().iter().find(|feature| !KNOWN_FEATURES.contains(&feature.as_str())) {
        return Err(unreadable(tr!("it needs {feature}, which landleft does not know", feature = feature)));
    }
    loop {
        let batch = blobs.by_ref().take(PBF_BATCH).collect::<Result<Vec<_>, _>>().map_err(unreadable)?;
        if batch.is_empty() {
            return Ok(());
        }
        for objects in batch.par_iter().map(decode_safely).collect::<Result<Vec<_>>>()? {
            take(objects)?;
        }
    }
}

/// osmpbf panics on some malformed data.
fn decode_safely(blob: &osmpbf::Blob) -> Result<Vec<Object>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(blob))).unwrap_or_else(|_| Err(unreadable(tr!("it is damaged"))))
}

fn decode(blob: &osmpbf::Blob) -> Result<Vec<Object>> {
    let BlobDecode::OsmData(block) = blob.decode().map_err(unreadable)? else { return Ok(Vec::new()) };
    // osmpbf stops at a text it cannot read as if the object had no more tags
    for text in block.raw_stringtable() {
        std::str::from_utf8(text).map_err(unreadable)?;
    }
    block.elements().map(object_from).collect()
}

fn object_from(element: Element) -> Result<Object> {
    fn owned<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Tags {
        tags.map(|(key, value)| (key.to_string(), value.to_string())).collect()
    }
    let place = |id, nano_lat: i64, nano_lon: i64| place(id, nano_lat as f64 / 100.0, nano_lon as f64 / 100.0);
    let (kind, id, file_version, visible) = match &element {
        // osmpbf only gives the version when the file also has dates, changesets and users (or zeros in their place)
        Element::DenseNode(node) => (Kind::Node, node.id(), node.info().map(|info| info.version()), node.info().is_none_or(|info| info.visible())),
        Element::Node(node) => (Kind::Node, node.id(), node.info().version(), node.info().visible()),
        Element::Way(way) => (Kind::Way, way.id(), way.info().version(), way.info().visible()),
        Element::Relation(relation) => (Kind::Relation, relation.id(), relation.info().version(), relation.info().visible()),
    };
    if !visible {
        return Ok(deleted(kind, id));
    }
    let (tags, data) = match element {
        Element::DenseNode(node) => (owned(node.tags()), place(id, node.nano_lat(), node.nano_lon())?),
        Element::Node(node) => (owned(node.tags()), place(id, node.nano_lat(), node.nano_lon())?),
        Element::Way(way) => (owned(way.tags()), Data::Way(way.refs().collect())),
        Element::Relation(relation) => {
            let member = |member: osmpbf::RelMember| {
                let kind = match member.member_type {
                    RelMemberType::Node => Kind::Node,
                    RelMemberType::Way => Kind::Way,
                    RelMemberType::Relation => Kind::Relation,
                };
                Ok(Member { kind, id: member.member_id, role: member.role().map_err(unreadable)?.into() })
            };
            (owned(relation.tags()), Data::Relation(relation.members().map(member).collect::<Result<_>>()?))
        }
    };
    Ok(Object { id, version: version(file_version.map(i64::from)), revision: 0, visible, tags, data })
}
