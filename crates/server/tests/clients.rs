//! What each editor counts on (PLAN 3.2), found by reading their sources: JOSM a3eeacc, iD 60b1af0, and rosm's own client,
//! which is run here. For JOSM the expected texts are described, not its code copied.

mod common;

use common::*;
use osm::{Kind, Primitive, Tags};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use store::{Area, Data, Role};

const BOX: [f64; 4] = [3.86, 43.59, 3.88, 43.61];

/// Whether a text is exactly this pattern, where '#' stands for a number, '@' for numbers separated by commas only, and a
/// final '*' for anything.
fn fits(pattern: &str, text: &str) -> bool {
    let is_digit = |c: char| c.is_ascii_digit();
    match pattern.chars().next() {
        None => text.is_empty(),
        Some('*') => true,
        Some('#') => text.starts_with(is_digit) && fits(&pattern[1..], text.trim_start_matches(is_digit)),
        Some('@') => {
            let list = &text[..text.len() - text.trim_start_matches(|c: char| is_digit(c) || c == ',').len()];
            // a comma may also follow the list
            let list = list.strip_suffix(',').unwrap_or(list);
            list.split(',').all(|number| !number.is_empty()) && fits(&pattern[1..], &text[list.len()..])
        }
        Some(c) => text.strip_prefix(c).is_some_and(|rest| fits(&pattern[c.len_utf8()..], rest)),
    }
}

/// A token as if this user had logged in with rosm.
fn token_of(test: &Test, user: i64) -> String {
    let token = format!("token of {user}");
    let mut edit = test.world.write().unwrap();
    edit.add_token(&<sha2::Sha256 as sha2::Digest>::digest(&token), user, "oauth:rosm").unwrap();
    edit.commit().unwrap();
    token
}

fn comment(text: &str) -> Vec<(String, String)> {
    vec![("comment".into(), text.into()), ("created_by".into(), "rosm".into())]
}

/// Objects of a download by kind and number: version, tags, and places or members, whatever their order in memory.
fn content(data: &osm::DataSet) -> BTreeMap<(Kind, i64), String> {
    let place = |pos: [f64; 2]| {
        let (lat, lon) = osm::mercator_to_latlon(pos);
        format!("{lat:.7} {lon:.7}")
    };
    data.live_prims()
        .map(|prim| {
            let mut tags = data.tag_pairs(prim);
            tags.sort();
            let shape = match prim {
                Primitive::Node(node) => place(data.nodes[node as usize].pos),
                Primitive::Way(way) => format!("{:?}", data.ways[way as usize].nodes.iter().map(|&node| data.nodes[node as usize].meta.id).collect::<Vec<_>>()),
                Primitive::Relation(relation) => format!("{:?}", data.relations[relation as usize].members.iter().map(|m| (m.kind, m.id, data.strings.str(m.role))).collect::<Vec<_>>()),
            };
            let meta = data.meta(prim);
            ((prim.kind(), meta.id), format!("v{} {tags:?} {shape}", meta.version))
        })
        .collect()
}

// ---------------- rosm ----------------

