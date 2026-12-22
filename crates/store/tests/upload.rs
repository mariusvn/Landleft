//! What an upload accepts, what it refuses, and that a refused one leaves no trace.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use store::*;

struct Test {
    world: World,
    /// To look at the tables themselves.
    file: rusqlite::Connection,
    // deleted last: Windows keeps the files that are open
    _directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.landleft");
    let world = World::create(&path, &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { _directory: directory, world, file: rusqlite::Connection::open(&path).unwrap() }
}

impl Test {
    /// Uploads in a changeset of its own, as the server does: a refusal drops the edit.
    fn send(&self, changes: &[Change]) -> Result<(i64, Vec<Outcome>), Refusal> {
        let mut edit = self.world.write()?;
        let changeset = edit.open_changeset(1, &vec![])?;
        let outcomes = edit.upload(changeset, changes)?;
        edit.commit()?;
        Ok((changeset, outcomes))
    }

    /// Number and version of each object after an upload that must be accepted.
    fn accepted(&self, changes: &[Change]) -> Vec<Option<(i64, u32)>> {
        let (_, outcomes) = self.send(changes).unwrap();
        assert!(outcomes.iter().zip(changes).all(|(outcome, change)| (outcome.kind, outcome.old_id) == (change.data.kind(), change.id)));
        outcomes.into_iter().map(|outcome| outcome.now).collect()
    }

    /// Why an upload is refused, having checked that nothing of it remains.
    fn refused(&self, changes: &[Change]) -> String {
        let before = self.dump();
        let refusal = self.send(changes).expect_err("must be refused");
        assert_eq!(self.dump(), before, "{refusal:?} left a trace");
        format!("{refusal:?}")
    }

    fn get(&self, kind: Kind, id: i64) -> Object {
        self.world.read().unwrap().object(kind, id).unwrap().unwrap()
    }

    fn is_visible(&self, kind: Kind, id: i64) -> bool {
        self.get(kind, id).visible
    }

    fn rows(&self, table: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut statement = self.file.prepare_cached(&format!("SELECT * FROM {table}")).unwrap();
        let columns = statement.column_count();
        let rows = statement.query_map([], |row| (0..columns).map(|column| row.get(column)).collect());
        rows.unwrap().map(Result::unwrap).collect()
    }

    /// Everything in the file.
    fn dump(&self) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
        ["setting", "revision", "changeset", "node", "way", "relation", "way_node", "relation_member", "old_version", "change", "tag_use", "shape", "shape_box", "old_shape", "redrawn", "coast_way", "coast_ring", "kept_way"].map(|table| self.rows(table)).into()
    }
}

const DELETE: Action = Action::Delete { if_unused: false };
const DELETE_IF_UNUSED: Action = Action::Delete { if_unused: true };

fn tags(pairs: &[(&str, &str)]) -> Tags {
    pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
}

fn node(lat: i32, lon: i32) -> Data {
    Data::Node { lat, lon }
}

fn way(nodes: &[i64]) -> Data {
    Data::Way(nodes.to_vec())
}

fn relation(members: &[(Kind, i64)]) -> Data {
    Data::Relation(members.iter().map(|&(kind, id)| Member { kind, id, role: "part".into() }).collect())
}

fn create(id: i64, data: Data) -> Change {
    Change { action: Action::Create, id, version: 0, tags: vec![], data }
}

fn modify(id: i64, version: u32, data: Data) -> Change {
    Change { action: Action::Modify, id, version, tags: vec![], data }
}

/// `data` only tells the kind.
fn delete(action: Action, id: i64, version: u32, data: Data) -> Change {
    Change { action, id, version, tags: vec![], data }
}

fn tagged(change: Change, pairs: &[(&str, &str)]) -> Change {
    Change { tags: tags(pairs), ..change }
}

/// Nodes 1 to 4, way 1 through nodes 1 and 2, relation 1 with way 1 and node 3, relation 2 with relation 1.
fn small_world() -> Test {
    let test = new_world();
    let made = test.accepted(&[
        create(-1, node(10, 10)),
        create(-2, node(20, 20)),
        create(-3, node(30, 30)),
        create(-4, node(40, 40)),
        tagged(create(-1, way(&[-1, -2])), &[("highway", "path")]),
        tagged(create(-1, relation(&[(Kind::Way, -1), (Kind::Node, -3)])), &[("type", "site")]),
        create(-2, relation(&[(Kind::Relation, -1)])),
    ]);
    assert_eq!(made, [(1, 1), (2, 1), (3, 1), (4, 1), (1, 1), (1, 1), (2, 1)].map(Some));
    test
}

#[test]
fn placeholders_become_numbers() {
    let test = small_world();
    assert_eq!(test.get(Kind::Way, 1).data, way(&[1, 2]));
    assert_eq!(test.get(Kind::Relation, 1).data, relation(&[(Kind::Way, 1), (Kind::Node, 3)]));
    // mixed with numbers of the world, in a modification too
    test.accepted(&[create(-7, node(0, 0)), modify(1, 1, way(&[2, -7, 1])), create(-7, way(&[-7, 4]))]);
    assert_eq!((test.get(Kind::Way, 1).data, test.get(Kind::Way, 2).data), (way(&[2, 5, 1]), way(&[5, 4])));

    // only what an earlier change created, and of the same kind
    assert_eq!(test.refused(&[create(-1, way(&[-1])), create(-1, node(0, 0))]), "UnknownPlaceholder { kind: Node, id: -1, by: (Way, -1) }");
    assert_eq!(test.refused(&[create(-1, node(0, 0)), create(-1, relation(&[(Kind::Way, -1)]))]), "UnknownPlaceholder { kind: Way, id: -1, by: (Relation, -1) }");
    assert_eq!(test.refused(&[create(-1, relation(&[(Kind::Relation, -1)]))]), "UnknownPlaceholder { kind: Relation, id: -1, by: (Relation, -1) }", "itself");
    assert_eq!(test.refused(&[modify(-5, 1, node(0, 0))]), "UnknownPlaceholder { kind: Node, id: -5, by: (Node, -5) }");
    assert_eq!(test.refused(&[delete(DELETE_IF_UNUSED, -5, 1, way(&[]))]), "UnknownPlaceholder { kind: Way, id: -5, by: (Way, -5) }");
    assert_eq!(test.refused(&[create(-1, node(0, 0)), create(-1, node(1, 1))]), "RepeatedPlaceholder { kind: Node, id: -1 }");
    assert_eq!(test.refused(&[create(-1, node(0, 0)), delete(DELETE, -1, 1, node(0, 0)), create(-1, node(1, 1))]), "RepeatedPlaceholder { kind: Node, id: -1 }");
    assert_eq!(test.refused(&[create(8, node(0, 0))]), "NotAPlaceholder { kind: Node, id: 8 }");
    assert_eq!(test.refused(&[create(0, way(&[1]))]), "NotAPlaceholder { kind: Way, id: 0 }");
}

