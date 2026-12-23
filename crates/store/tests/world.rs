//! The promises of the world file that every other part relies on.

use std::path::PathBuf;
use store::*;

struct Test {
    path: PathBuf,
    world: World,
    // deleted last: Windows keeps the files that are open
    _directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.landleft");
    let world = World::create(&path, &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { _directory: directory, path, world }
}

fn tags(pairs: &[(&str, &str)]) -> Tags {
    pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
}

fn node(id: i64, version: u32, lat: i32, lon: i32) -> Object {
    Object { id, version, revision: 0, visible: true, tags: vec![], data: Data::Node { lat, lon } }
}

fn way(id: i64, version: u32, nodes: &[i64], pairs: &[(&str, &str)]) -> Object {
    Object { id, version, revision: 0, visible: true, tags: tags(pairs), data: Data::Way(nodes.to_vec()) }
}

fn relation(id: i64, version: u32, members: &[(Kind, i64)]) -> Object {
    let members = members.iter().map(|&(kind, id)| Member { kind, id, role: "outer".into() }).collect();
    Object { id, version, revision: 0, visible: true, tags: vec![], data: Data::Relation(members) }
}

fn deleted(object: &Object) -> Object {
    let data = match &object.data {
        Data::Node { lat, lon } => Data::Node { lat: *lat, lon: *lon },
        Data::Way(_) => Data::Way(vec![]),
        Data::Relation(_) => Data::Relation(vec![]),
    };
    Object { version: object.version + 1, visible: false, tags: vec![], data, ..object.clone() }
}

/// Uploads in a changeset of its own; returns (changeset, revision).
fn upload(world: &World, objects: &[Object]) -> (i64, Revision) {
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &tags(&[("comment", "test")])).unwrap();
    let revision = edit.begin_upload(changeset).unwrap();
    for object in objects {
        edit.save(object).unwrap();
    }
    edit.commit().unwrap();
    (changeset, revision)
}

#[test]
fn creates_opens_and_refuses() {
    let test = new_world();
    let new = NewWorld { name: "again", base: Base::Land, owner: "x" };
    assert!(matches!(World::create(&test.path, &new), Err(Error::AlreadyExists(_))));
    drop(test.world);
    let world = World::open(&test.path).unwrap();
    let snapshot = world.read().unwrap();
    let settings = Settings { name: "Bréval".into(), base: Base::Ocean, credit: "".into(), licence: "".into(), first_view: None, largest_area: None, most_nodes: None };
    assert_eq!(snapshot.settings().unwrap(), settings);
    assert_eq!((snapshot.counts().unwrap(), snapshot.revision), (Counts::default(), 0));
    let owner = &snapshot.users().unwrap()[0];
    assert_eq!((owner.name.as_str(), owner.role, &owner.password), ("mvan", Role::Owner, &None));

    let other = test.path.with_file_name("other");
    assert!(World::open(&other).is_err() && !other.exists(), "opening never makes a file");
    std::fs::write(&other, "not a database, but long enough to be read as the header of one: ".repeat(20)).unwrap();
    assert!(matches!(World::open(&other), Err(Error::NotAWorld(_))));
    std::fs::write(&other, "").unwrap();
    assert!(matches!(World::open(&other), Err(Error::NotAWorld(_))));
}

/// A world is one file that people copy and send: nothing may stay in SQLite's journal beside it.
#[test]
fn a_closed_world_is_a_single_file() {
    let test = new_world();
    upload(&test.world, &[node(1, 1, 0, 0)]);
    // leaves a connection that only reads, ready for the next time
    drop(test.world.read().unwrap());
    let directory = test.path.parent().unwrap().to_path_buf();
    drop(test.world);
    let files: Vec<_> = std::fs::read_dir(&directory).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(files, ["test.landleft"]);
    let copy = directory.join("copy.landleft");
    std::fs::copy(&test.path, &copy).unwrap();
    assert_eq!(World::open(&copy).unwrap().read().unwrap().counts().unwrap().nodes, 1);
}

#[test]
fn a_later_version_is_not_opened() {
    let test = new_world();
    drop(test.world);
    // user_version, in the header of every SQLite file (bytes 60 to 63)
    let mut bytes = std::fs::read(&test.path).unwrap();
    bytes[63] = 99;
    std::fs::write(&test.path, bytes).unwrap();
    assert!(matches!(World::open(&test.path), Err(Error::TooNew(_))));
}

