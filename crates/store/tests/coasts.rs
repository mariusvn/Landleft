//! Land and sea as they are drawn, and the shapes kept while a coast is broken (see shape/coast.rs). Random uploads are
//! compared with the rule itself in the crate.

use store::*;

struct Test {
    world: World,
    // deleted last: Windows keeps the files that are open
    _directory: tempfile::TempDir,
}

const EVERYWHERE: Frame = Frame { min: [0; 2], max: [u32::MAX; 2] };
const LAND: &str = "land";
const SEA: &str = "sea";

fn new_world(base: Base) -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval", base, owner: "mvan" }).unwrap();
    Test { world, _directory: directory }
}

impl Test {
    fn send(&self, changes: &[Change]) -> Revision {
        let mut edit = self.world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, changes).unwrap();
        let revision = edit.current_revision().unwrap();
        edit.commit().unwrap();
        revision
    }

    /// Way, land or sea, and how many corners, in the order to paint them.
    fn coasts(&self) -> Vec<(i64, String, usize)> {
        let mut found = Vec::new();
        let mut take = |shape: Shape| {
            if let Some(kind) = shape.tag("natural").filter(|kind| *kind != "coastline") {
                assert_eq!((shape.geometry, shape.kind, shape.tags.len()), (Geometry::Area, Kind::Way, 1));
                found.push((shape.id, kind.to_string(), shape.parts[0].len()));
            }
            Ok(())
        };
        self.world.read().unwrap().shapes(EVERYWHERE, 14, None, &mut take).unwrap();
        found
    }

    fn version(&self, kind: Kind, id: i64) -> u32 {
        self.world.read().unwrap().object(kind, id).unwrap().unwrap().version
    }

    /// Changes the nodes of a coastline.
    fn change(&self, id: i64, nodes: &[i64]) -> Change {
        Change { action: Action::Modify, version: self.version(Kind::Way, id), ..coast(id, nodes) }
    }

    fn delete(&self, id: i64) -> Change {
        Change { action: Action::Delete { if_unused: false }, id, version: self.version(Kind::Way, id), tags: vec![], data: Data::Way(vec![]) }
    }

    fn open(&self) -> Vec<[i64; 2]> {
        self.world.read().unwrap().open_coasts().unwrap().into_iter().map(|open| open.ends).collect()
    }
}

fn shown(list: &[(i64, &str, usize)]) -> Vec<(i64, String, usize)> {
    list.iter().map(|&(id, kind, corners)| (id, kind.into(), corners)).collect()
}

fn coast(id: i64, nodes: &[i64]) -> Change {
    Change { action: Action::Create, id, version: 0, tags: vec![("natural".into(), "coastline".into())], data: Data::Way(nodes.to_vec()) }
}

/// The corners of squares around the same place, 1° away, then 2°...: 1 to 4, 5 to 8...
fn squares(test: &Test, count: i32) {
    let corner = |i: i32| {
        let away = 10_000_000 * (1 + i / 4);
        let (north, east) = [(1, -1), (1, 1), (-1, 1), (-1, -1)][i as usize % 4];
        Data::Node { lat: north * away, lon: east * away }
    };
    test.send(&(0..count * 4).map(|i| Change { action: Action::Create, id: -1 - i as i64, version: 0, tags: vec![], data: corner(i) }).collect::<Vec<_>>());
}

/// An island in two ways: 1 (nodes 1 2 3) and 2 (nodes 3 4 1).
fn island() -> Test {
    let test = new_world(Base::Ocean);
    squares(&test, 2);
    test.send(&[coast(-1, &[1, 2, 3]), coast(-2, &[3, 4, 1])]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    test
}

#[test]
fn land_and_sea_by_turns() {
    for (base, [outside, inside]) in [(Base::Ocean, [LAND, SEA]), (Base::Land, [SEA, LAND])] {
        let test = new_world(base);
        squares(&test, 4);
        // the middle one first, in any direction
        test.send(&[coast(-1, &[5, 6, 7, 8, 5])]);
        assert_eq!(test.coasts(), shown(&[(1, outside, 4)]));
        test.send(&[coast(-1, &[1, 4, 3, 2, 1])]);
        assert_eq!(test.coasts(), shown(&[(1, outside, 4), (2, inside, 4)]));
        // a coast around them turns both, which are drawn again
        let before = test.send(&[]);
        test.send(&[coast(-1, &[15, 14, 13]), coast(-2, &[15, 16, 13])]);
        assert_eq!(test.coasts(), shown(&[(3, outside, 4), (1, inside, 4), (2, outside, 4)]));
        test.send(&[test.delete(3), test.delete(4)]);
        assert_eq!(test.coasts(), shown(&[(1, outside, 4), (2, inside, 4)]));
        let redrawn = test.world.read().unwrap().redrawn_since(before).unwrap();
        assert!(redrawn.iter().any(|redrawn| redrawn.last_zoom == LAST_ZOOM && redrawn.frame.min[0] == project(0, -40_000_000)[0]), "{redrawn:?}");
        let mut past = Vec::new();
        test.world.read().unwrap().shapes(EVERYWHERE, 14, Some(before), &mut |shape| {
            past.extend(shape.tag("natural").filter(|kind| *kind != "coastline").map(str::to_string));
            Ok(())
        }).unwrap();
        assert_eq!(past, [outside, inside]);
    }
}

#[test]
fn a_way_split_and_rejoined() {
    let test = island();
    // half of a way is cut off, then drawn again as another way
    test.send(&[test.change(2, &[3, 4])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4)]), vec![[1, 4]]));
    test.send(&[coast(-1, &[4, 1])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4)]), vec![]));
    // nothing was drawn again but the line
    let areas = rusqlite::Connection::open(test.world.path()).unwrap().query_row("SELECT count(*) FROM old_shape WHERE kind>2", [], |row| row.get::<_, i64>(0));
    assert_eq!(areas.unwrap(), 0);
    // and in one upload, the other way round
    test.send(&[test.delete(3), test.change(2, &[3, 4, 1])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4)]), vec![]));
}