#[test]
fn numbers_are_never_used_twice() {
    let test = small_world();
    test.accepted(&[delete(DELETE, 4, 1, node(0, 0))]);
    assert_eq!(test.accepted(&[create(-1, node(0, 0)), delete(DELETE, -1, 1, node(0, 0)), create(-2, node(0, 0))]), [Some((5, 1)), None, Some((6, 1))]);
}

#[test]
fn several_changes_of_one_object() {
    let test = small_world();
    // cgimap's own test: each change takes the version the one before made
    let changes = [
        tagged(create(-1, node(1, 1)), &[("highway", "bus_stop")]),
        delete(DELETE, -1, 1, node(0, 0)),
        modify(-1, 2, node(5, 5)),
        delete(DELETE, -1, 3, node(0, 0)),
    ];
    let (changeset, outcomes) = test.send(&changes).unwrap();
    assert_eq!(outcomes.iter().map(|outcome| outcome.now).collect::<Vec<_>>(), [Some((5, 1)), None, Some((5, 3)), None]);
    let snapshot = test.world.read().unwrap();
    let changeset = snapshot.changeset(changeset).unwrap().unwrap();
    assert_eq!((changeset.created, changeset.modified, changeset.deleted), (1, 1, 2));
    assert_eq!(snapshot.history(Kind::Node, 5).unwrap().iter().map(|node| (node.version, node.visible)).collect::<Vec<_>>(), [(1, true), (2, false), (3, true), (4, false)]);
    drop(snapshot);

    assert_eq!(test.accepted(&[modify(4, 1, node(1, 1)), modify(4, 2, node(2, 2)), modify(4, 3, node(3, 3))]), [Some((4, 2)), Some((4, 3)), Some((4, 4))]);
    assert_eq!(test.refused(&[modify(4, 4, node(1, 1)), modify(4, 4, node(2, 2))]), "VersionMismatch { kind: Node, id: 4, sent: 4, current: 5 }");
    assert_eq!(test.refused(&[create(-1, node(1, 1)), delete(DELETE, -1, 1, node(0, 0)), delete(DELETE, -1, 1, node(0, 0))]), "AlreadyDeleted { kind: Node, id: 6 }");
}

#[test]
fn versions_must_be_exact() {
    let test = small_world();
    test.accepted(&[modify(4, 1, node(1, 1))]);
    for sent in [0, 1, 3] {
        assert_eq!(test.refused(&[modify(4, sent, node(2, 2))]), format!("VersionMismatch {{ kind: Node, id: 4, sent: {sent}, current: 2 }}"));
        assert_eq!(test.refused(&[delete(DELETE_IF_UNUSED, 4, sent, node(2, 2))]), format!("VersionMismatch {{ kind: Node, id: 4, sent: {sent}, current: 2 }}"));
    }
    assert_eq!(test.refused(&[modify(9, 1, way(&[1]))]), "NotFound { kind: Way, id: 9 }");
    assert_eq!(test.refused(&[delete(DELETE_IF_UNUSED, 9, 1, relation(&[]))]), "NotFound { kind: Relation, id: 9 }");
}

#[test]
fn refusals_come_in_the_order_of_the_reference() {
    let test = small_world();
    test.accepted(&[delete(DELETE, 4, 1, node(0, 0))]);
    // content, placeholders, existence, version, then what it uses
    assert_eq!(test.refused(&[modify(9, 5, way(&[]))]), "WayWithoutNodes { way: 9 }");
    assert_eq!(test.refused(&[modify(9, 5, way(&[-1]))]), "UnknownPlaceholder { kind: Node, id: -1, by: (Way, 9) }");
    assert_eq!(test.refused(&[modify(9, 5, way(&[99]))]), "NotFound { kind: Way, id: 9 }");
    assert_eq!(test.refused(&[modify(1, 5, way(&[99]))]), "VersionMismatch { kind: Way, id: 1, sent: 5, current: 1 }");
    assert_eq!(test.refused(&[modify(1, 1, way(&[99]))]), "MissingNodes { way: 1, nodes: [99] }");
    // a deletion: already done, then version, then use
    assert_eq!(test.refused(&[delete(DELETE, 4, 9, node(0, 0))]), "AlreadyDeleted { kind: Node, id: 4 }");
    assert_eq!(test.refused(&[delete(DELETE, 1, 9, node(0, 0))]), "VersionMismatch { kind: Node, id: 1, sent: 9, current: 1 }");
    // the first wrong change, not the worst
    assert_eq!(test.refused(&[modify(1, 5, way(&[1])), create(-1, way(&[]))]), "VersionMismatch { kind: Way, id: 1, sent: 5, current: 1 }");
}

