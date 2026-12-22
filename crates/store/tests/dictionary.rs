//! The world's own tags.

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