#[test]
fn every_version_is_kept_and_dated() {
    let test = new_world();
    let first = way(7, 1, &[1, 2], &[("highway", "residential")]);
    let (_, one) = upload(&test.world, &[node(1, 1, 10, 10), node(2, 1, 20, 20), first.clone()]);
    let second = way(7, 2, &[1, 2], &[("highway", "canal_street")]);
    let (changeset, two) = upload(&test.world, std::slice::from_ref(&second));
    let (_, three) = upload(&test.world, &[deleted(&second)]);
    let snapshot = test.world.read().unwrap();
    let versions: Vec<(u32, Revision, bool)> = snapshot.history(Kind::Way, 7).unwrap().iter().map(|v| (v.version, v.revision, v.visible)).collect();
    assert_eq!(versions, [(1, one, true), (2, two, true), (3, three, false)]);
    let at = |revision| snapshot.object_at(Kind::Way, 7, revision).unwrap().map(|way| (way.version, way.tag("highway").map(str::to_string)));
    assert_eq!(at(0), None);
    assert_eq!(at(one), Some((1, Some("residential".into()))));
    assert_eq!(at(two), Some((2, Some("canal_street".into()))));
    assert_eq!(at(three), Some((3, None)));
    assert_eq!(snapshot.version(Kind::Way, 7, 1).unwrap().unwrap(), Object { revision: one, ..first });
    assert_eq!(snapshot.version(Kind::Way, 7, 9).unwrap(), None);
    assert_eq!(snapshot.object(Kind::Way, 8).unwrap(), None);
    let info = snapshot.revision_info(two).unwrap();
    assert_eq!((info.changeset, info.user_name.as_str()), (changeset, "mvan"));
    assert_eq!((snapshot.revision_at(info.at).unwrap() >= two, snapshot.revision_at(0).unwrap()), (true, 0));
    assert_eq!(snapshot.changes_of(changeset).unwrap(), [(Kind::Way, 7, 2)]);
}

#[test]
fn lookups_totals_and_tag_counts_follow() {
    let test = new_world();
    let closed = way(7, 1, &[1, 2, 1], &[("building", "guild_hall"), ("name", "Hôtel des Marchands"), ("height", "12")]);
    upload(&test.world, &[node(1, 1, 0, 0), node(2, 1, 5, 5), node(3, 1, 9, 9), closed.clone(), relation(4, 1, &[(Kind::Way, 7), (Kind::Node, 3), (Kind::Way, 7)])]);
    let read = |test: &Test| {
        let s = test.world.read().unwrap();
        (s.ways_of(1).unwrap(), s.ways_of(3).unwrap(), s.relations_of(Kind::Way, 7).unwrap(), s.counts().unwrap(), s.tag_uses("building", "guild_hall").unwrap(), s.key_uses("name").unwrap())
    };
    assert_eq!(read(&test), (vec![7], vec![], vec![4], Counts { nodes: 3, ways: 1, relations: 1 }, 1, 1));
    {
        let snapshot = test.world.read().unwrap();
        assert_eq!(snapshot.values_of("name").unwrap(), [], "names are not kinds of things");
        assert_eq!(snapshot.values_of("building").unwrap(), [("guild_hall".to_string(), 1)]);
    }
    // the way moves to other nodes and loses its tags
    let moved = way(7, 2, &[2, 3], &[]);
    upload(&test.world, std::slice::from_ref(&moved));
    assert_eq!(read(&test), (vec![], vec![7], vec![4], Counts { nodes: 3, ways: 1, relations: 1 }, 0, 0));
    upload(&test.world, &[deleted(&relation(4, 1, &[])), deleted(&moved)]);
    assert_eq!(read(&test), (vec![], vec![], vec![], Counts { nodes: 3, ways: 0, relations: 0 }, 0, 0));
}

#[test]
fn objects_are_found_by_their_tags() {
    let test = new_world();
    let shop = Object { tags: tags(&[("shop", "bakery"), ("name", "Au bon pain")]), ..node(5_000_000_000, 1, 0, 0) };
    let gone = Object { tags: tags(&[("shop", "bakery")]), ..node(7, 1, 0, 0) };
    // the bytes of the key inside a value
    let trap = Object { tags: tags(&[("note", "\u{4}shop\u{6}bakery")]), ..node(8, 1, 0, 0) };
    upload(&test.world, &[shop, gone.clone(), trap, way(3, 1, &[7, 8], &[("shop", "yes")])]);
    upload(&test.world, &[deleted(&gone)]);
    let find = |key: &str, value: Option<&str>| {
        let found = std::sync::Mutex::new(vec![]);
        test.world
            .tagged(key, value, &|kind, id, _| {
                found.lock().unwrap().push((kind, id));
                true
            })
            .unwrap();
        let mut found = found.into_inner().unwrap();
        found.sort();
        found
    };
    assert_eq!(find("shop", None), [(Kind::Node, 5_000_000_000), (Kind::Way, 3)]);
    assert_eq!(find("shop", Some("bakery")), [(Kind::Node, 5_000_000_000)]);
    assert_eq!(find("bakery", None), []);
}

