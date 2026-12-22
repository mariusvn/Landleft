//! What is drawn of a world, seen from outside. That uploads and imports give the same shapes is tested in the crate.

use store::*;

struct Test {
    world: World,
    // deleted last: Windows keeps the files that are open
    _directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { _directory: directory, world }
}

const EVERYWHERE: Frame = Frame { min: [0; 2], max: [u32::MAX; 2] };

impl Test {
    fn send(&self, changes: &[Change]) -> Revision {
        let mut edit = self.world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, changes).unwrap();
        let revision = edit.current_revision().unwrap();
        edit.commit().unwrap();
        revision
    }

    fn shapes(&self, zoom: u8, at: Option<Revision>) -> Vec<Shape> {
        shapes(&self.world.read().unwrap(), zoom, at)
    }
}

fn shapes(db: &Db, zoom: u8, at: Option<Revision>) -> Vec<Shape> {
    let mut found = Vec::new();
    db.shapes(EVERYWHERE, zoom, at, &mut |shape| {
        found.push(shape);
        Ok(())
    })
    .unwrap();
    found.sort_by_key(|shape| (shape.kind, shape.id));
    for shape in found.iter().filter(|shape| zoom >= 17 && !matches!(shape.tag("natural"), Some("land" | "sea"))) {
        assert_eq!(db.shape(shape.kind, shape.id, at).unwrap().as_ref(), Some(shape));
    }
    found
}

fn tags(text: &str) -> Tags {
    text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect()
}

fn create(id: i64, text: &str, data: Data) -> Change {
    Change { action: Action::Create, id, version: 0, tags: tags(text), data }
}

fn modify(id: i64, version: u32, text: &str, data: Data) -> Change {
    Change { action: Action::Modify, id, version, tags: tags(text), data }
}

fn node(lat: i32, lon: i32) -> Data {
    Data::Node { lat, lon }
}

fn relation(ways: &[i64]) -> Data {
    Data::Relation(ways.iter().map(|&id| Member { kind: Kind::Way, id, role: "outer".into() }).collect())
}

/// Two squares side by side, 1° wide: nodes 1 2 3 on top, 4 5 6 below; ways 1 (left), 2 (the side they share, 2-5), 3 (right).
fn two_countries(left: &str, right: &str) -> Test {
    let test = new_world();
    let mut changes: Vec<Change> = (0..6).map(|i| create(-1 - i, "", node(10_000_000 * (1 - i as i32 / 3), 10_000_000 * (i as i32 % 3)))).collect();
    changes.push(create(-1, "", Data::Way(vec![-2, -1, -4, -5])));
    changes.push(create(-2, "waterway=river admin_level=9", Data::Way(vec![-2, -5])));
    changes.push(create(-3, "", Data::Way(vec![-2, -3, -6, -5])));
    changes.push(create(-1, left, relation(&[-1, -2])));
    changes.push(create(-2, right, relation(&[-2, -3])));
    test.send(&changes);
    test
}

#[test]
fn borders_take_the_lowest_level() {
    let test = two_countries("type=boundary boundary=administrative admin_level=6", "type=boundary boundary=administrative admin_level=4");
    let level = |id: i64| test.shapes(14, None).into_iter().find(|shape| (shape.kind, shape.id) == (Kind::Way, id)).map(|shape| shape.tag("admin_level").unwrap().to_string());
    // the ways of a border have a shape, even without tags of their own
    assert_eq!([1, 2, 3].map(level), ["6", "4", "4"].map(|level| Some(level.to_string())));
    let river = test.shapes(4, None).into_iter().find(|shape| shape.kind == Kind::Way && shape.id == 2).unwrap();
    assert_eq!((river.geometry, river.tags), (Geometry::Line, tags("waterway=river admin_level=4")));
    // the relation changes, the ways follow
    test.send(&[modify(2, 1, "type=boundary boundary=administrative admin_level=8", relation(&[2, 3]))]);
    assert_eq!([1, 2, 3].map(level), ["6", "6", "8"].map(|level| Some(level.to_string())));
    test.send(&[modify(1, 1, "type=route", relation(&[1, 2])), modify(2, 2, "type=route", relation(&[2, 3]))]);
    assert_eq!([1, 2, 3].map(level), [None, Some("9".into()), None]);
}

