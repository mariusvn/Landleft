//! Undoing changesets and going back to restore points.

use std::cell::Cell;
use std::time::{Duration, Instant};
use store::*;

struct Test {
    world: World,
    _directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { world, _directory: directory }
}

fn tags(text: &str) -> Tags {
    text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect()
}

fn node(lat: i32) -> Data {
    Data::Node { lat, lon: 38_700_000 }
}

fn member(kind: Kind, id: i64) -> Member {
    Member { kind, id, role: String::new() }
}

fn create(id: i64, pairs: &str, data: Data) -> Change {
    Change { action: Action::Create, id, version: 0, tags: tags(pairs), data }
}

fn modify(id: i64, version: u32, pairs: &str, data: Data) -> Change {
    Change { action: Action::Modify, id, version, tags: tags(pairs), data }
}

fn delete(id: i64, version: u32, data: Data) -> Change {
    Change { action: Action::Delete { if_unused: false }, id, version, tags: vec![], data }
}

impl Test {
    /// Gives the changeset.
    fn send(&self, changes: &[Change]) -> i64 {
        let mut edit = self.world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, changes).unwrap();
        edit.commit().unwrap();
        changeset
    }

    /// Every visible object, without its version.
    fn objects(&self) -> Vec<(Kind, i64, Tags, Data)> {
        let snapshot = self.world.read().unwrap();
        let mut objects = Vec::new();
        for kind in Kind::ALL {
            for id in 1.. {
                let Some(object) = snapshot.object(kind, id).unwrap() else { break };
                if object.visible {
                    let mut tags = object.tags;
                    tags.sort();
                    objects.push((kind, id, tags, object.data));
                }
            }
        }
        objects
    }

    fn undo(&self, changeset: i64, overwrite: bool) -> Undo {
        self.apply(|db| db.undo_of(changeset, overwrite, &|| Ok(())).unwrap())
    }

    /// Applies it, and checks that nothing refers to what is not there.
    fn apply(&self, prepare: impl Fn(&Db) -> Undo) -> Undo {
        let undo = prepare(&self.world.read().unwrap());
        let mut edit = self.world.write().unwrap();
        assert_eq!(prepare(&edit), undo);
        let changeset = edit.apply_undo(1, &undo, "undo").unwrap();
        edit.commit().unwrap();
        let objects = self.objects();
        let is_there = |kind: Kind, id: i64| objects.iter().any(|object| (object.0, object.1) == (kind, id));
        for (_, _, _, data) in &objects {
            match data {
                Data::Node { .. } => {}
                Data::Way(nodes) => assert!(nodes.iter().all(|&node| is_there(Kind::Node, node))),
                Data::Relation(members) => assert!(members.iter().all(|member| is_there(member.kind, member.id))),
            }
        }
        let made = self.world.read().unwrap().changeset(changeset).unwrap().unwrap();
        assert_eq!((made.modified as usize, made.deleted as usize, made.closed.is_some()), (undo.modified + undo.revived, undo.deleted, true));
        undo
    }
}

fn left(undo: &Undo) -> Vec<(Kind, i64, LeftBecause)> {
    undo.left.iter().map(|left| (left.kind, left.id, left.because)).collect()
}

/// Nodes 1 to 4, way 1 through 1 2 3, relation 1 with way 1.
fn town() -> Test {
    let test = new_world();
    test.send(&[
        create(-1, "", node(1)),
        create(-2, "", node(2)),
        create(-3, "", node(3)),
        create(-4, "amenity=cafe name=Orange", node(4)),
        create(-1, "highway=path", Data::Way(vec![-1, -2, -3])),
        create(-1, "type=route", Data::Relation(vec![member(Kind::Way, -1)])),
    ]);
    test
}