#[test]
fn a_changeset_knows_what_it_touched() {
    let test = new_world();
    let (created, _) = upload(&test.world, &[node(1, 1, 100, 100), node(2, 1, 300, 200), node(3, 1, 900, 900), way(7, 1, &[1, 2], &[]), way(8, 1, &[2, 3], &[])]);
    let (moved, _) = upload(&test.world, &[node(1, 2, -50, 400)]);
    let (members, _) = upload(&test.world, &[relation(4, 1, &[(Kind::Way, 7), (Kind::Way, 8)])]);
    let (one_member, _) = upload(&test.world, &[relation(4, 2, &[(Kind::Way, 7)])]);
    let snapshot = test.world.read().unwrap();
    let get = |id| snapshot.changeset(id).unwrap().unwrap();
    let area = |min_lat, min_lon, max_lat, max_lon| Some(Area { min_lat, min_lon, max_lat, max_lon });
    assert_eq!((get(created).created, get(created).modified, get(created).area), (5, 0, area(100, 100, 900, 900)));
    assert_eq!((get(moved).created, get(moved).modified, get(moved).area), (0, 1, area(-50, 100, 100, 400)), "where it was and where it is");
    assert_eq!(get(members).area, area(-50, 200, 900, 900));
    assert_eq!(get(one_member).area, area(300, 200, 900, 900), "only the member that left");
    let list = |filter: ChangesetFilter| snapshot.changesets(&filter, 10).unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(list(Default::default()), [one_member, members, moved, created]);
    assert_eq!(list(ChangesetFilter { before: Some(moved), ..Default::default() }), [created]);
    assert_eq!(list(ChangesetFilter { area: area(850, 850, 950, 950), open: Some(true), ..Default::default() }), [one_member, members, created]);
    assert_eq!(list(ChangesetFilter { ids: vec![moved, 99], user: Some(1), ..Default::default() }), [moved]);
    let (first, last) = (get(created), get(one_member));
    assert!(first.last_change >= first.opened && last.last_change <= now());
    assert_eq!(list(ChangesetFilter { opened_before: Some(first.opened - 1), ..Default::default() }), []);
    assert_eq!(list(ChangesetFilter { closed_after: Some(now() + 1), ..Default::default() }).len(), 4, "all still open");
    assert_eq!((snapshot.changeset_count(1).unwrap(), snapshot.changeset_count(2).unwrap()), (4, 0));
    assert!(list(ChangesetFilter { user: Some(2), ..Default::default() }).is_empty() && list(ChangesetFilter { open: Some(false), ..Default::default() }).is_empty());
}

#[test]
fn a_dropped_edit_leaves_no_trace() {
    let test = new_world();
    upload(&test.world, &[node(1, 1, 0, 0)]);
    {
        let mut edit = test.world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.begin_upload(changeset).unwrap();
        edit.save(&node(1, 2, 7, 7)).unwrap();
        edit.save(&node(2, 1, 7, 7)).unwrap();
        assert_eq!(edit.object(Kind::Node, 1).unwrap().unwrap().version, 2, "an edit sees what it wrote");
        assert_eq!(edit.new_id(Kind::Node).unwrap(), 3);
    }
    let snapshot = test.world.read().unwrap();
    assert_eq!((snapshot.object(Kind::Node, 1).unwrap().unwrap().version, snapshot.revision, snapshot.changesets(&Default::default(), 9).unwrap().len()), (1, 1, 1));
    assert_eq!(snapshot.counts().unwrap().nodes, 1);
    drop(snapshot);
    // nor does a thread that panics while it writes
    let _ = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut edit = test.world.write().unwrap();
                edit.rename_world("lost").unwrap();
                std::panic::resume_unwind(Box::new("on purpose"));
            })
            .join()
    });
    upload(&test.world, &[node(2, 1, 0, 0)]);
    assert_eq!(test.world.read().unwrap().settings().unwrap().name, "Bréval");
}

