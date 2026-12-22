//! What there is to say of one object at one moment.

use crate::measure;
use crate::outline::Outline;
use crate::view::{from_place, Spot};
use i18n::tr;
use store::{Data, Db, Geometry, Kind, Object, Revision, RevisionInfo, Shape};

/// An object at a moment: None is the present.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wanted {
    pub kind: Kind,
    pub id: i64,
    pub at: Option<Revision>,
    /// The last upload of the world: after another one, everything is read again.
    pub known: Revision,
}

pub struct Version {
    pub number: u32,
    pub revision: Revision,
    pub made: RevisionInfo,
    /// What it changed, a line each.
    pub changes: Vec<String>,
}

pub struct Parent {
    pub kind: Kind,
    pub id: i64,
    pub name: String,
    pub role: String,
}

pub enum Extent {
    At(Spot),
    Length(f64),
    Area(f64),
}

pub struct Details {
    pub wanted: Wanted,
    /// Its version at that moment, or the last one before it was deleted; None when it did not exist yet.
    pub object: Option<Object>,
    pub is_deleted: bool,
    /// The last change at that moment.
    pub changed: Option<RevisionInfo>,
    /// None when nothing is drawn of it.
    pub shape: Option<Shape>,
    pub outline: Outline,
    pub extent: Option<Extent>,
    pub parents: Vec<Parent>,
    /// The newest first, those after that moment too.
    pub versions: Vec<Version>,
}

pub fn read(db: &Db, wanted: Wanted) -> store::Result<Details> {
    let Wanted { kind, id, at, .. } = wanted;
    let history = db.history(kind, id)?;
    let last = history.partition_point(|version| version.revision <= at.unwrap_or(Revision::MAX));
    let shown = history[..last].last();
    let is_deleted = shown.is_some_and(|version| !version.visible);
    let object = history[..last].iter().rfind(|version| version.visible).cloned();
    // that of a deleted object is what it was just before
    let drawn_at = if is_deleted { shown.map(|version| version.revision - 1) } else { at };
    let outline = Outline::of_object(db, kind, id, at)?;
    let shape = if object.is_some() { db.shape(kind, id, drawn_at)? } else { None };
    let extent = match (&shape, &object) {
        (Some(shape), _) if shape.geometry == Geometry::Area => Some(Extent::Area(area(shape))),
        (_, Some(Object { data: Data::Node { .. }, .. })) => outline.points.first().map(|&spot| Extent::At(spot)),
        _ => Some(outline.lines.iter().map(|line| measure::path_length(line)).sum()).filter(|&length: &f64| length > 0.0).map(Extent::Length),
    };
    let mut versions = Vec::with_capacity(history.len());
    for (i, version) in history.iter().enumerate() {
        let made = db.revision_info(version.revision)?;
        let changes = if i > 0 { differences(&history[i - 1], version) } else { vec![first_version(db, &made)?] };
        versions.push(Version { number: version.version, revision: version.revision, made, changes });
    }
    versions.reverse();
    let changed = shown.map(|version| db.revision_info(version.revision)).transpose()?;
    Ok(Details { wanted, object, is_deleted, changed, shape, outline, extent, parents: parents(db, wanted)?, versions })
}

/// What its rings cover: each is added or taken away by the number of rings around it.
fn area(shape: &Shape) -> f64 {
    let rings: Vec<Vec<Spot>> = shape.parts.iter().map(|part| part.iter().map(|place| place.map(from_place)).collect()).collect();
    let is_hole = |ring: usize| rings.iter().enumerate().filter(|(other, around)| *other != ring && osm::point_in_ring(rings[ring][0], around)).count() % 2 == 1;
    (0..rings.len()).map(|ring| measure::ring_area(&rings[ring]) * if is_hole(ring) { -1.0 } else { 1.0 }).sum()
}

/// shortcut: one that has let go of the object since a past date is not found; until the file keeps past members the other way round.
fn parents(db: &Db, Wanted { kind, id, at, .. }: Wanted) -> store::Result<Vec<Parent>> {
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
        parents.push(Parent { kind: parent_kind, id: parent, name: name_of(&object), role });
    }
    Ok(parents)
}

/// Its name, else the tag that says best what it is, else its number.
pub fn name_of(object: &Object) -> String {
    let telling = || object.tags.iter().find(|tag| !matches!(tag.0.as_str(), "type" | "source" | "note" | "created_by")).map(|(key, value)| format!("{key}={value}"));
    object.tag("name").map(str::to_string).or_else(telling).unwrap_or_else(|| title(object.kind(), object.id))
}

/// "way 135808305".
pub fn title(kind: Kind, id: i64) -> String {
    let kind = match kind {
        Kind::Node => tr!("node"),
        Kind::Way => tr!("way"),
        Kind::Relation => tr!("relation"),
    };
    format!("{kind} {id}")
}