#[test]
fn what_is_used_must_be_visible() {
    let test = small_world();
    test.accepted(&[delete(DELETE, 4, 1, node(0, 0))]);
    // each once, sorted; a new way is named by its placeholder
    assert_eq!(test.refused(&[create(-8, way(&[77, 4, 1, 77, 0]))]), "MissingNodes { way: -8, nodes: [0, 4, 77] }");
    assert_eq!(test.refused(&[modify(1, 1, way(&[1, 4]))]), "MissingNodes { way: 1, nodes: [4] }");
    let members = |list: &[(Kind, i64)]| test.refused(&[create(-8, relation(list))]);
    assert_eq!(members(&[(Kind::Relation, 9), (Kind::Way, 8), (Kind::Node, 4), (Kind::Node, 1)]), "MissingMembers { relation: -8, kind: Node, ids: [4] }");
    assert_eq!(members(&[(Kind::Relation, 9), (Kind::Way, 8), (Kind::Way, 7)]), "MissingMembers { relation: -8, kind: Way, ids: [7, 8] }");
    assert_eq!(members(&[(Kind::Relation, 9), (Kind::Way, 1)]), "MissingMembers { relation: -8, kind: Relation, ids: [9] }");
    assert_eq!(test.refused(&[create(-1, node(0, 0)), delete(DELETE, -1, 1, node(0, 0)), create(-1, way(&[-1]))]), "MissingNodes { way: -1, nodes: [5] }");
    assert_eq!(test.accepted(&[create(-8, relation(&[]))]), [Some((3, 1))], "a relation may be empty");
}

#[test]
fn what_is_used_stays() {
    let test = small_world();
    test.accepted(&[create(-1, way(&[1, 3, 1]))]);
    assert_eq!(test.refused(&[delete(DELETE, 1, 1, node(0, 0))]), "UsedByWays { node: 1, ways: [1, 2] }");
    assert_eq!(test.refused(&[delete(DELETE, 3, 1, node(0, 0))]), "UsedByWays { node: 3, ways: [2] }", "ways before relations");
    assert_eq!(test.refused(&[delete(DELETE, 1, 1, way(&[]))]), "UsedByRelations { kind: Way, id: 1, relations: [1] }");
    assert_eq!(test.refused(&[delete(DELETE, 1, 1, relation(&[]))]), "UsedByRelations { kind: Relation, id: 1, relations: [2] }");
    // users first
    let gone = test.accepted(&[
        delete(DELETE, 2, 1, relation(&[])),
        delete(DELETE, 1, 1, relation(&[])),
        delete(DELETE, 1, 1, way(&[])),
        delete(DELETE, 2, 1, way(&[])),
        delete(DELETE, 1, 1, node(0, 0)),
        delete(DELETE, 3, 1, node(0, 0)),
    ]);
    assert_eq!(gone, [None; 6]);
    // a node keeps its place, the others nothing
    let (way_1, relation_1, node_1) = (test.get(Kind::Way, 1), test.get(Kind::Relation, 1), test.get(Kind::Node, 1));
    assert_eq!((way_1.visible, way_1.version, way_1.tags, way_1.data), (false, 2, vec![], way(&[])));
    assert_eq!((relation_1.visible, relation_1.version, relation_1.tags, relation_1.data), (false, 2, vec![], relation(&[])));
    assert_eq!((node_1.visible, node_1.version, node_1.data), (false, 2, node(10, 10)));
}

#[test]
fn deleting_if_unused() {
    let test = small_world();
    let outcomes = test.accepted(&[
        delete(DELETE_IF_UNUSED, 1, 1, relation(&[])),
        delete(DELETE_IF_UNUSED, 1, 1, way(&[])),
        delete(DELETE_IF_UNUSED, 1, 1, node(0, 0)),
        delete(DELETE_IF_UNUSED, 4, 1, node(0, 0)),
        // already deleted, whatever version was sent: its current one is answered
        delete(DELETE_IF_UNUSED, 4, 1, node(0, 0)),
        delete(DELETE_IF_UNUSED, 4, 7, node(0, 0)),
    ]);
    assert_eq!(outcomes, [Some((1, 1)), Some((1, 1)), Some((1, 1)), None, Some((4, 2)), Some((4, 2))]);
    assert!(test.is_visible(Kind::Relation, 1) && test.is_visible(Kind::Way, 1) && test.is_visible(Kind::Node, 1));
    assert_eq!(test.world.read().unwrap().history(Kind::Node, 4).unwrap().len(), 2);
}

#[test]
fn relations_deleted_together() {
    let test = small_world();
    let gone = |action, id, version| delete(action, id, version, relation(&[]));
    // a member of itself is not in use
    test.accepted(&[create(-1, relation(&[]))]);
    test.accepted(&[modify(3, 1, relation(&[(Kind::Relation, 3)]))]);
    assert_eq!(test.accepted(&[gone(DELETE, 3, 2)]), [None]);
    // the member before the one that has it
    assert_eq!(test.accepted(&[gone(DELETE, 1, 1), gone(DELETE, 2, 1)]), [None, None]);
    // each a member of the other
    test.accepted(&[create(-1, relation(&[])), create(-2, relation(&[(Kind::Relation, -1)]))]);
    test.accepted(&[modify(4, 1, relation(&[(Kind::Relation, 5)]))]);
    assert_eq!(test.refused(&[gone(DELETE, 4, 2)]), "UsedByRelations { kind: Relation, id: 4, relations: [5] }");
    assert_eq!(test.accepted(&[gone(DELETE, 4, 2), gone(DELETE, 5, 1)]), [None, None]);

    // 6 is a member of 7, itself a member of 8: when 8 stays, so do both
    test.accepted(&[create(-1, relation(&[])), create(-2, relation(&[(Kind::Relation, -1)])), create(-3, relation(&[(Kind::Relation, -2)]))]);
    assert_eq!(test.accepted(&[gone(DELETE_IF_UNUSED, 6, 1), gone(DELETE_IF_UNUSED, 7, 1)]), [Some((6, 1)), Some((7, 1))]);
    assert_eq!(test.refused(&[gone(DELETE, 6, 1), gone(DELETE_IF_UNUSED, 7, 1)]), "UsedByRelations { kind: Relation, id: 6, relations: [7] }");
    // another change between them: no longer together
    assert_eq!(test.refused(&[gone(DELETE, 7, 1), create(-1, node(0, 0)), gone(DELETE, 8, 1)]), "UsedByRelations { kind: Relation, id: 7, relations: [8] }");
    assert_eq!(test.accepted(&[gone(DELETE, 6, 1), gone(DELETE, 7, 1), gone(DELETE, 8, 1)]), [None; 3]);
}