#[test]
fn rosm_draws_a_street_from_login_to_download() {
    let test = start();
    let rosm = api::Server::local(&test.server.address());
    let token = log_in_with_rosm(&test);
    let mut data = api::download(&rosm, Some(&token), BOX).unwrap();
    let find = |data: &osm::DataSet, kind: Kind, id: i64| data.by_id(kind, id).unwrap();

    let (moved, way, unused) = (find(&data, Kind::Node, 1), find(&data, Kind::Way, 10), find(&data, Kind::Relation, 20));
    let mut edit = data.edit();
    let tags = edit.intern_tags(&[("name".into(), "Rue de l'Été & <fils>".into()), ("highway".into(), "canal_street".into())]);
    let ends = [[3.871, 43.601], [3.872, 43.602]].map(|[lon, lat]| edit.add_node(osm::latlon_to_mercator(lat, lon), Tags::default()));
    edit.add_way(ends.to_vec(), tags);
    let Primitive::Node(moved) = moved else { unreachable!() };
    edit.move_node(moved, osm::latlon_to_mercator(43.6005, 3.8705));
    edit.set_tag(way, "surface", Some("cobblestone"));
    edit.delete(unused);
    assert!(edit.commit("a street"));
    assert_eq!(data.upload_problems(rosm.limits.way_nodes), Vec::<String>::new());
    let review = api::fetch_for_review(&rosm, Some(&token), &osm::review::objects_to_check(&data)).unwrap();
    assert!(!osm::review::review(&data, &review).iter().any(|warning| warning.contains("version") || warning.contains("missing")), "{:?}", osm::review::review(&data, &review));

    let prepared = api::Prepared::new(&data, &rosm).unwrap();
    let uploaded = api::upload(&rosm, &token, &prepared, &comment("a street")).unwrap();
    assert_eq!((prepared.count, uploaded.diff.len()), (6, 6));
    assert!(test.server.visitors().iter().any(|visitor| visitor.last_deed == server::Deed::Uploaded { objects: 6 }));
    data.apply_diff(&uploaded.diff).unwrap();
    assert!(!data.is_modified());
    // what rosm holds is what the server gives; relation 20 is gone, and rosm only downloads what it can see
    let again = api::download(&rosm, Some(&token), BOX).unwrap();
    assert_eq!(content(&data), content(&again));
    assert!(again.by_id(Kind::Relation, 20).is_none() && again.ways.len() == 2);
    let history = api::history(&rosm, Some(&token), Kind::Way, 10).unwrap();
    assert_eq!(history.iter().map(|v| (v.version, v.changeset as u64)).collect::<Vec<_>>(), [(1, 1), (2, uploaded.changeset)]);
    // rosm closed its changeset
    let changeset = test.get(&format!("changeset/{}.json", uploaded.changeset)).json()["changeset"].clone();
    assert_eq!((changeset["open"].as_bool(), changeset["changes_count"].as_i64(), changeset["tags"]["comment"].as_str()), (Some(false), Some(6), Some("a street")));
}

#[test]
fn rosm_tells_two_mappers_that_they_changed_the_same_node() {
    let test = start();
    let rosm = api::Server::local(&test.server.address());
    let [alice, bob] = ["alice", "bob"].map(|name| token_of(&test, test.add(name, Role::Editor, None)));
    let prepare = |token: &str, lon: f64| {
        let mut data = api::download(&rosm, Some(token), BOX).unwrap();
        let Some(Primitive::Node(node)) = data.by_id(Kind::Node, 1) else { panic!("node 1") };
        let mut edit = data.edit();
        edit.add_node(osm::latlon_to_mercator(43.6, lon), Tags::default());
        edit.move_node(node, osm::latlon_to_mercator(43.6, lon));
        edit.commit("move");
        api::Prepared::new(&data, &rosm).unwrap()
    };
    let (first, second) = (prepare(&alice, 3.871), prepare(&bob, 3.872));
    api::upload(&rosm, &alice, &first, &comment("alice")).unwrap();
    let nodes = test.world.read().unwrap().counts().unwrap().nodes;
    let error = api::upload(&rosm, &bob, &second, &comment("bob")).unwrap_err();
    let conflict = error.downcast_ref::<api::Conflict>().unwrap_or_else(|| panic!("{error:#}"));
    assert_eq!((conflict.kind, conflict.id, conflict.message.as_str()), (Kind::Node, 1, "Version mismatch: Provided 2, server had: 3 of Node 1"));
    assert_eq!(test.world.read().unwrap().counts().unwrap().nodes, nodes, "nothing of bob's upload stays");
    // after downloading again, it passes
    api::upload(&rosm, &bob, &prepare(&bob, 3.872), &comment("bob")).unwrap();
    assert_eq!(api::history(&rosm, Some(&bob), Kind::Node, 1).unwrap().last().unwrap().user, "bob");
    // and a viewer's upload is an error, not a doubt
    let viewer = token_of(&test, test.add("victor", Role::Viewer, None));
    let error = api::upload(&rosm, &viewer, &prepare(&viewer, 3.873), &comment("victor")).unwrap_err();
    assert!(error.downcast_ref::<api::Unknown>().is_none() && format!("{error:#}").contains("403"), "{error:#}");
}

