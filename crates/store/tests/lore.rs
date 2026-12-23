//! Notes, their documents, and what happens to them.

use store::*;

struct Test {
    world: World,
    // deleted last: Windows keeps the files that are open
    directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { world, directory }
}

impl Test {
    fn edit<T>(&self, change: impl FnOnce(&mut Edit) -> Result<T>) -> T {
        let mut edit = self.world.write().unwrap();
        let made = change(&mut edit).unwrap();
        edit.commit().unwrap();
        made
    }

    fn read<T>(&self, read: impl FnOnce(&Db) -> Result<T>) -> T {
        read(&self.world.read().unwrap()).unwrap()
    }

    fn note(&self, kind: &str, name: &str) -> i64 {
        self.edit(|edit| edit.add_lore_note(1, kind, name, 434_100_000, 37_000_000))
    }

    fn document(&self, note: Option<i64>, title: &str, text: &str) -> i64 {
        self.edit(|edit| edit.add_lore_document(1, note, title, text))
    }

    fn set(&self, note: i64, name: &str, value: &str, target: Option<i64>) {
        self.edit(|edit| edit.set_lore_property(note, name, value, target));
    }

    fn titles(&self, note: Option<i64>) -> Vec<String> {
        self.read(|db| db.lore_documents(note)).into_iter().map(|document| document.title).collect()
    }

    fn sql(&self, sql: &str) {
        rusqlite::Connection::open(self.world.path()).unwrap().execute_batch(sql).unwrap();
    }
}

fn years(year: i64, last_year: Option<i64>) -> LoreDate {
    LoreDate { text: "around then".into(), year: Some(year), last_year }
}

#[test]
fn an_older_world_receives_the_tables() {
    let Test { world, directory } = new_world();
    let path = world.path().to_path_buf();
    drop(world);
    // as 0.1.0 made it
    rusqlite::Connection::open(&path).unwrap().execute_batch("DROP TABLE lore_note; DROP TABLE lore_property; DROP TABLE lore_document; DROP TABLE lore_version;").unwrap();
    let test = Test { world: World::open(&path).unwrap(), directory };
    let note = test.note("town", "Vallmoure");
    test.document(Some(note), "History", "Salt.");
    assert_eq!((test.read(|db| db.lore_notes()).len(), test.titles(Some(note))), (1, vec!["History".to_string()]));
    // a copy holds it too
    let copy = test.directory.path().join("copy.landleft");
    test.world.duplicate(&copy, Some("Another")).unwrap();
    let details = |world: &World| world.read().unwrap().lore_note(note).unwrap().unwrap();
    assert_eq!(details(&World::open(&copy).unwrap()), details(&test.world));
}

#[test]
fn a_note_keeps_its_properties_and_its_links() {
    let test = new_world();
    let (town, bridge) = (test.note("town", "Vallmoure"), test.note("building", "Old Bridge"));
    test.set(bridge, "part_of", "Vallmoure", Some(town));
    test.set(bridge, "built", "1280", None);
    test.set(bridge, "architect", "Aude", None);
    test.set(bridge, "architect", "", None);
    test.edit(|edit| edit.rename_lore_note(town, "Valmoure"));
    test.edit(|edit| edit.set_lore_kind(bridge, "a type of 2030"));
    test.edit(|edit| edit.move_lore_note(bridge, 1, -2));
    let property = |name: &str, value: &str, target, is_target_removed| LoreProperty { name: name.into(), value: value.into(), target, is_target_removed };
    let details = |note| test.read(|db| db.lore_note(note)).unwrap();
    let found = details(bridge);
    assert_eq!(found.note, LoreNote { id: bridge, kind: "a type of 2030".into(), name: "Old Bridge".into(), lat: 1, lon: -2 });
    assert_eq!((lore_kind(&found.note.kind).word, found.author.as_str()), ("other", "mvan"));
    assert_eq!(found.properties, [property("built", "1280", None, false), property("part_of", "Valmoure", Some(town), false)]);
    assert_eq!(details(town).linked_from, [(found.note.clone(), "part_of".to_string())]);

    // the link to a removed note keeps its name, and a removed note links to nothing any more
    test.edit(|edit| edit.set_lore_note_removed(town, true));
    assert_eq!(details(bridge).properties[1], property("part_of", "Valmoure", Some(town), true));
    test.edit(|edit| edit.set_lore_note_removed(town, false));
    test.edit(|edit| edit.set_lore_note_removed(bridge, true));
    assert_eq!((details(town).linked_from.len(), test.read(|db| db.lore_notes()).len()), (0, 1));
    assert_eq!(test.read(|db| db.lore_note(99)), None);
}

