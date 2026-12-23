//! The world's own tags.

use std::sync::atomic::{AtomicUsize, Ordering};
use store::*;

fn tag(text: &str) -> Tag {
    text.split_once('=').map(|(key, value)| (key.into(), value.into())).unwrap()
}

fn create(id: i64, tags: &[&str], data: Data) -> Change {
    Change { action: Action::Create, id, version: 0, tags: tags.iter().map(|text| tag(text)).collect(), data }
}

/// First zoom, geometry and models of each shape of an object, at zoom 20.
fn shape_of(db: &Db, id: i64) -> (Geometry, Vec<(String, Tag)>) {
    let mut found = None;
    db.shapes(Frame { min: [0; 2], max: [u32::MAX; 2] }, 20, None, &mut |shape| {
        if (shape.kind, shape.id) == (Kind::Way, id) {
            found = Some((shape.geometry, shape.models));
        }
        Ok(())
    })
    .unwrap();
    found.unwrap()
}

#[test]
fn entries_are_kept_and_change_the_drawing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("w.landleft");
    let world = World::create(&path, &NewWorld { name: "w", base: Base::Land, owner: "o" }).unwrap();
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    let mut changes: Vec<Change> = [(0, 0), (0, 90_000), (90_000, 90_000)].into_iter().enumerate().map(|(i, (lat, lon))| create(-1 - i as i64, &[], Data::Node { lat, lon })).collect();
    changes.push(create(-1, &["airfield=yes", "name=A"], Data::Way(vec![-1, -2, -3, -1])));
    changes.push(create(-2, &["airfeild=yes"], Data::Way(vec![-1, -2])));
    changes.push(create(-3, &["surface=lava", "highway=canal_street", "magic=3 dragons"], Data::Way(vec![-1, -2])));
    edit.upload(changeset, &changes).unwrap();
    edit.commit().unwrap();
    assert_eq!(shape_of(&world.read().unwrap(), 1), (Geometry::Line, vec![]));
    let unknown = |world: &World| world.read().unwrap().unknown_tags().unwrap().into_iter().map(|(tag, uses)| format!("{}={} {uses}", tag.0, tag.1)).collect::<Vec<_>>();
    assert_eq!(unknown(&world), ["highway=canal_street 1", "airfeild=yes 1", "airfield=yes 1"]);

    let airfield = DictionaryEntry {
        names: vec![("en".into(), "Airfield".into()), ("fr".into(), "Aérodrome".into())],
        fields: vec![Field { key: "ref".into(), kind: String::new() }, Field { key: "level".into(), kind: "low;high".into() }],
        similar_to: Some(tag("aeroway=aerodrome")),
        description: "Grass".into(),
        ..DictionaryEntry::new(tag("airfield=yes"), Geometry::Area)
    };
    assert_eq!([airfield.name("fr"), airfield.name("de")], ["Aérodrome", "Airfield"]);
    let set = |entries: &[DictionaryEntry]| {
        let mut edit = world.write().unwrap();
        edit.set_dictionary(1, entries, &mut |_| true).unwrap();
        edit.commit().unwrap();
        world.read().unwrap().revision
    };
    let unused = DictionaryEntry { similar_to: Some(tag("highway=primary")), first_zoom: Some(4), ..DictionaryEntry::new(tag("a=b"), Geometry::Line) };
    assert_eq!(set(&[unused.clone(), airfield.clone()]), 2);
    assert_eq!(world.read().unwrap().dictionary().unwrap(), [unused, airfield.clone()]);
    assert_eq!(shape_of(&world.read().unwrap(), 1), (Geometry::Area, vec![("airfield".into(), tag("aeroway=aerodrome"))]));
    assert_eq!(unknown(&world), ["highway=canal_street 1", "airfeild=yes 1"]);
    // a name or a tag nobody uses changes no picture; given up, nothing changes
    assert_eq!(set(&[DictionaryEntry { description: String::new(), ..airfield.clone() }]), 2);
    assert!(matches!(world.write().unwrap().set_dictionary(1, &[], &mut |_| false), Err(Error::Cancelled)));
    assert_eq!(world.read().unwrap().dictionary().unwrap().len(), 1);

    let mut edit = world.write().unwrap();
    assert_eq!(edit.replace_tag(1, &tag("airfeild=yes"), &tag("airfield=yes")).unwrap(), 1);
    // it would lose its road
    assert_eq!(edit.replace_tag(1, &tag("surface=lava"), &tag("highway=lava")).unwrap(), 0);
    edit.commit().unwrap();
    let snapshot = world.read().unwrap();
    assert_eq!((snapshot.tag_uses("airfield", "yes").unwrap(), snapshot.object(Kind::Way, 2).unwrap().unwrap().version), (2, 2));
    assert_eq!(shape_of(&snapshot, 2).1.len(), 1);
}

