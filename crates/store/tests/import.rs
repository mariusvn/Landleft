//! An import leaves the world as uploads of the same objects would have, or as it was.

use std::io::Write;
use std::path::PathBuf;
use store::*;

struct Test {
    world: World,
    // deleted last: Windows keeps the files that are open
    directory: tempfile::TempDir,
}

fn new_world() -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval", base: Base::Ocean, owner: "mvan" }).unwrap();
    Test { directory, world }
}

impl Test {
    fn file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.directory.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn import(&self, name: &str, content: &[u8]) -> Result<ImportReport> {
        self.world.import(&self.file(name, content), 1, &mut |_, _| true)
    }

    /// Every row of every table, except times and `change`, which an import leaves empty.
    fn dump(&self) -> Vec<String> {
        let db = rusqlite::Connection::open(self.world.path()).unwrap();
        let mut dump: Vec<String> = Vec::new();
        let mut add = |sql: &str| {
            let mut statement = db.prepare(sql).unwrap();
            let columns = statement.column_count();
            let rows = statement.query_map([], |row| (0..columns).map(|i| row.get::<_, rusqlite::types::Value>(i)).collect::<rusqlite::Result<Vec<_>>>()).unwrap();
            dump.extend(rows.map(|row| format!("{sql}: {:?}", row.unwrap())));
        };
        add("SELECT type, name, sql FROM sqlite_master");
        for table in ["setting WHERE name<>'id'", "node", "way", "relation", "way_node", "relation_member", "old_version", "tag_use", "token", "coast_way", "coast_ring", "kept_way"] {
            add(&format!("SELECT * FROM {table}"));
        }
        // in any order; `redrawn` is a single frame for an import
        add("SELECT kind, object, revision, zoom, data, min_x, max_x, min_y, max_y, min_zoom, max_zoom FROM shape JOIN shape_box USING(id)");
        add("SELECT object FROM shape INDEXED BY shape_object WHERE kind>=0");
        // through the index, which must hold the same nodes
        add("SELECT id FROM node INDEXED BY node_square WHERE visible AND square>=0");
        add("SELECT id, changeset FROM revision");
        add("SELECT id, user, closed IS NULL, tags, created, modified, deleted, min_lat, min_lon, max_lat, max_lon FROM changeset");
        add("SELECT id, name, role, password, disabled, last_visit FROM user");
        add("PRAGMA integrity_check");
        dump.sort();
        dump
    }
}

/// The state that `Edit::save` gives to a world with these objects.
fn saved(file_name: &str, objects: &[Object]) -> Vec<String> {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    let changeset = edit.open_changeset(1, &tags(&[("comment", &format!("Import of {file_name}"))])).unwrap();
    edit.begin_upload(changeset).unwrap();
    for object in objects {
        edit.save(object).unwrap();
    }
    edit.close_changeset(changeset, now()).unwrap();
    edit.commit().unwrap();
    test.dump()
}

fn tags(pairs: &[(&str, &str)]) -> Tags {
    pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
}

fn object(id: i64, version: u32, pairs: &[(&str, &str)], data: Data) -> Object {
    Object { id, version, revision: 0, visible: true, tags: tags(pairs), data }
}

fn members(list: &[(Kind, i64, &str)]) -> Data {
    Data::Relation(list.iter().map(|&(kind, id, role)| Member { kind, id, role: role.into() }).collect())
}