#[test]
fn an_undone_changeset_leaves_the_world_as_before() {
    let test = town();
    let before = test.objects();
    let changeset = test.send(&[
        // one of each: created, moved, tagged, deleted with what it was made of
        create(-1, "", node(50)),
        modify(1, 1, "highway=primary", Data::Way(vec![1, 2, -1])),
        delete(3, 1, node(0)),
        modify(2, 1, "", node(22)),
        delete(1, 1, Data::Relation(vec![])),
        create(-9, "", node(9)),
        delete(-9, 1, node(0)),
    ]);
    let changed = test.objects();
    let undo = test.undo(changeset, false);
    assert_eq!((undo.deleted, undo.modified, undo.revived, undo.left.len()), (1, 2, 2, 0));
    assert_eq!(test.objects(), before);
    // an undo is a changeset like another
    let last = test.world.read().unwrap().changesets(&Default::default(), 1).unwrap()[0].id;
    test.undo(last, false);
    assert_eq!(test.objects(), changed);
    // already undone: nothing left to do
    test.undo(changeset, false);
    assert_eq!(test.world.read().unwrap().undo_of(changeset, false, &|| Ok(())).unwrap(), Undo::default());
}

#[test]
fn later_edits_are_kept() {
    let test = town();
    let changeset = test.send(&[modify(4, 1, "amenity=bar name=Orange", node(44)), modify(1, 1, "highway=primary", Data::Way(vec![1, 2, 3])), modify(2, 1, "", node(22))]);
    // another tag, the same tag, the same place
    test.send(&[modify(4, 2, "amenity=bar name=Citron", node(44)), modify(1, 2, "highway=secondary", Data::Way(vec![1, 2, 3])), modify(2, 2, "", node(222))]);
    let undo = test.undo(changeset, false);
    assert_eq!(left(&undo), [(Kind::Node, 2, LeftBecause::EditedSince), (Kind::Way, 1, LeftBecause::EditedSince)]);
    assert_eq!((undo.left[1].by.as_str(), &undo.left[1].tags), ("mvan", &tags("highway=secondary")));
    let get = |kind, id| test.world.read().unwrap().object(kind, id).unwrap().unwrap();
    assert_eq!((get(Kind::Node, 4).data, get(Kind::Node, 4).tags), (node(4), tags("amenity=cafe name=Citron")));
    assert_eq!((get(Kind::Way, 1).tags, get(Kind::Node, 2).data), (tags("highway=secondary"), node(222)));
    // unless they go too
    test.undo(changeset, true);
    assert_eq!(test.objects(), town().objects());
}

#[test]
fn references_are_never_broken() {
    let test = town();
    // two new nodes, one used since by somebody's way, itself a member of a relation
    let made = test.send(&[create(-1, "", node(5)), create(-2, "", node(6)), create(-1, "", Data::Way(vec![-1, -2]))]);
    test.send(&[create(-1, "building=yes", Data::Way(vec![1, 5]))]);
    let undo = test.undo(made, false);
    assert_eq!((left(&undo), undo.deleted), (vec![(Kind::Node, 5, LeftBecause::StillUsed)], 2));
    // a way comes back only with all its nodes
    let test = town();
    let gone = test.send(&[delete(1, 1, Data::Relation(vec![])), delete(1, 1, Data::Way(vec![]))]);
    test.send(&[delete(3, 1, node(0))]);
    for overwrite in [false, true] {
        let undo = test.world.read().unwrap().undo_of(gone, overwrite, &|| Ok(())).unwrap();
        assert_eq!((left(&undo), undo.changes.len()), (vec![(Kind::Way, 1, LeftBecause::PartsMissing), (Kind::Relation, 1, LeftBecause::PartsMissing)], 0));
    }
    // two relations that hold each other leave together
    let test = town();
    let made = test.send(&[
        create(-1, "", Data::Relation(vec![member(Kind::Way, 1)])),
        create(-2, "", Data::Relation(vec![member(Kind::Relation, -1)])),
        modify(-1, 1, "", Data::Relation(vec![member(Kind::Relation, -2)])),
    ]);
    test.undo(made, false);
    assert_eq!(test.objects(), town().objects());
}