#[test]
fn members_of_a_multipolygon_draw_nothing() {
    let test = two_countries("type=multipolygon landuse=forest", "type=multipolygon dragon=red");
    let found: Vec<(Kind, i64, Geometry)> = test.shapes(14, None).into_iter().map(|shape| (shape.kind, shape.id, shape.geometry)).collect();
    assert_eq!(found, [(Kind::Way, 2, Geometry::Line), (Kind::Relation, 1, Geometry::Area), (Kind::Relation, 2, Geometry::Area)]);
    assert_eq!(test.shapes(14, None)[1].parts[0].len(), 4);
}

#[test]
fn open_rings_are_told() {
    let test = two_countries("type=multipolygon landuse=forest", "type=multipolygon natural=water");
    let open = |relation| test.world.read().unwrap().open_rings(relation).unwrap();
    assert_eq!(open(None), []);
    let before = test.shapes(14, None);
    test.send(&[modify(1, 1, "type=multipolygon landuse=forest", relation(&[1]))]);
    assert_eq!(open(None), [OpenRing { relation: 1, ends: [2, 5] }]);
    assert_eq!((open(Some(1)).len(), open(Some(2)).len(), open(Some(99)).len()), (1, 0, 0));
    assert_eq!(test.shapes(14, None).len(), before.len() - 1);
    assert_eq!(test.shapes(14, Some(1)), before);
}

#[test]
fn only_what_changes_is_written() {
    let test = two_countries("type=multipolygon landuse=forest", "type=multipolygon natural=water");
    let rows = |table: &str| {
        let file = rusqlite::Connection::open(test.world.path()).unwrap();
        file.query_row(&format!("SELECT count(*) FROM {table} WHERE revision>1 OR '{table}'='old_shape'"), [], |row| row.get::<_, i64>(0)).unwrap()
    };
    // another version of the same way, and a tag nobody draws on a node nobody sees
    let revision = test.send(&[modify(2, 1, "waterway=river admin_level=9", Data::Way(vec![2, 5])), modify(1, 1, "source=me", node(10_000_000, 0))]);
    assert_eq!((rows("shape"), rows("old_shape")), (0, 0));
    assert_eq!(test.world.read().unwrap().redrawn_since(revision - 1).unwrap(), []);
    // 1 m, out at the left: too little to show from afar
    let revision = test.send(&[modify(1, 2, "source=me", node(10_000_000, -100))]);
    assert_eq!((rows("shape"), rows("old_shape")), (5, 5), "node 1 is a corner in every band");
    let redrawn = test.world.read().unwrap().redrawn_since(revision - 1).unwrap();
    assert!(redrawn.iter().all(|redrawn| redrawn.frame.max[0] <= project(0, 10_000_000)[0]), "the right side did not change: {redrawn:?}");
    assert_eq!(redrawn.iter().map(|redrawn| redrawn.last_zoom).max(), Some(LAST_ZOOM));
}

#[test]
fn several_uploads_in_one_edit() {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.upload(changeset, &[create(-1, "dragon=red", node(0, 0))]).unwrap();
    edit.upload(changeset, &[modify(1, 1, "dragon=red", node(500, 0))]).unwrap();
    edit.upload(changeset, &[modify(1, 2, "dragon=red", node(900, 0)), modify(1, 3, "dragon=blue", node(500, 0))]).unwrap();
    edit.commit().unwrap();
    let at = |revision| test.shapes(17, revision).into_iter().map(|shape| (shape.tag("dragon").unwrap().to_string(), shape.parts[0][0])).collect::<Vec<_>>();
    assert_eq!([at(Some(0)), at(Some(1)), at(Some(2))], [vec![], vec![("red".into(), project(0, 0))], vec![("red".into(), project(500, 0))]]);
    assert_eq!((at(Some(3)), at(None)), (vec![("blue".into(), project(500, 0))], at(Some(3))));
    let snapshot = test.world.read().unwrap();
    assert_eq!((snapshot.redrawn_since(0).unwrap().len(), snapshot.redrawn_since(3).unwrap().len()), (1, 0));
}

