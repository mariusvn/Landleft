//! What editors read, to the letter: the traps of PLAN 3.2, and rosm's own client.

mod common;

use common::*;
use osm::Kind;
use server::{Limits, Options, Server, StartError};
use std::io::Read;
use store::{Data, NewUser, Role};

fn is_date(text: &str) -> bool {
    let shape: String = text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    shape == "0000-00-00T00:00:00Z"
}

/// Numbers of the objects of a JSON answer, in order, deleted ones marked with '-'.
fn ids(reply: &Reply) -> String {
    let json = reply.json();
    let elements = json["elements"].as_array().unwrap();
    elements.iter().map(|e| format!("{}{}{}", if e["visible"] == false { "-" } else { "" }, &e["type"].as_str().unwrap()[..1], e["id"])).collect::<Vec<_>>().join(" ")
}

#[test]
fn a_map_in_xml_is_what_editors_expect() {
    let test = start();
    let reply = test.get(MAP);
    assert_eq!((reply.status, reply.header("content-type")), (200, Some("application/xml; charset=utf-8")));
    assert_eq!(reply.header("content-disposition"), Some("attachment; filename=\"map.osm\""));
    let text = reply.text();
    let start = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<osm version=\"0.6\" generator=\"landleft ";
    assert!(text.starts_with(start), "{text}");
    assert!(text.contains("<bounds minlat=\"43.5900000\" minlon=\"3.8600000\" maxlat=\"43.6100000\" maxlon=\"3.8800000\"/>"), "{text}");
    let date = text.split("timestamp=\"").nth(1).unwrap().split('"').next().unwrap();
    assert!(is_date(date), "{date}");
    let text = text.replace(date, "DATE");
    assert!(text.contains("<node id=\"1\" visible=\"true\" version=\"2\" changeset=\"2\" timestamp=\"DATE\" user=\"Zoé &lt;z&gt;\" uid=\"1\" lat=\"43.6000007\" lon=\"3.8700000\"/>"), "{text}");
    assert!(text.contains("<tag k=\"name\" v=\"Café &quot;l&#39;Été&quot;&#10;&amp; co\"/>"), "a line end inside a value must survive: {text}");
    assert!(text.contains("<nd ref=\"1\"/>\n<nd ref=\"2\"/>\n<nd ref=\"1\"/>\n<tag k=\"highway\" v=\"canal_street\"/>\n</way>"), "{text}");
    assert!(text.contains("<member type=\"way\" ref=\"10\" role=\"l&#39;entrée\"/>"), "{text}");
    // nodes, then ways, then relations; nothing deleted
    assert!(text.find("<node").unwrap() < text.find("<way").unwrap() && text.find("<way").unwrap() < text.find("<relation").unwrap());
    assert!(!text.contains("id=\"4\"") && !text.contains("id=\"11\"") && !text.contains("visible=\"false\""));
}

#[test]
fn json_is_what_id_reads() {
    let test = start();
    let reply = test.get("map.json?bbox=3.86,43.59,3.88,43.61");
    assert_eq!(reply.header("content-type"), Some("application/json; charset=utf-8"));
    assert_eq!(ids(&reply), "n1 n2 w10 r20 r21");
    let json = reply.json();
    assert_eq!((json["version"].as_str(), json["bounds"]["maxlat"].as_f64()), (Some("0.6"), Some(43.61)));
    let elements = json["elements"].as_array().unwrap();
    assert_eq!((elements[0]["lat"].as_f64(), elements[0]["user"].as_str(), elements[0]["changeset"].as_i64(), elements[0]["uid"].as_i64()), (Some(43.6000007), Some("Zoé <z>"), Some(2), Some(1)));
    assert!(elements[0].get("tags").is_none() && elements[0].get("visible").is_none(), "left out when empty or true");
    assert_eq!(elements[1]["tags"]["name"], "Café \"l'Été\"\n& co");
    assert_eq!(elements[2]["nodes"], serde_json::json!([1, 2, 1]));
    assert_eq!(elements[3]["members"][0], serde_json::json!({ "type": "way", "ref": 10, "role": "l'entrée" }));
    // the extension, or the header
    let accept = |accept: &str| test.send("GET", "/api/0.6/node/1", &[("Accept", accept)], "").header("content-type").unwrap()[12..15].to_string();
    assert_eq!(accept("application/json"), "jso");
    for xml in ["application/xml, */*;q=0.8", "*/*", "text/html, image/gif, image/jpeg, *; q=.2, */*; q=.2", "application/json;q=0.5, text/xml", "image/png"] {
        assert_eq!(accept(xml), "xml", "{xml}");
    }
}