#[test]
fn bringing_back() {
    let test = small_world();
    test.accepted(&[delete(DELETE, 2, 1, relation(&[])), delete(DELETE, 1, 1, relation(&[])), delete(DELETE, 1, 1, way(&[])), delete(DELETE, 1, 1, node(0, 0))]);
    assert_eq!(test.refused(&[modify(1, 1, node(0, 0))]), "VersionMismatch { kind: Node, id: 1, sent: 1, current: 2 }");
    assert_eq!(test.refused(&[modify(1, 2, way(&[1, 2]))]), "MissingNodes { way: 1, nodes: [1] }");
    // users before what they use, in consecutive modifications
    let outcomes = test.accepted(&[
        modify(2, 2, relation(&[(Kind::Relation, 1), (Kind::Relation, 2)])),
        modify(1, 2, relation(&[(Kind::Way, 1), (Kind::Node, 3)])),
        modify(1, 2, way(&[1, 2])),
        modify(1, 2, node(10, 10)),
    ]);
    assert_eq!(outcomes, [Some((2, 3)), Some((1, 3)), Some((1, 3)), Some((1, 3))]);
    assert!(Kind::ALL.iter().all(|&kind| test.is_visible(kind, 1)));
    // not once another change comes between
    test.accepted(&[create(-1, way(&[4])), delete(DELETE, -1, 1, way(&[])), delete(DELETE, 4, 1, node(0, 0))]);
    assert_eq!(test.refused(&[modify(2, 2, way(&[4])), create(-1, node(0, 0)), modify(4, 2, node(0, 0))]), "MissingNodes { way: 2, nodes: [4] }");
    let (changeset, _) = test.send(&[modify(4, 2, node(0, 0))]).unwrap();
    assert_eq!(test.world.read().unwrap().changeset(changeset).unwrap().unwrap().modified, 1);
}

#[test]
fn limits() {
    let test = small_world();
    let long = "é".repeat(MAX_TEXT + 1);
    let fits = "é".repeat(MAX_TEXT);
    assert_eq!(test.refused(&[tagged(create(-1, node(0, 0)), &[(&long, "x")])]), "TextTooLong { kind: Node, id: -1 }");
    assert_eq!(test.refused(&[tagged(modify(1, 1, way(&[1])), &[("x", &long)])]), "TextTooLong { kind: Way, id: 1 }");
    let with_role = |role: &str| create(-1, Data::Relation(vec![Member { kind: Kind::Node, id: 1, role: role.into() }]));
    assert_eq!(test.refused(&[with_role(&long)]), "TextTooLong { kind: Relation, id: -1 }");
    assert_eq!(test.refused(&[tagged(modify(1, 1, way(&[1])), &[("a", "1"), ("b", "1"), ("a", "2")])]), "RepeatedKey { kind: Way, id: 1, key: \"a\" }");
    test.accepted(&[tagged(with_role(&fits), &[(&fits, &fits)])]);

    for (lat, lon) in [(900_000_001, 0), (-900_000_001, 0), (0, 1_800_000_001), (0, -1_800_000_001)] {
        assert_eq!(test.refused(&[create(-1, node(lat, lon))]), "OutsideWorld { node: -1 }");
        assert_eq!(test.refused(&[modify(4, 1, node(lat, lon))]), "OutsideWorld { node: 4 }");
    }
    test.accepted(&[create(-1, node(900_000_000, 1_800_000_000)), create(-2, node(-900_000_000, -1_800_000_000))]);
    // a deletion is not judged on what comes with it
    test.accepted(&[tagged(delete(DELETE, 4, 1, node(i32::MAX, 0)), &[("a", &long), ("a", "")])]);

    assert_eq!(test.refused(&[create(-1, way(&[]))]), "WayWithoutNodes { way: -1 }");
    assert_eq!(test.refused(&[create(-1, way(&[1; MAX_WAY_NODES + 1]))]), "TooManyNodes { way: -1, found: 2001 }");
    assert_eq!(test.refused(&[create(-1, relation(&vec![(Kind::Node, 1); MAX_MEMBERS + 1]))]), "TooManyMembers { relation: -1, found: 32001 }");
    test.accepted(&[create(-1, way(&[1; MAX_WAY_NODES])), create(-1, relation(&vec![(Kind::Node, 1); MAX_MEMBERS])), create(-2, way(&[1]))]);
}

#[test]
fn an_upload_is_one_revision() {
    let test = small_world();
    let before = test.world.read().unwrap().revision;
    test.accepted(&[modify(4, 1, node(1, 1)), modify(4, 2, node(2, 2)), create(-1, node(3, 3))]);
    let snapshot = test.world.read().unwrap();
    assert_eq!(snapshot.revision, before + 1);
    assert_eq!(snapshot.object_at(Kind::Node, 4, before).unwrap().unwrap().version, 1);
    assert_eq!(snapshot.object_at(Kind::Node, 4, before + 1).unwrap().unwrap().version, 3, "nobody saw version 2, which stays in the history");
    assert_eq!(snapshot.version(Kind::Node, 4, 2).unwrap().unwrap().data, node(1, 1));
}

