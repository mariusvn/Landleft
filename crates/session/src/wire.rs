//! What travels between two landleft, as bytes. Both sides have the same version, so nothing says what it is: values follow each
//! other in the order of their fields, numbers as they are in memory, lists and texts after their length.
//!
//! Bytes come from anybody: whatever they are, reading them gives a value or `Rubbish`, never a panic, and takes no more memory
//! than what really came.

use crate::about::About;
use crate::failures::WrongPassword;
use crate::dictionary::DictionaryReport;
use crate::live::{Again, Applying, Cursor, DocumentKey, LongWork, Myself, News, Opened, Present, Say, Shared, Spot};
use crate::lore::{Lore, LoreText};
use crate::password::{NewPassword, PasswordOffer};
use crate::problems::{CutArea, LooseCoast, Problems};
use crate::properties::Properties;
use crate::right::Refusal;
use crate::saved_views::SavedViewChange;
use crate::search::{FoundObject, Wanted};
use crate::styles::{SharedStyle, Styles};
use map::{Compression, Image, Style, WorldChange};
use std::sync::Arc;
use store::{
    Area, Base, Changeset, ChronicleEntry, Counts, DictionaryEntry, Field, Frame, Geometry, Kind, Left, LeftBecause, LoreDate, LoreDocument, LoreFound, LoreHit, LoreNote, LoreNoteDetails, LoreProperty,
    LoreThing, LoreVersion, Redrawn, RemovedLore, RestorePoint, RevisionInfo, Right, Rights, Role, SavedView, Settings, Shape, Sights,
};

/// Bytes that say nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rubbish;

pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader(bytes)
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Rubbish> {
        let (taken, left) = self.0.split_at_checked(count).ok_or(Rubbish)?;
        self.0 = left;
        Ok(taken)
    }

    fn length(&mut self) -> Result<usize, Rubbish> {
        Ok(u32::get(self)? as usize)
    }

    /// What was not read yet, for whoever knows what it is.
    pub fn rest(self) -> &'a [u8] {
        self.0
    }

    /// Something left over is rubbish too.
    pub fn finish(self) -> Result<(), Rubbish> {
        if self.0.is_empty() { Ok(()) } else { Err(Rubbish) }
    }
}

pub trait Wire: Sized {
    fn put(&self, out: &mut Vec<u8>);
    fn get(reader: &mut Reader) -> Result<Self, Rubbish>;

    /// The values of a list: a hook for those that can be copied all at once.
    fn put_all(values: &[Self], out: &mut Vec<u8>) {
        for value in values {
            value.put(out);
        }
    }

    fn get_all(count: usize, reader: &mut Reader) -> Result<Vec<Self>, Rubbish> {
        // each takes a byte at least: a length that cannot be true reserves nothing
        if count > reader.0.len() {
            return Err(Rubbish);
        }
        let mut values = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            values.push(Self::get(reader)?);
        }
        Ok(values)
    }
}

pub fn encode(value: &impl Wire) -> Vec<u8> {
    let mut out = Vec::new();
    value.put(&mut out);
    out
}

pub fn decode<T: Wire>(bytes: &[u8]) -> Result<T, Rubbish> {
    let mut reader = Reader(bytes);
    let value = T::get(&mut reader)?;
    reader.finish()?;
    Ok(value)
}

/// `wire!(struct Name { field, … })`, or `wire!(enum Name { 0 Unit, 1 Tuple(a, b), 2 Struct { field } })`. The type must be in scope
/// under this name. One that has a field or a variant more does not compile.
macro_rules! wire {
    (struct $name:ident { $($field:ident),* $(,)? }) => {
        #[allow(unused_variables)]
        impl $crate::wire::Wire for $name {
            fn put(&self, out: &mut Vec<u8>) {
                let $name { $($field),* } = self;
                $($crate::wire::Wire::put($field, out);)*
            }

            fn get(reader: &mut $crate::wire::Reader) -> Result<Self, $crate::wire::Rubbish> {
                Ok($name { $($field: $crate::wire::Wire::get(reader)?),* })
            }
        }
    };
    (enum $name:ident { $($number:literal $variant:ident $(($($inner:ident),*))? $({ $($field:ident),* })?),* $(,)? }) => {
        impl $crate::wire::Wire for $name {
            fn put(&self, out: &mut Vec<u8>) {
                match self {
                    $($name::$variant $(($($inner),*))? $({ $($field),* })? => {
                        out.push($number);
                        $($($crate::wire::Wire::put($inner, out);)*)?
                        $($($crate::wire::Wire::put($field, out);)*)?
                    })*
                }
            }

            fn get(reader: &mut $crate::wire::Reader) -> Result<Self, $crate::wire::Rubbish> {
                Ok(match <u8 as $crate::wire::Wire>::get(reader)? {
                    $($number => $name::$variant $(($({ let $inner = $crate::wire::Wire::get(reader)?; $inner }),*))? $({ $($field: $crate::wire::Wire::get(reader)?),* })?,)*
                    _ => return Err($crate::wire::Rubbish),
                })
            }
        }
    };
}
pub(crate) use wire;

