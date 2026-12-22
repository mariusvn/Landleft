//! Tags, node lists, members and shapes packed in blobs: variable-length integers, texts preceded by their length.

use crate::shape::{meaning, Geometry, Place};
use crate::types::{Kind, Member, Tag, Tags};
use crate::{Error, Result};

pub fn put(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Small whether positive or negative.
fn put_signed(out: &mut Vec<u8>, value: i64) {
    put(out, ((value << 1) ^ (value >> 63)) as u64);
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn damaged() -> Error {
        Error::Damaged("unreadable blob".into())
    }

    fn unsigned(&mut self) -> Result<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first().ok_or_else(Self::damaged)?;
            self.0 = rest;
            value |= ((byte & 127) as u64) << shift;
            if byte < 128 {
                return Ok(value);
            }
        }
        Err(Self::damaged())
    }

    fn signed(&mut self) -> Result<i64> {
        let value = self.unsigned()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    fn text(&mut self) -> Result<String> {
        let length = self.unsigned()? as usize;
        let (text, rest) = self.0.split_at_checked(length).ok_or_else(Self::damaged)?;
        self.0 = rest;
        String::from_utf8(text.to_vec()).map_err(|_| Self::damaged())
    }
}

/// The bytes of a tag, or only of its key, as they are inside those of `from_tags`.
pub fn from_tag(key: &str, value: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    put_text(&mut out, key);
    value.inspect(|value| put_text(&mut out, value));
    out
}

/// None when there are no tags: most nodes then cost nothing.
pub fn from_tags(tags: &[(String, String)]) -> Option<Vec<u8>> {
    if tags.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (key, value) in tags {
        put_text(&mut out, key);
        put_text(&mut out, value);
    }
    Some(out)
}

pub fn to_tags(blob: Option<&[u8]>) -> Result<Tags> {
    let mut reader = Reader(blob.unwrap_or_default());
    let mut tags = Vec::new();
    while !reader.0.is_empty() {
        tags.push((reader.text()?, reader.text()?));
    }
    Ok(tags)
}

pub fn from_ids(ids: &[i64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ids.len() * 2);
    let mut last = 0i64;
    for &id in ids {
        put_signed(&mut out, id.wrapping_sub(last));
        last = id;
    }
    out
}

pub fn to_ids(blob: &[u8]) -> Result<Vec<i64>> {
    let mut reader = Reader(blob);
    let mut ids = Vec::new();
    let mut last = 0i64;
    while !reader.0.is_empty() {
        last = last.wrapping_add(reader.signed()?);
        ids.push(last);
    }
    Ok(ids)
}

pub fn from_members(members: &[Member]) -> Vec<u8> {
    let mut out = Vec::new();
    for member in members {
        out.push(member.kind as u8);
        put_signed(&mut out, member.id);
        put_text(&mut out, &member.role);
    }
    out
}

pub fn to_members(blob: &[u8]) -> Result<Vec<Member>> {
    let mut reader = Reader(blob);
    let mut members = Vec::new();
    while let Some((&code, rest)) = reader.0.split_first() {
        reader.0 = rest;
        let kind = *Kind::ALL.get(code as usize).ok_or_else(Reader::damaged)?;
        members.push(Member { kind, id: reader.signed()?, role: reader.text()? });
    }
    Ok(members)
}

/// What the drawing needs of a shape, as packed in its blob.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Drawn {
    pub geometry: Geometry,
    /// Every node of an area's border is there, in order: moving one of them moves one place (see shape/follow.rs).
    pub is_whole: bool,
    pub depth: u8,
    pub tags: Tags,
    /// See `Shape::models`; `from_shape` gets them among the tags.
    pub models: Vec<(String, Tag)>,
    pub parts: Vec<Vec<Place>>,
}

const WHOLE: u8 = 4;
/// Above the bits of the geometry and of `WHOLE`: how many rings are around, for land and sea (see shape/coast.rs).
const DEPTH_SHIFT: u32 = 3;
const DEEPEST: usize = 31;
/// Instead of a geometry: the blob only says how it differs from another one.
const SPLICE: u8 = 3;

