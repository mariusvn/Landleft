//! Finding objects of the map by their number, a tag or their name. The host searches: the names of a region are half a million.

use crate::geometry::{distance, from_place, MapSpot};
use crate::host::{Host, Question};
use crate::right::Refusal;
use crate::{lock, said_name};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Instant;
use store::{fold, Db, Kind, Revision, Tags, World};

/// Given at most.
pub const MOST_HITS: usize = 300;
/// Those with the same name are often many: the nearest are looked for among this many.
const MOST_NEIGHBOURS: usize = 2000;

#[derive(Clone, PartialEq, Debug)]
pub enum Wanted {
    Object(Kind, i64),
    /// `value`: None for any.
    Tag { key: String, value: Option<String> },
    /// A part of it, folded: see `store::fold`.
    Name(String),
}

/// The nearest to `centre` first among those that fit as well.
#[derive(Clone, PartialEq, Debug)]
pub struct FindObjects {
    pub wanted: Wanted,
    pub centre: MapSpot,
}

#[derive(Clone, PartialEq, Debug)]
pub struct FoundObject {
    pub kind: Kind,
    pub id: i64,
    /// None: it has none.
    pub name: Option<String>,
    /// The tag that says what it is, "amenity=cafe". Empty: none does, or it was asked for by its number.
    pub what: String,
    /// To the centre. None: not looked for, or nothing is drawn of it.
    pub metres: Option<f64>,
    pub is_deleted: bool,
}

impl Question for FindObjects {
    type Answer = Vec<FoundObject>;

    fn answer(self, host: &Host) -> Result<Vec<FoundObject>, Refusal> {
        self.answer_while(host, &|| true)
    }

    fn answer_while(self, host: &Host, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Vec<FoundObject>, Refusal> {
        let start = Instant::now();
        let found = find(&host.world, &host.names, &self, is_wanted)?;
        log::debug!("{:?}: {} found in {:.1?}", self.wanted, found.len(), start.elapsed());
        Ok(found)
    }
}

struct Name {
    kind: Kind,
    id: i64,
    folded: Box<str>,
    name: Box<str>,
    /// The tag that says what it is.
    what: Box<str>,
}

/// Every name of a world, kept while it is open.
#[derive(Default)]
pub(crate) struct Names {
    names: Vec<Name>,
    /// What it holds; None before it is read.
    revision: Option<Revision>,
}

/// What one shows of a tagged object beside its name.
fn what_is(tags: &Tags) -> String {
    let tells = |key: &str| !key.contains(':') && !["name", "ref", "type", "source", "note", "created_by", "operator", "wikidata", "wikipedia", "population", "alt_name", "old_name", "website"].contains(&key);
    let told = ["place", "amenity", "shop", "highway", "railway", "waterway", "natural", "landuse", "leisure", "tourism", "boundary", "building"];
    let known = told.iter().find_map(|key| tags.iter().find(|tag| tag.0 == *key));
    known.or_else(|| tags.iter().find(|tag| tells(&tag.0))).map_or(String::new(), |(key, value)| format!("{key}={value}"))
}

impl Names {
    fn add(&mut self, kind: Kind, id: i64, tags: &Tags) {
        if let Some((_, name)) = tags.iter().find(|tag| tag.0 == "name") {
            self.names.push(Name { kind, id, folded: fold(name).into(), name: name.as_str().into(), what: what_is(tags).into() });
        }
    }

    /// Reads them all the first time, then what uploads changed.
    fn follow(&mut self, world: &World, is_wanted: &(dyn Fn() -> bool + Sync)) -> store::Result<()> {
        let db = world.read()?;
        if let Some(known) = self.revision.filter(|&known| known <= db.revision) {
            let mut changed = HashSet::new();
            let mut is_import = false;
            for revision in known + 1..=db.revision {
                let changes = db.changes_in(revision)?;
                is_import |= changes.is_empty();
                changed.extend(changes.into_iter().map(|(kind, id, _)| (kind, id)));
            }
            if !is_import {
                if !changed.is_empty() {
                    self.names.retain(|name| !changed.contains(&(name.kind, name.id)));
                }
                for (kind, id) in changed {
                    if let Some(object) = db.object(kind, id)?.filter(|object| object.visible) {
                        self.add(kind, id, &object.tags);
                    }
                }
                self.revision = Some(db.revision);
                return Ok(());
            }
        }
        let all = Mutex::new(Names::default());
        world.tagged("name", None, &|kind, id, tags| {
            lock(&all).add(kind, id, &tags);
            is_wanted()
        })?;
        if !is_wanted() {
            return Err(store::Error::Cancelled);
        }
        // an upload that came meanwhile is read again
        *self = Names { names: std::mem::take(&mut lock(&all).names), revision: Some(db.revision) };
        Ok(())
    }

