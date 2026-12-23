//! After any upload, the shapes are those a rebuild would give, and the past stays as it was.

use super::build::{build, Located};
use super::coast::{is_inside, rings_of, COAST, KEPT};
use super::prepare::{of_coast, Coast};
use super::*;
use crate::dictionary::DictionaryEntry;
use crate::sort::Sorter;
use crate::upload::{Action, Change};
use crate::world::{Base, NewWorld, World};
use std::collections::{BTreeMap, BTreeSet};

const EVERYWHERE: Frame = Frame { min: [0; 2], max: [u32::MAX; 2] };

/// Kind, object, first zoom in its band, blob, frame.
type Row = (i64, i64, u8, Vec<u8>, [i32; 4]);

fn rows(db: &Db) -> Vec<Row> {
    let sql = "SELECT s.kind, s.object, s.zoom, s.data, b.min_x, b.max_x, b.min_y, b.max_y, b.min_zoom, b.max_zoom FROM shape s LEFT JOIN shape_box b ON b.id=s.id ORDER BY 1, 2, 3, 4";
    let rows = db
        .rows(sql, [], |row| {
            let zoom = row.get(2)?;
            assert_eq!((row.get::<_, u8>(8)?, row.get::<_, u8>(9)?), (zoom, band(zoom).1));
            Ok((row.get(0)?, row.get(1)?, zoom, row.get(3)?, [row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?]))
        })
        .unwrap();
    let boxes = db.first("SELECT count(*) FROM shape_box", [], |row| Ok(row.get::<_, i64>(0)?)).unwrap();
    assert_eq!(boxes, Some(rows.len() as i64));
    rows
}

/// What an import of the present objects would write.
fn rebuilt(world: &World) -> Vec<Row> {
    // dropped at the end: nothing of this stays
    let edit = world.write().unwrap();
    edit.0.execute_batch("DELETE FROM shape; DELETE FROM shape_box; DELETE FROM coast_way; DELETE FROM coast_ring; DELETE FROM kept_way; DROP INDEX shape_object; DELETE FROM redrawn").unwrap();
    let mut located = Sorter::new(&std::env::temp_dir());
    let sql = "SELECT w.way, n.id, n.lat, n.lon FROM way_node w JOIN node n ON n.id=w.node";
    for one in edit.rows(sql, [], |row| Ok(Located { way: row.get(0)?, node: row.get(1)?, lat: row.get(2)?, lon: row.get(3)? })).unwrap() {
        located.push(one).unwrap();
    }
    build(&edit, 1, located, &std::env::temp_dir(), &mut |_| Ok(())).unwrap();
    rows(&edit)
}

fn shapes(db: &Db, frame: Frame, zoom: u8, at: Option<Revision>) -> Vec<Shape> {
    let mut found = Vec::new();
    db.shapes(frame, zoom, at, &mut |shape| {
        found.push(shape);
        Ok(())
    })
    .unwrap();
    found.sort_by_cached_key(|shape| (shape.kind, shape.id, shape.tags.clone(), shape.parts.clone()));
    found
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }

    fn pick<T: Clone>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())].clone()
    }

    fn tags(&mut self, choices: &[&str]) -> Tags {
        self.pick(choices).split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect()
    }

    /// Few different places, so that nodes meet; some far apart, some within a pixel.
    fn place(&mut self) -> Data {
        let step = self.pick(&[40_000_000, 1_000_000, 20_000, 1_000]);
        Data::Node { lat: 436_000_000 + step * self.below(5) as i32, lon: 38_000_000 + step * self.below(5) as i32 }
    }
}

const NODE_TAGS: [&str; 6] = ["", "", "place=city name=Bréval", "dragon=red", "source=me", "amenity=cafe"];
const WAY_TAGS: [&str; 12] = ["", "", "", "natural=coastline", "natural=coastline", "natural=coastline place=island", "highway=motorway", "highway=residential admin_level=8", "landuse=forest", "building=yes", "airship_line=yes", "waterway=river name=Oule"];
const RELATION_TAGS: [&str; 8] = [
    "type=multipolygon landuse=forest",
    "type=multipolygon natural=water",
    "type=multipolygon",
    "type=boundary boundary=administrative admin_level=2 name=Bréval",
    "type=boundary boundary=administrative admin_level=6",
    "type=boundary boundary=magic",
    "type=route route=bus",
    "type=multipolygon building=yes",
];