/// Two worlds that hold the same objects, as copies do: only their identity tells them apart.
#[test]
fn rosm_never_uploads_to_another_world() {
    let (home, other) = (start(), start());
    let [here, there] = [&home, &other].map(|test| api::Server::local(&test.server.address()));
    let token = token_of(&home, home.add("alice", Role::Editor, None));
    let other_token = token_of(&other, other.add("alice", Role::Editor, None));
    let mut data = api::download(&here, Some(&token), BOX).unwrap();
    let Some(Primitive::Node(node)) = data.by_id(Kind::Node, 1) else { panic!("node 1") };
    let mut edit = data.edit();
    edit.move_node(node, osm::latlon_to_mercator(43.6, 3.871));
    edit.commit("move");

    // before the first answer of the other server, only that server can tell
    let prepared = api::Prepared::new(&data, &there).unwrap();
    let before = other.world.read().unwrap().current_revision().unwrap();
    let error = api::upload(&there, &other_token, &prepared, &comment("lost")).unwrap_err();
    assert!(error.downcast_ref::<api::Unknown>().is_none() && format!("{error:#}").contains("another world"), "{error:#}");
    assert_eq!((other.world.read().unwrap().current_revision().unwrap(), other.get("changeset/3").status), (before, 404));
    // its own world takes it, wherever it is served
    api::upload(&here, &token, &api::Prepared::new(&data, &here).unwrap(), &comment("home")).unwrap();
}

// ---------------- JOSM ----------------

/// JOSM's requests: always `text/xml`, and a changeset with attributes of its own.
struct Josm<'t> {
    test: &'t Test,
    auth: String,
}

impl Josm<'_> {
    fn send(&self, method: &str, path: &str, body: &str) -> Reply {
        let headers = [("Authorization", self.auth.as_str()), ("Content-Type", "text/xml"), ("Accept", "application/xml, */*;q=0.8"), ("User-Agent", "JOSM/1.5 (19707 en) Windows 11"), ("Accept-Encoding", "gzip, deflate")];
        self.test.send(method, &format!("/api/0.6/{path}"), &headers, body)
    }

    fn open(&self) -> String {
        let reply = self.send("PUT", "changeset/create", "<?xml version='1.0' encoding='UTF-8'?>\n<osm version='0.6' generator='JOSM'>\n  <changeset id='0' open='false'>\n    <tag k='comment' v='x' />\n  </changeset>\n</osm>\n");
        assert_eq!(reply.status, 200);
        reply.text().into()
    }

    fn upload(&self, changeset: &str, changes: &str) -> Reply {
        self.send("POST", &format!("changeset/{changeset}/upload"), &format!("<osmChange version=\"0.6\" generator=\"JOSM\">\n{}</osmChange>\n", changes.replace("CS", changeset)))
    }
}

