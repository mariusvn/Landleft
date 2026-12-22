//! What comes out goes back in.

use osmpbf::{Element, ElementReader};
use std::path::Path;
use store::*;

fn tags(text: &str) -> Tags {
    text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect()
}

fn create(id: i64, text: &str, data: Data) -> Change {
    Change { action: Action::Create, id, version: 0, tags: tags(text), data }
}

/// Two islands with a lake in the first one, coasts in every direction; streets, one closed place, relations, and a node that
/// was deleted.
fn world(path: &Path) -> World {
    let world = World::create(path, &NewWorld { name: "Bréval", base: Base::Ocean, owner: "Zoé <z>" }).unwrap();
    let send = |changes: &[Change]| {
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, changes).unwrap();
        edit.commit().unwrap();
    };
    // squares of four nodes: 1 to 4 around 5 to 8, then 9 to 12 far away; lat, lon in hundredths of a degree
    let squares = [(0, 0, 100), (30, 30, 20), (-500, 500, 50)];
    let corners = squares.iter().flat_map(|&(lat, lon, side)| [(lat, lon), (lat, lon + side), (lat + side, lon + side), (lat + side, lon)]);
    let mut changes: Vec<Change> = corners.enumerate().map(|(i, (lat, lon))| create(-1 - i as i64, "", Data::Node { lat: lat * 100_000 + 7, lon: lon * 100_000 - 3 })).collect();
    changes.push(create(-13, "name=Café note=<&\"'> place=town", Data::Node { lat: -1, lon: 1 }));
    changes.push(create(-14, "amenity=bench", Data::Node { lat: 5, lon: 5 }));
    let way = |id: i64, text: &str, nodes: &[i64]| create(id, text, Data::Way(nodes.to_vec()));
    changes.extend([
        // to the east, the north, the west: land on the left; its second half goes the other way
        way(-1, "natural=coastline", &[-1, -2, -3]),
        way(-2, "natural=coastline", &[-1, -4, -3]),
        // a lake with water on the left
        way(-3, "natural=coastline", &[-5, -6, -7, -8, -5]),
        // land on the right
        way(-4, "natural=coastline", &[-9, -12, -11, -10, -9]),
        way(-5, "highway=canal_street", &[-1, -13, -3]),
        way(-6, "airfield=yes", &[-5, -6, -7, -5]),
        way(-7, "natural=coastline", &[-13, -14]),
    ]);
    let member = |kind, id, role: &str| Member { kind, id, role: role.into() };
    changes.push(create(-1, "type=site", Data::Relation(vec![member(Kind::Way, -5, "l'entrée"), member(Kind::Node, -13, ""), member(Kind::Node, -9, "far")])));
    send(&changes);
    send(&[
        Change { action: Action::Modify, id: 13, version: 1, tags: tags("name=Ys"), data: Data::Node { lat: -2, lon: 2 } },
        Change { action: Action::Modify, id: 7, version: 1, tags: tags("landuse=grass highway=canal_street"), data: Data::Way(vec![13, 2]) },
        Change { action: Action::Delete { if_unused: false }, id: 14, version: 1, tags: vec![], data: Data::Node { lat: 0, lon: 0 } },
    ]);
    let mut edit = world.write().unwrap();
    let like = |own: &str, geometry, model: &str| DictionaryEntry { similar_to: tags(model).pop(), ..DictionaryEntry::new(tags(own).remove(0), geometry) };
    edit.set_dictionary(1, &[like("highway=canal_street", Geometry::Line, "highway=residential"), like("airfield=yes", Geometry::Area, "highway=pedestrian")], &mut |_| true).unwrap();
    edit.commit().unwrap();
    world
}

/// All the objects, without the upload that made them.
fn objects(world: &World) -> Vec<Object> {
    let snapshot = world.read().unwrap();
    let everything = Area { min_lat: -900_000_000, min_lon: -1_800_000_000, max_lat: 900_000_000, max_lon: 1_800_000_000 };
    let MapData { nodes, ways, relations } = snapshot.map(everything, 1000).unwrap();
    [nodes, ways, relations].concat().into_iter().map(|object| Object { revision: 0, ..object }).collect()
}

