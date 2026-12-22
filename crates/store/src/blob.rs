//! Tags, node lists and members packed in blobs: variable-length integers, texts preceded by their length.

use crate::types::{Kind, Member, Tags};
use crate::{Error, Result};

fn put(out: &mut Vec<u8>, mut value: u64) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