/// Out of order, cut like an extract, with a cycle of relations and what editors leave in their files.
const EXTRACT: &str = r#"<?xml version='1.0' encoding='UTF-8'?>
<osm version='0.6' generator='test'>
  <bounds minlat='0' minlon='0' maxlat='1' maxlon='1'/>
  <relation id='30' version='2'>
    <member type='relation' ref='31' role=''/>
    <member type='way' ref='21' role='outer'/>
    <member type='way' ref='20' role='outer'/>
    <member type='way' ref='20' role='inner'/>
    <member type='node' ref='99' role='label'/>
    <member type='relation' ref='77' role=''/>
    <tag k='type' v='multipolygon'/>
  </relation>
  <relation id='31' version='1'><member type='relation' ref='30' role=''/><member type='relation' ref='31' role='self'/><member type='node' ref='2' role='stop'/></relation>
  <relation id='32' version='1'><member type='way' ref='22' role=''/><tag k='type' v='route'/></relation>
  <way id='20' version='7'><nd ref='1'/><nd ref='98'/><nd ref='2'/><nd ref='1'/><nd ref='98'/><tag k='highway' v='residential'/><tag k='name' v=' Rue &quot;des Prés&quot; &amp; é&#10;b '/></way>
  <way id='21'><nd ref='97'/><nd ref='98'/><tag k='highway' v='residential'/><tag k='oneway' v='yes'/></way>
  <way id='22' version='3'><nd ref='4'/></way>
  <way id='23' version='3'><tag k='highway' v='path'/></way>
  <node id='3' version='4' lat='-89.9999999' lon='180'/>
  <node id='2' version='1' lat='43.6110001' lon='3.8770009'><tag k='highway' v='crossing'/></node>
  <node id='1' lat='43.5' lon='-3.1'/>
  <node id='4' version='2' visible='false'/>
  <node id='5' version='2' action='delete' lat='80' lon='80'/>
</osm>
"#;

fn extract() -> Vec<Object> {
    vec![
        object(1, 1, &[], Data::Node { lat: 435_000_000, lon: -31_000_000 }),
        object(2, 1, &[("highway", "crossing")], Data::Node { lat: 436_110_001, lon: 38_770_009 }),
        object(3, 4, &[], Data::Node { lat: -899_999_999, lon: 1_800_000_000 }),
        object(20, 7, &[("highway", "residential"), ("name", " Rue \"des Prés\" & é\nb ")], Data::Way(vec![1, 2, 1])),
        object(30, 2, &[("type", "multipolygon")], members(&[(Kind::Relation, 31, ""), (Kind::Way, 20, "outer"), (Kind::Way, 20, "inner")])),
        object(31, 1, &[], members(&[(Kind::Relation, 30, ""), (Kind::Relation, 31, "self"), (Kind::Node, 2, "stop")])),
        object(32, 1, &[("type", "route")], members(&[])),
    ]
}

#[test]
fn the_same_state_as_uploads() {
    let test = new_world();
    let report = test.import("a.osm", EXTRACT.as_bytes()).unwrap();
    // nodes: 98 twice, 97, 98, 4 in ways, 99 in a relation; ways 21, 22; relation 77
    assert_eq!(report, ImportReport { imported: Counts { nodes: 3, ways: 1, relations: 3 }, changeset: 1, missing: 9, base: Base::Land });
    assert_eq!(test.dump(), saved("a.osm", &extract()));
    assert!(test.dump().iter().any(|row| row.contains("FROM shape JOIN")));
    let snapshot = test.world.read().unwrap();
    assert_eq!(snapshot.changes_of(1).unwrap(), []);
    assert_eq!(snapshot.changeset(1).unwrap().unwrap().tags, tags(&[("comment", "Import of a.osm")]));
    drop(snapshot);
    assert_eq!(std::fs::metadata(test.directory.path().join("test.landleft-wal")).unwrap().len(), 0, "the journal is emptied");
    // and the world goes on
    let mut edit = test.world.write().unwrap();
    assert_eq!(edit.new_id(Kind::Way).unwrap(), 21);
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    edit.save(&object(2, 2, &[], Data::Node { lat: 0, lon: 0 })).unwrap();
    edit.commit().unwrap();
}

#[test]
fn every_format_gives_the_same_world() {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    gz.write_all(EXTRACT.as_bytes()).unwrap();
    let mut bz2 = bzip2::write::BzEncoder::new(Vec::new(), Default::default());
    bz2.write_all(EXTRACT.as_bytes()).unwrap();
    for (name, content) in [("a.osm.gz", gz.finish().unwrap()), ("a.osm.bz2", bz2.finish().unwrap())] {
        let test = new_world();
        test.import(name, &content).unwrap();
        assert_eq!(test.dump(), saved(name, &extract()));
        // cut anywhere, it is refused
        for length in [content.len() / 3, content.len() * 2 / 3] {
            let cut = new_world();
            assert!(matches!(cut.import(name, &content[..length]), Err(Error::Unreadable(_))), "{name} cut at {length}");
        }
    }
    // PBF: the same objects before they are cut
    let mut objects = extract();
    objects[3].data = Data::Way(vec![1, 98, 2, 1, 98]);
    objects.push(Object { visible: false, ..object(40, 9, &[], Data::Node { lat: 0, lon: 0 }) });
    let test = new_world();
    let report = test.import("a.osm.pbf", &pbf(&objects, "DenseNodes")).unwrap();
    assert_eq!((report.imported, report.missing), (Counts { nodes: 3, ways: 1, relations: 3 }, 2));
    assert_eq!(test.dump(), saved("a.osm.pbf", &extract()));
}

