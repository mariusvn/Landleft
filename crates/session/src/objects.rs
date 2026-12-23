//! What there is to say of an object at one moment, and what is drawn around a spot.

use crate::geometry::{from_place, path_length, ring_area, MapSpot};
use crate::host::{Host, Question};
use crate::outline::{lighten, Outline};
use crate::right::Refusal;
use crate::wire::wire;
use store::{Data, Db, Frame, Geometry, Kind, Object, Revision, RevisionInfo, Shape, Tag, Tags};

/// Versions told of one object, the newest ones.
const MOST_VERSIONS: usize = 1000;

/// About 50 bytes for each version, and 16 for each place of its outline: a country has a hundred thousand of them.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadObject {
    pub kind: Kind,
    pub id: i64,
    /// None: as it is now.
    pub at: Option<Revision>,
    /// Places of its outline, which is made coarser if it has more.
    pub most_places: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ObjectDetails {
    /// Its version at that moment, or the last one before it was deleted; None when it did not exist yet.
    pub object: Option<ObjectVersion>,
    pub is_deleted: bool,
    /// The last change at that moment.
    pub changed: Option<RevisionInfo>,
    /// What rules know it by, without its geometry; None when nothing is drawn of it.
    pub shape: Option<Shape>,
    pub outline: Outline,
    pub extent: Option<Extent>,
    pub parents: Vec<Parent>,
    /// The newest first, those after that moment too.
    pub versions: Vec<VersionMade>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ObjectVersion {
    pub number: u32,
    pub tags: Tags,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Extent {
    At(MapSpot),
    /// Metres.
    Length(f64),
    /// Square metres.
    Area(f64),
}

/// A way or a relation it belongs to.
#[derive(Clone, PartialEq, Debug)]
pub struct Parent {
    pub kind: Kind,
    pub id: i64,
    /// See `said_name`.
    pub name: Option<String>,
    pub role: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct VersionMade {
    pub number: u32,
    pub revision: Revision,
    pub made: RevisionInfo,
    /// Empty: nothing changed.
    pub changes: Vec<Difference>,
}

/// What a version did to an object.
#[derive(Clone, PartialEq, Debug)]
pub enum Difference {
    Created,
    Imported,
    Deleted,
    Restored,
    Added(Tag),
    Changed { key: String, old: String, new: String },
    Removed(Tag),
    Moved { from: MapSpot, to: MapSpot },
    /// None of both: they are in another order.
    Nodes { added: u32, removed: u32 },
    /// None of both: their order or their roles changed.
    Members { added: u32, removed: u32 },
}

impl Question for ReadObject {
    type Answer = ObjectDetails;

    fn answer(self, host: &Host) -> Result<ObjectDetails, Refusal> {
        Ok(read(&*host.world.read()?, &self)?)
    }
}

fn read(db: &Db, wanted: &ReadObject) -> store::Result<ObjectDetails> {
    let &ReadObject { kind, id, at, most_places } = wanted;
    let history = db.history(kind, id)?;
    let last = history.partition_point(|version| version.revision <= at.unwrap_or(Revision::MAX));
    let shown = history[..last].last();
    let is_deleted = shown.is_some_and(|version| !version.visible);
    let object = history[..last].iter().rfind(|version| version.visible);
    // that of a deleted object is what it was just before
    let drawn_at = if is_deleted { shown.map(|version| version.revision - 1) } else { at };
    let mut outline = Outline::of_object(db, kind, id, at)?;
    let mut shape = if object.is_some() { db.shape(kind, id, drawn_at)? } else { None };
    let extent = match (&shape, object) {
        (Some(shape), _) if shape.geometry == Geometry::Area => Some(Extent::Area(area(shape))),
        (_, Some(Object { data: Data::Node { .. }, .. })) => outline.points.first().map(|&spot| Extent::At(spot)),
        _ => Some(outline.lines.iter().map(|line| path_length(line)).sum()).filter(|&length: &f64| length > 0.0).map(Extent::Length),
    };
    if let Some(shape) = &mut shape {
        shape.parts = Vec::new();
    }
    lighten([&mut outline].into_iter(), most_places);
    let first_told = history.len().saturating_sub(MOST_VERSIONS);
    let mut versions = Vec::with_capacity(history.len() - first_told);
    for (i, version) in history.iter().enumerate().skip(first_told) {
        let made = db.revision_info(version.revision)?;
        let changes = if i > 0 { differences(&history[i - 1], version) } else { vec![first_version(db, &made)?] };
        versions.push(VersionMade { number: version.version, revision: version.revision, made, changes });
    }
    versions.reverse();
    let changed = shown.map(|version| db.revision_info(version.revision)).transpose()?;
    let object = object.map(|object| ObjectVersion { number: object.version, tags: object.tags.clone() });
    Ok(ObjectDetails { object, is_deleted, changed, shape, outline, extent, parents: parents(db, wanted)?, versions })
}

/// What its rings cover: each is added or taken away by the number of rings around it.
fn area(shape: &Shape) -> f64 {
    let rings: Vec<Vec<MapSpot>> = shape.parts.iter().map(|part| part.iter().map(|place| place.map(from_place)).collect()).collect();
    let is_hole = |ring: usize| rings.iter().enumerate().filter(|(other, around)| *other != ring && osm::point_in_ring(rings[ring][0], around)).count() % 2 == 1;
    (0..rings.len()).map(|ring| ring_area(&rings[ring]) * if is_hole(ring) { -1.0 } else { 1.0 }).sum()
}

/// shortcut: one that has let go of the object since a past date is not found; until the file keeps past members the other way round.
fn parents(db: &Db, &ReadObject { kind, id, at, .. }: &ReadObject) -> store::Result<Vec<Parent>> {
    let ways = if kind == Kind::Node { db.ways_of(id)? } else { vec![] };
    let relations = db.relations_of(kind, id)?;
    let mut parents = Vec::new();
    for (parent_kind, parent) in ways.into_iter().map(|way| (Kind::Way, way)).chain(relations.into_iter().map(|relation| (Kind::Relation, relation))) {
        let Some(object) = db.object_at(parent_kind, parent, at.unwrap_or(Revision::MAX))?.filter(|object| object.visible) else { continue };
        let role = match &object.data {
            Data::Way(nodes) if nodes.contains(&id) => String::new(),
            Data::Relation(members) => match members.iter().find(|member| (member.kind, member.id) == (kind, id)) {
                Some(member) => member.role.clone(),
                None => continue,
            },
            _ => continue,
        };
        parents.push(Parent { kind: parent_kind, id: parent, name: said_name(&object.tags), role });
    }
    Ok(parents)
}

/// Its name, else the tag that says best what it is.
pub fn said_name(tags: &Tags) -> Option<String> {
    let telling = || tags.iter().find(|tag| !matches!(tag.0.as_str(), "type" | "source" | "note" | "created_by")).map(|(key, value)| format!("{key}={value}"));
    tags.iter().find(|tag| tag.0 == "name").map(|tag| tag.1.clone()).or_else(telling)
}

fn first_version(db: &Db, made: &RevisionInfo) -> store::Result<Difference> {
    // as `store::Db::credit` does
    let is_import = db.changeset(made.changeset)?.is_some_and(|changeset| changeset.tags.iter().any(|(key, value)| key == "comment" && value.starts_with("Import of ")));
    Ok(if is_import { Difference::Imported } else { Difference::Created })
}

fn differences(before: &Object, after: &Object) -> Vec<Difference> {
    match (before.visible, after.visible) {
        (_, false) => return vec![Difference::Deleted],
        (false, true) => return vec![Difference::Restored],
        _ => {}
    }
    let mut changes = Vec::new();
    for tag in &after.tags {
        let (key, value) = tag;
        match before.tag(key) {
            None => changes.push(Difference::Added(tag.clone())),
            Some(old) if old != value => changes.push(Difference::Changed { key: key.clone(), old: old.into(), new: value.clone() }),
            _ => {}
        }
    }
    changes.extend(before.tags.iter().filter(|(key, _)| after.tag(key).is_none()).cloned().map(Difference::Removed));
    match (&before.data, &after.data) {
        (&Data::Node { lat, lon }, &Data::Node { lat: new_lat, lon: new_lon }) if (lat, lon) != (new_lat, new_lon) => {
            changes.push(Difference::Moved { from: store::project(lat, lon).map(from_place), to: store::project(new_lat, new_lon).map(from_place) });
        }
        (Data::Way(old), Data::Way(new)) if old != new => {
            let (added, removed) = count_changes(old, new);
            changes.push(Difference::Nodes { added, removed });
        }
        (Data::Relation(old), Data::Relation(new)) if old != new => {
            let of = |members: &[store::Member]| members.iter().map(|member| (member.kind, member.id)).collect::<Vec<_>>();
            let (added, removed) = count_changes(&of(old), &of(new));
            changes.push(Difference::Members { added, removed });
        }
        _ => {}
    }
    changes
}

/// How many are only in `new`, and only in `old`; one that is there several times counts once.
fn count_changes<T: std::hash::Hash + Eq>(old: &[T], new: &[T]) -> (u32, u32) {
    let (old, new): (std::collections::HashSet<&T>, std::collections::HashSet<&T>) = (old.iter().collect(), new.iter().collect());
    (new.difference(&old).count() as u32, old.difference(&new).count() as u32)
}

// ---------------- around a spot ----------------

/// The farthest thing that is looked for, in points from the spot: half the width of the widest line.
pub const FARTHEST: f64 = 40.0;
/// Shapes given at most, the nearest and the smallest.
const MOST_NEAR: usize = 300;

/// The shapes drawn around a spot. Which of them is meant depends on the style, that only the window knows. Land and sea are not among
/// them: they belong to no object.
///
/// About 150 bytes for each shape: a few kilobytes, 50 in the densest places.
#[derive(Clone, PartialEq, Debug)]
pub struct FindNear {
    pub spot: MapSpot,
    /// The whole world is 256 × 2^zoom points wide.
    pub zoom: f64,
    /// None: as they are now.
    pub at: Option<Revision>,
    /// Only those that have a name, and of their tags what helps to know which one is meant.
    pub is_for_name: bool,
}

/// Tags that say no more of what an object is; their names start so.
const DETAILS: [&str; 11] = ["name:", "old_name", "alt_name", "addr:", "contact:", "source", "ref:", "wiki", "website", "phone", "opening_hours"];

#[derive(Clone, PartialEq, Debug)]
pub struct NearShape {
    /// Without its geometry.
    pub shape: Shape,
    /// The spot is in it.
    pub is_inside: bool,
    /// In points, from the spot to the point, or to the nearest line or edge.
    pub distance: f64,
    /// Square points, 0 but for areas.
    pub size: f64,
}

impl Question for FindNear {
    type Answer = Vec<NearShape>;

    fn answer(self, host: &Host) -> Result<Vec<NearShape>, Refusal> {
        Ok(shapes_near(&*host.world.read()?, &self)?)
    }
}

/// The zoom of the shapes drawn at a zoom of the map.
pub fn level_of(zoom: f64) -> u8 {
    zoom.round().min(store::LAST_ZOOM as f64) as u8
}

pub fn shapes_near(db: &Db, &FindNear { spot, zoom, at, is_for_name }: &FindNear) -> store::Result<Vec<NearShape>> {
    let points_per_unit = map::TILE as f64 * zoom.exp2();
    let around = |side: f64| spot.map(|axis| ((axis + side * FARTHEST / points_per_unit) * 4_294_967_296.0) as u32);
    let mut near: Vec<NearShape> = Vec::new();
    db.shapes(Frame { min: around(-1.0), max: around(1.0) }, level_of(zoom), at, &mut |mut shape| {
        if shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea")) || is_for_name && shape.tag("name").is_none() {
            return Ok(());
        }
        let to_points = |place: &store::Place| [0, 1].map(|axis| (from_place(place[axis]) - spot[axis]) * points_per_unit);
        let parts: Vec<Vec<[f64; 2]>> = shape.parts.iter().map(|part| part.iter().map(to_points).collect()).collect();
        let is_area = shape.geometry == Geometry::Area;
        let distance = match shape.geometry {
            Geometry::Point => parts.first().and_then(|part| part.first()).map_or(f64::INFINITY, |place| place[0].hypot(place[1])),
            Geometry::Line | Geometry::Area => distance_to(&parts, is_area),
        };
        let is_inside = is_area && parts.iter().filter(|ring| osm::point_in_ring([0.0; 2], ring)).count() % 2 == 1;
        if is_inside || distance <= FARTHEST {
            let size = if is_area { parts.iter().map(|ring| surface(ring)).fold(0.0, f64::max) } else { 0.0 };
            shape.parts = Vec::new();
            if is_for_name {
                shape.tags.retain(|(key, _)| !DETAILS.iter().any(|detail| key.starts_with(detail)));
            }
            near.push(NearShape { shape, is_inside, distance, size });
        }
        Ok(())
    })?;
    if near.len() > MOST_NEAR {
        let rank = |near: &NearShape| (if near.is_inside { 0.0 } else { near.distance }, near.size);
        near.sort_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal));
        near.truncate(MOST_NEAR);
    }
    Ok(near)
}