const DICTIONARY_TAGS: [&str; 6] = ["airship_line=yes", "dragon=red", "landuse=forest", "natural=coastline", "highway=motorway", "boundary=magic"];

/// Some of the tags above, invented or not, with any meaning.
fn random_dictionary(random: &mut Random) -> Vec<DictionaryEntry> {
    let mut entries = Vec::new();
    for own in DICTIONARY_TAGS {
        if random.below(2) == 0 {
            let [own, model] = [own, random.pick(&["railway=rail", "landuse=farmland", "dragon=red", "airship_line=yes"])].map(|tag| random.tags(&[tag]).remove(0));
            entries.push(DictionaryEntry {
                similar_to: (random.below(3) > 0).then_some(model),
                first_zoom: (random.below(3) == 0).then_some(random.below(18) as u8),
                ..DictionaryEntry::new(own, random.pick(&[Geometry::Point, Geometry::Line, Geometry::Area]))
            });
        }
    }
    entries
}

fn modify(object: Object) -> Change {
    Change { action: Action::Modify, id: object.id, version: object.version, tags: object.tags, data: object.data }
}

/// A few changes that go together. `placeholder` is new for each call.
fn random_changes(db: &Db, random: &mut Random, placeholder: i64) -> Vec<Change> {
    let visible = |kind: Kind| -> Vec<i64> { db.rows(&format!("SELECT id FROM {} WHERE visible ORDER BY id", kind.name()), [], |row| Ok(row.get(0)?)).unwrap() };
    let [nodes, ways, relations] = Kind::ALL.map(visible);
    let get = |kind: Kind, id: i64| db.object(kind, id).unwrap().unwrap();
    let create = |id: i64, tags: Tags, data: Data| Change { action: Action::Create, id, version: 0, tags, data };
    let member = |id: i64, role: &str| Member { kind: Kind::Way, id, role: role.into() };
    if nodes.len() < 30 {
        return (0..10).map(|i| create(placeholder - i, random.tags(&NODE_TAGS), random.place())).collect();
    }
    match random.below(20) {
        0 => vec![create(placeholder, random.tags(&NODE_TAGS), random.place())],
        1 | 2 => {
            // a way, often closed
            let mut path: Vec<i64> = (0..2 + random.below(5)).map(|_| random.pick(&nodes)).collect();
            if random.below(2) == 0 {
                path.push(path[0]);
            }
            vec![create(placeholder, random.tags(&WAY_TAGS), Data::Way(path))]
        }
        3 | 4 => {
            // a ring in three ways, in any direction, and the area it makes
            let mut ring: Vec<i64> = (0..60).map(|_| random.pick(&nodes)).collect();
            ring.sort();
            ring.dedup();
            ring.truncate(9);
            ring.push(ring[0]);
            let mut changes = Vec::new();
            for (i, part) in [&ring[..4], &ring[3..6], &ring[5..]].into_iter().enumerate() {
                let mut part = part.to_vec();
                if random.below(2) == 0 {
                    part.reverse();
                }
                changes.push(create(placeholder - i as i64, random.tags(&WAY_TAGS), Data::Way(part)));
            }
            // half of the time, an island
            if random.below(2) == 0 {
                changes.iter_mut().for_each(|way| way.tags = random.tags(&["natural=coastline"]));
                return changes;
            }
            let first = random.below(3) as i64;
            let members = (0..3).map(|i| member(placeholder - (first + i) % 3, random.pick(&["outer", ""]))).collect();
            changes.push(create(placeholder, random.tags(&RELATION_TAGS), Data::Relation(members)));
            changes
        }
        5 | 6 if !ways.is_empty() => {
            // a node joins another one of its way, or leaves it
            let Data::Way(path) = get(Kind::Way, random.pick(&ways)).data else { unreachable!() };
            let (node, other) = (get(Kind::Node, random.pick(&path)), get(Kind::Node, random.pick(&path)));
            let data = if node.data == other.data { random.place() } else { other.data };
            vec![Change { data, ..modify(node) }]
        }
        5..=9 => {
            // several nodes move, possibly to the place of another one
            let mut moved: Vec<i64> = (0..1 + random.below(4)).map(|_| random.pick(&nodes)).collect();
            moved.sort();
            moved.dedup();
            moved
                .into_iter()
                .map(|node| Change { data: if random.below(3) == 0 { get(Kind::Node, random.pick(&nodes)).data } else { random.place() }, ..modify(get(Kind::Node, node)) })
                .collect()
        }
        10 => vec![Change { tags: random.tags(&NODE_TAGS), ..modify(get(Kind::Node, random.pick(&nodes))) }],
        11 if !ways.is_empty() => vec![Change { tags: random.tags(&WAY_TAGS), ..modify(get(Kind::Way, random.pick(&ways))) }],
        12 | 13 if !ways.is_empty() => {
            // a node more, a node less, or backwards
            let way = get(Kind::Way, random.pick(&ways));
            let Data::Way(mut path) = way.data.clone() else { unreachable!() };
            let at = random.below(path.len());
            match random.below(3) {
                0 if path.len() > 2 => drop(path.remove(at)),
                1 => path.reverse(),
                _ => path.insert(at, random.pick(&nodes)),
            }
            vec![Change { data: Data::Way(path), ..modify(way) }]
        }
        14 if !ways.is_empty() => {
            // a way cut in two, in its relations too
            let way = get(Kind::Way, random.pick(&ways));
            let Data::Way(path) = way.data.clone() else { unreachable!() };
            if path.len() < 3 {
                return Vec::new();
            }
            let at = 1 + random.below(path.len() - 2);
            let mut changes = vec![create(placeholder, way.tags.clone(), Data::Way(path[at..].to_vec()))];
            for relation in db.relations_of(Kind::Way, way.id).unwrap() {
                let relation = get(Kind::Relation, relation);
                let Data::Relation(mut members) = relation.data.clone() else { unreachable!() };
                let place = members.iter().position(|member| member.id == way.id).unwrap();
                let role = members[place].role.clone();
                members.insert(place, member(placeholder, &role));
                changes.push(Change { data: Data::Relation(members), ..modify(relation) });
            }
            changes.push(Change { data: Data::Way(path[..=at].to_vec()), ..modify(way) });
            changes
        }
        15 if !relations.is_empty() => vec![Change { tags: random.tags(&RELATION_TAGS), ..modify(get(Kind::Relation, random.pick(&relations))) }],
        16 if !relations.is_empty() => {
            // a member more, a member less, or another role
            let relation = get(Kind::Relation, random.pick(&relations));
            let Data::Relation(mut members) = relation.data.clone() else { unreachable!() };
            match random.below(3) {
                0 if !members.is_empty() => drop(members.remove(random.below(members.len()))),
                1 if !members.is_empty() => {
                    let at = random.below(members.len());
                    members[at].role = random.pick(&["outer", "inner"]).into();
                }
                _ => members.push(member(random.pick(&ways), random.pick(&["outer", "inner", ""]))),
            }
            vec![Change { data: Data::Relation(members), ..modify(relation) }]
        }
        _ => {
            let (kind, ids) = random.pick(&[(Kind::Node, &nodes), (Kind::Way, &ways), (Kind::Way, &ways), (Kind::Relation, &relations)]);
            if ids.len() < 12 {
                return Vec::new();
            }
            vec![Change { action: Action::Delete { if_unused: true }, ..modify(get(kind, random.pick(ids))) }]
        }
    }
}