#[test]
fn what_is_removed_can_be_taken_back() {
    let test = new_world();
    let town = test.note("town", "Vallmoure");
    let documents = ["History", "Economy", "To draw"].map(|title| test.document(Some(town), title, "Salt and boats."));
    test.document(None, "Peoples", "Salt too.");
    // before another one, then last
    test.edit(|edit| edit.move_lore_document(documents[2], Some(documents[0])));
    assert_eq!(test.titles(Some(town)), ["To draw", "History", "Economy"]);
    test.edit(|edit| edit.move_lore_document(documents[0], None));
    assert_eq!((test.titles(Some(town)), test.titles(None)), (["To draw", "Economy", "History"].map(String::from).to_vec(), vec!["Peoples".to_string()]));

    let removed = || test.read(|db| db.removed_lore()).into_iter().map(|removed| removed.thing).collect::<Vec<_>>();
    let economy = LoreThing { note: Some(town), document: Some(documents[1]), name: "Economy".into() };
    test.edit(|edit| edit.set_lore_document_removed(documents[1], true));
    assert_eq!((test.titles(Some(town)), removed()), (["To draw", "History"].map(String::from).to_vec(), vec![economy.clone()]));
    test.edit(|edit| edit.set_lore_note_removed(town, true));
    assert_eq!((removed().len(), test.read(|db| db.find_lore("salt")).len()), (2, 1), "its documents are hidden with it");
    // it comes back with its note, where it was
    test.edit(|edit| edit.set_lore_document_removed(documents[1], false));
    assert_eq!((test.titles(Some(town)), removed(), test.read(|db| db.lore_notes()).len()), (["To draw", "Economy", "History"].map(String::from).to_vec(), vec![], 1));
}

#[test]
fn a_sitting_is_one_version() {
    let test = new_world();
    let aude = test.edit(|edit| edit.add_user(&NewUser { name: "Aude", role: Role::Editor, password: None }));
    let document = test.document(None, "Peoples", "");
    let write = |user, text: &str| test.edit(|edit| edit.write_lore_version(user, document, "Peoples", text, false));
    let versions = || test.read(|db| db.lore_versions(document));
    let texts = || -> Vec<(i64, String)> {
        versions().into_iter().map(|version| (version.user, test.read(|db| db.lore_version_text(document, version.at, version.user)).unwrap())).collect()
    };
    let expected = |texts: &[(i64, &str)]| texts.iter().map(|&(user, text)| (user, text.to_string())).collect::<Vec<_>>();
    for text in ["O", "On", "One", "One"] {
        write(1, text);
    }
    assert_eq!(texts(), expected(&[(1, "One")]));
    write(aude, "One two");
    write(1, "One two three");
    assert_eq!(texts(), expected(&[(1, "One two three"), (aude, "One two")]), "each one has their own");

    test.sql("UPDATE lore_version SET at = at - 11 * 60 * 1000");
    write(1, "");
    assert_eq!(texts(), expected(&[(1, ""), (1, "One two three"), (aude, "One two")]));
    // taking one back is a new writing, and loses nothing of the sitting
    test.edit(|edit| edit.write_lore_version(1, document, "Nations", "", false));
    let before = versions();
    assert_eq!((before.len(), before[0].title.as_str(), before[0].author.as_str()), (3, "Nations", "mvan"));
    test.edit(|edit| edit.write_lore_version(1, document, &before[2].title, "One two", true));
    assert_eq!(texts(), expected(&[(1, "One two"), (1, ""), (1, "One two three"), (aude, "One two")]));
    let (found, text) = test.read(|db| db.lore_document(document)).unwrap();
    assert_eq!((found.title.as_str(), text.as_str()), ("Peoples", "One two"));
    write(1, "One two four");
    assert_eq!((versions().len(), texts()[0].1.as_str()), (4, "One two four"));
}

