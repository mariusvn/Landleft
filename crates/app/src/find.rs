//! What a line typed in Search means, and what it finds.

use crate::object::{name_of, title};
use crate::view::{from_place, spot_of, Spot, LAST_ZOOM};
use i18n::tr;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use store::{Db, Kind, Revision, Tags, World};

#[derive(Clone, PartialEq, Debug)]
pub enum Query {
    /// With a zoom when it says one.
    Place(Spot, Option<f64>),
    Object(Kind, i64),
    /// None: any value.
    Tag(String, Option<String>),
    /// Folded.
    Name(String),
}

impl Query {
    /// None: nothing to look for yet.
    pub fn parse(text: &str) -> Option<Query> {
        let text = text.trim();
        if let Some((spot, zoom)) = place(text) {
            return Some(Query::Place(spot, zoom));
        }
        if let Some((kind, id)) = object(text) {
            return Some(Query::Object(kind, id));
        }
        if let Some((key, value)) = text.split_once('=') {
            let (key, value) = (key.trim(), value.trim());
            return (!key.is_empty() && !value.is_empty()).then(|| Query::Tag(key.into(), (value != "*").then(|| value.into())));
        }
        let name = fold(text);
        (name.chars().count() > 1).then_some(Query::Name(name))
    }
}

/// Small letters without accents.
pub fn fold(text: &str) -> String {
    let is_accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    let plain = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(text).chars().filter(|&c| !is_accent(c)).collect::<String>();
    plain.to_lowercase().replace('œ', "oe").replace('æ', "ae").replace('’', "'")
}

/// "43.41, 3.7", "43,41 3,7", "14/43.41/3.7", or an address that holds one of them after its `#`.
pub fn place(text: &str) -> Option<(Spot, Option<f64>)> {
    let text = text.rsplit('#').next()?.trim_start_matches("map=").trim_start_matches("geo:");
    let read = |words: Vec<&str>| words.iter().map(|word| word.trim().parse::<f64>().ok()).collect::<Option<Vec<f64>>>();
    let numbers = if text.contains('/') {
        // the page of a server also writes its style there
        read(text.split('/').take(3).collect()).filter(|numbers| numbers.len() == 3)?
    } else if let Some(numbers) = read(text.split([',', ';']).collect()).filter(|numbers| numbers.len() == 2) {
        numbers
    } else {
        let with_points = text.replace(',', ".").replace(';', " ");
        read(with_points.split_whitespace().map(|word| word.trim_end_matches('.')).collect()).filter(|numbers| numbers.len() == 2)?
    };
    let (zoom, lat, lon) = match numbers[..] {
        [zoom, lat, lon] => (Some(zoom), lat, lon),
        [lat, lon] => (None, lat, lon),
        _ => return None,
    };
    let is_right = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && zoom.is_none_or(|zoom| (0.0..=LAST_ZOOM).contains(&zoom));
    is_right.then(|| (spot_of(lat, lon), zoom))
}

/// "way 123", "w123", "https://www.openstreetmap.org/way/123".
fn object(text: &str) -> Option<(Kind, i64)> {
    let text = text.to_lowercase();
    let mut parts = text.trim_end_matches('/').rsplit('/');
    let (last, before) = (parts.next()?, parts.next());
    let digits = last.find(|c: char| c.is_ascii_digit())?;
    let kind = match (last[..digits].trim(), before) {
        ("", Some(kind)) => Kind::from_name(kind)?,
        ("n", _) => Kind::Node,
        ("w", _) => Kind::Way,
        ("r", _) => Kind::Relation,
        (word, _) => Kind::from_name(word)?,
    };
    Some((kind, last[digits..].parse().ok()?))
}

#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    Place(Spot, Option<f64>),
    Object { kind: Kind, id: i64, name: String, note: String },
}

struct Name {
    kind: Kind,
    id: i64,
    folded: Box<str>,
    name: Box<str>,
    /// The tag that says what it is.
    what: Box<str>,
}

/// Every name of a world, kept while it is open: half a million of them in a region.
#[derive(Default)]
pub struct Names {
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
    pub fn follow(&mut self, world: &World, is_cancelled: &AtomicBool) -> store::Result<()> {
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
            all.lock().unwrap_or_else(std::sync::PoisonError::into_inner).add(kind, id, &tags);
            !is_cancelled.load(Ordering::Relaxed)
        })?;
        if !is_cancelled.load(Ordering::Relaxed) {
            // an upload that came meanwhile is read again
            *self = Names { revision: Some(db.revision), ..all.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner) };
        }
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

/// Given at most.
pub const MOST_HITS: usize = 300;
/// Those with the same name are often many: the nearest are looked for among this many.
const MOST_NEIGHBOURS: usize = 2000;