/// JOSM reads the reason of a refusal in the `Error` header, and takes the objects out of it by exact sentences.
#[test]
fn josm_finds_the_objects_in_refusals() {
    let test = start();
    let josm = Josm { test: &test, auth: basic("Zoé <z>", "") };
    let changeset = josm.open();
    let refused = |changes: &str, status: u16, pattern: &str| {
        let reply = josm.upload(&changeset, changes);
        let header = reply.header("error").expect("the reason in the header");
        assert!(reply.status == status && fits(pattern, header), "{status} {pattern:?}: {} {header:?}", reply.status);
        assert_eq!(header, reply.text(), "it reads the body for a closed changeset");
    };
    // the whole sentence for 409 and 410
    refused("<modify><node id='1' version='1' changeset='CS' lat='1' lon='1'/></modify>", 409, "Version mismatch: Provided #, server had: # of Node #");
    refused("<delete><way id='11' version='2' changeset='CS'/></delete>", 410, "The way with the id # has already been deleted");
    // somewhere in the sentence for 412; numbers separated by commas, without spaces or brackets
    refused("<delete><node id='1' version='2' changeset='CS'/></delete>", 412, "Precondition failed: Node # is still used by ways @*");
    refused("<delete><way id='10' version='1' changeset='CS'/></delete>", 412, "Precondition failed: Way # is still used by relations @*");
    refused("<delete><relation id='21' version='1' changeset='CS'/></delete>", 412, "Precondition failed: The relation # is used in relations @*");
    refused("<create><way id='-7' changeset='CS'><nd ref='4'/><nd ref='99'/></way></create>", 412, "Precondition failed: Way -# requires the nodes with id in @, which *");
    refused("<modify><relation id='21' version='1' changeset='CS'><member type='node' ref='98'/><member type='node' ref='99'/></relation></modify>", 412, "Precondition failed: Relation # requires the nodes with id in @, which *");
    refused("<modify><relation id='21' version='1' changeset='CS'><member type='way' ref='99'/></relation></modify>", 412, "Precondition failed: Relation # requires the ways with id in @, which *");
    // the date in a form it reads
    assert_eq!(josm.send("PUT", &format!("changeset/{changeset}/close"), "\r\n").status, 200);
    refused("", 409, "The changeset # was closed at #-#-# #:#:# UTC");
}

/// JOSM takes any status but 200 for a failure, and sends again after a 5xx.
#[test]
fn josm_only_accepts_200() {
    let test = start();
    let josm = Josm { test: &test, auth: basic("Zoé <z>", "") };
    let changeset = josm.open();
    let object = |inside: &str| format!("<osm version='0.6' generator='JOSM'>{}</osm>", inside.replace("CS", &changeset));
    let mut replies = vec![
        josm.send("PUT", &format!("changeset/{changeset}"), "<osm><changeset id='3' open='true'><tag k='a' v='b' /></changeset></osm>"),
        josm.upload(&changeset, "<create>\n  <node id='-1' changeset='CS' lat='43.6' lon='3.87' />\n</create>\n"),
        josm.upload(&changeset, ""),
        josm.send("PUT", "node/create", &object("<node id='-2' changeset='CS' lat='43.6' lon='3.87' />")),
        josm.send("PUT", "node/5", &object("<node id='5' version='1' changeset='CS' lat='43.6' lon='3.88' />")),
        josm.send("DELETE", "node/5", &object("<node id='5' version='2' changeset='CS' />")),
    ];
    replies.push(josm.send("PUT", &format!("changeset/{changeset}/close"), "\r\n"));
    assert_eq!(replies.iter().map(|reply| reply.status).collect::<Vec<_>>(), [200; 7]);
    // whatever is sent, it is not worth sending again
    let changeset = josm.open();
    for body in ["", "<", "<osmChange>", "<osmChange><create><node/></create></osmChange>", "\u{0}", "<!DOCTYPE a [<!ENTITY b \"c\">]><osmChange>&b;</osmChange>", "[]"] {
        for path in [format!("changeset/{changeset}/upload"), "changeset/x/upload".into(), "changeset/99999999999999999999/upload".into()] {
            let status = josm.send("POST", &path, body).status;
            assert!(status < 500, "{path} {body:?}: {status}");
        }
    }
}