#[test]
fn a_changed_relation_shows_on_the_map() {
    let test = small_world();
    let area = |members: &[(Kind, i64, &str)], version: u32, pairs: &[(&str, &str)]| {
        let members = members.iter().map(|&(kind, id, role)| Member { kind, id, role: role.into() }).collect();
        let (changeset, _) = test.send(&[tagged(modify(1, version, Data::Relation(members)), pairs)]).unwrap();
        test.world.read().unwrap().changeset(changeset).unwrap().unwrap().area
    };
    let everything = Some(Area { min_lat: 10, min_lon: 10, max_lat: 30, max_lon: 30 });
    let (way, node, child) = ((Kind::Way, 1, "part"), (Kind::Node, 3, "part"), (Kind::Relation, 2, "part"));
    assert_eq!(area(&[way, node], 1, &[("type", "site")]), None, "nothing changed");
    assert_eq!(area(&[way, node], 2, &[("type", "site"), ("name", "Fort")]), everything, "a tag is about all of it");
    assert_eq!(area(&[way, node, child], 3, &[("type", "site"), ("name", "Fort")]), everything, "a relation has no place of its own");
    assert_eq!(area(&[way, (Kind::Node, 3, "entrance"), child], 4, &[("type", "site"), ("name", "Fort")]), Some(Area::point(30, 30)), "only the member that changed");
}

// ---------------- against a model ----------------

/// The rules again, written to be read rather than to be fast.
#[derive(Clone, Default)]
struct Model {
    revision: Revision,
    /// Every version of every object, in order.
    objects: BTreeMap<(Kind, i64), Vec<Object>>,
}

impl Model {
    fn now(&self, kind: Kind, id: i64) -> Option<&Object> {
        self.objects.get(&(kind, id)).map(|versions| versions.last().unwrap())
    }

    fn visible(&self) -> impl Iterator<Item = &Object> {
        self.objects.values().map(|versions| versions.last().unwrap()).filter(|object| object.visible)
    }

    fn uses(object: &Object) -> BTreeSet<(Kind, i64)> {
        match &object.data {
            Data::Node { .. } => BTreeSet::new(),
            Data::Way(nodes) => nodes.iter().map(|&node| (Kind::Node, node)).collect(),
            Data::Relation(members) => members.iter().map(|member| (member.kind, member.id)).collect(),
        }
    }

    fn users(&self, used: (Kind, i64), kind: Kind) -> Vec<i64> {
        self.visible().filter(|object| object.kind() == kind && Model::uses(object).contains(&used)).map(|object| object.id).collect()
    }

    /// The world after this upload and what is answered to it.
    fn after(&self, changes: &[Change]) -> Result<(Model, Vec<Outcome>), Refusal> {
        let mut world = self.clone();
        world.revision += 1;
        let mut given: HashMap<(Kind, i64), i64> = HashMap::new();
        let mut outcomes = Vec::new();
        for (index, change) in changes.iter().enumerate() {
            let (kind, old_id) = (change.data.kind(), change.id);
            let real = |kind: Kind, id: i64| if id >= 0 { Ok(id) } else { given.get(&(kind, id)).copied().ok_or(Refusal::UnknownPlaceholder { kind, id, by: (change.data.kind(), old_id) }) };
            let real_data = || -> Result<Data, Refusal> {
                let mut data = change.data.clone();
                match &mut data {
                    Data::Node { .. } => {}
                    Data::Way(nodes) => nodes.iter_mut().try_for_each(|node| real(Kind::Node, *node).map(|id| *node = id))?,
                    Data::Relation(members) => members.iter_mut().try_for_each(|member| real(member.kind, member.id).map(|id| member.id = id))?,
                }
                Ok(data)
            };
            let deletes = matches!(change.action, Action::Delete { .. });
            if !deletes {
                if matches!(change.data, Data::Node { lat, lon } if lat.abs() > 900_000_000 || lon.abs() > 1_800_000_000) {
                    return Err(Refusal::OutsideWorld { node: old_id });
                }
                for (position, (key, value)) in change.tags.iter().enumerate() {
                    if key.chars().count() > MAX_TEXT || value.chars().count() > MAX_TEXT {
                        return Err(Refusal::TextTooLong { kind, id: old_id });
                    }
                    if change.tags[..position].iter().any(|tag| tag.0 == *key) {
                        return Err(Refusal::RepeatedKey { kind, id: old_id, key: key.clone() });
                    }
                }
                if change.data == Data::Way(vec![]) {
                    return Err(Refusal::WayWithoutNodes { way: old_id });
                }
            }
            let (id, object) = if change.action == Action::Create {
                if old_id >= 0 {
                    return Err(Refusal::NotAPlaceholder { kind, id: old_id });
                }
                if given.contains_key(&(kind, old_id)) {
                    return Err(Refusal::RepeatedPlaceholder { kind, id: old_id });
                }
                let id = world.objects.keys().filter(|key| key.0 == kind).map(|key| key.1).max().unwrap_or(0) + 1;
                (id, Object { id, version: 1, revision: world.revision, visible: true, tags: change.tags.clone(), data: real_data()? })
            } else {
                let id = real(kind, old_id)?;
                let data = if deletes { change.data.clone() } else { real_data()? };
                let current = world.now(kind, id).ok_or(Refusal::NotFound { kind, id })?;
                let if_unused = change.action == Action::Delete { if_unused: true };
                if deletes && !current.visible && !if_unused {
                    return Err(Refusal::AlreadyDeleted { kind, id });
                }
                if (current.visible || !deletes) && current.version != change.version {
                    return Err(Refusal::VersionMismatch { kind, id, sent: change.version, current: current.version });
                }
                if deletes {
                    // relations deleted from here on, less those that something else keeps
                    let mut together: BTreeSet<i64> = BTreeSet::new();
                    if kind == Kind::Relation {
                        let run = changes[index..].iter().take_while(|change| matches!(change.action, Action::Delete { .. }) && change.data.kind() == Kind::Relation);
                        together = run.filter_map(|change| real(Kind::Relation, change.id).ok()).collect();
                        while let Some(kept) = together.iter().copied().find(|&id| world.users((Kind::Relation, id), Kind::Relation).iter().any(|user| !together.contains(user))) {
                            together.remove(&kept);
                        }
                    }
                    let ways = world.users((kind, id), Kind::Way);
                    let relations: Vec<i64> = world.users((kind, id), Kind::Relation).into_iter().filter(|user| !together.contains(user)).collect();
                    let used = !ways.is_empty() || !relations.is_empty();
                    if if_unused && (used || !current.visible) {
                        outcomes.push(Outcome { kind, old_id, now: Some((id, current.version)) });
                        continue;
                    }
                    if !ways.is_empty() {
                        return Err(Refusal::UsedByWays { node: id, ways });
                    }
                    if used {
                        return Err(Refusal::UsedByRelations { kind, id, relations });
                    }
                    let data = match current.data {
                        Data::Node { lat, lon } => node(lat, lon),
                        Data::Way(_) => way(&[]),
                        Data::Relation(_) => relation(&[]),
                    };
                    (id, Object { id, version: current.version + 1, revision: world.revision, visible: false, tags: vec![], data })
                } else {
                    (id, Object { id, version: current.version + 1, revision: world.revision, visible: true, tags: change.tags.clone(), data })
                }
            };
            if !deletes {
                let is_modify = |change: &&Change| change.action == Action::Modify;
                let mut brought_back: HashSet<(Kind, i64)> = HashSet::new();
                if change.action == Action::Modify {
                    brought_back.extend(changes[index..].iter().take_while(is_modify).filter_map(|change| Some((change.data.kind(), real(change.data.kind(), change.id).ok()?))));
                }
                for used in Kind::ALL {
                    let is_missing = |key: &(Kind, i64)| key.0 == used && !world.now(key.0, key.1).is_some_and(|object| object.visible) && !brought_back.contains(key);
                    let ids: Vec<i64> = Model::uses(&object).into_iter().filter(is_missing).map(|key| key.1).collect();
                    if !ids.is_empty() {
                        return Err(if kind == Kind::Way { Refusal::MissingNodes { way: old_id, nodes: ids } } else { Refusal::MissingMembers { relation: old_id, kind: used, ids } });
                    }
                }
            }
            outcomes.push(Outcome { kind, old_id, now: (!deletes).then_some((id, object.version)) });
            if change.action == Action::Create {
                given.insert((kind, old_id), id);
            }
            world.objects.entry((kind, id)).or_default().push(object);
        }
        Ok((world, outcomes))
    }
}