macro_rules! numbers {
    ($($number:ty),*) => {
        $(impl Wire for $number {
            fn put(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }

            fn get(reader: &mut Reader) -> Result<Self, Rubbish> {
                let bytes = reader.take(size_of::<$number>())?;
                Ok(<$number>::from_le_bytes(bytes.try_into().map_err(|_| Rubbish)?))
            }
        })*
    };
}
numbers!(u32, u64, i32, i64);

/// As wide on every computer.
impl Wire for usize {
    fn put(&self, out: &mut Vec<u8>) {
        (*self as u64).put(out);
    }

    fn get(reader: &mut Reader) -> Result<usize, Rubbish> {
        u64::get(reader)?.try_into().map_err(|_| Rubbish)
    }
}

impl Wire for u8 {
    fn put(&self, out: &mut Vec<u8>) {
        out.push(*self);
    }

    fn get(reader: &mut Reader) -> Result<u8, Rubbish> {
        Ok(reader.take(1)?[0])
    }

    fn put_all(values: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(values);
    }

    fn get_all(count: usize, reader: &mut Reader) -> Result<Vec<u8>, Rubbish> {
        Ok(reader.take(count)?.to_vec())
    }
}

/// What is not a number would spread through everything computed with it.
impl Wire for f64 {
    fn put(&self, out: &mut Vec<u8>) {
        self.to_bits().put(out);
    }

    fn get(reader: &mut Reader) -> Result<f64, Rubbish> {
        Some(f64::from_bits(u64::get(reader)?)).filter(|number| number.is_finite()).ok_or(Rubbish)
    }
}

impl Wire for bool {
    fn put(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }

    fn get(reader: &mut Reader) -> Result<bool, Rubbish> {
        match u8::get(reader)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Rubbish),
        }
    }
}

impl Wire for () {
    fn put(&self, _: &mut Vec<u8>) {}

    fn get(_: &mut Reader) -> Result<(), Rubbish> {
        Ok(())
    }
}

impl Wire for String {
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        out.extend_from_slice(self.as_bytes());
    }

    fn get(reader: &mut Reader) -> Result<String, Rubbish> {
        let length = reader.length()?;
        std::str::from_utf8(reader.take(length)?).map(str::to_string).map_err(|_| Rubbish)
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        T::put_all(self, out);
    }

    fn get(reader: &mut Reader) -> Result<Vec<T>, Rubbish> {
        let count = reader.length()?;
        T::get_all(count, reader)
    }
}

impl Wire for Arc<[u8]> {
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        out.extend_from_slice(self);
    }

    fn get(reader: &mut Reader) -> Result<Arc<[u8]>, Rubbish> {
        let length = reader.length()?;
        Ok(reader.take(length)?.into())
    }
}

impl<T: Wire, const N: usize> Wire for [T; N] {
    fn put(&self, out: &mut Vec<u8>) {
        T::put_all(self, out);
    }

    fn get(reader: &mut Reader) -> Result<[T; N], Rubbish> {
        T::get_all(N, reader)?.try_into().map_err(|_| Rubbish)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        if let Some(value) = self {
            value.put(out);
        }
    }

    fn get(reader: &mut Reader) -> Result<Option<T>, Rubbish> {
        Ok(if bool::get(reader)? { Some(T::get(reader)?) } else { None })
    }
}

impl<T: Wire, E: Wire> Wire for Result<T, E> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_ok().put(out);
        match self {
            Ok(value) => value.put(out),
            Err(e) => e.put(out),
        }
    }

    fn get(reader: &mut Reader) -> Result<Result<T, E>, Rubbish> {
        Ok(if bool::get(reader)? { Ok(T::get(reader)?) } else { Err(E::get(reader)?) })
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
        self.1.put(out);
    }

    fn get(reader: &mut Reader) -> Result<(A, B), Rubbish> {
        Ok((A::get(reader)?, B::get(reader)?))
    }
}