/// No count of places: changing one place, or adding one, only changes the bytes around it (see `splice`). Each place says
/// instead whether it is the last of its part.
pub fn from_shape(geometry: Geometry, is_whole: bool, tags: &[(String, String)], parts: &[Vec<Place>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + tags.iter().map(|tag| tag.0.len() + tag.1.len() + 2).sum::<usize>() + parts.iter().map(|part| part.len() * 5).sum::<usize>());
    out.push(geometry as u8 | if is_whole { WHOLE } else { 0 });
    put(&mut out, tags.len() as u64);
    for (key, value) in tags {
        put_text(&mut out, key);
        put_text(&mut out, value);
    }
    let mut last = [0i64; 2];
    for part in parts {
        for (i, place) in part.iter().enumerate() {
            let place = place.map(i64::from);
            let along = place[0] - last[0];
            put(&mut out, ((along << 1) ^ (along >> 63)) as u64 * 2 + (i + 1 == part.len()) as u64);
            put_signed(&mut out, place[1] - last[1]);
            last = place;
        }
    }
    out
}

pub fn to_shape(blob: &[u8]) -> Result<Drawn> {
    let mut reader = Reader(blob);
    let (&first, rest) = blob.split_first().ok_or_else(Reader::damaged)?;
    reader.0 = rest;
    let geometry = *[Geometry::Point, Geometry::Line, Geometry::Area].get((first & 3) as usize).ok_or_else(Reader::damaged)?;
    let (mut tags, mut models) = (Vec::new(), Vec::new());
    for _ in 0..reader.unsigned()? {
        let (key, value) = (reader.text()?, reader.text()?);
        match meaning::read_model(&key, &value) {
            Some(model) => models.push(model),
            None => tags.push((key, value)),
        }
    }
    let (mut parts, mut part) = (Vec::new(), Vec::new());
    let mut last = [0i64; 2];
    while !reader.0.is_empty() {
        let along = reader.unsigned()?;
        let (is_last, along) = (along & 1 == 1, along >> 1);
        last = [last[0].wrapping_add((along >> 1) as i64 ^ -((along & 1) as i64)), last[1].wrapping_add(reader.signed()?)];
        part.push([u32::try_from(last[0]).map_err(|_| Reader::damaged())?, u32::try_from(last[1]).map_err(|_| Reader::damaged())?]);
        if is_last {
            parts.push(std::mem::take(&mut part));
        }
    }
    if part.is_empty() { Ok(Drawn { geometry, is_whole: first & WHOLE != 0, depth: first >> DEPTH_SHIFT, tags, models, parts }) } else { Err(Reader::damaged()) }
}

/// The blob of a shape at another depth. Deeper than 31, only odd and even are told apart.
pub fn with_depth(mut blob: Vec<u8>, depth: usize) -> Vec<u8> {
    let depth = if depth > DEEPEST { DEEPEST - 1 + depth % 2 } else { depth };
    if let Some(first) = blob.first_mut() {
        *first = *first & (WHOLE | 3) | (depth as u8) << DEPTH_SHIFT;
    }
    blob
}

/// Bytes a splice must save: finding `new` again takes a search.
const WORTH_A_SPLICE: usize = if cfg!(test) { 8 } else { 2000 };

/// `old` as the bytes that differ from `new`, when it is worth it: moving one node of a country must not write its whole
/// border in the history.
pub fn splice(old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    let shortest = old.len().min(new.len());
    let start = (0..shortest).find(|&i| old[i] != new[i]).unwrap_or(shortest);
    let end = (0..shortest - start).find(|&i| old[old.len() - 1 - i] != new[new.len() - 1 - i]).unwrap_or(shortest - start);
    let mut out = vec![SPLICE];
    put(&mut out, start as u64);
    put(&mut out, end as u64);
    out.extend_from_slice(&old[start..old.len() - end]);
    (out.len() + WORTH_A_SPLICE <= old.len()).then_some(out)
}