#[test]
fn nodes_at_the_same_place() {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    let send = |changes: &[Change]| {
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, changes).unwrap();
        edit.commit().unwrap();
        assert_eq!(rows(&world.read().unwrap()), rebuilt(&world));
    };
    let node = |lat: i32, lon: i32| Data::Node { lat, lon };
    let create = |id: i64, tags: Tags, data: Data| Change { action: Action::Create, id, version: 0, tags, data };
    let forest = vec![("type".into(), "multipolygon".into()), ("landuse".into(), "forest".into())];
    let places = [node(0, 0), node(0, 90_000), node(90_000, 90_000), node(0, 90_000), node(90_000, 0)];
    let mut changes: Vec<Change> = places.into_iter().enumerate().map(|(i, place)| create(-1 - i as i64, vec![], place)).collect();
    changes.push(create(-1, vec![], Data::Way(vec![-1, -2, -3, -4, -5, -1])));
    changes.push(create(-1, forest, Data::Relation(vec![Member { kind: Kind::Way, id: -1, role: "outer".into() }])));
    send(&changes);
    // only one of the two moves; then it can be told apart; then both move, one to where the other was
    let moved = |id: i64, version: u32, data: Data| Change { action: Action::Modify, id, version, tags: vec![], data };
    send(&[moved(2, 1, node(0, 50_000))]);
    send(&[moved(2, 2, node(10_000, 50_000))]);
    send(&[moved(2, 3, node(0, 90_000)), moved(4, 1, node(10_000, 50_000))]);
    assert_eq!(shapes(&world.read().unwrap(), EVERYWHERE, 20, None)[0].parts, [[(0, 0), (0, 90_000), (90_000, 90_000), (10_000, 50_000), (90_000, 0)].map(|(lat, lon)| project(lat, lon))]);
}