// ---------------- live documents ----------------

wire!(enum DocumentKey { 0 Note(id), 1 Text(id), 2 Draft(word), 3 Dictionary });
wire!(enum Say {
    0 Open { document, again },
    1 Close { document },
    2 Change { document, number, change, update, is_apart },
    3 Cursor { document, number, spot },
    4 Hurry,
    5 CancelWork { window, what },
});
wire!(struct Again { number, author });
wire!(struct Opened { number, author, changes, state });
wire!(struct Spot { after });
wire!(struct Cursor { window, name, spot });
wire!(enum News {
    0 Opened { document, opened },
    1 Changed { document, number, update },
    2 Refused { document, number, taken, because },
    3 Safe { document, number, author, changes },
    4 NotSaved(why),
    5 Cursor { document, number, cursor },
    6 Note(note),
    7 ReadAgain(shared),
    8 People(present),
    9 StartAgain,
    10 Account(account),
    11 WorldChanged(change),
    12 Applying(applying),
});
wire!(struct Applying { by, window, what });
wire!(enum LongWork { 0 Dictionary { percent }, 1 Tag, 2 Undo });
wire!(enum Shared { 0 LoreNotes, 1 LoreNote(note), 2 LoreDocuments(note), 3 SavedViews, 4 Accounts, 5 RestorePoints, 6 Styles, 7 Dictionary, 8 Properties });
wire!(struct Myself { name, role, rights, is_disabled, owner });
wire!(struct Present { window, user, name, is_host, is_away });

// ---------------- passwords ----------------

wire!(struct PasswordOffer { number, host_key, salt });
wire!(struct NewPassword { number, window_key, salt, hidden_key, proof });
wire!(enum WrongPassword { 0 Wrong, 1 Wait(seconds) });

// ---------------- styles ----------------

wire!(struct Styles { all, served, shown, icons });
wire!(struct SharedStyle { word, published, draft, publications, writers });

// ---------------- search, problems, dictionary, properties, saved views ----------------

wire!(enum Wanted { 0 Object(kind, id), 1 Tag { key, value }, 2 Name(text) });
wire!(struct FoundObject { kind, id, name, what, metres, is_deleted });
wire!(struct LooseCoast { node, ends, metres, near });
wire!(struct CutArea { relation, name, ends });
wire!(struct Problems { coastlines, coastline_count, areas, area_count, tags, tag_count });
wire!(struct DictionaryReport { applied, uses, unknown, unknown_count });
wire!(struct Properties { settings, credit });
wire!(enum SavedViewChange { 0 Add(view), 1 Rename { view, name }, 2 Remove(view) });

// ---------------- the lore ----------------

wire!(struct LoreNote { id, kind, name, lat, lon });
wire!(struct LoreProperty { name, value, target, is_target_removed });
wire!(struct LoreDate { text, year, last_year });
wire!(struct LoreDocument { id, note, title, date, written, author });
wire!(struct LoreNoteDetails { note, created, author, removed, properties, documents, linked_from });
wire!(struct LoreVersion { at, user, author, title, words });
wire!(struct LoreThing { note, document, name });
wire!(struct ChronicleEntry { thing, date, year, last_year });
wire!(struct RemovedLore { thing, kind, at });
wire!(enum LoreFound { 0 Name, 1 Property(name, value), 2 Text(text) });
wire!(struct LoreHit { thing, note, found });
wire!(struct Lore { notes, world_documents, removed, chronicle });
wire!(struct LoreText { note, title, text });

// ---------------- types of the world and of the map ----------------

wire!(enum Role { 0 Owner, 1 Editor, 2 Viewer });

impl Wire for Rights {
    fn put(&self, out: &mut Vec<u8>) {
        Right::TICKS.map(|right| self.has(right)).put(out);
    }