#[test]
fn limits_are_refused_in_the_words_josm_knows() {
    let test = start_with(Options { limits: Limits { nodes: 2, ..Default::default() }, ..Default::default() });
    let refused = |bbox: &str| {
        let reply = test.get(&format!("map{bbox}"));
        assert_eq!((reply.status, reply.header("content-type")), (400, Some("text/plain; charset=utf-8")));
        assert_eq!(reply.header("error"), Some(reply.text()), "the header says what the body says");
        reply.text().to_string()
    };
    assert_eq!(refused("?bbox=3,43,3.6,43.5"), "The maximum bbox size is 0.25, and your request was too large. Either request a smaller area, or use planet.osm");
    assert_eq!(refused(""), "The parameter bbox is required, and must be of the form min_lon,min_lat,max_lon,max_lat.");
    assert_eq!(refused("?bbox=1,2,3"), refused(""));
    for wrong in ["NaN,1,2,2", "2,1,1,2", "1,95,2,96"] {
        assert!(refused(&format!("?bbox={wrong}")).starts_with("The latitudes must be between -90 and 90"), "{wrong}");
    }
    // exactly the limit passes, wherever it is
    assert_eq!(test.get("map?bbox=3.1,43.3,3.6,43.8").status, 200);
    save(&test.world, 1, &[node(30, LAT, LON)]);
    assert_eq!(refused("?bbox=3.86,43.59,3.88,43.61"), "You requested too many nodes (limit is 2). Either request a smaller area, or use planet.osm");
    let empty = test.get("map?bbox=100,10,100,10");
    assert!(empty.status == 200 && !empty.text().contains("<node"));
}

#[test]
fn deleted_and_unknown_objects() {
    let test = start();
    let refused = |path: &str, status: u16, text: &str| {
        let reply = test.get(path);
        assert_eq!((reply.status, reply.text(), reply.header("error")), (status, text, Some(text)), "{path}");
    };
    refused("node/4", 410, "The node with the id 4 has already been deleted");
    refused("way/11/full", 410, "The way with the id 11 has already been deleted");
    refused("node/99", 404, "Node 99 was not found.");
    refused("relation/99/full", 404, "Relation 99 was not found.");
    refused("way/99/history", 404, "Way 99 was not found.");
    refused("node/1/9", 404, "Node 1 was not found.");
    for path in ["node/abc", "node/1/full", "way/10/ways", "thing/1", "node", "", "gpx/1"] {
        assert_eq!(test.get(path).status, 404, "{path}");
    }
    // several at once: the deleted ones come, marked, without a place
    let reply = test.get("nodes?nodes=4,1,4,2");
    let deleted = reply.text().lines().find(|line| line.contains("id=\"4\"")).unwrap();
    assert!(deleted.contains("visible=\"false\" version=\"2\"") && !deleted.contains("lat="), "{deleted}");
    assert_eq!(ids(&test.get("nodes.json?nodes=4,1,4,2")), "n1 n2 -n4");
    assert_eq!(ids(&test.get("ways.json?ways=11v1%2C10")), "w10 w11", "past versions too");
    assert_eq!(ids(&test.get("relations.json?relations=21")), "r21");
    // one number that never existed refuses the whole
    refused("nodes?nodes=1,99", 404, "One or more of the nodes were not found.");
    refused("ways?ways=10v7", 404, "One or more of the ways were not found.");
    for path in ["nodes", "nodes?nodes=", "nodes?nodes=x"] {
        refused(path, 400, "The parameter nodes is required, and must be of the form nodes=ID[vVER][,ID[vVER][,ID[vVER]...]].");
    }
}