/// The world file holds the model, and all that is derived from its objects.
fn check(test: &Test, model: &Model) {
    let snapshot = test.world.read().unwrap();
    assert_eq!(snapshot.revision, model.revision);
    assert_eq!(Kind::ALL.iter().map(|kind| test.rows(kind.name()).len()).sum::<usize>(), model.objects.len());
    for (&(kind, id), versions) in &model.objects {
        assert_eq!(snapshot.object(kind, id).unwrap().as_ref(), versions.last());
    }
    let (mut way_nodes, mut members) = (BTreeSet::new(), BTreeSet::new());
    let mut uses: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut counts = Counts::default();
    for object in model.visible() {
        for (kind, used) in Model::uses(object) {
            assert!(snapshot.object(kind, used).unwrap().is_some_and(|used| used.visible), "{object:?} uses {kind:?} {used}");
            match object.kind() {
                Kind::Way => way_nodes.insert(vec![used, object.id]),
                _ => members.insert(vec![kind as i64, used, object.id]),
            };
        }
        for (key, value) in &object.tags {
            for value in BTreeSet::from(["", counted_value(value)]) {
                *uses.entry((key.clone(), value.into())).or_default() += 1;
            }
        }
        *[&mut counts.nodes, &mut counts.ways, &mut counts.relations][object.kind() as usize] += 1;
    }
    assert_eq!(snapshot.counts().unwrap(), counts);
    let numbers = |table| -> BTreeSet<Vec<i64>> {
        let number = |value| if let rusqlite::types::Value::Integer(number) = value { number } else { panic!("{value:?} in {table}") };
        test.rows(table).into_iter().map(|row| row.into_iter().map(number).collect()).collect()
    };
    assert_eq!((numbers("way_node"), numbers("relation_member")), (way_nodes, members));
    assert_eq!(test.rows("tag_use").len(), uses.len());
    for ((key, value), count) in uses {
        assert_eq!(snapshot.tag_uses(&key, &value).unwrap(), count as u64, "{key}={value}");
    }
    let everywhere = Area { min_lat: -900_000_000, min_lon: -1_800_000_000, max_lat: 900_000_000, max_lon: 1_800_000_000 };
    let found: BTreeSet<i64> = snapshot.nodes_in(everywhere, usize::MAX).unwrap().iter().map(|node| node.id).collect();
    assert_eq!(found, model.visible().filter(|object| object.kind() == Kind::Node).map(|object| object.id).collect());
}

fn check_history(test: &Test, model: &Model) {
    let snapshot = test.world.read().unwrap();
    for (&(kind, id), versions) in &model.objects {
        assert_eq!(&snapshot.history(kind, id).unwrap(), versions);
        for version in versions {
            assert_eq!(snapshot.version(kind, id, version.version).unwrap().as_ref(), Some(version));
        }
        for revision in 0..=model.revision {
            let at = versions.iter().rfind(|version| version.revision <= revision);
            assert_eq!(snapshot.object_at(kind, id, revision).unwrap().as_ref(), at, "{kind:?} {id} at {revision}");
        }
    }
}