/// `cargo test --release -p store --test shapes -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, to run in release mode"]
fn measure_uploads() {
    let test = new_world();
    // a country: a ring of 5,000 ways of 20 nodes, then 10,000 streets of 10 nodes inside
    let around = |i: i64, count: i64| {
        let angle = i as f64 / count as f64 * std::f64::consts::TAU;
        let distance = 5e7 + 1e5 * (angle * 500.0).sin() + 3e4 * (angle * 7919.0).sin();
        node((4.5e8 + distance * angle.sin()) as i32, (distance * angle.cos()) as i32)
    };
    let (ways, per_way) = (5_000, 20);
    let nodes = ways * (per_way - 1);
    test.send(&(0..nodes).map(|i| create(-1 - i, "", around(i, nodes))).collect::<Vec<_>>());
    let border = |i: i64| Data::Way((0..per_way).map(|k| 1 + (i * (per_way - 1) + k) % nodes).collect());
    test.send(&(0..ways).map(|i| create(-1 - i, "", border(i))).collect::<Vec<_>>());
    test.send(&[create(-1, "type=boundary boundary=administrative admin_level=2 name=Bréval", relation(&(1..=ways).collect::<Vec<_>>()))]);
    let street_node = |i: i64, moved: i32| node(450_000_000 + (i / 300 * 1_000) as i32 + moved, (i % 300 * 1_000) as i32);
    let mut streets: Vec<Change> = (0..100_000).map(|i| create(-1 - i, "", street_node(i, 0))).collect();
    streets.extend((0..10_000).map(|i| create(-1 - i, "highway=residential name=Rue_des_Lices", Data::Way((0..10).map(|k| -1 - i * 10 - k).collect()))));
    test.send(&streets);

    let measure = |name: &str, changes: &dyn Fn(u32) -> Vec<Change>| {
        let mut times = Vec::new();
        let file = rusqlite::Connection::open(test.world.path()).unwrap();
        let size = || file.query_row("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size", [], |row| row.get::<_, i64>(0)).unwrap();
        let before = size();
        for turn in 0..5 {
            let changes = changes(turn);
            let start = std::time::Instant::now();
            let mut edit = test.world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, &changes).unwrap();
            let applied = start.elapsed();
            edit.commit().unwrap();
            times.push((start.elapsed(), applied));
        }
        times.sort();
        println!("{name}: {:.1?} in all, of which {:.1?} before the shapes; the file grew by {} KB each time", times[2].0, times[2].1, (size() - before) / 5 / 1024);
    };
    let wobble = |turn: u32| 100 + turn as i32 * 37;
    measure("one node of a street", &|turn| vec![modify(nodes + 5, turn + 1, "", street_node(4, wobble(turn)))]);
    measure("one node of the border", &|turn| {
        let Data::Node { lat, lon } = around(777, nodes) else { unreachable!() };
        vec![modify(778, turn + 1, "", node(lat + wobble(turn), lon))]
    });
    measure("one way of the border reversed", &|turn| {
        let Data::Way(mut path) = border(100) else { unreachable!() };
        if turn % 2 == 0 {
            path.reverse();
        }
        vec![modify(101, turn + 1, "", Data::Way(path))]
    });
    measure("10,000 nodes of 1,000 streets", &|turn| (0..10_000).map(|i| modify(nodes + 1_001 + i, turn + 1, "", street_node(1_000 + i, wobble(turn)))).collect());
    measure("10,000 nodes of 10,000 streets", &|turn| (0..10_000).map(|i| modify(nodes + 1 + i * 10, turn + if i == 0 || !(100..1_100).contains(&i) { 1 } else { 6 }, "", street_node(i * 10, wobble(turn)))).collect());
    let start = std::time::Instant::now();
    let count = test.shapes(14, None).len();
    println!("{count} shapes read in {:.1?}", start.elapsed());
    let start = std::time::Instant::now();
    test.shapes(14, Some(5));
    println!("the same 20 revisions ago: {:.1?}", start.elapsed());
}