/// The nearest to `centre` first among those that fit as well. Not for the window's thread.
pub fn find(world: &World, names: &mut Names, query: &Query, centre: Spot, is_cancelled: &AtomicBool) -> store::Result<Vec<Hit>> {
    let found: Vec<(u8, Kind, i64, String, String)> = match query {
        Query::Place(spot, zoom) => return Ok(vec![Hit::Place(*spot, *zoom)]),
        &Query::Object(kind, id) => {
            let history = world.read()?.history(kind, id)?;
            let last = history.iter().rfind(|version| version.visible);
            let is_deleted = history.last().is_some_and(|version| !version.visible);
            let note = if is_deleted { tr!("deleted").to_string() } else { title(kind, id) };
            return Ok(last.map(|object| Hit::Object { kind, id, name: name_of(object), note }).into_iter().collect());
        }
        Query::Tag(key, value) => {
            let found = Mutex::new(Vec::new());
            world.tagged(key, value.as_deref(), &|kind, id, tags| {
                let name = tags.iter().find(|tag| tag.0 == "name").map_or_else(|| title(kind, id), |tag| tag.1.clone());
                let what = tags.iter().find(|tag| tag.0 == *key).map_or(String::new(), |tag| format!("{key}={}", tag.1));
                let mut found = found.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                found.push((0, kind, id, name, what));
                found.len() < MOST_HITS && !is_cancelled.load(Ordering::Relaxed)
            })?;
            found.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner)
        }
        Query::Name(text) => {
            names.follow(world, is_cancelled)?;
            names.holding(text).into_iter().take(MOST_NEIGHBOURS).map(|(rank, name)| (rank, name.kind, name.id, name.name.to_string(), name.what.to_string())).collect()
        }
    };
    let db = world.read()?;
    let mut far = Vec::with_capacity(found.len());
    for (rank, kind, id, name, what) in found {
        if is_cancelled.load(Ordering::Relaxed) {
            return Ok(vec![]);
        }
        far.push((rank, distance_from(&db, kind, id, centre)?, Hit::Object { kind, id, name, note: what }));
    }
    far.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    far.truncate(MOST_HITS);
    Ok(far.into_iter().map(|(_, metres, hit)| with_distance(hit, metres)).collect())
}

fn distance_from(db: &Db, kind: Kind, id: i64, centre: Spot) -> store::Result<f64> {
    let shape = db.shape(kind, id, None)?;
    let place = shape.and_then(|shape| shape.parts.first().and_then(|part| part.first()).copied());
    Ok(place.map_or(f64::INFINITY, |place| crate::measure::distance(place.map(from_place), centre)))
}

fn with_distance(hit: Hit, metres: f64) -> Hit {
    match hit {
        Hit::Object { kind, id, name, note } if metres.is_finite() => {
            let far = tr!("{value} km", value = i18n::format_decimal(metres / 1000.0, usize::from(metres < 10_000.0)));
            Hit::Object { kind, id, name, note: format!("{note}, {far}") }
        }
        hit => hit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_it_looks_for() {
        let place = |lat, lon, zoom| Some(Query::Place(spot_of(lat, lon), zoom));
        for text in ["43.41, 3.7", "43.41 3.7", "43,41 3,7", "43,41; 3,7", "geo:43.41,3.7", " 43.41,3.7 "] {
            assert_eq!(Query::parse(text), place(43.41, 3.7, None), "{text}");
        }
        for text in ["14/43.41/3.7", "http://127.0.0.1:8080/#14/43.41/3.7/atlas", "https://www.openstreetmap.org/#map=14/43.41/3.7"] {
            assert_eq!(Query::parse(text), place(43.41, 3.7, Some(14.0)), "{text}");
        }
        for text in ["way 12", "w12", "way12", "https://www.openstreetmap.org/way/12", "Way 12"] {
            assert_eq!(Query::parse(text), Some(Query::Object(Kind::Way, 12)), "{text}");
        }
        assert_eq!(Query::parse("highway = canal_street"), Some(Query::Tag("highway".into(), Some("canal_street".into()))));
        assert_eq!((Query::parse("shop=*"), Query::parse("shop="), Query::parse("a")), (Some(Query::Tag("shop".into(), None)), None, None));
        for (text, name) in [("Sète", "sete"), ("95 3000", "95 3000"), ("rue 12", "rue 12"), ("L’Œuvre", "l'oeuvre"), ("way station", "way station")] {
            assert_eq!(Query::parse(text), Some(Query::Name(name.into())), "{text}");
        }
    }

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
        let mut names = Names::default();
        let mut search = |text: &str| -> Vec<(i64, String)> {
            let hits = find(&world, &mut names, &Query::parse(text).unwrap(), [0.5; 2], &AtomicBool::new(false)).unwrap();
            hits.into_iter().map(|hit| if let Hit::Object { id, note, .. } = hit { (id, note) } else { unreachable!() }).collect()
        };
        use store::Action::*;
        send(&[(Create, -1, 0, "Le Café du Port", 0), (Create, -2, 0, "Cafe", 1_000_000), (Create, -3, 0, "Décaféiné", 0), (Create, -4, 0, "CAFÉ", 500_000)]);
        let ids = |found: Vec<(i64, String)>| found.into_iter().map(|hit| hit.0).collect::<Vec<i64>>();
        assert_eq!(search("café"), [(4, "amenity=cafe, 5.6 km".into()), (2, "amenity=cafe, 11 km".into()), (1, "amenity=cafe, 0.0 km".into()), (3, "amenity=cafe, 0.0 km".into())]);
        send(&[(Modify, 2, 1, "Bar", 0), (Delete { if_unused: false }, 4, 1, "", 0), (Create, -1, 0, "Café neuf", 0)]);
        assert_eq!((ids(search("cafe")), ids(search("bar")), ids(search("amenity=cafe")).len(), ids(search("n4"))), (vec![5, 1, 3], vec![2], 4, vec![4]));
        assert_eq!((search("n4")[0].1.as_str(), search("n99").len()), ("deleted", 0));
    }
}