pub fn is_splice(blob: &[u8]) -> bool {
    blob.first() == Some(&SPLICE)
}

/// The old blob, from its splice and the new one.
pub fn unsplice(splice: &[u8], new: &[u8]) -> Result<Vec<u8>> {
    let mut reader = Reader(splice.get(1..).ok_or_else(Reader::damaged)?);
    let (start, end) = (reader.unsigned()? as usize, reader.unsigned()? as usize);
    if start.checked_add(end).is_none_or(|kept| kept > new.len()) {
        return Err(Reader::damaged());
    }
    Ok([&new[..start], reader.0, &new[new.len() - end..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let tags = vec![("name".to_string(), "運河".to_string())];
        let parts = vec![vec![[0, u32::MAX], [u32::MAX, 0], [5, 5]], vec![[5, 5]]];
        for (geometry, is_whole) in [(Geometry::Point, false), (Geometry::Line, false), (Geometry::Area, true)] {
            let blob = from_shape(geometry, is_whole, &tags, &parts);
            assert_eq!(to_shape(&blob).unwrap(), Drawn { geometry, is_whole, depth: 0, tags: tags.clone(), models: vec![], parts: parts.clone() });
            for (depth, found) in [(1, 1), (31, 31), (32, 30), (33, 31)] {
                assert_eq!(to_shape(&with_depth(blob.clone(), depth)).unwrap(), Drawn { geometry, is_whole, depth: found, tags: tags.clone(), models: vec![], parts: parts.clone() });
            }
            for length in 0..blob.len() {
                // a cut blob may end on a part, but never makes one up
                assert!(to_shape(&blob[..length]).is_ok_and(|drawn| parts.starts_with(&drawn.parts)) || to_shape(&blob[..length]).is_err());
            }
        }
        assert!(to_shape(&[3, 0]).is_err() && to_shape(&[11, 0]).is_err() && to_shape(&[0, 0, 3, 0]).is_err());
    }

    #[test]
    fn splices() {
        let line = |moved: usize, length: usize| from_shape(Geometry::Line, false, &[], &[(0..length as u32).map(|i| [i * 1000, if i as usize == moved { 77 } else { 0 }]).collect()]);
        let (old, new) = (line(500, 1000), line(501, 1001));
        for (a, b) in [(&old, &new), (&new, &old), (&old, &line(500, 1001))] {
            let splice = splice(a, b).unwrap();
            assert!(is_splice(&splice) && splice.len() < 30, "{}", splice.len());
            assert_eq!(&unsplice(&splice, b).unwrap(), a);
        }
        assert_eq!(splice(b"different", b"all of it"), None);
        // bytes that both ends could claim
        assert_eq!(unsplice(&splice(&[1; 40], &[1; 30]).unwrap(), &[1; 30]).unwrap(), [1; 40]);
        assert!(unsplice(&[SPLICE, 9, 9], &[0; 10]).is_err() && unsplice(&[], &[]).is_err());
    }

    #[test]
    fn round_trips() {
        let tags = vec![("name".to_string(), "Rue-canal «é» 運河".to_string()), ("empty".to_string(), String::new())];
        assert_eq!(to_tags(from_tags(&tags).as_deref()).unwrap(), tags);
        assert_eq!((from_tags(&[]), to_tags(None).unwrap().len()), (None, 0));
        let ids = [5, 6, 4, 13_000_000_000, 1, i64::MAX, i64::MIN, -3];
        assert_eq!(to_ids(&from_ids(&ids)).unwrap(), ids);
        let members = vec![Member { kind: Kind::Relation, id: 9, role: "outer".into() }, Member { kind: Kind::Node, id: 1, role: String::new() }];
        assert_eq!(to_members(&from_members(&members)).unwrap(), members);
    }

    #[test]
    fn damaged_blobs_are_errors() {
        assert!(to_tags(Some(&[200, 1, 65])).is_err());
        assert!(to_ids(&[128, 128]).is_err());
        assert!(to_members(&[7, 0, 0]).is_err());
    }
}