    /// Those that hold a folded text, the closest to it first: the same, one that starts with it, a word that does.
    fn holding(&self, text: &str) -> Vec<(u8, &Name)> {
        let rank = |name: &str| {
            let at = name.find(text)?;
            Some(if name.len() == text.len() {
                0
            } else if at == 0 {
                1
            } else if name.match_indices(text).any(|(at, _)| !name[..at].ends_with(char::is_alphanumeric)) {
                2
            } else {
                3
            })
        };
        let mut found: Vec<(u8, &Name)> = self.names.iter().filter_map(|name| Some((rank(&name.folded)?, name))).collect();
        found.sort_by_key(|(rank, name)| (*rank, !name.what.starts_with("place="), name.folded.len(), name.kind, name.id));
        found
    }
}

fn find(world: &World, names: &Mutex<Names>, asked: &FindObjects, is_wanted: &(dyn Fn() -> bool + Sync)) -> store::Result<Vec<FoundObject>> {
    let new = |kind, id, name, what| FoundObject { kind, id, name, what, metres: None, is_deleted: false };
    let found: Vec<(u8, FoundObject)> = match &asked.wanted {
        &Wanted::Object(kind, id) => {
            let history = world.read()?.history(kind, id)?;
            let is_deleted = history.last().is_some_and(|version| !version.visible);
            let last = history.iter().rfind(|version| version.visible);
            return Ok(last.map(|object| FoundObject { is_deleted, ..new(kind, id, said_name(&object.tags), String::new()) }).into_iter().collect());
        }
        Wanted::Tag { key, value } => {
            let found = Mutex::new(Vec::new());
            world.tagged(key, value.as_deref(), &|kind, id, tags| {
                let of = |key: &str| tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.clone());
                let mut found = lock(&found);
                found.push((0, new(kind, id, of("name"), format!("{key}={}", of(key).unwrap_or_default()))));
                found.len() < MOST_HITS && is_wanted()
            })?;
            std::mem::take(&mut *lock(&found))
        }
        Wanted::Name(text) => {
            let mut names = lock(names);
            // whoever held it may have taken a while
            if !is_wanted() {
                return Err(store::Error::Cancelled);
            }
            names.follow(world, is_wanted)?;
            names.holding(text).into_iter().take(MOST_NEIGHBOURS).map(|(rank, name)| (rank, new(name.kind, name.id, Some(name.name.to_string()), name.what.to_string()))).collect()
        }
    };
    let db = world.read()?;
    let mut far = Vec::with_capacity(found.len());
    for (rank, object) in found {
        if !is_wanted() {
            return Err(store::Error::Cancelled);
        }
        let metres = distance_from(&db, object.kind, object.id, asked.centre)?;
        far.push((rank, metres.unwrap_or(f64::INFINITY), FoundObject { metres, ..object }));
    }
    far.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    far.truncate(MOST_HITS);
    Ok(far.into_iter().map(|(_, _, object)| object).collect())
}

fn distance_from(db: &Db, kind: Kind, id: i64, centre: MapSpot) -> store::Result<Option<f64>> {
    let shape = db.shape(kind, id, None)?;
    let place = shape.and_then(|shape| shape.parts.first().and_then(|part| part.first()).copied());
    Ok(place.map(|place| distance(place.map(from_place), centre)).filter(|metres| metres.is_finite()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_world() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Land, owner: "mvan" }).unwrap();
        let send = |changes: &[(store::Action, i64, u32, &str, i32)]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            let change = |&(action, id, version, name, lon): &(store::Action, i64, u32, &str, i32)| store::Change { action, id, version, tags: vec![("amenity".into(), "cafe".into()), ("name".into(), name.into())], data: store::Data::Node { lat: 0, lon } };
            edit.upload(changeset, &changes.iter().map(change).collect::<Vec<_>>()).unwrap();
            edit.commit().unwrap();
        };
        let names = Mutex::new(Names::default());
        let search = |wanted: Wanted| find(&world, &names, &FindObjects { wanted, centre: [0.5; 2] }, &|| true).unwrap();
        let named = |text: &str| search(Wanted::Name(fold(text))).into_iter().map(|found| (found.id, found.metres.unwrap().round())).collect::<Vec<_>>();
        let ids = |found: Vec<(i64, f64)>| found.into_iter().map(|found| found.0).collect::<Vec<i64>>();
        use store::Action::*;
        send(&[(Create, -1, 0, "Le Café du Port", 0), (Create, -2, 0, "Cafe", 1_000_000), (Create, -3, 0, "Décaféiné", 0), (Create, -4, 0, "CAFÉ", 500_000)]);
        // given up before the end: nothing is kept of it
        assert!(find(&world, &names, &FindObjects { wanted: Wanted::Name("cafe".into()), centre: [0.5; 2] }, &|| false).is_err());
        assert_eq!(named("café"), [(4, 5566.0), (2, 11132.0), (1, 0.0), (3, 0.0)]);
        send(&[(Modify, 2, 1, "Bar", 0), (Delete { if_unused: false }, 4, 1, "", 0), (Create, -1, 0, "Café neuf", 0)]);
        assert_eq!((ids(named("cafe")), ids(named("bar"))), (vec![5, 1, 3], vec![2]));
        let cafes = search(Wanted::Tag { key: "amenity".into(), value: Some("cafe".into()) });
        assert_eq!((cafes.len(), cafes[0].what.as_str()), (4, "amenity=cafe"));
        let deleted = search(Wanted::Object(Kind::Node, 4));
        assert_eq!((deleted[0].name.as_deref(), deleted[0].is_deleted), (Some("CAFÉ"), true));
        assert!(search(Wanted::Object(Kind::Node, 99)).is_empty());
    }
}