#[test]
fn random_uploads_equal_a_rebuild() {
    let (mut splices, mut whole, mut open, mut kept, mut deep) = (0, 0, 0, 0, 0);
    for seed in 1..=3 {
        let mut random = Random(seed);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.landleft");
        let mut world = World::create(&path, &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
        // the shapes of each revision, at the last zoom of each band and those before it
        let mut coasts = Coasts::default();
        const ZOOMS: [u8; 7] = [2, 5, 6, 10, 13, 14, 20];
        let mut past: Vec<Vec<Vec<Shape>>> = vec![ZOOMS.map(|_| Vec::new()).into()];
        let mut found = None;
        for upload in 0..180 {
            // before the uploads that come until the dictionary changes
            if upload % 7 == 4 {
                found = Some(world.find_tagged(DICTIONARY_TAGS.map(|tag| Random(0).tags(&[tag]).remove(0)).into(), &|| true).unwrap());
            }
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            let changes: Vec<Change> = (0..1 + random.below(3)).flat_map(|i| random_changes(&edit, &mut random, -1 - 100 * i as i64)).collect();
            if upload % 7 == 6 {
                drop(edit);
                edit = world.write().unwrap();
                let before = edit.current_revision().unwrap();
                edit.use_found(found.take().unwrap());
                edit.set_dictionary(1, &random_dictionary(&mut random), &mut |_| true).unwrap();
                if edit.current_revision().unwrap() == before {
                    edit.commit().unwrap();
                    continue;
                }
            // two changes of the same object: one of them has the wrong version
            } else if changes.is_empty() || edit.upload(changeset, &changes).is_err() {
                continue;
            }
            let revision = edit.current_revision().unwrap();
            edit.commit().unwrap();
            if upload == 100 {
                drop(world);
                world = World::open(&path).unwrap();
            }

            let snapshot = world.read().unwrap();
            let present = rows(&snapshot);
            coasts.follow(&snapshot);
            let expected = coasts.rows();
            let is_coast = |row: &Row| row.0 >= COAST;
            assert_eq!(present.iter().filter(|row| is_coast(row)).cloned().collect::<Vec<_>>(), expected, "seed {seed}, upload {upload}: {changes:#?}");
            deep += expected.iter().filter(|row| blob::to_shape(&row.3).unwrap().depth > 0).count();
            kept += coasts.kept.len();
            // a rebuild knows nothing of what is kept, nor of what is inside
            let ignored = |row: &Row| is_coast(row) && !coasts.kept.is_empty();
            let [present_rows, rebuilt_rows] = [present.clone(), rebuilt(&world)].map(|rows| rows.into_iter().filter(|row| !ignored(row)).collect::<Vec<_>>());
            assert_eq!(present_rows, rebuilt_rows, "seed {seed}, upload {upload}: {changes:#?}");
            whole += present.iter().filter(|row| row.0 == Kind::Relation as i64 && blob::to_shape(&row.3).unwrap().is_whole).count();
            open += snapshot.open_rings(None).unwrap().len();

            let now: Vec<Vec<Shape>> = ZOOMS.iter().map(|&zoom| shapes(&snapshot, EVERYWHERE, zoom, None)).collect();
            let redrawn = snapshot.redrawn_since(revision - 1).unwrap();
            let before = past.last().unwrap();
            for ((zoom, before), now) in ZOOMS.into_iter().zip(before).zip(&now) {
                let changed = before.iter().filter(|shape| !now.contains(shape)).chain(now.iter().filter(|shape| !before.contains(shape)));
                for shape in changed {
                    let frame = Frame::of(&shape.parts);
                    assert!(redrawn.iter().any(|r| (r.first_zoom..=r.last_zoom).contains(&zoom) && r.frame.union(frame) == r.frame), "{shape:?} at {zoom} not in {redrawn:?}");
                }
            }
            past.push(now);
            assert_eq!(past.len() as i64, revision + 1);
        }

        assert!(past.len() > 110, "{} uploads", past.len());
        let snapshot = world.read().unwrap();
        splices += snapshot.first("SELECT count(*) FROM old_shape WHERE substr(data, 1, 1)=x'03'", [], |row| Ok(row.get::<_, i64>(0)?)).unwrap().unwrap();
        for (revision, shown) in past.iter().enumerate() {
            for (&zoom, shown) in ZOOMS.iter().zip(shown) {
                assert_eq!(&shapes(&snapshot, EVERYWHERE, zoom, Some(revision as i64)), shown, "revision {revision}, zoom {zoom}");
                // a part of the world
                let corner = Frame { min: project(436_100_000, 38_000_000), max: project(436_000_000, 38_050_000) };
                let inside: Vec<Shape> = shown.iter().filter(|shape| touches(Frame::of(&shape.parts), corner)).cloned().collect();
                assert_eq!(shapes(&snapshot, corner, zoom, Some(revision as i64)), inside);
            }
        }
    }
    let seen = format!("{splices} splices, {whole} whole areas, {open} open rings, {kept} kept coasts, {deep} pieces of coasts inside others");
    println!("{seen}");
    assert!([splices as usize, whole, open, kept, deep].iter().all(|&seen| seen > 100), "{seen}");
}

/// What coast.rs says of land and sea, done the simplest way: everything again after each upload.
#[derive(Default)]
struct Coasts {
    /// The ways of each ring, by the lowest one, and its shape.
    closed: BTreeMap<i64, (BTreeSet<i64>, Option<Coast>)>,
    kept: BTreeMap<i64, (BTreeSet<i64>, Option<Coast>)>,
}

impl Coasts {
    fn follow(&mut self, db: &Db) {
        let mut ends = BTreeMap::new();
        let mut places = BTreeMap::new();
        for id in db.rows("SELECT id FROM way WHERE visible", [], |row| Ok(row.get::<_, i64>(0)?)).unwrap() {
            let way = db.object(Kind::Way, id).unwrap().unwrap();
            let Data::Way(nodes) = &way.data else { unreachable!() };
            if way.tag("natural") == Some("coastline") && nodes.len() > 1 {
                ends.insert(id, [nodes[0], nodes[nodes.len() - 1]]);
                places.insert(id, db.places(nodes).unwrap());
            }
        }
        let mut now = BTreeMap::new();
        let mut loose: BTreeSet<i64> = ends.keys().copied().collect();
        for ring in rings_of(&ends) {
            let ways: BTreeSet<i64> = ring.iter().map(|way| way.0).collect();
            loose.retain(|way| !ways.contains(way));
            let drawn = of_coast(&ring.iter().map(|&(way, backwards)| (places[&way].clone(), backwards)).collect::<Vec<_>>());
            now.insert(ring[0].0, (ways, drawn));
        }
        self.kept.retain(|_, (ways, _)| !ways.is_disjoint(&loose));
        for (id, (ways, drawn)) in std::mem::replace(&mut self.closed, now) {
            let is_same = self.closed.get(&id).is_some_and(|now| now.0 == ways);
            if !is_same && drawn.is_some() && !ways.is_disjoint(&loose) && self.kept.values().all(|kept| kept.0.is_disjoint(&ways)) {
                assert!(self.kept.insert(id, (ways, drawn)).is_none());
            }
        }
    }

    fn rows(&self) -> Vec<Row> {
        let all = || [(COAST, &self.closed), (KEPT, &self.kept)].into_iter().flat_map(|(kind, rings)| rings.iter().filter_map(move |(&id, (ways, drawn))| Some((kind, id, ways, drawn.as_ref()?))));
        let mut rows = Vec::new();
        for (kind, id, ways, coast) in all() {
            let is_around = |other: &(i64, i64, &BTreeSet<i64>, &Coast)| {
                let exact = other.3.rows.iter().filter(|piece| band(piece.zoom).1 == LAST_ZOOM).flat_map(|piece| blob::to_shape(&piece.data).unwrap().parts);
                let is_ignored = kind != other.0 && !ways.is_disjoint(other.2);
                (other.3.area, other.1, other.0) > (coast.area, id, kind) && !is_ignored && exact.filter(|part| is_inside(part, coast.point)).count() % 2 == 1
            };
            let depth = all().filter(is_around).count();
            rows.extend(coast.rows.iter().map(|piece| (kind, id, piece.zoom, blob::with_depth(piece.data.clone(), depth), piece.frame.to_tree())));
        }
        rows.sort();
        rows
    }
}

fn touches(a: Frame, b: Frame) -> bool {
    (0..2).all(|axis| a.min[axis] <= b.max[axis] && a.max[axis] >= b.min[axis])
}
