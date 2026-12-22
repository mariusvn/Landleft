//! Blocks of a `.osm.pbf` file (https://wiki.openstreetmap.org/wiki/PBF_Format).

use super::{Header, Origins};
use crate::protobuf::Message;
use crate::types::*;
use crate::Result;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::HashMap;
use std::io::Write;

/// A block as it is in the file, after its length and its kind.
fn blob(kind: &str, content: &Message) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&content.0)?;
    let mut blob = Message::default();
    blob.number(2, content.0.len() as u64);
    blob.bytes(3, &encoder.finish()?);
    let mut head = Message::default();
    head.bytes(1, kind.as_bytes());
    head.number(3, blob.0.len() as u64);
    Ok([&(head.0.len() as u32).to_be_bytes()[..], &head.0, &blob.0].concat())
}

pub fn header(header: &Header) -> Result<Vec<u8>> {
    let mut block = Message::default();
    if let Some(area) = header.area {
        let mut bounds = Message::default();
        for (field, side) in [(1, area.min_lon), (2, area.max_lon), (3, area.max_lat), (4, area.min_lat)] {
            // in 1e-9 degree
            bounds.number(field, crate::protobuf::zigzag(side as i64 * 100));
        }
        block.bytes(1, &bounds.0);
    }
    for feature in ["OsmSchema-V0.6", "DenseNodes"].into_iter().chain(header.has_history.then_some("HistoricalInformation")) {
        block.bytes(4, feature.as_bytes());
    }
    block.bytes(5, b"Sort.Type_then_ID");
    block.bytes(16, header.program.as_bytes());
    // the only place this format has to say that it is not OpenStreetMap's
    block.bytes(17, format!("landleft world {}, not OpenStreetMap", header.world).as_bytes());
    blob("OSMHeader", &block)
}

/// The texts of a block, each written once.
struct Texts<'o> {
    all: Vec<&'o str>,
    ranks: HashMap<&'o str, u64>,
}

impl<'o> Texts<'o> {
    fn rank(&mut self, text: &'o str) -> u64 {
        *self.ranks.entry(text).or_insert_with(|| {
            self.all.push(text);
            self.all.len() as u64 - 1
        })
    }
}

/// Objects of the same kind.
pub fn block(objects: &[Object], origins: &Origins, has_history: bool) -> Result<Vec<u8>> {
    // the first text is never used: 0 ends the tags of a node
    let mut texts = Texts { all: vec![""], ranks: HashMap::new() };
    let mut group = Message::default();
    if objects.first().is_some_and(|object| object.kind() == Kind::Node) {
        group.bytes(2, &nodes(objects, origins, has_history, &mut texts).0);
    } else {
        for object in objects {
            let mut message = Message::default();
            message.number(1, object.id as u64);
            let tags: Vec<[u64; 2]> = object.tags.iter().map(|(key, value)| [texts.rank(key), texts.rank(value)]).collect();
            message.packed(2, tags.iter().map(|tag| tag[0]));
            message.packed(3, tags.iter().map(|tag| tag[1]));
            let origin = &origins[&object.revision];
            let mut info = Message::default();
            info.number(1, object.version as u64);
            info.number(2, (origin.at / 1000) as u64);
            info.number(3, origin.changeset as u64);
            info.number(4, origin.user as u64);
            info.number(5, texts.rank(&origin.user_name));
            if has_history {
                info.number(6, object.visible as u64);
            }
            message.bytes(4, &info.0);
            match &object.data {
                Data::Node { .. } => {}
                Data::Way(nodes) => message.packed_deltas(8, nodes.iter().copied()),
                Data::Relation(members) => {
                    message.packed(8, members.iter().map(|member| texts.rank(&member.role)));
                    message.packed_deltas(9, members.iter().map(|member| member.id));
                    message.packed(10, members.iter().map(|member| member.kind as u64));
                }
            }
            group.bytes(if object.kind() == Kind::Way { 3 } else { 4 }, &message.0);
        }
    }
    let mut table = Message::default();
    texts.all.iter().for_each(|text| table.bytes(1, text.as_bytes()));
    let mut block = Message::default();
    block.bytes(1, &table.0);
    block.bytes(2, &group.0);
    blob("OSMData", &block)
}

fn nodes<'o>(objects: &'o [Object], origins: &'o Origins, has_history: bool, texts: &mut Texts<'o>) -> Message {
    let origin = |object: &Object| &origins[&object.revision];
    let place = |object: &Object| if let Data::Node { lat, lon } = object.data { [lat as i64, lon as i64] } else { [0; 2] };
    let mut info = Message::default();
    info.packed(1, objects.iter().map(|object| object.version as u64));
    info.packed_deltas(2, objects.iter().map(|object| origin(object).at / 1000));
    info.packed_deltas(3, objects.iter().map(|object| origin(object).changeset));
    info.packed_deltas(4, objects.iter().map(|object| origin(object).user));
    info.packed_deltas(5, objects.iter().map(|object| texts.rank(&origin(object).user_name) as i64));
    if has_history {
        info.packed(6, objects.iter().map(|object| object.visible as u64));
    }
    let mut dense = Message::default();
    dense.packed_deltas(1, objects.iter().map(|object| object.id));
    dense.bytes(5, &info.0);
    dense.packed_deltas(8, objects.iter().map(|object| place(object)[0]));
    dense.packed_deltas(9, objects.iter().map(|object| place(object)[1]));
    if objects.iter().any(|object| !object.tags.is_empty()) {
        let mut tags = Vec::new();
        for object in objects {
            for (key, value) in &object.tags {
                tags.extend([texts.rank(key), texts.rank(value)]);
            }
            tags.push(0);
        }
        dense.packed(10, tags);
    }
    dense
}