#[test]
fn settings_are_kept_and_copies_are_whole() {
    let test = new_world();
    let (_, revision) = upload(&test.world, &[node(1, 1, 0, 0)]);
    let mut settings = test.world.read().unwrap().settings().unwrap();
    assert_eq!(test.world.read().unwrap().credit().unwrap(), "");
    settings = Settings { name: "Neuville".into(), licence: "CC BY 4.0".into(), credit: " the Bréval group".into(), first_view: Some([14.5, -43.25, 3.7]), largest_area: Some(1.5), most_nodes: Some(200_000), ..settings };
    let mut edit = test.world.write().unwrap();
    edit.set_settings(&settings).unwrap();
    edit.commit().unwrap();
    assert_eq!(test.world.read().unwrap().settings().unwrap(), settings);
    assert_eq!(test.world.read().unwrap().credit().unwrap(), "the Bréval group · CC BY 4.0");

    let (backup, separate) = (test.path.with_file_name("backup.landleft"), test.path.with_file_name("it's another.landleft"));
    test.world.duplicate(&backup, None).unwrap();
    test.world.duplicate(&separate, Some("Another")).unwrap();
    assert!(matches!(test.world.duplicate(&backup, None), Err(Error::AlreadyExists(_))));
    // an upload to the first one stays out of the copies
    upload(&test.world, &[node(2, 1, 0, 0)]);
    for (path, name, same_world) in [(&backup, "Neuville", true), (&separate, "Another", false)] {
        let copy = World::open(path).unwrap();
        assert_eq!((copy.read().unwrap().settings().unwrap().name.as_str(), copy.id() == test.world.id()), (name, same_world));
        assert_eq!((copy.read().unwrap().revision, copy.read().unwrap().counts().unwrap().nodes), (revision, 1));
        upload(&copy, &[node(3, 1, 0, 0)]);
    }
    assert_eq!(std::fs::read_dir(test.path.parent().unwrap()).unwrap().filter(|entry| entry.as_ref().unwrap().path().extension().is_some_and(|extension| extension == "part")).count(), 0);
}

#[test]
fn a_snapshot_does_not_move() {
    let test = new_world();
    upload(&test.world, &[node(1, 1, 0, 0)]);
    let before = test.world.read().unwrap();
    upload(&test.world, &[node(1, 2, 5, 5), node(2, 1, 0, 0)]);
    assert_eq!((before.revision, before.object(Kind::Node, 1).unwrap().unwrap().version, before.counts().unwrap().nodes), (1, 1, 1));
    let after = test.world.read().unwrap();
    assert_eq!((after.revision, after.object(Kind::Node, 1).unwrap().unwrap().version, after.counts().unwrap().nodes), (2, 2, 2));
}

#[test]
fn a_map_is_complete() {
    let test = new_world();
    let inside = Area { min_lat: 0, min_lon: 0, max_lat: 10_000, max_lon: 10_000 };
    upload(
        &test.world,
        &[
            node(1, 1, 5_000, 5_000),
            node(2, 1, 900_000_000, 1_800_000_000),
            node(3, 1, -900_000_000, -1_800_000_000),
            node(4, 1, 10_000, 0),
            node(5, 1, 6_000, 6_000),
            way(7, 1, &[1, 2], &[]),
            way(8, 1, &[2, 3], &[]),
            relation(20, 1, &[(Kind::Way, 7)]),
            relation(21, 1, &[(Kind::Relation, 20)]),
            relation(22, 1, &[(Kind::Relation, 21)]),
            relation(23, 1, &[(Kind::Node, 3)]),
        ],
    );
    upload(&test.world, &[deleted(&node(5, 1, 6_000, 6_000))]);
    let snapshot = test.world.read().unwrap();
    let map = snapshot.map(inside, 2).unwrap();
    let ids = |objects: &[Object]| objects.iter().map(|object| object.id).collect::<Vec<_>>();
    // node 2 is far away but the way needs it; node 4 is on the edge; way 8 only shares a node outside
    assert_eq!((ids(&map.nodes), ids(&map.ways), ids(&map.relations)), (vec![1, 2, 4], vec![7], vec![20, 21]));
    assert!(matches!(snapshot.map(inside, 1), Err(Error::TooManyNodes(1))));
}