#[test]
fn a_kept_shape_stays_as_it_was() {
    let test = island();
    test.send(&[test.change(2, &[3, 4])]);
    // what is left of the coast moves, the land does not
    let moved = Change { action: Action::Modify, id: 2, version: 1, tags: vec![], data: Data::Node { lat: 90_000_000, lon: 90_000_000 } };
    let revision = test.send(&[moved]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    let mut frames = Vec::new();
    test.world.read().unwrap().shapes(EVERYWHERE, 14, None, &mut |shape| {
        frames.extend((shape.geometry == Geometry::Area).then(|| shape.parts[0].contains(&project(90_000_000, 90_000_000))));
        Ok(())
    }).unwrap();
    assert_eq!(frames, [false]);
    // closing it draws the new one
    test.send(&[coast(-1, &[4, 1])]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    assert!(!test.world.read().unwrap().redrawn_since(revision).unwrap().is_empty());
}

#[test]
fn a_way_deleted_and_drawn_again() {
    let test = island();
    test.send(&[test.delete(2)]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4)]), vec![[1, 3]]));
    test.send(&[coast(-1, &[1, 5, 3])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4)]), vec![]));
    // the lowest way goes this time: the ring gets another number, once
    test.send(&[test.delete(1)]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    test.send(&[coast(-1, &[3, 2, 1])]);
    assert_eq!(test.coasts(), shown(&[(3, LAND, 4)]));
    // all of it at once
    test.send(&[test.delete(3), test.delete(4), coast(-1, &[1, 2, 3, 4, 1])]);
    assert_eq!(test.coasts(), shown(&[(5, LAND, 4)]));
}

#[test]
fn an_island_deleted() {
    let test = island();
    test.send(&[test.delete(1), test.delete(2)]);
    assert_eq!(test.coasts(), []);
    let test = island();
    test.send(&[test.delete(1)]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    test.send(&[test.delete(2)]);
    assert_eq!((test.coasts(), test.open()), (vec![], vec![]));
    // or it is not a coast any more
    let test = island();
    let without_tags = |id: i64, nodes: &[i64]| Change { tags: vec![], ..test.change(id, nodes) };
    test.send(&[without_tags(1, &[1, 2, 3])]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4)]));
    test.send(&[without_tags(2, &[3, 4, 1])]);
    assert_eq!(test.coasts(), []);
}

#[test]
fn islands_merged_and_cut() {
    // side by side, by the two squares: 1 2 6 5 on top, 4 3 7 8 below; four ways each time
    let test = new_world(Base::Ocean);
    squares(&test, 2);
    test.send(&[coast(-1, &[5, 6, 2]), coast(-2, &[2, 1, 5]), coast(-3, &[8, 7, 3]), coast(-4, &[3, 4, 8])]);
    assert_eq!(test.coasts(), shown(&[(1, LAND, 4), (3, LAND, 4)]));
    // the ways between them go one after the other, then others join what is left
    test.send(&[test.delete(2)]);
    test.send(&[test.delete(4)]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4), (3, LAND, 4)]), vec![[2, 5], [3, 8]]));
    test.send(&[coast(-1, &[2, 3])]);
    assert_eq!(test.coasts().len(), 2);
    test.send(&[coast(-1, &[5, 8])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 6)]), vec![]));
    // back to two rings, in one upload
    test.send(&[test.delete(5), test.delete(6), coast(-1, &[2, 1, 5]), coast(-2, &[3, 4, 8])]);
    assert_eq!((test.coasts(), test.open()), (shown(&[(1, LAND, 4), (3, LAND, 4)]), vec![]));
}