#[test]
fn what_comes_out_goes_back_in() {
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str| directory.path().join(name);
    let world = world(&path("w.landleft"));
    let plain = |format| DataOptions { format, area: None, is_translated: false, is_coast_oriented: false, has_history: false };
    let again = |name: &str, options: DataOptions| {
        let count = world.export(&path(name), &options, &mut |_| true).unwrap();
        let copy = World::create(&path(&format!("{name}.landleft")), &NewWorld { name: "copy", base: Base::Ocean, owner: "o" }).unwrap();
        copy.import(&path(name), 1, &mut |_, _| true).unwrap();
        let found = objects(&copy);
        assert!(options.area.is_some() || found.len() as u64 == count);
        found
    };
    let all = objects(&world);
    assert_eq!(all.len(), 13 + 7 + 1);
    for (name, format) in [("a.osm.pbf", DataFormat::Pbf), ("a.osm", DataFormat::Xml)] {
        assert_eq!(again(name, plain(format)), all, "{name}");
    }
    let text = std::fs::read_to_string(path("a.osm")).unwrap();
    assert!(text.contains(&format!("upload=\"never\" world=\"{}\"", world.id())) && text.contains("user=\"Zoé &lt;z&gt;\""));

    // an area: the ways that touch it, whole
    let area = Area { min_lat: -10, min_lon: -10, max_lat: 10, max_lon: 10 };
    let part = again("b.osm.pbf", DataOptions { area: Some(area), ..plain(DataFormat::Pbf) });
    let ids = |kind: Kind| part.iter().filter(|object| object.kind() == kind).map(|object| object.id).collect::<Vec<_>>();
    assert_eq!((ids(Kind::Node), ids(Kind::Way), ids(Kind::Relation)), (vec![1, 2, 3, 4, 13], vec![1, 2, 5, 7], vec![1]));

    let changed = again("c.osm.pbf", DataOptions { is_translated: true, is_coast_oriented: true, ..plain(DataFormat::Pbf) });
    let way = |id: i64| changed.iter().find(|object| (object.kind(), object.id) == (Kind::Way, id)).unwrap();
    assert_eq!([1, 2, 3, 4].map(|id| way(id).data.clone()), [vec![1, 2, 3], vec![3, 4, 1], vec![5, 8, 7, 6, 5], vec![9, 10, 11, 12, 9]].map(Data::Way));
    assert_eq!([5, 6, 7].map(|id| way(id).tags.clone()), ["highway=residential", "highway=pedestrian area=yes", "landuse=grass highway=residential"].map(tags));

    // given up
    assert!(matches!(world.export(&path("d.osm"), &plain(DataFormat::Xml), &mut |_| false), Err(Error::Cancelled)));
}

#[test]
fn history_has_every_version() {
    let directory = tempfile::tempdir().unwrap();
    let world = world(&directory.path().join("w.landleft"));
    let file = directory.path().join("a.osh.pbf");
    let options = DataOptions { format: DataFormat::Pbf, area: None, is_translated: false, is_coast_oriented: false, has_history: true };
    assert_eq!(world.export(&file, &options, &mut |_| true).unwrap(), 14 + 2 + 7 + 1 + 1);
    let mut found = Vec::new();
    ElementReader::from_path(&file)
        .unwrap()
        .for_each(|element| match element {
            Element::DenseNode(node) => found.push(("node", node.id(), node.info().unwrap().version(), node.info().unwrap().visible(), node.info().unwrap().changeset())),
            Element::Way(way) => found.push(("way", way.id(), way.info().version().unwrap(), way.info().visible(), way.info().changeset().unwrap())),
            Element::Relation(relation) => found.push(("relation", relation.id(), relation.info().version().unwrap(), relation.info().visible(), relation.info().changeset().unwrap())),
            Element::Node(_) => panic!("nodes are dense"),
        })
        .unwrap();
    assert_eq!(found[12..16], [("node", 13, 1, true, 1), ("node", 13, 2, true, 2), ("node", 14, 1, true, 1), ("node", 14, 2, false, 2)]);
    assert_eq!(found[22..], [("way", 7, 1, true, 1), ("way", 7, 2, true, 2), ("relation", 1, 1, true, 1)]);
}