/// A cheap generator: the test must be the same each time.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }

    fn percent(&mut self, chance: usize) -> bool {
        self.below(100) < chance
    }

    fn pick<T: Clone>(&mut self, list: &[T]) -> Option<T> {
        if list.is_empty() { None } else { Some(list[self.below(list.len())].clone()) }
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for last in (1..list.len()).rev() {
            list.swap(last, self.below(last + 1));
        }
    }

    /// An object as an editor may write it: mostly a visible one, sometimes by its placeholder, sometimes wrong.
    fn reference(&mut self, kind: Kind, world: &Model, outcomes: &[Outcome]) -> i64 {
        let created: Vec<i64> = outcomes.iter().filter(|outcome| outcome.kind == kind && outcome.old_id < 0).map(|outcome| outcome.old_id).collect();
        let visible: Vec<i64> = world.visible().filter(|object| object.kind() == kind).map(|object| object.id).collect();
        let all: Vec<i64> = world.objects.keys().filter(|key| key.0 == kind).map(|key| key.1).collect();
        match self.below(100) {
            0 => return -999,
            1 => return 9_999,
            2..10 => self.pick(&all),
            10..35 => self.pick(&created),
            _ => None,
        }
        .or_else(|| self.pick(&visible))
        .unwrap_or(9_999)
    }

    fn content(&mut self, kind: Kind, world: &Model, outcomes: &[Outcome]) -> (Data, Tags) {
        let data = match kind {
            Kind::Node if self.percent(2) => node(900_000_001, 0),
            Kind::Node => node(self.below(1_800_000_001) as i32 - 900_000_000, self.below(2_000_000_000) as i32 - 1_000_000_000),
            Kind::Way => Data::Way((0..if self.percent(3) { 0 } else { 1 + self.below(4) }).map(|_| self.reference(Kind::Node, world, outcomes)).collect()),
            Kind::Relation => {
                let member = |random: &mut Random| {
                    let kind = random.pick(&[Kind::Node, Kind::Way, Kind::Relation, Kind::Relation]).unwrap();
                    Member { kind, id: random.reference(kind, world, outcomes), role: random.pick(&["", "outer", "stop"]).unwrap().into() }
                };
                Data::Relation((0..self.below(4)).map(|_| member(self)).collect())
            }
        };
        let mut tags = Tags::new();
        for key in ["highway", "name", "building"] {
            if self.percent(30) {
                tags.push((key.into(), self.pick(&["path", "yes", "Rue des Lices", "12", ""]).unwrap().into()));
            }
        }
        if self.percent(4) {
            tags.extend(tags.first().cloned());
        }
        if self.percent(1) {
            tags.push(("note".into(), "é".repeat(256)));
        }
        (data, tags)
    }

    fn change(&mut self, world: &Model, outcomes: &[Outcome]) -> Change {
        let kind = self.pick(&[Kind::Node, Kind::Node, Kind::Way, Kind::Relation]).unwrap();
        let (data, tags) = self.content(kind, world, outcomes);
        if self.percent(35) {
            let id = match self.below(100) {
                0..3 => 3,
                3..12 => -1,
                _ => -1 - outcomes.len() as i64,
            };
            return Change { action: Action::Create, id, version: 0, tags, data };
        }
        let id = self.reference(kind, world, outcomes);
        let real = if id >= 0 { id } else { outcomes.iter().find(|outcome| (outcome.kind, outcome.old_id) == (kind, id)).and_then(|outcome| outcome.now).map_or(0, |now| now.0) };
        let version = world.now(kind, real).map_or(1, |object| object.version) + self.percent(3) as u32;
        let action = self.pick(&[Action::Modify, DELETE, DELETE_IF_UNUSED]).unwrap();
        Change { action, id, version, tags, data }
    }

    /// Several relations deleted together, in any order.
    fn delete_relations(&mut self, world: &Model) -> Vec<Change> {
        let relations: Vec<&Object> = world.visible().filter(|object| object.kind() == Kind::Relation).collect();
        let Some(first) = self.pick(&relations) else { return vec![] };
        // with those it is made of and those it is in: the ones that hold each other
        let mut chosen = BTreeSet::from([first.id]);
        for other in relations {
            let related = |a: &Object, b: &Object| Model::uses(a).contains(&(Kind::Relation, b.id));
            if (related(first, other) || related(other, first)) && self.percent(80) {
                chosen.insert(other.id);
            }
        }
        let mut changes: Vec<Change> =
            chosen.into_iter().map(|id| delete(self.pick(&[DELETE, DELETE_IF_UNUSED]).unwrap(), id, world.now(Kind::Relation, id).unwrap().version, relation(&[]))).collect();
        self.shuffle(&mut changes);
        changes
    }

    /// A deleted object brought back with all it used, in any order.
    fn bring_back(&mut self, world: &Model) -> Vec<Change> {
        let deleted: Vec<(Kind, i64)> = world.objects.iter().filter(|(_, versions)| !versions.last().unwrap().visible).map(|(&key, _)| key).collect();
        let mut waiting: Vec<(Kind, i64)> = self.pick(&deleted).into_iter().collect();
        let mut done = BTreeSet::new();
        let mut changes = Vec::new();
        while let Some((kind, id)) = waiting.pop() {
            if world.now(kind, id).unwrap().visible || !done.insert((kind, id)) {
                continue;
            }
            let last = world.objects[&(kind, id)].iter().rfind(|version| version.visible).unwrap();
            waiting.extend(Model::uses(last));
            changes.push(Change { action: Action::Modify, id, version: world.now(kind, id).unwrap().version, tags: last.tags.clone(), data: last.data.clone() });
        }
        self.shuffle(&mut changes);
        changes
    }
}

