//! What is wrong in the map: open coastlines, broken areas, tags that nobody knows. The host checks once for everybody.

use crate::geometry::{distance, from_place, MapSpot};
use crate::host::{Host, Question};
use crate::right::Refusal;
use crate::{lock, said_name};
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use store::{Data, Db, Frame, Geometry, Kind, Revision, Tag, World};

/// Of each kind, given at most: an extract of a country may have thousands of cut areas.
pub const MOST_PROBLEMS: usize = 200;
/// Between two checks of everything: anybody may ask for them, as often as they click.
const WHOLE_PERIOD: Duration = Duration::from_secs(60);
/// Open coastlines whose nearest place is looked for.
const MOST_NAMED: usize = 50;

/// A coastline that does not go on.
#[derive(Clone, PartialEq, Debug)]
pub struct LooseCoast {
    /// One of its ends.
    pub node: i64,
    /// What to join.
    pub ends: Option<[MapSpot; 2]>,
    /// Between them.
    pub metres: f64,
    /// The name of the nearest town or village.
    pub near: Option<String>,
}

/// A multipolygon or a boundary that is not closed.
#[derive(Clone, PartialEq, Debug)]
pub struct CutArea {
    pub relation: i64,
    /// None: it has none.
    pub name: Option<String>,
    /// What to join.
    pub ends: Option<[MapSpot; 2]>,
}

/// The first ones of each kind, and how many there are.
#[derive(Clone, PartialEq, Debug)]
pub struct Problems {
    pub coastlines: Vec<LooseCoast>,
    pub coastline_count: u64,
    pub areas: Vec<CutArea>,
    pub area_count: u64,
    /// Neither OpenStreetMap nor the dictionary has them; with their number of uses.
    pub tags: Vec<(Tag, u64)>,
    pub tag_count: u64,
}

/// Those there are now: only what uploads touched since the last time is checked, unless `is_whole` and everything was not checked
/// a moment ago.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadProblems {
    pub is_whole: bool,
}

impl Question for ReadProblems {
    type Answer = Problems;

    fn answer(self, host: &Host) -> Result<Problems, Refusal> {
        self.answer_while(host, &|| true)
    }