/// A world with as many wells, and what a reader sees of it.
fn world_of_wells(path: &std::path::Path, count: i64) -> World {
    let world = World::create(path, &NewWorld { name: "w", base: Base::Land, owner: "o" }).unwrap();
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    let changes: Vec<Change> = (1..=count).map(|i| create(-i, &["magic=well"], Data::Node { lat: 0, lon: i as i32 * 1000 })).collect();
    edit.upload(changeset, &changes).unwrap();
    edit.commit().unwrap();
    world
}

fn shapes_at(db: &Db, zoom: u8) -> Vec<Shape> {
    let mut found = Vec::new();
    db.shapes(Frame { min: [0; 2], max: [u32::MAX; 2] }, zoom, None, &mut |shape| {
        found.push(shape);
        Ok(())
    })
    .unwrap();
    found.sort_by_key(|shape| (shape.kind, shape.id));
    found
}

#[test]
fn given_up_in_the_middle_nothing_has_changed() {
    let directory = tempfile::tempdir().unwrap();
    let world = world_of_wells(&directory.path().join("w.landleft"), 60);
    let seen = || {
        let db = world.read().unwrap();
        let objects: Vec<_> = (1..=60).map(|id| db.object(Kind::Node, id).unwrap()).collect();
        (db.revision, db.all_changesets_count().unwrap(), db.dictionary().unwrap(), objects, [5, 14, 20].map(|zoom| shapes_at(&db, zoom)), ["well", "wells"].map(|value| db.tag_uses("magic", value).unwrap()))
    };
    let before = seen();
    let entries = [DictionaryEntry { first_zoom: Some(5), ..DictionaryEntry::new(tag("magic=well"), Geometry::Point) }];
    // among the shapes, among the objects, and at the end, among the shapes of an upload
    let calls = AtomicUsize::new(0);
    let is_wanted = || calls.fetch_add(1, Ordering::Relaxed) < 30;
    let mut edit = world.write().unwrap();
    edit.give_up_unless(&is_wanted);
    assert!(matches!(edit.set_dictionary(1, &entries, &mut |_| true), Err(Error::Cancelled)));
    drop(edit);
    assert_eq!(seen(), before);
    calls.store(0, Ordering::Relaxed);
    let mut edit = world.write().unwrap();
    edit.give_up_unless(&is_wanted);
    assert!(matches!(edit.replace_tag(1, &tag("magic=well"), &tag("magic=wells")), Err(Refusal::Store(Error::Cancelled))));
    drop(edit);
    assert_eq!(seen(), before);
    let mut edit = world.write().unwrap();
    assert_eq!(edit.replace_tag(1, &tag("magic=well"), &tag("magic=wells")).unwrap(), 60);
    calls.store(0, Ordering::Relaxed);
    edit.give_up_unless(&is_wanted);
    assert!(matches!(edit.commit(), Err(Error::Cancelled)));
    assert_eq!(seen(), before);
    // while they are looked for
    assert!(matches!(world.find_tagged(vec![tag("magic=well")], &|| false), Err(Error::Cancelled)));
}

#[test]
fn uploads_go_on_while_objects_are_looked_for() {
    let directory = tempfile::tempdir().unwrap();
    let world = world_of_wells(&directory.path().join("w.landleft"), 20);
    let entries = [DictionaryEntry { first_zoom: Some(5), ..DictionaryEntry::new(tag("magic=well"), Geometry::Point) }];
    let tags = world.read().unwrap().tags_changed_by(&entries).unwrap();
    assert_eq!(tags, [tag("magic=well")]);
    let found = world.find_tagged(tags, &|| true).unwrap();
    // one is dug, one dries up, one moves
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    let modify = |id: i64, tags: &[&str], lon| Change { action: Action::Modify, version: 1, ..create(id, tags, Data::Node { lat: 0, lon }) };
    edit.upload(changeset, &[create(-1, &["magic=well"], Data::Node { lat: 0, lon: 0 }), modify(1, &["natural=tree"], 1000), modify(2, &["magic=well"], 900_000)]).unwrap();
    edit.commit().unwrap();
    let mut edit = world.write().unwrap();
    edit.use_found(found);
    edit.set_dictionary(1, &entries, &mut |_| true).unwrap();
    edit.commit().unwrap();
    let db = world.read().unwrap();
    let shown = shapes_at(&db, 5);
    assert_eq!(shown.iter().map(|shape| shape.id).collect::<Vec<_>>(), (2..=21).collect::<Vec<_>>());
    assert_eq!(shown[0].parts, [[project(0, 900_000)]]);
}

#[test]
fn known_tags_are_known() {
    for (group, tags) in KNOWN_TAGS {
        for known in *tags {
            assert!(is_known(known.key, known.value), "{group}: {}={}", known.key, known.value);
            let own = [tag(&format!("{}={}", known.key, known.value))];
            assert!(known.geometry != Geometry::Area || is_area(&own) || matches!(known.key, "boundary" | "highway"), "{own:?}");
            assert!(known.geometry != Geometry::Line || !is_area(&own) || matches!(known.value, "pier" | "runway" | "taxiway"), "{own:?}");
        }
    }
    assert!(!is_known("highway", "canal_street") && !is_known("airship_line", "yes") && is_known("surface", "lava") && is_known("shop", "wands"));
}