#[test]
fn full_history_and_parents() {
    let test = start();
    let get = |path: &str| ids(&test.get(path));
    assert_eq!(get("node/1.json"), "n1");
    assert_eq!(get("way/10/full.json"), "n1 n2 w10");
    // node 4 is deleted and still a member; relation 21 comes without its own members; relation 20 is its own member
    assert_eq!(get("relation/20/full.json"), "n1 n2 w10 r20 r21");
    let relation = test.get("relation/20.json").json();
    assert_eq!(relation["elements"][0]["members"].as_array().unwrap().len(), 4, "members are listed even when they are not sent");
    assert_eq!(get("way/11/history.json"), "w11 -w11");
    assert_eq!(get("way/11/2.json"), "-w11", "a deletion is a version like the others");
    assert_eq!(get("node/1/1.json"), "n1");
    assert_eq!(get("node/2/ways.json"), "w10", "way 11 is deleted");
    assert_eq!(get("way/10/relations.json"), "r20 r21");
    assert_eq!(get("relation/21/relations.json"), "r20");
    assert_eq!((get("node/99/ways.json"), get("node/4/ways.json"), get("node/3/relations.json")), Default::default());
}

#[test]
fn changesets_are_listed_and_downloaded() {
    let test = start();
    let open = {
        let mut edit = test.world.write().unwrap();
        let alice = edit.add_user(&NewUser { name: "Alice", role: Role::Editor, password: None }).unwrap();
        let open = edit.open_changeset(alice, &vec![]).unwrap();
        edit.commit().unwrap();
        open
    };
    let list = |query: &str| {
        let reply = test.get(&format!("changesets.json?{query}"));
        assert_eq!(reply.status, 200, "{query}: {}", reply.text());
        reply.json()["changesets"].as_array().unwrap().iter().map(|changeset| changeset["id"].as_i64().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(list(""), [open, 2, 1]);
    assert_eq!((list("open=true"), list("closed=true"), list("open=true&closed=true")), (vec![open], vec![2, 1], vec![]));
    assert_eq!((list("user=1"), list("display_name=Alice"), list("limit=1"), list("changesets=1,77")), (vec![2, 1], vec![open], vec![open], vec![1]));
    assert_eq!((list("bbox=3.86,43.59,3.88,43.61"), list("bbox=10,10,11,11")), (vec![2, 1], vec![]));
    assert_eq!((list("time=2020-01-01"), list("time=2020-01-01,2020-02-01")), (vec![open, 2, 1], vec![]));
    assert_eq!(list("time=2100-01-01T00:00:00Z"), [open], "an open changeset is not closed yet");
    for (query, status, text) in [
        ("limit=101", 400, "Changeset limit must be between 1 and 100"),
        ("user=1&display_name=Alice", 400, "provide either the user ID or display name, but not both"),
        ("user=0", 400, "invalid user ID"),
        ("user=99", 404, "Object not found"),
        ("changesets=", 400, "No changesets were given to search for"),
        ("time=tomorrow", 400, "no time information in \"tomorrow\""),
    ] {
        let reply = test.get(&format!("changesets?{query}"));
        assert_eq!((reply.status, reply.text()), (status, text));
    }

    let reply = test.get("changeset/2?include_discussion=true");
    let text = reply.text();
    assert!(text.contains(" open=\"false\" user=\"Zoé &lt;z&gt;\" uid=\"1\" min_lat=\"43.6000000\" min_lon=\"3.8700000\"") || text.contains("min_lat=\"-43.6000000\""), "{text}");
    assert!(text.contains(" comments_count=\"0\" changes_count=\"3\" created_count=\"0\" modified_count=\"1\" deleted_count=\"2\">"), "{text}");
    assert!(text.contains("closed_at=") && text.contains("<tag k=\"comment\" v=\"a &lt;b&gt; &amp; &quot;c&quot;\"/>\n<discussion/>"), "{text}");
    let json = test.get("changeset/2.json").json();
    assert_eq!((json["changeset"]["tags"]["comment"].as_str(), json["changeset"]["changes_count"].as_i64()), (Some("a <b> & \"c\""), Some(3)));
    let open_text = test.get(&format!("changeset/{open}"));
    assert!(open_text.text().contains("open=\"true\"") && !open_text.text().contains("closed_at") && !open_text.text().contains("min_lat"));
    assert_eq!(test.get("changeset/99").status, 404);

    let changes = test.get("changeset/2/download");
    let changes = changes.text();
    assert!(changes.contains("<osmChange version=\"0.6\"") && changes.trim_end().ends_with("</osmChange>"));
    assert!(changes.contains("<modify>\n<node id=\"1\" visible=\"true\" version=\"2\"") && changes.contains("<delete>\n<way id=\"11\" visible=\"false\" version=\"2\""), "{changes}");
    assert_eq!(test.get("changeset/1/download").text().matches("<create>").count(), 8);
}

#[test]
fn what_editors_ask_besides_the_map() {
    let test = start_with(Options { limits: Limits { area: 1.5, nodes: 50_000 }, ..Default::default() });
    // JOSM starts without the version
    for path in ["/api/capabilities", "/api/0.6/capabilities"] {
        let reply = test.send("GET", path, &[], "");
        assert!(reply.status == 200 && reply.text().contains("<version minimum=\"0.6\" maximum=\"0.6\"/>\n<area maximum=\"1.5\"/>"), "{}", reply.text());
        assert!(reply.text().contains("<waynodes maximum=\"2000\"/>") && reply.text().contains("api=\"online\""));
    }
    let json = test.send("GET", "/api/capabilities.json", &[], "").json();
    assert_eq!((json["api"]["waynodes"]["maximum"].as_i64(), json["api"]["changesets"]["maximum_elements"].as_i64(), json["api"]["status"]["api"].as_str()), (Some(2000), Some(10_000), Some("online")));
    assert!(json["policy"]["imagery"]["blacklist"].is_array(), "iD goes through it");
    assert_eq!(test.send("GET", "/api/versions.json", &[], "").json()["api"]["versions"][0], "0.6");
    assert_eq!(test.get("notes.json?bbox=1,1,2,2").json(), serde_json::json!({ "type": "FeatureCollection", "features": [] }));
    assert!(test.get("trackpoints?bbox=1,1,2,2&page=0").text().contains("<gpx version=\"1.0\""));
    assert!(test.get("permissions").text().contains("<permissions>\n</permissions>"));
    assert_eq!(test.get("user/details").status, 401);
    assert!(test.get("user/1").text().contains("<user id=\"1\" display_name=\"Zoé &lt;z&gt;\""));
    assert_eq!(test.get("user/1.json").json()["user"]["changesets"]["count"], 2);
    let users = test.get("users.json?users=1,99").json();
    assert_eq!((users["users"].as_array().unwrap().len(), users["users"][0]["user"]["id"].as_i64()), (1, Some(1)));
    assert_eq!((test.get("user/99").status, test.get("users").status), (404, 400));
}

#[test]
fn answers_are_compressed_when_asked() {
    let test = start();
    let many: Vec<_> = (0..3_000).map(|i| node(1_000 + i, LAT + 10 * i as i32, LON)).collect();
    save(&test.world, 1, &many);
    let plain = test.get(MAP);
    let zipped = test.send("GET", &format!("/api/0.6/{MAP}"), &[("Accept-Encoding", "gzip, x-gzip, deflate")], "");
    assert_eq!((plain.header("content-encoding"), zipped.header("content-encoding")), (None, Some("gzip")));
    let mut text = String::new();
    flate2::read::GzDecoder::new(&zipped.body[..]).read_to_string(&mut text).unwrap();
    assert!(text == plain.text() && zipped.body.len() * 5 < text.len());
    let head = test.send("HEAD", &format!("/api/0.6/{MAP}"), &[], "");
    assert!(head.status == 200 && head.body.is_empty());
    assert_eq!(test.send("GET", "/api/0.6/node/1", &[("Accept-Encoding", "gzip;q=0")], "").header("content-encoding"), None);
}

#[test]
fn rosm_reads_a_world() {
    let test = start();
    let rosm = api::Server::local(&test.server.address());
    let map = api::download(&rosm, None, [3.86, 43.59, 3.88, 43.61]).unwrap();
    let key = map.strings.get("name").unwrap();
    let name = map.nodes.iter().find_map(|node| node.tags.get(key)).map(|value| map.strings.str(value).to_string());
    assert_eq!((map.nodes.len(), map.ways.len(), map.relations.len(), name.as_deref()), (2, 1, 2, Some("Café \"l'Été\"\n& co")));
    let way = api::fetch(&rosm, None, Kind::Way, 10, false).unwrap();
    assert_eq!((way.nodes.len(), way.ways.len()), (2, 1));
    let both = api::fetch_objects(&rosm, None, &[(Kind::Way, 11), (Kind::Relation, 20)], true).unwrap();
    assert_eq!((both.ways.len(), both.relations.len()), (1, 2), "a deleted object does not stop the others");
    let review = api::fetch_for_review(&rosm, None, &[(Kind::Node, 1), (Kind::Node, 4), (Kind::Way, 11), (Kind::Relation, 21)]).unwrap();
    assert!(!review.nodes.is_empty());
    let versions = api::history(&rosm, None, Kind::Way, 11).unwrap();
    assert_eq!(versions.iter().map(|v| (v.version, v.visible, v.size, v.user.as_str())).collect::<Vec<_>>(), [(1, true, 2, "Zoé <z>"), (2, false, 0, "Zoé <z>")]);
    assert_eq!((api::notes(&rosm, None, [1.0, 1.0, 2.0, 2.0]).unwrap().len(), api::trackpoints(&rosm, None, [1.0, 1.0, 1.1, 1.1], 0).unwrap().contains("trkpt")), (0, false));
}

#[test]
fn a_port_in_use_is_told_apart_and_a_stopped_server_frees_it() {
    let test = start();
    let start_on = |port| Server::start(test.world.clone(), Options { port, ..Default::default() });
    let port = test.server.port();
    assert!(matches!(start_on(port), Err(StartError::PortInUse(p)) if p == port));
    let other_program = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    assert!(matches!(start_on(other_program.local_addr().unwrap().port()), Err(StartError::PortInUse(_))));
    test.server.stop();
    let again = start_on(port).unwrap();
    assert_eq!((again.port(), again.address(), again.network_address()), (port, format!("http://127.0.0.1:{port}"), None));
}

#[test]
fn a_download_does_not_wait_for_a_writer() {
    let test = start();
    // an import holds the world file for minutes
    let _edit = test.world.write().unwrap();
    assert_eq!(test.get(MAP).status, 200);
}

/// Run by hand: `cargo test --release -p server -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn a_large_download() {
    let test = start_with(Options { limits: Limits { area: 1.0, nodes: 300_000 }, ..Default::default() });
    let many: Vec<_> = (0..270_000).map(|i| store::Object { data: Data::Node { lat: LAT + (i % 500) * 100, lon: LON + (i / 500) * 100 }, ..node(1_000 + i as i64, 0, 0) }).collect();
    save(&test.world, 1, &many);
    for encoding in ["identity", "gzip"] {
        let start = std::time::Instant::now();
        let reply = test.send("GET", "/api/0.6/map?bbox=3.8,43.5,4,43.7", &[("Accept-Encoding", encoding)], "");
        println!("{encoding}: {} bytes in {:?}", reply.body.len(), start.elapsed());
        assert_eq!(reply.status, 200);
    }
}

#[test]
fn a_used_port_gives_the_next_free_one() {
    let test = start();
    let used = Options { port: test.server.port(), ..Default::default() };
    assert!(matches!(server::Server::start(test.world.clone(), used), Err(server::StartError::PortInUse(port)) if port == used.port));
    let next = server::next_free_port(used).unwrap();
    assert!(next > used.port);
    let options = Options { port: next, ..used };
    assert_eq!(server::Server::start(test.world.clone(), options).unwrap().port(), next);
}

#[test]
fn a_world_sets_its_limits_and_its_credit() {
    let test = start();
    let mut settings = test.world.read().unwrap().settings().unwrap();
    assert_eq!(server::Limits::of(&settings), server::Limits::default());
    (settings.largest_area, settings.most_nodes) = (Some(2.0), Some(70_000));
    assert_eq!(server::Limits::of(&settings), server::Limits { area: 2.0, nodes: 70_000 });
    (settings.credit, settings.first_view) = ("© <us>".into(), Some([12.0, 43.6, 3.87]));
    let (mapped, _tiles) = start_with_map(Options::default(), |_| ());
    let mut edit = mapped.world.write().unwrap();
    edit.set_settings(&settings).unwrap();
    edit.commit().unwrap();
    let page = mapped.send("GET", "/", &[], "");
    let page = page.text();
    assert!(page.contains("data-view=\"12/43.6/3.87\"") && page.contains("© &lt;us&gt;"), "{page}");
}