/// JOSM holds changesets, users and versions in 32 bits, and reads the result of an upload object by object.
#[test]
fn josm_reads_the_numbers() {
    let test = start();
    let josm = Josm { test: &test, auth: basic("Zoé <z>", "") };
    let changeset = josm.open();
    changeset.parse::<i32>().expect("a bare number");
    let reply = josm.upload(&changeset, "<create>\n  <node id='-1' changeset='CS' lat='43.6' lon='3.87' />\n</create>\n<modify>\n  <node id='1' version='2' changeset='CS' lat='43.6' lon='3.87' />\n</modify>\n<delete>\n  <node id='3' version='1' changeset='CS'/>\n</delete>\n");
    let lines: Vec<&str> = reply.text().lines().skip(2).collect();
    assert!(fits("<node old_id=\"-#\" new_id=\"#\" new_version=\"#\"/>", lines[0]) && fits("<node old_id=\"#\" new_id=\"#\" new_version=\"#\"/>", lines[1]) && fits("<node old_id=\"#\"/>", lines[2]), "{lines:?}");
    assert_eq!((lines.len(), lines[3]), (4, "</diffResult>"), "any other element is an error for it");
    for text in [test.get(MAP), josm.send("GET", "user/details", "")] {
        for name in ["uid=\"", "changeset=\"", "version=\"", "user id=\""] {
            let numbers = text.text().split(name).skip(1).map(|rest| rest.split('"').next().unwrap()).filter(|number| *number != "1.0" && *number != "0.6");
            numbers.for_each(|number| assert!(number.parse::<i32>().is_ok(), "{name}{number}"));
        }
    }
}

/// With a password, JOSM still downloads without it: a private world needs its personal address, for writing as well.
#[test]
fn josm_works_in_a_private_world_by_its_address() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let key = server::create_key(&test.world, alice).unwrap();
    let elsewhere = ("Host", "world.example:8080");
    let send = |method: &str, path: &str, headers: &[(&str, &str)], body: &str| test.send(method, &format!("/k/{key}/api/{path}"), &[headers, &[elsewhere]].concat(), body);
    assert_eq!(send("GET", "capabilities", &[], "").status, 200);
    assert_eq!(send("GET", &format!("0.6/{MAP}"), &[], "").status, 200);
    let auth = basic("alice", PASSWORD);
    let changeset = send("PUT", "0.6/changeset/create", &[("Authorization", &auth)], "<osm><changeset/></osm>").text().to_string();
    let body = format!("<osmChange><create><node id='-1' changeset='{changeset}' lat='43.6' lon='3.87'/></create></osmChange>");
    assert_eq!(send("POST", &format!("0.6/changeset/{changeset}/upload"), &[("Authorization", &auth)], &body).status, 200);
    assert_eq!(test.world.read().unwrap().changeset(changeset.parse().unwrap()).unwrap().unwrap().user_name, "alice");
}

// ---------------- iD ----------------

/// iD sends gzip, in an order of its own, and only looks at the status: after a 409 it downloads again and compares.
#[test]
fn id_saves_and_finds_conflicts() {
    let test = start();
    let token = format!("Bearer {}", token_of(&test, 1));
    let send = |method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]| {
        let own = [("Authorization", token.as_str()), ("Origin", "https://id.example"), ("Content-Type", "text/xml")];
        test.send(method, &format!("/api/0.6/{path}"), &[&own, headers].concat(), body)
    };
    let changeset = send("PUT", "changeset/create", &[], b"<osm><changeset version=\"0.6\" generator=\"iD\"><tag k=\"comment\" v=\"x\"/></changeset></osm>");
    assert_eq!((changeset.status, changeset.header("access-control-allow-origin")), (200, Some("*")));
    let changeset = changeset.text();
    let upload = |version: u32| {
        let text = format!(
            "<osmChange version=\"0.6\" generator=\"iD\"><create><node id=\"-1\" lon=\"3.87\" lat=\"43.6\" version=\"0\" changeset=\"{changeset}\"/></create>\
             <modify><node id=\"1\" lon=\"3.87\" lat=\"43.601\" version=\"{version}\" changeset=\"{changeset}\"/></modify>\
             <delete if-unused=\"true\"><node id=\"3\" lon=\"0\" lat=\"0\" version=\"1\" changeset=\"{changeset}\"/><node id=\"2\" lon=\"0\" lat=\"0\" version=\"1\" changeset=\"{changeset}\"/></delete></osmChange>"
        );
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(text.as_bytes()).unwrap();
        send("POST", &format!("changeset/{changeset}/upload"), &[("Content-Encoding", "gzip")], &encoder.finish().unwrap())
    };
    assert_eq!(upload(1).status, 409);
    let loaded = send("GET", "nodes.json?nodes=1,4", &[], b"").json();
    assert_eq!((loaded["elements"][0]["version"].as_i64(), loaded["elements"][1]["visible"].as_bool()), (Some(2), Some(false)), "deleted ones too");
    // the same changeset, still open, is used again
    assert_eq!(send("PUT", &format!("changeset/{changeset}"), &[], b"<osm><changeset><tag k=\"merge_conflict_resolved\" v=\"automatically\"/></changeset></osm>").status, 200);
    assert_eq!(upload(2).status, 200, "node 2 is still used: left alone, not an error");
    assert_eq!(send("PUT", &format!("changeset/{changeset}/close"), &[], b"").status, 200);
    // it reads the comment of each changeset of its user, those without any tag included
    send("PUT", "changeset/create", &[], b"<osm><changeset/></osm>");
    let list = send("GET", "changesets.json?user=1", &[], b"").json();
    assert!(list["changesets"].as_array().unwrap().iter().all(|changeset| changeset["tags"].is_object()), "{list}");
}