fn first_version(db: &Db, made: &RevisionInfo) -> store::Result<String> {
    // as `open_world::Content` does
    let is_import = db.changeset(made.changeset)?.is_some_and(|changeset| changeset.tags.iter().any(|(key, value)| key == "comment" && value.starts_with("Import of ")));
    Ok(if is_import { tr!("Imported") } else { tr!("Created") }.into())
}

/// What a version changed, in words.
pub fn differences(before: &Object, after: &Object) -> Vec<String> {
    match (before.visible, after.visible) {
        (_, false) => return vec![tr!("Deleted").into()],
        (false, true) => return vec![tr!("Restored").into()],
        _ => {}
    }
    let mut changes = Vec::new();
    for (key, value) in &after.tags {
        match before.tag(key) {
            None => changes.push(tr!("Added {tag}", tag = format!("{key}={value}"))),
            Some(old) if old != value => changes.push(tr!("Changed {key} from {old} to {new}", key = key, old = old, new = value)),
            _ => {}
        }
    }
    changes.extend(before.tags.iter().filter(|(key, _)| after.tag(key).is_none()).map(|(key, value)| tr!("Removed {tag}", tag = format!("{key}={value}"))));
    match (&before.data, &after.data) {
        (Data::Node { lat, lon }, Data::Node { lat: new_lat, lon: new_lon }) if (lat, lon) != (new_lat, new_lon) => {
            let spot = |lat, lon| store::project(lat, lon).map(from_place);
            changes.push(tr!("Moved by {distance}", distance = measure::distance_text(measure::distance(spot(*lat, *lon), spot(*new_lat, *new_lon)))));
        }
        (Data::Way(old), Data::Way(new)) if old != new => {
            let (added, removed) = count_changes(old, new);
            changes.push(if added + removed > 0 { tr!("Nodes: {added} added, {removed} removed", added = added, removed = removed) } else { tr!("Nodes in another order").into() });
        }
        (Data::Relation(old), Data::Relation(new)) if old != new => {
            let of = |members: &[store::Member]| members.iter().map(|member| (member.kind, member.id)).collect::<Vec<_>>();
            let (added, removed) = count_changes(&of(old), &of(new));
            changes.push(if added + removed > 0 { tr!("Members: {added} added, {removed} removed", added = added, removed = removed) } else { tr!("Roles or order of the members").into() });
        }
        _ => {}
    }
    if changes.is_empty() {
        changes.push(tr!("Nothing changed").into());
    }
    changes
}

/// How many are only in `new`, and only in `old`; one that is there several times counts once.
fn count_changes<T: std::hash::Hash + Eq>(old: &[T], new: &[T]) -> (usize, usize) {
    let (old, new): (std::collections::HashSet<&T>, std::collections::HashSet<&T>) = (old.iter().collect(), new.iter().collect());
    (new.difference(&old).count(), old.difference(&new).count())
}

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
        let tags = |text: &str| -> store::Tags { text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect() };
        let change = |action, id, version, text: &str, data| Change { action, id, version, tags: tags(text), data };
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
        let details = |id, at| read(&db, Wanted { kind: Kind::Way, id, at, known: 3 }).unwrap();
        let start = details(1, Some(1));
        assert!(matches!(start.extent, Some(Extent::Area(area)) if (area - 12_350.0).abs() < 100.0));
        assert!(start.object.unwrap().version == 1 && start.parents.is_empty() && !start.is_deleted && start.shape.is_some());
        let then = details(1, Some(2));
        assert_eq!((then.parents.len(), then.object.unwrap().version), (0, 2), "the relation has let go of it since: see `parents`");
        let now = details(1, None);
        assert!(now.is_deleted && now.outline == then.outline && now.object.unwrap().tag("name") == Some("Mairie"));
        assert!(matches!(now.extent, Some(Extent::Area(area)) if (area - 6_175.0).abs() < 100.0));
        let changes: Vec<Vec<String>> = now.versions.into_iter().map(|version| version.changes).collect();
        assert_eq!(changes, [vec!["Deleted"], vec!["Changed building from yes to house", "Added amenity=townhall", "Nodes: 0 added, 1 removed"], vec!["Created"]]);
        let absent = details(9, None);
        assert!(absent.object.is_none() && absent.versions.is_empty() && absent.changed.is_none());
    }

    #[test]
    fn changes_are_told_in_words() {
        let object = |text: &str, data: Data| Object { id: 1, version: 1, revision: 1, visible: true, tags: text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect(), data };
        let node = |lon| Data::Node { lat: 0, lon };
        assert_eq!(differences(&object("a=1", node(0)), &object("", node(10_000))), ["Removed a=1", "Moved by 111.3 m"]);
        assert_eq!(differences(&object("", Data::Way(vec![1, 2])), &object("", Data::Way(vec![2, 1]))), ["Nodes in another order"]);
        assert_eq!(differences(&object("", node(0)), &object("", node(0))), ["Nothing changed"]);
    }
}