/// Enough objects for several batches, the new ones numbered as editors do and only found in the second.
#[test]
fn new_objects_get_ids() {
    let count = 12_000;
    let mut xml = String::from("<osm version='0.6'>");
    let mut objects = Vec::new();
    // ids after 500_000, the largest that is mentioned although it does not exist
    let id_of = |i: i64| if i < 10_500 { i + 1 } else { 500_000 + i };
    for i in 0..count {
        let id = if i < 10_500 { i + 1 } else { -i };
        let (lat, lon) = (i * 7919 % 1_000_003, i * 104_729 % 1_000_003);
        xml += &format!("<node id='{id}' lat='{}' lon='{}'/>", lat as f64 / 1e7, lon as f64 / 1e7);
        objects.push(object(id_of(i), 1, &[], Data::Node { lat: lat as i32, lon: lon as i32 }));
    }
    xml += "<way id='-3'><nd ref='-11999'/><nd ref='7'/><nd ref='-11999'/><nd ref='500000'/><tag k='waterway' v='canal'/></way>";
    objects.push(object(3, 1, &[("waterway", "canal")], Data::Way(vec![511_999, 7, 511_999])));
    xml += "<relation id='-1' version='0'><member type='way' ref='-3' role='a'/><member type='way' ref='-4' role='b'/><member type='relation' ref='-1' role=''/></relation></osm>";
    objects.push(object(1, 1, &[], members(&[(Kind::Way, 3, "a"), (Kind::Relation, 1, "")])));
    let test = new_world();
    let report = test.import("new.osm", xml.as_bytes()).unwrap();
    assert_eq!((report.imported, report.missing), (Counts { nodes: count as u64, ways: 1, relations: 1 }, 2));
    assert_eq!(test.dump(), saved("new.osm", &objects));
}

#[test]
fn only_an_empty_world() {
    let test = new_world();
    let mut edit = test.world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    edit.save(&Object { visible: false, ..object(9, 2, &[], Data::Node { lat: 0, lon: 0 }) }).unwrap();
    edit.commit().unwrap();
    let before = test.dump();
    assert!(matches!(test.import("a.osm", EXTRACT.as_bytes()), Err(Error::NotEmpty)));
    assert_eq!(test.dump(), before);
}

#[test]
fn what_cannot_be_imported_leaves_no_trace() {
    let test = new_world();
    let before = test.dump();
    let osm = |inside: &str| format!("<osm>{inside}</osm>").into_bytes();
    let (one, deleted) = ("<node id='1' version='1' lat='1' lon='1'/>", "<node id='1' version='2' visible='false'/>");
    for file in [osm(&[one, one].concat()), osm(&[one, deleted].concat()), osm(&[deleted, one].concat())] {
        assert!(matches!(test.import("a.osm", &file), Err(Error::ManyVersions(Kind::Node, 1))));
    }
    let node = extract().remove(0);
    let whole = pbf(&extract(), "DenseNodes");
    // the kinds of the members of relation 30, one of them unknown
    let mut unknown_kind = whole.clone();
    let kinds = whole.windows(5).position(|bytes| bytes == [82, 3, 2, 1, 1]).unwrap();
    unknown_kind[kinds + 3] = 9;
    let unreadable = [
        Vec::new(),
        b"hello, world".to_vec(),
        b"<html><body/></html>".to_vec(),
        b"<osmChange version='0.6'><create/></osmChange>".to_vec(),
        EXTRACT.as_bytes()[..EXTRACT.len() - 8].to_vec(),
        EXTRACT.as_bytes()[..700].to_vec(),
        osm("<node id='1' lat='91' lon='1'/>"),
        osm("<node id='1' lat='NaN' lon='1'/>"),
        osm("<node id='1' lon='1'/>"),
        osm("<node lat='1' lon='1'/>"),
        osm("<node id='0' lat='1' lon='1'/>"),
        osm("<node id='one' lat='1' lon='1'/>"),
        osm("<way id='1'><nd/></way>"),
        osm("<way id='1'><nd ref='1'/></node>"),
        osm("<way id='-9223372036854775808'><nd ref='1'/></way>"),
        osm("<relation id='1'><member type='area' ref='1' role=''/></relation>"),
        pbf(std::slice::from_ref(&node), "Holograms"),
        whole[..whole.len() - 1].to_vec(),
        whole[..whole.len() / 2].to_vec(),
        whole[..10].to_vec(),
        unknown_kind,
    ];
    for (i, file) in unreadable.iter().enumerate() {
        let result = test.import("a.osm", file);
        assert!(matches!(result, Err(Error::Unreadable(_))), "file {i}: {result:?}");
    }
    assert!(matches!(test.world.import(&test.directory.path().join("absent"), 1, &mut |_, _| true), Err(Error::Io(_))));
    assert_eq!(test.dump(), before);
    test.import("a.osm", EXTRACT.as_bytes()).unwrap();
}