/// From the origin to the nearest segment.
fn distance_to(parts: &[Vec<[f64; 2]>], is_area: bool) -> f64 {
    parts
        .iter()
        .flat_map(|part| part.windows(2).map(|pair| [pair[0], pair[1]]).chain(is_area.then(|| [part[part.len() - 1], part[0]])))
        .map(|[a, b]| osm::distance_to_segment([0.0; 2], a, b).0)
        .fold(f64::INFINITY, f64::min)
}

fn surface(ring: &[[f64; 2]]) -> f64 {
    let doubled: f64 = ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    doubled.abs() / 2.0
}

wire!(struct ReadObject { kind, id, at, most_places });
wire!(struct ObjectDetails { object, is_deleted, changed, shape, outline, extent, parents, versions });
wire!(struct ObjectVersion { number, tags });
wire!(enum Extent { 0 At(spot), 1 Length(metres), 2 Area(square_metres) });
wire!(struct Parent { kind, id, name, role });
wire!(struct VersionMade { number, revision, made, changes });
wire!(enum Difference {
    0 Created,
    1 Imported,
    2 Deleted,
    3 Restored,
    4 Added(tag),
    5 Changed { key, old, new },
    6 Removed(tag),
    7 Moved { from, to },
    8 Nodes { added, removed },
    9 Members { added, removed },
});
wire!(struct FindNear { spot, zoom, at, is_for_name });
wire!(struct NearShape { shape, is_inside, distance, size });

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Action, Change, World};

    #[test]
    fn an_object_is_described_at_each_date() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
        };
        let tag = |text: &str| -> Tag { text.split_once('=').map(|(key, value)| (key.into(), value.into())).unwrap() };
        let change = |action, id, version, text: &str, data| Change { action, id, version, tags: text.split_whitespace().map(tag).collect(), data };
        let node = |lat, lon| Data::Node { lat, lon };
        let ring = |nodes: &[i64]| Data::Way(nodes.to_vec());
        // about 111 m a side
        let corners = [(0, 0), (0, 10_000), (10_000, 10_000), (10_000, 0)];
        let mut first: Vec<Change> = corners.iter().enumerate().map(|(i, &(lat, lon))| change(Action::Create, -1 - i as i64, 0, "", node(lat, lon))).collect();
        first.push(change(Action::Create, -1, 0, "building=yes name=Mairie", ring(&[-1, -2, -3, -4, -1])));
        let member = |role: &str| Data::Relation(vec![store::Member { kind: Kind::Way, id: 1, role: role.into() }]);
        send(&first);
        send(&[change(Action::Create, -1, 0, "type=site name=Bourg", member("hall")), change(Action::Modify, 1, 1, "building=house name=Mairie amenity=townhall", ring(&[1, 2, 3, 1]))]);
        send(&[change(Action::Modify, 1, 1, "type=site", Data::Relation(vec![])), change(Action::Delete { if_unused: false }, 1, 2, "", ring(&[]))]);

        let db = world.read().unwrap();
        let details = |id, at| read(&db, &ReadObject { kind: Kind::Way, id, at, most_places: u32::MAX }).unwrap();
        let start = details(1, Some(1));
        assert!(matches!(start.extent, Some(Extent::Area(area)) if (area - 12_350.0).abs() < 100.0));
        assert!(start.object.unwrap().number == 1 && start.parents.is_empty() && !start.is_deleted && start.shape.unwrap().parts.is_empty());
        let then = details(1, Some(2));
        assert_eq!((then.parents.len(), then.object.unwrap().number), (0, 2), "the relation has let go of it since: see `parents`");
        let now = details(1, None);
        assert!(now.is_deleted && now.outline == then.outline && said_name(&now.object.unwrap().tags).as_deref() == Some("Mairie"));
        assert!(matches!(now.extent, Some(Extent::Area(area)) if (area - 6_175.0).abs() < 100.0));
        let changes: Vec<Vec<Difference>> = now.versions.into_iter().map(|version| version.changes).collect();
        let second = vec![
            Difference::Changed { key: "building".into(), old: "yes".into(), new: "house".into() },
            Difference::Added(tag("amenity=townhall")),
            Difference::Nodes { added: 0, removed: 1 },
        ];
        assert_eq!(changes, [vec![Difference::Deleted], second, vec![Difference::Created]]);
        let absent = details(9, None);
        assert!(absent.object.is_none() && absent.versions.is_empty() && absent.changed.is_none());
    }
}