    fn answer_while(self, host: &Host, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Problems, Refusal> {
        let mut kept = lock(&host.problems);
        let start = Instant::now();
        let checked = check(&host.world, kept.as_ref().filter(|kept| !self.is_whole || kept.whole_at.elapsed() < WHOLE_PERIOD), is_wanted)?;
        log::debug!("problems checked in {:.1?}", start.elapsed());
        Ok(kept.insert(checked).answer())
    }
}

/// The problems of a world as they were after an upload.
#[derive(Clone)]
pub(crate) struct Checked {
    revision: Revision,
    /// When everything was checked last.
    whole_at: Instant,
    /// The tags of the dictionary then: no upload tells that they changed.
    own_tags: Vec<Tag>,
    coastlines: Vec<LooseCoast>,
    coastline_count: usize,
    /// All of them: an upload mends only some.
    areas: Vec<CutArea>,
    tags: Vec<(Tag, u64)>,
    tag_count: usize,
}

impl Checked {
    fn answer(&self) -> Problems {
        Problems {
            coastlines: self.coastlines.clone(),
            coastline_count: self.coastline_count as u64,
            areas: self.areas.iter().take(MOST_PROBLEMS).cloned().collect(),
            area_count: self.areas.len() as u64,
            tags: self.tags.clone(),
            tag_count: self.tag_count as u64,
        }
    }
}

/// `known`: what was found the last time. None: everything is checked.
fn check(world: &World, known: Option<&Checked>, is_wanted: &(dyn Fn() -> bool + Sync)) -> store::Result<Checked> {
    let db = world.read()?;
    let own_tags: Vec<Tag> = db.dictionary()?.into_iter().map(|entry| entry.tag).collect();
    if let Some(known) = known.filter(|known| known.revision == db.revision && known.own_tags == own_tags) {
        return Ok(known.clone());
    }
    let mut touched = BTreeSet::new();
    let mut is_whole = known.is_none();
    if let Some(known) = known {
        for revision in known.revision + 1..=db.revision {
            let changes = db.changes_in(revision)?;
            // an import does not say what it brought
            is_whole |= changes.is_empty();
            for (kind, id, _) in changes {
                match kind {
                    // a ring is cut by its ways, wherever its nodes are
                    Kind::Node => {}
                    Kind::Way => touched.extend(db.relations_of(Kind::Way, id)?),
                    Kind::Relation => _ = touched.insert(id),
                }
            }
        }
    }
    let mut areas = known.map(|known| known.areas.clone()).unwrap_or_default();
    if is_whole {
        let all = Mutex::new(BTreeSet::new());
        for assembled in ["multipolygon", "boundary"] {
            world.tagged("type", Some(assembled), &|kind, id, _| {
                if kind == Kind::Relation {
                    lock(&all).insert(id);
                }
                // relations come first: the rest has nothing to say
                kind == Kind::Relation && is_wanted()
            })?;
        }
        // it may have stopped before the end
        if !is_wanted() {
            return Err(store::Error::Cancelled);
        }
        touched = std::mem::take(&mut *lock(&all));
        areas.clear();
    }
    areas.retain(|area| !touched.contains(&area.relation));
    for relation in touched {
        if !is_wanted() {
            return Err(store::Error::Cancelled);
        }
        for ring in db.open_rings(Some(relation))? {
            let Some(object) = db.object(Kind::Relation, relation)? else { continue };
            areas.push(CutArea { relation, name: said_name(&object.tags), ends: spots(&db, ring.ends)? });
        }
    }
    areas.sort_by_key(|area| area.relation);
    let coasts = db.open_coasts()?;
    let mut coastlines = Vec::new();
    for coast in coasts.iter().take(MOST_PROBLEMS) {
        let ends = spots(&db, coast.ends)?;
        let near = match ends {
            Some([spot, _]) if coastlines.len() < MOST_NAMED => place_near(&db, spot)?,
            _ => None,
        };
        coastlines.push(LooseCoast { node: coast.ends[0], ends, metres: coast.distance, near });
    }
    let mut tags = db.unknown_tags()?;
    let tag_count = tags.len();
    tags.truncate(MOST_PROBLEMS);
    tags.shrink_to_fit();
    let whole_at = known.filter(|_| !is_whole).map_or_else(Instant::now, |known| known.whole_at);
    Ok(Checked { revision: db.revision, whole_at, own_tags, coastlines, coastline_count: coasts.len(), areas, tags, tag_count })
}

fn spots(db: &Db, nodes: [i64; 2]) -> store::Result<Option<[MapSpot; 2]>> {
    let mut spots = [[0.0; 2]; 2];
    for (node, spot) in nodes.into_iter().zip(&mut spots) {
        match db.object(Kind::Node, node)?.map(|node| node.data) {
            Some(Data::Node { lat, lon }) => *spot = store::project(lat, lon).map(from_place),
            _ => return Ok(None),
        }
    }
    Ok(Some(spots))
}

/// The name of the nearest town or village, not farther than about 10 km.
fn place_near(db: &Db, spot: MapSpot) -> store::Result<Option<String>> {
    /// Villages show from there.
    const ZOOM: u8 = 11;
    let around = |side: f64| spot.map(|axis| ((axis + side * 0.0003).clamp(0.0, 1.0) * u32::MAX as f64) as u32);
    let mut nearest: Option<(f64, String)> = None;
    db.shapes(Frame { min: around(-1.0), max: around(1.0) }, ZOOM, None, &mut |shape| {
        if shape.geometry == Geometry::Point && shape.tag("place").is_some() && let Some(name) = shape.tag("name") {
            let far = distance(shape.parts[0][0].map(from_place), spot);
            if nearest.as_ref().is_none_or(|nearest| far < nearest.0) {
                nearest = Some((far, name.to_string()));
            }
        }
        Ok(())
    })?;
    Ok(nearest.map(|nearest| nearest.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Change, DictionaryEntry, Member};

    #[test]
    fn only_what_uploads_touch_is_checked_again() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
        };
        use store::Action::{Create, Modify};
        let tags = |text: &str| -> store::Tags { text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect() };
        let change = |action, id, version, text: &str, data| Change { action, id, version, tags: tags(text), data };
        let node = |lat, lon| Data::Node { lat, lon };
        let areas = |ways: &[i64]| Data::Relation(ways.iter().map(|&id| Member { kind: Kind::Way, id, role: "outer".into() }).collect());
        // two woods and a coast of the same three nodes, none of them closed; a village
        send(&[
            change(Create, -1, 0, "", node(0, 0)),
            change(Create, -2, 0, "", node(0, 10_000)),
            change(Create, -3, 0, "", node(10_000, 10_000)),
            change(Create, -4, 0, "place=village name=Bourg", node(20_000, 0)),
            change(Create, -1, 0, "", Data::Way(vec![-1, -2, -3])),
            change(Create, -2, 0, "natural=coastline", Data::Way(vec![-1, -2, -3])),
            change(Create, -1, 0, "type=multipolygon natural=wood name=Bois", areas(&[-1])),
            change(Create, -2, 0, "type=multipolygon natural=wood", areas(&[-1])),
        ]);
        send(&[change(Create, -5, 0, "highway=canal_steet", node(1, 1)), change(Create, -6, 0, "highway=footway", node(2, 2))]);
        let names = |checked: &Checked| checked.areas.iter().map(|area| area.name.clone().unwrap()).collect::<Vec<_>>();
        let first = check(&world, None, &|| true).unwrap();
        assert_eq!(names(&first), ["Bois", "natural=wood"]);
        let Some([a, b]) = first.areas[0].ends else { panic!() };
        assert_eq!((distance(a, b) * 10.0).round(), 1574.0);
        assert_eq!(((first.coastlines[0].metres * 10.0).round(), first.coastlines[0].near.as_deref()), (1573.0, Some("Bourg")));
        let unknown = tags("highway=canal_steet").remove(0);
        assert_eq!(first.tags, [(unknown.clone(), 1)]);
        // the dictionary changes without an upload
        let mut edit = world.write().unwrap();
        edit.set_dictionary(1, &[DictionaryEntry::new(unknown, Geometry::Point)], &mut |_| true).unwrap();
        edit.commit().unwrap();
        let first = check(&world, Some(&first), &|| true).unwrap();
        assert_eq!((first.tags.len(), first.tag_count, names(&first).len()), (0, 0, 2));
        // the first wood gets its last side, then the coast
        send(&[change(Create, -1, 0, "", Data::Way(vec![3, 1])), change(Modify, 1, 1, "type=multipolygon natural=wood name=Bois", areas(&[1, -1]))]);
        let second = check(&world, Some(&first), &|| true).unwrap();
        assert_eq!(names(&second), ["natural=wood"]);
        send(&[change(Modify, 2, 1, "natural=coastline", Data::Way(vec![1, 2, 3, 1])), change(Modify, 1, 1, "", Data::Way(vec![1, 2, 3, 1]))]);
        let third = check(&world, Some(&second), &|| true).unwrap();
        // the way is closed now: its other side is one too many for the first wood
        assert_eq!((third.coastline_count, third.areas.iter().map(|area| area.relation).collect::<Vec<_>>()), (0, vec![1]));
        assert_eq!(check(&world, None, &|| true).unwrap().areas, third.areas);
        assert!(check(&world, None, &|| false).is_err());
    }
}