#[test]
fn a_lake_stays_in_a_broken_land() {
    let test = new_world(Base::Ocean);
    squares(&test, 2);
    test.send(&[coast(-1, &[5, 6, 7]), coast(-2, &[7, 8, 5]), coast(-3, &[1, 2, 3, 4, 1])]);
    let both = shown(&[(1, LAND, 4), (3, SEA, 4)]);
    assert_eq!(test.coasts(), both);
    test.send(&[test.delete(2)]);
    assert_eq!(test.coasts(), both);
    // a ring made with a way of the kept shape is not inside it, and does not end it while another way is loose
    test.send(&[coast(-1, &[7, 8, 5])]);
    test.send(&[test.change(1, &[5, 6])]);
    assert_eq!((test.coasts(), test.open()), (both, vec![[6, 7]]));
}

#[test]
fn open_coasts_are_listed() {
    let test = new_world(Base::Ocean);
    squares(&test, 1);
    test.send(&[coast(-1, &[2, 3]), coast(-2, &[4, 3])]);
    assert_eq!(test.coasts(), []);
    let open = test.world.read().unwrap().open_coasts().unwrap();
    // 2° of longitude, at 1° north and 1° south
    assert_eq!(open.iter().map(|open| open.ends).collect::<Vec<_>>(), [[2, 4]]);
    assert!((open[0].distance - 314_475.0).abs() < 100.0, "{open:?}");
}

/// `cargo test --release -p store --test coasts -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, to run in release mode"]
fn measure_a_continent() {
    let test = new_world(Base::Ocean);
    let (ways, per_way) = (2_000i64, 501);
    let nodes = ways * (per_way - 1);
    let place = |i: i64| {
        let angle = i as f64 / nodes as f64 * std::f64::consts::TAU;
        let bays: f64 = [(7.0, 3e7), (131.0, 3e6), (2_003.0, 2e5), (50_021.0, 1e4)].iter().map(|(count, size)| size * (angle * count).sin()).sum();
        let distance = 2.5e8 + bays;
        ((distance * angle.sin()) as i32, (distance * angle.cos()) as i32)
    };
    let node = |i: i64, moved: i32| Data::Node { lat: place(i).0 + moved, lon: place(i).1 };
    for part in 0..10 {
        let some = part * nodes / 10..(part + 1) * nodes / 10;
        test.send(&some.map(|i| Change { action: Action::Create, id: -1 - i, version: 0, tags: vec![], data: node(i, 0) }).collect::<Vec<_>>());
    }
    let start = std::time::Instant::now();
    test.send(&(0..ways).map(|i| coast(-1 - i, &(0..per_way).map(|k| 1 + (i * (per_way - 1) + k) % nodes).collect::<Vec<_>>())).collect::<Vec<_>>());
    println!("drawn in {:.1?}", start.elapsed());

    let file = rusqlite::Connection::open(test.world.path()).unwrap();
    let pieces = file.prepare("SELECT zoom, count(*), max(length(data)) FROM shape WHERE kind=3 GROUP BY zoom").unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().collect::<rusqlite::Result<Vec<(u8, i64, i64)>>>();
    println!("first zoom, pieces, largest in bytes: {:?}", pieces.unwrap());
    for (name, (lat, lon)) in [("coast", place(777)), ("middle", (3_000_000, 4_000_000))] {
        for zoom in [6, 12, 16] {
            let side = (units_per_pixel(zoom) * 2048.0) as u32;
            let min = project(lat, lon).map(|value| value / side * side);
            let mut times = Vec::new();
            let (mut shapes, mut places) = (0, 0);
            for _ in 0..5 {
                let start = std::time::Instant::now();
                (shapes, places) = (0, 0);
                test.world.read().unwrap().shapes(Frame { min, max: min.map(|value| value + (side - 1)) }, zoom, None, &mut |shape| {
                    shapes += 1;
                    places += shape.parts.iter().map(Vec::len).sum::<usize>();
                    Ok(())
                }).unwrap();
                times.push(start.elapsed());
            }
            times.sort();
            println!("{name}, zoom {zoom}: {:.1?}, {shapes} shapes, {places} places", times[2]);
        }
    }
    let measure = |name: &str, changes: &dyn Fn(u32) -> Vec<Change>| {
        let mut times = Vec::new();
        for turn in 0..6 {
            let changes = changes(turn);
            let start = std::time::Instant::now();
            test.send(&changes);
            times.push(start.elapsed());
        }
        times.sort();
        println!("{name}: {:.1?}", times[3]);
    };
    measure("one node moved", &|turn| vec![Change { action: Action::Modify, id: 778, version: turn + 1, tags: vec![], data: node(777, 100 + turn as i32 * 37) }]);
    measure("a way removed, then drawn again", &|turn| {
        if turn % 2 == 0 { vec![test.delete(if turn == 0 { 100 } else { ways + turn as i64 / 2 })] } else { vec![coast(-1, &(0..per_way).map(|k| 1 + 99 * (per_way - 1) + k).collect::<Vec<_>>())] }
    });
}