// ---------------- all together ----------------

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }
}

/// What an editor's accepted uploads made.
#[derive(Default)]
struct Made {
    uploads: usize,
    /// Node, version, and the longitude sent for it; none for a deletion.
    versions: Vec<(i64, u32, Option<i32>)>,
}

/// Several editors upload at the same time, to the same nodes, sometimes losing the answer and sending again. Every upload
/// that was accepted must be in the world exactly once, and nothing else.
#[test]
fn nothing_is_lost_or_doubled() {
    const EDITORS: usize = 5;
    const UPLOADS: usize = 40;
    let test = start();
    let first_revision = test.world.read().unwrap().revision;
    let tokens: Vec<String> = (0..EDITORS).map(|i| token_of(&test, test.add(&format!("editor{i}"), Role::Editor, None))).collect();
    let made: Vec<Made> = std::thread::scope(|scope| {
        let editors: Vec<_> = tokens.iter().enumerate().map(|(index, token)| {
            let test = &test;
            scope.spawn(move || edit_at_random(test, token, Random(index as u64 + 1), UPLOADS))
        }).collect();
        editors.into_iter().map(|editor| editor.join().unwrap()).collect()
    });

    let snapshot = test.world.read().unwrap();
    let accepted: usize = made.iter().map(|editor| editor.uploads).sum();
    assert!(accepted > EDITORS, "only {accepted} accepted");
    assert_eq!(snapshot.revision - first_revision, accepted as i64, "one revision for each");
    let versions: Vec<_> = made.into_iter().flat_map(|editor| editor.versions).collect();
    assert_eq!(versions.iter().map(|v| (v.0, v.1)).collect::<HashSet<_>>().len(), versions.len(), "no version was given twice");
    for &(id, version, lon) in &versions {
        let object = snapshot.version(store::Kind::Node, id, version).unwrap().unwrap();
        assert_eq!(object.visible, lon.is_some());
        if let Some(sent) = lon {
            assert!(matches!(object.data, Data::Node { lon, .. } if lon == sent), "node {id} version {version}");
        }
    }
    let kept: i64 = test.world.read().unwrap().changesets(&Default::default(), 1_000).unwrap().iter().filter(|c| c.id > 2).map(|c| (c.created + c.modified + c.deleted) as i64).sum();
    assert_eq!(kept as usize, versions.len());

    // and an editor sees the same
    let area = Area { min_lat: 435_900_000, min_lon: 38_600_000, max_lat: 436_100_000, max_lon: 38_800_000 };
    let expected: HashMap<i64, (u32, Data)> = snapshot.map(area, 100_000).unwrap().nodes.into_iter().map(|node| (node.id, (node.version, node.data))).collect();
    let map = test.get("map.json?bbox=3.86,43.59,3.88,43.61").json();
    let nodes: Vec<_> = map["elements"].as_array().unwrap().iter().filter(|element| element["type"] == "node").collect();
    assert_eq!(nodes.len(), expected.len());
    for node in nodes {
        let bound = |name: &str| (node[name].as_f64().unwrap() * 1e7).round() as i32;
        assert_eq!((node["version"].as_u64().unwrap() as u32, Data::Node { lat: bound("lat"), lon: bound("lon") }), expected[&node["id"].as_i64().unwrap()]);
    }
}