/// Uploads drawn at random, then back to each moment.
#[test]
fn any_moment_comes_back() {
    let test = town();
    let mut state = 7u64;
    let mut random = move |below: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize % below
    };
    let mut moments = Vec::new();
    for _ in 0..60 {
        let snapshot = test.world.read().unwrap();
        moments.push((snapshot.revision, test.objects()));
        let objects = test.objects();
        let nodes: Vec<i64> = objects.iter().filter(|object| object.0 == Kind::Node).map(|object| object.1).collect();
        let (kind, id, _, data) = objects[random(objects.len())].clone();
        let version = snapshot.object(kind, id).unwrap().unwrap().version;
        let is_used = !snapshot.relations_of(kind, id).unwrap().is_empty() || kind == Kind::Node && !snapshot.ways_of(id).unwrap().is_empty();
        drop(snapshot);
        let picked: Vec<i64> = (0..3).map(|_| nodes[random(nodes.len())]).collect();
        let number = random(1000);
        test.send(&match random(4) {
            0 => vec![create(-1, "", node(number as i32)), create(-1, &format!("a={number}"), Data::Way([&picked[..], &[-1]].concat()))],
            1 if !is_used && nodes.len() > 3 => vec![delete(id, version, data)],
            2 if kind == Kind::Way => vec![modify(id, version, "b=1", Data::Way(picked))],
            _ => vec![modify(id, version, &format!("c={number}"), data)],
        });
    }
    // backwards, forwards, anywhere
    for _ in 0..40 {
        let (revision, objects) = &moments[random(moments.len())];
        let undo = test.apply(|db| db.way_back_to(*revision, &|| Ok(())).unwrap());
        assert!(undo.left.is_empty());
        assert_eq!(&test.objects(), objects);
    }
}

#[test]
fn a_plan_is_given_up_at_any_moment() {
    let test = town();
    let changeset = test.send(&[create(-1, "", node(5)), create(-2, "", node(6)), create(-1, "", Data::Way(vec![-1, -2]))]);
    // one of them stays
    test.send(&[create(-1, "building=yes", Data::Way(vec![1, 5]))]);
    let db = test.world.read().unwrap();
    let plans: [&dyn Fn(&dyn Fn() -> Result<()>) -> Result<Undo>; 2] = [&|go_on| db.undo_of(changeset, false, go_on), &|go_on| db.way_back_to(1, go_on)];
    for plan in plans {
        let calls = Cell::new(0);
        let count = || {
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert!(plan(&count).unwrap().deleted > 0);
        for last in 0..calls.get() {
            let left = Cell::new(last);
            let go_on = || if left.replace(left.get() - 1) == 0 { Err(Error::Cancelled) } else { Ok(()) };
            assert!(matches!(plan(&go_on), Err(Error::Cancelled)), "after {last}");
        }
    }
}

#[test]
fn restore_points_have_a_name() {
    let test = town();
    let mut edit = test.world.write().unwrap();
    edit.add_restore_point("Before the canal", 1).unwrap();
    edit.commit().unwrap();
    let points = test.world.read().unwrap().restore_points().unwrap();
    assert_eq!((points.len(), points[0].name.as_str(), points[0].revision), (1, "Before the canal", 1));
    let mut edit = test.world.write().unwrap();
    edit.remove_restore_point(points[0].id).unwrap();
    edit.commit().unwrap();
    assert!(test.world.read().unwrap().restore_points().unwrap().is_empty());
}

#[test]
fn a_large_changeset_is_undone_quickly() {
    let test = new_world();
    // 9,000 nodes in 300 ways
    let mut changes: Vec<Change> = (1..=9000).map(|i| create(-i, "", node(i as i32 * 100))).collect();
    changes.extend((0..300).map(|way| create(-1 - way, "highway=path", Data::Way((1..=30).map(|i| -(way * 30 + i)).collect()))));
    let changeset = test.send(&changes);
    let start = Instant::now();
    let undo = test.world.read().unwrap().undo_of(changeset, false, &|| Ok(())).unwrap();
    let mut edit = test.world.write().unwrap();
    edit.apply_undo(1, &undo, "undo").unwrap();
    edit.commit().unwrap();
    assert_eq!((undo.deleted, test.world.read().unwrap().counts().unwrap()), (9300, Counts::default()));
    // a tenth of that is usual; a slow computer is not a failure
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}