#[test]
fn readers_and_writers_do_not_wait_after_an_import() {
    let xml = b"<osm version='0.6'><node id='5' version='2' lat='1' lon='2'/></osm>";
    let journal = |test: &Test| rusqlite::Connection::open(test.world.path()).unwrap().pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0)).unwrap();
    for snapshot_open in [false, true] {
        let test = new_world();
        // an idle reader must not count as someone reading
        drop(test.world.read().unwrap());
        let before = snapshot_open.then(|| test.world.read().unwrap());
        test.import("one.osm", xml).unwrap();
        assert_eq!(before.map_or(0, |before| before.counts().unwrap().nodes), 0);
        assert_eq!(journal(&test), "wal");
        let during = test.world.read().unwrap();
        let mut edit = test.world.write().unwrap();
        edit.rename_world("later").unwrap();
        edit.commit().unwrap();
        assert_eq!((during.settings().unwrap().name.as_str(), during.counts().unwrap().nodes), ("Bréval", 1));
    }
    // an import cut short by a power failure leaves the other journal: opening puts it right
    let test = new_world();
    let path = test.world.path().to_path_buf();
    let Test { directory: _directory, world } = test;
    drop(world);
    rusqlite::Connection::open(&path).unwrap().pragma_update_and_check(None, "journal_mode", "delete", |_| Ok(())).unwrap();
    let test = Test { directory: tempfile::tempdir().unwrap(), world: World::open(&path).unwrap() };
    assert_eq!(journal(&test), "wal");
}

#[test]
fn cancelling_leaves_no_trace() {
    let test = new_world();
    let before = test.dump();
    // enough references for `progress` to be told of them
    let mut xml = String::from("<osm><node id='1' lat='1' lon='1'/>");
    xml += &(1..=1_100).map(|id| format!("<way id='{id}'>{}</way>", "<nd ref='1'/><nd ref='2'/>".repeat(100))).collect::<String>();
    xml += &(1..=100_000).map(|id| format!("<way id='{}'><nd ref='1'/></way>", id + 2_000)).collect::<String>();
    xml += "</osm>";
    let file = test.file("a.osm", xml.as_bytes());
    // opening writes the tables that came since in the journal
    rusqlite::Connection::open(test.world.path()).unwrap().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    let bytes = std::fs::read(test.world.path()).unwrap();
    // at the start of each step, then while shapes are prepared, then while they are written
    for (stop, from) in [(Step::Reading, 0.0), (Step::Writing, 0.0), (Step::Preparing, 0.0), (Step::Preparing, 0.1), (Step::Preparing, 0.6), (Step::Finishing, 0.0)] {
        let result = test.world.import(&file, 1, &mut |step, done| {
            assert!((0.0..=1.0).contains(&done));
            step != stop || done < from
        });
        assert!(matches!(result, Err(Error::Cancelled)), "{stop:?} {from}");
        assert_eq!(test.dump(), before);
        // the first 100 bytes count the times the journal was changed
        assert!(std::fs::read(test.world.path()).unwrap()[100..] == bytes[100..], "not even in the file");
        let left = std::fs::read_dir(test.directory.path()).unwrap().count();
        assert!(left <= 4, "the world, its two journals and the file to import, no temporary file: {left}");
    }
    test.world.import(&file, 1, &mut |_, _| true).unwrap();
}