#[test]
fn the_chronicle_goes_by_year() {
    let test = new_world();
    let event = |name: &str, from: &str, to: &str| {
        let note = test.note("event", name);
        test.set(note, "from_year", from, None);
        test.set(note, "to_year", to, None);
        note
    };
    event("Fire", "1640", "");
    event("Long war", " 1640 ", "1652");
    event("Flood", "", "-20");
    event("Backwards", "1300", "1290");
    event("One day", "long ago", "");
    let gone = event("Gone", "1500", "");
    let town = test.note("town", "Vallmoure");
    test.set(town, "founded", "1000", None);
    let dated = |note, title: &str, date: LoreDate| {
        let document = test.document(note, title, "");
        test.edit(|edit| edit.set_lore_date(document, &date));
    };
    dated(Some(town), "Charter", years(1280, None));
    dated(None, "Year of the Bridge", years(1640, Some(1641)));
    dated(None, "Without a year", LoreDate { text: "once".into(), ..Default::default() });
    dated(Some(gone), "Hidden with its note", years(1501, None));
    test.edit(|edit| edit.set_lore_note_removed(gone, true));
    let chronicle = test.read(|db| db.chronicle());
    let lines: Vec<String> = chronicle.iter().map(|entry| format!("{} {} {}", entry.thing.name, entry.year, entry.last_year)).collect();
    assert_eq!(lines, ["Flood -20 -20", "Charter 1280 1280", "Backwards 1290 1300", "Long war 1640 1652", "Year of the Bridge 1640 1641", "Fire 1640 1640"]);
    assert_eq!((chronicle[1].thing.note, chronicle[1].date.as_str(), chronicle[4].thing.note), (Some(town), "around then", None));
}

#[test]
fn words_are_found_whatever_their_accents() {
    let test = new_world();
    let town = test.note("town", "Sète");
    let bridge = test.note("building", "Old bridge of Sète");
    test.set(bridge, "architect", "Émile Pons", None);
    test.set(town, "status", "county_town", None);
    test.set(town, "Patron saint", "Peter", None);
    test.document(Some(town), "Sète in 1666", "The harbour.");
    let peoples = test.document(None, "Peoples", "# By the sea\n\nIn the south, long before the sea came in, the fishermen of SÈTE spoke a tongue of their own that nobody has written down since then.\n");
    let search = |text: &str| -> Vec<(String, LoreFound)> { test.read(|db| db.find_lore(text)).into_iter().map(|hit| (hit.thing.name, hit.found)).collect() };
    let excerpt = "… came in, the fishermen of SÈTE spoke a tongue of their own that nobody has written down …";
    let by_name = |name: &str| (name.to_string(), LoreFound::Name);
    assert_eq!(search("sete"), [by_name("Sète"), by_name("Sète in 1666"), by_name("Old bridge of Sète"), ("Peoples".into(), LoreFound::Text(excerpt.into()))]);
    assert_eq!(search("pons  EMILE"), [("Old bridge of Sète".into(), LoreFound::Property("architect".into(), "Émile Pons".into()))]);
    assert_eq!(search("county town"), [("Sète".into(), LoreFound::Property("status".into(), "county_town".into()))]);
    assert_eq!(search("patron"), [("Sète".into(), LoreFound::Property("Patron saint".into(), "Peter".into()))]);
    // some in its title, the others in its text
    assert_eq!(search("peoples tongue").len(), 1);
    assert_eq!((search("status").len(), search("nowhere").len(), search("  ").len()), (0, 0, 0));
    test.edit(|edit| edit.set_lore_document_removed(peoples, true));
    assert!(search("tongue").is_empty());
}

#[test]
fn going_back_leaves_the_lore() {
    let test = new_world();
    let upload = |id, lat| {
        test.edit(|edit| {
            let changeset = edit.open_changeset(1, &vec![])?;
            edit.upload(changeset, &[Change { action: Action::Create, id, version: 0, tags: vec![], data: Data::Node { lat, lon: 0 } }]).unwrap();
            Ok(())
        })
    };
    upload(-1, 1);
    upload(-2, 2);
    let revision = test.world.read().unwrap().revision;
    let town = test.note("town", "Vallmoure");
    let document = test.document(Some(town), "History", "Salt.");
    assert_eq!(test.world.read().unwrap().revision, revision, "and the lore makes no revision");
    let lore = || test.read(|db| Ok((db.lore_notes()?, db.lore_note(town)?, db.lore_document(document)?, db.lore_versions(document)?)));
    let before = lore();
    test.edit(|edit| {
        let undo = edit.way_back_to(1, &|| Ok(()))?;
        assert_eq!(undo.deleted, 1);
        edit.apply_undo(1, &undo, "back")
    });
    assert_eq!((test.read(|db| db.counts()).nodes, lore() == before), (1, true));
}

#[test]
fn a_word_means_one_thing() {
    for kind in LORE_KINDS {
        for field in kind.fields {
            let known = lore_field(field.word).unwrap();
            assert_eq!((known.name, known.kind), (field.name, field.kind), "{}: {}", kind.word, field.word);
        }
    }
    assert_eq!((lore_kind("other").word, LORE_KINDS.last().unwrap().word), ("other", "other"));
}