    fn get(reader: &mut Reader) -> Result<Rights, Rubbish> {
        let ticks = <[bool; 4]>::get(reader)?;
        Ok(Right::TICKS.into_iter().zip(ticks).fold(Rights::NONE, |rights, (right, is_ticked)| rights.with(right, is_ticked)))
    }
}
wire!(enum Right { 0 Map, 1 Lore, 2 Styles, 3 History, 4 Ownership });
wire!(enum Refusal { 0 NotAllowed { right, owner }, 1 NotFromAfar, 2 NoAccount, 3 WrongPassword(why), 4 Expired, 5 Failed(what), 6 Gone, 7 Cancelled });
wire!(enum Kind { 0 Node, 1 Way, 2 Relation });
wire!(enum Geometry { 0 Point, 1 Line, 2 Area });
wire!(struct Shape { kind, id, geometry, tags, models, parts });
wire!(struct Area { min_lat, min_lon, max_lat, max_lon });
wire!(struct Frame { min, max });
wire!(struct Redrawn { frame, first_zoom, last_zoom });
wire!(struct WorldChange { revision, areas });
wire!(struct Counts { nodes, ways, relations });
wire!(struct RevisionInfo { at, changeset, user, user_name });
wire!(struct Changeset { id, user, user_name, opened, closed, last_change, tags, created, modified, deleted, area });
wire!(struct RestorePoint { id, name, revision, at });
wire!(struct Left { kind, id, tags, because, by, at });
wire!(enum LeftBecause { 0 EditedSince, 1 StillUsed, 2 PartsMissing });
wire!(struct SavedView { name, zoom, lat, lon });
wire!(struct Sights { densest, coast, crossing });
wire!(struct Field { key, kind });
wire!(struct DictionaryEntry { tag, names, geometry, fields, similar_to, first_zoom, description, is_hidden });
wire!(struct Settings { name, base, credit, licence, first_view, largest_area, most_nodes });
wire!(enum Base { 0 Ocean, 1 Land });
wire!(struct About { id, name, base, first_view, host });

/// As the text it is in the world file.
impl Wire for Style {
    fn put(&self, out: &mut Vec<u8>) {
        self.to_string().put(out);
    }

    fn get(reader: &mut Reader) -> Result<Style, Rubbish> {
        // a line that is not understood is left out, as when a style is opened: no reason to close a connection
        Ok(Style::parse(&String::get(reader)?).0)
    }
}

/// As a file: ten times smaller. One that is too large for a graphics card would end the program.
impl Wire for Image {
    fn put(&self, out: &mut Vec<u8>) {
        self.png(Compression::Fast).put(out);
    }

    fn get(reader: &mut Reader) -> Result<Image, Rubbish> {
        Image::from_png(&Vec::<u8>::get(reader)?, crate::map_picture::LARGEST_PREVIEW).ok_or(Rubbish)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }

    /// There and back; then cut at each length, and with bytes changed at random.
    fn check<T: Wire + PartialEq>(value: T) {
        let bytes = encode(&value);
        assert!(decode::<T>(&bytes).is_ok_and(|back| back == value), "{bytes:?}");
        for length in 0..bytes.len() {
            assert!(decode::<T>(&bytes[..length]).is_err(), "{length} of {bytes:?}");
        }
        assert!(decode::<T>(&[&bytes[..], &[0]].concat()).is_err());
        let mut state = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..500 {
            let mut changed = bytes.clone();
            for _ in 0..1 + random(&mut state) % 4 {
                if !changed.is_empty() {
                    let at = random(&mut state) % changed.len();
                    changed[at] = random(&mut state) as u8;
                }
            }
            // any answer will do, but for a panic
            let _ = decode::<T>(&changed);
        }
    }