// ---------------- a PBF writer, as small as can be ----------------

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn number(out: &mut Vec<u8>, field: u64, value: u64) {
    varint(out, field << 3);
    varint(out, value);
}

fn bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    varint(out, field << 3 | 2);
    varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn packed(out: &mut Vec<u8>, field: u64, values: impl IntoIterator<Item = u64>) {
    let mut content = Vec::new();
    values.into_iter().for_each(|value| varint(&mut content, value));
    bytes(out, field, &content);
}

/// Each number as its difference with the one before, small whatever its sign.
fn deltas(values: impl IntoIterator<Item = i64>) -> Vec<u64> {
    let mut last = 0;
    let delta = |value: i64| {
        let delta = value - std::mem::replace(&mut last, value);
        ((delta << 1) ^ (delta >> 63)) as u64
    };
    values.into_iter().map(delta).collect()
}

fn pbf(objects: &[Object], feature: &str) -> Vec<u8> {
    let mut texts: Vec<String> = vec![String::new()];
    let mut text = |text: &str| {
        texts.iter().position(|known| known == text).unwrap_or_else(|| {
            texts.push(text.into());
            texts.len() - 1
        }) as u64
    };
    let nodes: Vec<(&Object, i64, i64)> = objects.iter().filter_map(|object| if let Data::Node { lat, lon } = object.data { Some((object, lat as i64, lon as i64)) } else { None }).collect();
    let mut dense = Vec::new();
    packed(&mut dense, 1, deltas(nodes.iter().map(|node| node.0.id)));
    let mut info = Vec::new();
    packed(&mut info, 1, nodes.iter().map(|node| node.0.version as u64));
    for field in 2..=5 {
        packed(&mut info, field, nodes.iter().map(|_| 0));
    }
    packed(&mut info, 6, nodes.iter().map(|node| node.0.visible as u64));
    bytes(&mut dense, 5, &info);
    packed(&mut dense, 8, deltas(nodes.iter().map(|node| node.1)));
    packed(&mut dense, 9, deltas(nodes.iter().map(|node| node.2)));
    packed(&mut dense, 10, nodes.iter().flat_map(|node| node.0.tags.iter().flat_map(|(key, value)| [text(key), text(value)]).chain([0]).collect::<Vec<_>>()));
    let mut groups = vec![Vec::new()];
    bytes(&mut groups[0], 2, &dense);
    for object in objects {
        let mut out = Vec::new();
        number(&mut out, 1, object.id as u64);
        packed(&mut out, 2, object.tags.iter().map(|tag| text(&tag.0)));
        packed(&mut out, 3, object.tags.iter().map(|tag| text(&tag.1)));
        let mut info = Vec::new();
        number(&mut info, 1, object.version as u64);
        bytes(&mut out, 4, &info);
        let field = match &object.data {
            Data::Node { .. } => continue,
            Data::Way(nodes) => {
                packed(&mut out, 8, deltas(nodes.iter().copied()));
                3
            }
            Data::Relation(members) => {
                packed(&mut out, 8, members.iter().map(|member| text(&member.role)));
                packed(&mut out, 9, deltas(members.iter().map(|member| member.id)));
                packed(&mut out, 10, members.iter().map(|member| member.kind as u64));
                4
            }
        };
        let mut group = Vec::new();
        bytes(&mut group, field, &out);
        groups.push(group);
    }
    let mut table = Vec::new();
    texts.iter().for_each(|text| bytes(&mut table, 1, text.as_bytes()));
    let mut block = Vec::new();
    bytes(&mut block, 1, &table);
    groups.iter().for_each(|group| bytes(&mut block, 2, group));

    let mut header = Vec::new();
    bytes(&mut header, 4, b"OsmSchema-V0.6");
    bytes(&mut header, 4, feature.as_bytes());
    let mut file = Vec::new();
    for (kind, content) in [("OSMHeader", header), ("OSMData", block)] {
        let mut blob = Vec::new();
        bytes(&mut blob, 1, &content);
        let mut blob_header = Vec::new();
        bytes(&mut blob_header, 1, kind.as_bytes());
        number(&mut blob_header, 3, blob.len() as u64);
        file.extend((blob_header.len() as u32).to_be_bytes());
        file.extend(blob_header);
        file.extend(blob);
    }
    file
}