#[test]
fn users_and_tokens() {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    let alice = edit.add_user(&NewUser { name: "Alice", role: Role::Editor, password: Some("hash") }).unwrap();
    assert!(matches!(edit.add_user(&NewUser { name: "alice", role: Role::Viewer, password: None }), Err(Error::UserExists(_))));
    edit.add_token(b"secret", alice, "oauth:rosm").unwrap();
    edit.visited(alice).unwrap();
    edit.commit().unwrap();
    let token = test.world.read().unwrap().token(b"secret").unwrap().unwrap();
    let tokens = test.world.read().unwrap().tokens_of(alice).unwrap();
    assert_eq!((tokens.len(), tokens[0].0.as_slice(), tokens[0].1.as_str()), (1, b"secret".as_slice(), "oauth:rosm"));
    assert_eq!((token.user.id, token.purpose.as_str(), token.user.rights == Rights::NEW, token.user.last_visit.is_some()), (alice, "oauth:rosm", true, true));
    let mut edit = test.world.write().unwrap();
    edit.set_disabled(alice, true).unwrap();
    edit.set_role(alice, Role::Viewer).unwrap();
    edit.commit().unwrap();
    let snapshot = test.world.read().unwrap();
    assert_eq!(snapshot.token(b"secret").unwrap(), None, "a disabled user keeps no way in");
    let alice = snapshot.user_named("ALICE").unwrap().unwrap();
    assert!(alice.disabled && alice.rights == Rights::NONE);
}

#[test]
fn an_older_world_gets_its_rights_once() {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    let [alice, bob] = [("alice", Role::Editor), ("bob", Role::Viewer)].map(|(name, role)| edit.add_user(&NewUser { name, role, password: None }).unwrap());
    edit.commit().unwrap();
    drop(test.world);
    let file = rusqlite::Connection::open(&test.path).unwrap();
    file.execute_batch("DROP TABLE user_right").unwrap();
    drop(file);
    let rights = |world: &World| world.read().unwrap().users().unwrap().iter().map(|user| (user.role, user.rights)).collect::<Vec<_>>();

    let world = World::open(&test.path).unwrap();
    assert_eq!(rights(&world), [(Role::Owner, Rights::ALL), (Role::Editor, Rights::NEW), (Role::Viewer, Rights::NONE)]);
    let (styles_only, map_only) = (Rights::NONE.with(Right::Styles, true), Rights::NONE.with(Right::Map, true));
    let mut edit = world.write().unwrap();
    edit.set_rights(alice, map_only).unwrap();
    edit.set_rights(bob, styles_only).unwrap();
    assert!(matches!(edit.set_rights(1, Rights::ALL), Err(Error::LastOwner)));
    drop(edit);
    let mut edit = world.write().unwrap();
    edit.set_rights(alice, map_only).unwrap();
    edit.set_rights(bob, styles_only).unwrap();
    edit.commit().unwrap();
    drop(world);
    let world = World::open(&test.path).unwrap();
    assert_eq!(rights(&world)[1..], [(Role::Editor, map_only), (Role::Viewer, styles_only)], "what was unticked stays so");
}

#[test]
fn an_older_world_that_cannot_be_written_can_be_read() {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    edit.add_user(&NewUser { name: "alice", role: Role::Editor, password: None }).unwrap();
    edit.commit().unwrap();
    drop(test.world);
    let file = rusqlite::Connection::open(&test.path).unwrap();
    // as 0.1.0 made it
    file.execute_batch("DROP TABLE user_right; DROP TABLE lore_note; DROP TABLE lore_property; DROP TABLE lore_document; DROP TABLE lore_version").unwrap();
    drop(file);
    let before = std::fs::metadata(&test.path).unwrap().permissions();
    let mut read_only = before.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&test.path, read_only).unwrap();

    let world = World::open(&test.path).unwrap();
    // two connections: the tables are made for each
    let (one, other) = (world.read().unwrap(), world.read().unwrap());
    for snapshot in [&one, &other] {
        assert_eq!(snapshot.users().unwrap()[1].rights, Rights::NEW);
        assert_eq!((snapshot.lore_notes().unwrap().len(), snapshot.settings().unwrap().name.is_empty()), (0, false));
    }
    drop((one, other));
    // an administrator writes all the same
    if std::fs::File::options().write(true).open(&test.path).is_err() {
        let mut edit = world.write().unwrap();
        let written = edit.rename_world("another").and_then(|()| edit.commit());
        assert_eq!(written.unwrap_err().to_string(), "the file is read-only");
    }
    drop(world);
    std::fs::set_permissions(&test.path, before).unwrap();
}

#[test]
fn what_another_program_writes_is_noticed() {
    let test = new_world();
    assert!(!test.world.has_changed_elsewhere());
    // another name each time: SQLite writes nothing when nothing changes
    let write = |world: &World, name: &str| {
        let mut edit = world.write().unwrap();
        edit.rename_world(name).unwrap();
        edit.commit().unwrap();
    };
    write(&test.world, "ours");
    assert!(!test.world.has_changed_elsewhere(), "by this one");
    // as another program would
    let other = World::open(&test.path).unwrap();
    test.world.has_changed_elsewhere();
    write(&other, "theirs");
    assert_eq!([test.world.has_changed_elsewhere(), test.world.has_changed_elsewhere()], [true, false]);
}