    #[test]
    fn everything_comes_back_and_rubbish_is_refused() {
        check(());
        check((u64::MAX, -1i64));
        check(vec![Some("été".to_string()), None, Some(String::new())]);
        check([1.5f64, -0.0]);
        check(vec![0u8, 1, 255]);
        let view = SavedView { name: "Vieux pont".into(), zoom: 14.5, lat: 43.6, lon: -3.87 };
        check(Ok::<Option<Vec<SavedView>>, Refusal>(Some(vec![view.clone(), view])));
        check(Err::<(), Refusal>(Refusal::NotAllowed { right: Right::Styles, owner: "Zoé".into() }));
        check(Err::<(), Refusal>(Refusal::Failed("disk full".into())));
        check(vec![Refusal::NoAccount, Refusal::NotFromAfar]);
        check(Sights { densest: Some([43.6, 3.87]), coast: None, crossing: Some([0.0, -180.0]) });
        check(Image { width: 2, height: 1, rgba: vec![1, 2, 3, 255, 4, 5, 6, 255] });
        let spot = Some(Spot { after: Some((7, 12)) });
        check(vec![
            Say::Open { document: DocumentKey::Text(3), again: Some(Again { number: 1, author: u64::MAX }) },
            Say::Change { document: DocumentKey::Note(-3), number: 1, change: 2, update: Arc::from([1, 2, 3]), is_apart: true },
            Say::Cursor { document: DocumentKey::Text(3), number: 1, spot },
            Say::Close { document: DocumentKey::Draft("atlas-2".into()) },
        ]);
        let opened = Opened { number: 1, author: 2, changes: 3, state: Arc::from([9; 40]) };
        let note = LoreNote { id: 1, kind: "town".into(), name: "Salvenac".into(), lat: 436_000_000, lon: -38_700_000 };
        check(vec![
            News::Opened { document: DocumentKey::Text(3), opened: Ok(opened) },
            News::Opened { document: DocumentKey::Text(4), opened: Err(Refusal::NoAccount) },
            News::Cursor { document: DocumentKey::Text(3), number: 1, cursor: Cursor { window: 2, name: "Zoé".into(), spot } },
            News::Note(note.clone()),
            News::ReadAgain(Shared::LoreDocuments(None)),
            News::People(vec![Present { window: 1, user: 1, name: "Zoé".into(), is_host: true, is_away: false }]),
            News::StartAgain,
            News::WorldChanged(WorldChange { revision: 9, areas: Some(vec![Redrawn { frame: Frame { min: [1, 2], max: [3, 4] }, first_zoom: 14, last_zoom: 20 }]) }),
            News::Account(Myself { name: "Zoé".into(), role: Role::Editor, rights: Rights::NEW, is_disabled: false, owner: "mvan".into() }),
        ]);
        check(vec![Say::Close { document: DocumentKey::Dictionary }]);
        check(vec![News::Applying(Some(Applying { by: "Zoé".into(), window: Some(3), what: LongWork::Dictionary { percent: 40 } })), News::Applying(Some(Applying { by: String::new(), window: None, what: LongWork::Undo })), News::Applying(None), News::ReadAgain(Shared::Dictionary), News::ReadAgain(Shared::Properties)]);
        check(vec![Wanted::Object(Kind::Way, -3), Wanted::Tag { key: "highway".into(), value: None }, Wanted::Name("sete".into())]);
        check(FoundObject { kind: Kind::Relation, id: 7, name: None, what: "place=town".into(), metres: Some(12.5), is_deleted: false });
        let tag: store::Tag = ("highway".into(), "canal_street".into());
        check(Problems {
            coastlines: vec![LooseCoast { node: 1, ends: Some([[0.5, 0.25], [0.5, 0.5]]), metres: 3.0, near: Some("Salvenac".into()) }],
            coastline_count: 1,
            areas: vec![CutArea { relation: 2, name: None, ends: None }],
            area_count: 900,
            tags: vec![(tag.clone(), 3)],
            tag_count: 1,
        });
        let entry = DictionaryEntry {
            names: vec![("fr".into(), "Rue-canal".into())],
            fields: vec![Field { key: "width".into(), kind: "metres".into() }],
            similar_to: Some(tag.clone()),
            first_zoom: Some(11),
            ..DictionaryEntry::new(tag.clone(), Geometry::Line)
        };
        check(DictionaryReport { applied: vec![entry], uses: vec![(tag, 2)], unknown: vec![], unknown_count: 0 });
        let settings = Settings { name: "Salvenac".into(), base: Base::Ocean, credit: String::new(), licence: "CC0".into(), first_view: Some([12.0, 43.6, -3.8]), largest_area: Some(0.5), most_nodes: Some(70_000) };
        check(Properties { settings, credit: "CC0".into() });
        check(PasswordOffer { number: "7".into(), host_key: [1; 32], salt: Some([2; 16]) });
        check(Refusal::WrongPassword(WrongPassword::Wait(4)));
        assert!(decode::<f64>(&f64::NAN.to_bits().to_le_bytes()).is_err());
        // four billion views announced in four bytes
        assert!(decode::<Vec<SavedView>>(&[255; 4]).is_err());
        assert!(decode::<Image>(&encode(&((u32::MAX, u32::MAX), Vec::<u8>::new()))).is_err());
    }

    #[test]
    fn a_style_travels_as_its_text() {
        for style in [Style::atlas(), Style::chart(), Style::night()] {
            assert!(decode::<Style>(&encode(&style)).is_ok_and(|back| back == style), "{}", style.name);
        }
    }
}