fn edit_at_random(test: &Test, token: &str, mut random: Random, uploads: usize) -> Made {
    let auth = [("Authorization", format!("Bearer {token}"))];
    let headers = [(auth[0].0, auth[0].1.as_str())];
    let degrees = |scaled: i32| format!("{:.7}", scaled as f64 / 1e7);
    let (mut made, mut changeset) = (Made::default(), String::new());
    for turn in 0..uploads {
        if turn % 7 == 0 {
            changeset = test.send("PUT", "/api/0.6/changeset/create", &headers, "<osm><changeset/></osm>").text().into();
        }
        // what everyone may be changing at this moment: nodes 5 and above, those of this test
        let known: Vec<(i64, i64)> = test.get("map.json?bbox=3.86,43.59,3.88,43.61").json()["elements"].as_array().unwrap().iter()
            .filter(|element| element["type"] == "node" && element["id"].as_i64() > Some(4))
            .map(|element| (element["id"].as_i64().unwrap(), element["version"].as_i64().unwrap()))
            .collect();
        let mut sent: Vec<Option<i32>> = Vec::new();
        let mut text = String::from("<osmChange><create>");
        for placeholder in 1..=1 + random.below(3) {
            let lon = 38_600_001 + random.below(190_000) as i32;
            text.push_str(&format!("<node id='-{}' changeset='{changeset}' lat='43.6' lon='{}'/>", turn * 10 + placeholder, degrees(lon)));
            sent.push(Some(lon));
        }
        text.push_str("</create>");
        if !known.is_empty() {
            let (id, version) = known[random.below(known.len().min(6))];
            if random.below(4) == 0 {
                text.push_str(&format!("<delete><node id='{id}' version='{version}' changeset='{changeset}'/></delete>"));
                sent.push(None);
            } else {
                let lon = 38_600_001 + random.below(190_000) as i32;
                text.push_str(&format!("<modify><node id='{id}' version='{version}' changeset='{changeset}' lat='43.6' lon='{}'/></modify>", degrees(lon)));
                sent.push(Some(lon));
            }
        }
        text.push_str("</osmChange>");
        let path = format!("/api/0.6/changeset/{changeset}/upload");
        if random.below(3) == 0 {
            // the answer is lost on the way
            let mut stream = test.start_sending("POST", &path, &headers, text.len());
            stream.write_all(text.as_bytes()).unwrap();
            drop(stream);
        }
        let reply = test.send("POST", &path, &headers, &text);
        if reply.status == 409 || reply.status == 410 {
            continue;
        }
        assert_eq!(reply.status, 200, "{}", reply.text());
        made.uploads += 1;
        let results: Vec<&str> = reply.text().lines().filter(|line| line.starts_with("<node")).collect();
        assert_eq!(results.len(), sent.len());
        for (result, lon) in results.into_iter().zip(sent) {
            let value = |name: &str| result.split(&format!(" {name}=\"")).nth(1).map(|rest| rest.split('"').next().unwrap().parse::<i64>().unwrap());
            made.versions.push(match lon {
                Some(_) => (value("new_id").unwrap(), value("new_version").unwrap() as u32, lon),
                None => {
                    let id = value("old_id").unwrap();
                    let before = known.iter().find(|node| node.0 == id).unwrap().1;
                    (id, before as u32 + 1, None)
                }
            });
        }
    }
    made
}