#[test]
fn random_uploads_follow_the_model() {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut sent = 0;
    for seed in 1..=12 {
        let mut random = Random(seed);
        let test = new_world();
        let mut model = Model::default();
        for _ in 0..120 {
            let mut changes: Vec<Change> = Vec::new();
            let mut so_far = (model.clone(), Vec::new());
            for _ in 0..1 + random.below(12) {
                let length = changes.len();
                match random.below(100) {
                    0..8 => changes.extend(random.delete_relations(&so_far.0)),
                    8..16 => changes.extend(random.bring_back(&so_far.0)),
                    _ => changes.push(random.change(&so_far.0, &so_far.1)),
                }
                match model.after(&changes) {
                    Ok(after) => so_far = after,
                    // most wrong changes are taken back: one is enough to refuse an upload
                    Err(_) if random.percent(90) => changes.truncate(length),
                    Err(_) => {}
                }
            }
            sent += changes.len();
            let expected = model.after(&changes);
            let name = match &expected {
                Ok(_) => "accepted".into(),
                Err(refusal) => format!("{refusal:?}").split(' ').next().unwrap().to_string(),
            };
            *seen.entry(name).or_default() += 1;
            match expected {
                Ok((after, outcomes)) => {
                    let (changeset, found) = test.send(&changes).unwrap_or_else(|refusal| panic!("{refusal:?} for {changes:#?}"));
                    assert_eq!(found, outcomes, "{changes:#?}");
                    model = after;
                    let snapshot = test.world.read().unwrap();
                    let made: Vec<(Kind, i64, u32)> =
                        model.objects.iter().flat_map(|(&(kind, id), versions)| versions.iter().filter(|version| version.revision == model.revision).map(move |version| (kind, id, version.version))).collect();
                    assert_eq!(snapshot.changes_of(changeset).unwrap(), made);
                    let changeset = snapshot.changeset(changeset).unwrap().unwrap();
                    let count = |action| changes.iter().filter(|change| change.action == action).count() as u32;
                    let deleted = outcomes.iter().filter(|outcome| outcome.now.is_none()).count() as u32;
                    assert_eq!((changeset.created, changeset.modified, changeset.deleted), (count(Action::Create), count(Action::Modify), deleted));
                }
                Err(refusal) => assert_eq!(test.refused(&changes), format!("{refusal:?}"), "{changes:#?}"),
            }
            check(&test, &model);
        }
        check_history(&test, &model);
    }
    println!("{sent} changes: {seen:?}");
    assert!(sent > 5_000 && seen["accepted"] > 700, "{sent} changes: {seen:?}");
    for name in [
        "VersionMismatch",
        "NotFound",
        "AlreadyDeleted",
        "UsedByWays",
        "UsedByRelations",
        "MissingNodes",
        "MissingMembers",
        "UnknownPlaceholder",
        "NotAPlaceholder",
        "RepeatedPlaceholder",
        "WayWithoutNodes",
        "OutsideWorld",
        "RepeatedKey",
        "TextTooLong",
    ] {
        assert!(seen.contains_key(name), "{name} never happened: {seen:?}");
    }
}

// ---------------- speed ----------------

/// `cargo test --release -p store --test upload -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, to run in release mode"]
fn measure_ten_thousand_changes() {
    let test = new_world();
    let place = |i: i64| node(436_000_000 + (i / 300 * 1_000) as i32, 38_000_000 + (i % 300 * 1_000) as i32);
    // 200,000 nodes, 20,000 ways, 2,000 relations to start with
    for part in 0..20 {
        let mut changes: Vec<Change> = (0..10_000).map(|i| create(-1 - i, place(part * 10_000 + i))).collect();
        changes.extend((0..1_000).map(|i| tagged(create(-1 - i, Data::Way((0..10).map(|k| -1 - i * 10 - k).collect())), &[("highway", "residential"), ("name", "Rue des Lices")])));
        changes.extend((0..100).map(|i| tagged(create(-1 - i, relation(&[(Kind::Way, -1 - i), (Kind::Way, -2 - i)])), &[("type", "site")])));
        test.accepted(&changes);
    }
    let measure = |name: &str, changes: Vec<Change>| {
        let mut times = Vec::new();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let mut edit = test.world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, &changes).unwrap();
            // dropped: each turn finds the same world
            times.push(start.elapsed());
        }
        times.sort();
        println!("{name}: {} changes in {:.1?}, without the commit", changes.len(), times[2]);
    };
    let new_nodes = |count: i64| (0..count).map(move |i| create(-1 - i, place(300_000 + i)));
    let moved = |first: i64, count: i64| (first..first + count).map(move |i| modify(i, 1, place(400_000 + i)));
    let new_ways = |count: i64| (0..count).map(move |i| tagged(create(-1 - i, Data::Way((0..9).map(|k| -1 - i * 8 % 7_990 - k).collect())), &[("highway", "residential"), ("name", "Rue des Lices")]));
    let mixed: Vec<Change> = new_nodes(8_000).chain(new_ways(1_000)).chain(moved(50_001, 1_000)).collect();
    measure("new nodes", new_nodes(10_000).collect());
    measure("moved nodes", moved(1, 10_000).collect());
    measure("8,000 new nodes and 2,000 ways of 9 nodes", new_nodes(8_000).chain(new_ways(2_000)).collect());
    measure("ways given other tags", (1..=10_000).map(|i| tagged(modify(i, 1, way(&[i, i + 1, i + 2, i + 3, i + 4, i + 5, i + 6, i + 7, i + 8, i + 9])), &[("highway", "path")])).collect());
    measure("8,000 new nodes, 1,000 ways, 1,000 moved nodes", mixed.clone());
    let start = std::time::Instant::now();
    let mut edit = test.world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.upload(changeset, &mixed).unwrap();
    let applied = start.elapsed();
    edit.commit().unwrap();
    println!("the same, kept: {applied:.1?}, then {:.1?} to commit", start.elapsed() - applied);
}
