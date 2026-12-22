//! Changesets and uploads: what is applied, what is refused and in which words, and what a broken connection leaves.

mod common;

use common::*;
use flate2::write::{GzEncoder, ZlibEncoder};
use flate2::Compression;
use server::MAX_CHANGES;
use std::io::Write;
use store::{Counts, Kind, Role};

/// The owner, who needs no password here.
fn owner() -> String {
    basic("Zoé <z>", "")
}

fn write(test: &Test, method: &str, path: &str, body: &str) -> Reply {
    test.send(method, &format!("/api/0.6/{path}"), &[("Authorization", &owner())], body)
}

fn open(test: &Test) -> i64 {
    let reply = write(test, "PUT", "changeset/create", "<osm version='0.6'><changeset id='0' open='true'><tag k='comment' v='x'/></changeset></osm>");
    assert_eq!((reply.status, reply.header("content-type")), (200, Some("text/plain; charset=utf-8")), "{}", reply.text());
    reply.text().parse().expect("a bare number, which JOSM reads")
}

fn upload(test: &Test, changeset: i64, changes: &str) -> Reply {
    write(test, "POST", &format!("changeset/{changeset}/upload"), &format!("<osmChange version='0.6'>{changes}</osmChange>").replace("CS", &changeset.to_string()))
}

/// Everything an upload could have changed.
fn state(test: &Test) -> (i64, Counts, String) {
    let snapshot = test.world.read().unwrap();
    (snapshot.revision, snapshot.counts().unwrap(), format!("{:?}", snapshot.changesets(&Default::default(), 100).unwrap()))
}

const NEW_NODE: &str = "<create><node id='-1' changeset='CS' lat='43.6' lon='3.87'/></create>";

#[test]
fn a_changeset_from_opening_to_closing() {
    let test = start();
    test.add("alice", Role::Editor, Some(PASSWORD));
    let id = open(&test);
    let reply = write(&test, "PUT", &format!("changeset/{id}"), "<osm><changeset><tag k='comment' v='better'/><tag k='source' v='survey'/></changeset></osm>");
    assert!(reply.status == 200 && reply.text().contains(&format!("<changeset id=\"{id}\"")) && reply.text().contains("v=\"better\"") && !reply.text().contains("v=\"x\""), "{}", reply.text());
    let refused = |reply: Reply, status: u16, start: &str| {
        assert!(reply.status == status && reply.text().starts_with(start), "{} {}", reply.status, reply.text());
        assert_eq!(reply.header("error"), Some(reply.text()), "JOSM reads the header");
    };
    // someone else's
    let alice = basic("alice", PASSWORD);
    for (method, path, body) in [("PUT", format!("changeset/{id}"), "<osm><changeset/></osm>"), ("PUT", format!("changeset/{id}/close"), ""), ("POST", format!("changeset/{id}/upload"), "<osmChange/>")] {
        refused(test.send(method, &format!("/api/0.6/{path}"), &[("Authorization", &alice)], body), 409, "The user doesn't own that changeset");
    }
    let closed = write(&test, "PUT", &format!("changeset/{id}/close"), "\r\n");
    assert_eq!((closed.status, closed.text()), (200, ""));
    let was_closed = format!("The changeset {id} was closed at 2");
    refused(write(&test, "PUT", &format!("changeset/{id}/close"), ""), 409, &was_closed);
    refused(write(&test, "PUT", &format!("changeset/{id}"), "<osm><changeset/></osm>"), 409, &was_closed);
    // told before anything about its content
    refused(upload(&test, id, "<nonsense/>"), 409, &was_closed);
    refused(upload(&test, 99, NEW_NODE), 404, "Changeset 99 was not found.");
    // the website's other way of opening one
    assert_eq!(write(&test, "POST", "changesets", "<osm><changeset/></osm>").text().parse::<i64>().unwrap(), id + 1);
    assert_eq!(write(&test, "PUT", "changeset/create", "<osm/>").status, 400);
    assert_eq!(write(&test, "PATCH", "changeset/1", "").status, 405);
}

#[test]
fn an_upload_answers_change_by_change() {
    let test = start();
    let id = open(&test);
    let reply = upload(
        &test,
        id,
        "<create><node id='-1' changeset='CS' lat='43.6000001' lon='3.87'><tag k='name' v='L&apos;Été &amp; &#10;co'/></node>
           <way id='-1' changeset='CS'><nd ref='-1'/><nd ref='2'/></way></create>
         <modify><node id='1' version='2' changeset='CS' lat='43.61' lon='3.87'/></modify>
         <delete if-unused='true'><node id='2' version='1' changeset='CS'/></delete>
         <delete><node id='3' version='1' changeset='CS'/></delete>",
    );
    assert_eq!((reply.status, reply.header("content-type")), (200, Some("application/xml; charset=utf-8")));
    let (_, result) = reply.text().split_once("generator=\"").unwrap();
    // node 2 is still used and left alone: it comes with the version it has
    let expected = "<node old_id=\"-1\" new_id=\"5\" new_version=\"1\"/>\n<way old_id=\"-1\" new_id=\"12\" new_version=\"1\"/>\n<node old_id=\"1\" new_id=\"1\" new_version=\"3\"/>\n<node old_id=\"2\" new_id=\"2\" new_version=\"1\"/>\n<node old_id=\"3\"/>\n</diffResult>\n";
    assert!(reply.text().contains("<diffResult version=\"0.6\"") && result.ends_with(expected), "{result}");
    let changeset = test.get(&format!("changeset/{id}"));
    assert!(changeset.text().contains("changes_count=\"4\" created_count=\"2\" modified_count=\"1\" deleted_count=\"1\""), "{}", changeset.text());
    assert_eq!(test.get("node/5.json").json()["elements"][0]["tags"]["name"], "L'Été & \nco");
    assert_eq!(test.get("way/12.json").json()["elements"][0]["nodes"], serde_json::json!([5, 2]));
    let visitors = test.server.visitors();
    assert_eq!(visitors[0].last_deed.to_string(), "downloaded objects");
    let uploaded = server::Deed::Uploaded { objects: 5 };
    assert!(visitors.iter().any(|visitor| visitor.last_deed == uploaded && visitor.user.is_some()) && uploaded.to_string() == "uploaded 5 objects", "{visitors:?}");
}

#[test]
fn a_refused_upload_says_why_and_leaves_no_trace() {
    let test = start();
    let id = open(&test);
    let before = state(&test);
    let nodes = |count: usize| "<nd ref='1'/>".repeat(count);
    for (changes, status, text) in [
        ("<modify><node id='1' version='1' changeset='CS' lat='1' lon='1'/></modify>", 409, "Version mismatch: Provided 1, server had: 2 of Node 1"),
        ("<delete><way id='10' version='7' changeset='CS'/></delete>", 409, "Version mismatch: Provided 7, server had: 1 of Way 10"),
        ("<create><node id='-1' changeset='77' lat='1' lon='1'/></create>", 409, "Changeset mismatch: Provided 77 but only 3 is allowed"),
        ("<delete><node id='4' version='2' changeset='CS'/></delete>", 410, "The node with the id 4 has already been deleted"),
        ("<modify><node id='99' version='1' changeset='CS' lat='1' lon='1'/></modify>", 404, "The following node ids are not known on the database: 99"),
        ("<delete><relation id='99' version='1' changeset='CS'/></delete>", 404, "The following relation ids are unknown: 99"),
        ("<delete><node id='1' version='2' changeset='CS'/></delete>", 412, "Precondition failed: Node 1 is still used by ways 10."),
        ("<delete><way id='10' version='1' changeset='CS'/></delete>", 412, "Precondition failed: Way 10 is still used by relations 20,21."),
        ("<delete><relation id='21' version='1' changeset='CS'/></delete>", 412, "Precondition failed: The relation 21 is used in relations 20."),
        ("<create><way id='-7' changeset='CS'><nd ref='4'/><nd ref='1'/><nd ref='99'/></way></create>", 412, "Precondition failed: Way -7 requires the nodes with id in 4,99, which either do not exist, or are not visible."),
        ("<create><relation id='-7' changeset='CS'><member type='way' ref='11' role=''/></relation></create>", 412, "Precondition failed: Relation -7 requires the ways with id in 11, which either do not exist, or are not visible."),
        ("<create><way id='-7' changeset='CS'/></create>", 412, "Precondition failed: Way -7 must have at least one node"),
        ("<create><way id='-7' changeset='CS'><nd ref='-8'/></way></create>", 400, "Placeholder node not found for reference -8 in way -7"),
        ("<modify><node id='-7' version='1' changeset='CS' lat='1' lon='1'/></modify>", 400, "Placeholder id not found for node reference -7"),
        ("<create><node id='7' changeset='CS' lat='1' lon='1'/></create>", 400, "Placeholder IDs must be negative for created elements."),
        ("<create><node id='-7' changeset='CS' lat='1' lon='1'/><node id='-7' changeset='CS' lat='1' lon='1'/></create>", 400, "Placeholder IDs must be unique for created elements."),
        ("<create><node id='-7' changeset='CS' lat='1' lon='1'><tag k='a' v='1'/><tag k='a' v='2'/></node></create>", 400, "Node -7 has duplicate tags with key a"),
        (&format!("<create><way id='-7' changeset='CS'>{}</way></create>", nodes(2001)), 400, "You tried to add 2001 nodes to way -7, however only 2000 are allowed"),
        ("<create><node id='-7' changeset='CS' lat='91' lon='1'/></create>", 400, "Latitude outside of valid range"),
    ] {
        // after a change that is right: it must go too
        let reply = upload(&test, id, &format!("{}{changes}", "<create><node id='-100' changeset='CS' lat='43.6' lon='3.87'/></create>"));
        assert_eq!((reply.status, reply.text(), reply.header("error")), (status, text, Some(text)));
        assert_eq!(state(&test), before, "{text}");
    }
    assert!(upload(&test, id, &format!("<create><way id='-7' changeset='CS'>{}</way></create>", nodes(2000))).status == 200, "exactly the limit");
}

#[test]
fn a_forgotten_changeset_closes_by_itself() {
    let test = start();
    let (old, recent) = (open(&test), open(&test));
    assert_eq!(upload(&test, old, NEW_NODE).status, 200);
    test.age(old, 61);
    test.age(recent, 59);
    let list = |query: &str| test.get(&format!("changesets.json?{query}")).json()["changesets"].as_array().unwrap().iter().map(|c| c["id"].as_i64().unwrap()).collect::<Vec<_>>();
    assert_eq!((list("open=true"), list("closed=true")), (vec![recent], vec![old, 2, 1]));
    let shown = test.get(&format!("changeset/{old}.json")).json()["changeset"].clone();
    let closed = shown["closed_at"].as_str().unwrap().replace('T', " ").replace('Z', " UTC");
    assert_eq!(shown["open"], false);
    let refused = upload(&test, old, "<modify/>");
    assert_eq!((refused.status, refused.text()), (409, format!("The changeset {old} was closed at {closed}").as_str()), "when its hour ended, not now");
    assert_eq!(upload(&test, recent, NEW_NODE).status, 200, "still open, and open for one more hour");
    test.age(recent, 50);
    assert_eq!(list("open=true"), [recent]);
    // the world file learns it when the next one is opened
    let is_closed = |id: i64| test.world.read().unwrap().changeset(id).unwrap().unwrap().closed.is_some();
    assert!(!is_closed(old));
    open(&test);
    assert!(is_closed(old) && !is_closed(recent));
}

#[test]
fn a_full_changeset_refuses_more() {
    let test = start();
    let id = open(&test);
    let nodes = |first: usize, count: usize| (first..first + count).map(|i| format!("<node id='-{i}' changeset='CS' lat='43.6' lon='3.87'/>")).collect::<String>();
    let create = |first: usize, count: usize| upload(&test, id, &format!("<create>{}</create>", nodes(first, count)));
    let is_full = |reply: Reply| assert!(reply.status == 409 && reply.text().starts_with(&format!("The changeset {id} was closed at ")), "{}", reply.text());
    is_full(create(1, MAX_CHANGES + 1));
    assert_eq!(create(1, MAX_CHANGES - 1).status, 200);
    is_full(create(20_001, 2));
    assert_eq!(create(20_001, 1).status, 200, "exactly the limit announced by the capabilities");
    is_full(create(30_001, 1));
    assert_eq!(write(&test, "PUT", &format!("changeset/{id}/close"), "").status, 200);
}

#[test]
fn an_upload_sent_again_is_applied_once() {
    let test = start();
    let id = open(&test);
    let first = upload(&test, id, NEW_NODE);
    let after = state(&test);
    let again = upload(&test, id, NEW_NODE);
    assert_eq!((again.status, again.text()), (200, first.text()));
    // the same text in another changeset is another upload
    let other = open(&test);
    assert_ne!(upload(&test, other, NEW_NODE).text(), first.text());
    write(&test, "PUT", &format!("changeset/{id}/close"), "");
    assert_eq!(upload(&test, id, NEW_NODE).text(), first.text(), "even once its changeset is closed");
    assert_eq!(test.world.read().unwrap().counts().unwrap().nodes, after.1.nodes + 1);
    // several at once, before the first is answered
    let id = open(&test);
    let nodes = test.world.read().unwrap().counts().unwrap().nodes;
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..6).map(|_| scope.spawn(|| upload(&test, id, NEW_NODE).text().to_string())).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert!(answers.iter().all(|answer| *answer == answers[0]) && test.world.read().unwrap().counts().unwrap().nodes == nodes + 1);
}

#[test]
fn a_broken_connection_applies_all_or_nothing() {
    let test = start();
    let id = open(&test);
    let before = state(&test);
    let text = format!("<osmChange>{NEW_NODE}{}</osmChange>", " ".repeat(200_000)).replace("CS", &id.to_string());
    let path = format!("/api/0.6/changeset/{id}/upload");
    // lost while sending
    let mut stream = test.start_sending("POST", &path, &[("Authorization", &owner())], text.len());
    stream.write_all(&text.as_bytes()[..100_000]).unwrap();
    drop(stream);
    // lost before the answer
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(state(&test), before);
    let mut stream = test.start_sending("POST", &path, &[("Authorization", &owner())], text.len());
    stream.write_all(text.as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Both).unwrap();
    drop(stream);
    // whether the server got it all or not, sending it again gives the answer, and one node
    let reply = test.send("POST", &path, &[("Authorization", &owner())], &text);
    assert!(reply.status == 200 && reply.text().contains("new_id=\"5\""), "{}", reply.text());
    assert_eq!(test.world.read().unwrap().counts().unwrap().nodes, before.1.nodes + 1);
}

#[test]
fn compressed_uploads() {
    let test = start();
    let id = open(&test);
    let send = |encoding: &str, body: &[u8]| test.send("POST", &format!("/api/0.6/changeset/{id}/upload"), &[("Authorization", &owner()), ("Content-Encoding", encoding)], body);
    let gzip = |text: &[u8]| {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(text).unwrap();
        encoder.finish().unwrap()
    };
    let text = |node: i64| format!("<osmChange><create><node id='-{node}' changeset='{id}' lat='1' lon='1'/></create></osmChange>");
    assert_eq!(send("gzip", &gzip(text(1).as_bytes())).status, 200);
    let mut deflate = ZlibEncoder::new(Vec::new(), Compression::fast());
    deflate.write_all(text(2).as_bytes()).unwrap();
    assert_eq!(send("deflate", &deflate.finish().unwrap()).status, 200);
    let before = state(&test);
    // 60 MB of spaces in 300 kB
    let bomb = gzip(&vec![b' '; 60_000_000]);
    let refused = send("gzip", &bomb);
    assert!(bomb.len() < 1_000_000 && refused.status == 413 && refused.text() == "Payload exceeds limit of 50000000 bytes", "{}", refused.text());
    let whole = gzip(text(3).as_bytes());
    assert_eq!((send("gzip", text(3).as_bytes()).status, send("gzip", &whole[..whole.len() - 9]).status, send("br", b"x").status), (400, 400, 415));
    assert_eq!(state(&test), before);
}

#[test]
fn long_bodies_are_for_editors() {
    let test = start();
    let long = vec![b' '; 3_000_000];
    let reply = test.send("POST", "/api/0.6/changeset/1/upload", &[], &long);
    assert_eq!((reply.status, reply.header("error"), reply.header("access-control-allow-origin")), (401, Some("Couldn't authenticate you"), Some("*")), "the answer arrives although the body was refused");
    assert_eq!(test.send("POST", "/api/0.6/changeset/1/upload", &[("Authorization", &owner())], &long).status, 409, "read, then refused for its changeset");
}

#[test]
fn objects_one_by_one() {
    let test = start();
    let id = open(&test);
    let xml = |inside: &str| format!("<osm version='0.6' generator='JOSM'>{}</osm>", inside.replace("CS", &id.to_string()));
    let send = |method: &str, path: &str, inside: &str| {
        let reply = write(&test, method, path, &xml(inside));
        (reply.status, reply.text().to_string())
    };
    let ok = |text: &str| (200, text.to_string());
    assert_eq!(send("PUT", "node/create", "<node id='-3' changeset='CS' lat='43.6' lon='3.87'><tag k='a' v='b'/></node>"), ok("5"));
    assert_eq!(send("POST", "nodes", "<node changeset='CS' lat='43.6' lon='3.87'/>"), ok("6"), "a number is not needed");
    assert_eq!(send("PUT", "way/create", "<way id='-3' changeset='CS'><nd ref='5'/><nd ref='6'/></way>"), ok("12"));
    assert_eq!(send("PUT", "node/5", "<node id='5' version='1' changeset='CS' lat='43.7' lon='3.87'/>"), ok("2"));
    assert_eq!(send("DELETE", "way/12", "<way id='12' version='1' changeset='CS'/>"), ok("2"), "the version of the deletion");
    assert_eq!(send("DELETE", "node/5", "<node id='5' version='2' changeset='CS'/>"), ok("3"));
    assert_eq!(send("DELETE", "node/5", "<node id='5' version='3' changeset='CS'/>"), (410, "The node with the id 5 has already been deleted".into()));
    assert_eq!(send("PUT", "node/5", "<node id='5' version='3' changeset='CS' lat='1' lon='1'/>"), ok("4"), "back again");
    assert_eq!(send("PUT", "node/6", "<node id='5' version='4' changeset='CS' lat='1' lon='1'/>"), (400, "The id in the url (6) is not the same as provided in the xml (5)".into()));
    assert_eq!(send("PUT", "node/6", "<node id='6' version='1' changeset='99' lat='1' lon='1'/>"), (409, "You need to supply a changeset to be able to make a change".into()));
    assert_eq!(send("PUT", "node/6", "<node id='6' version='9' changeset='CS' lat='1' lon='1'/>"), (409, "Version mismatch: Provided 9, server had: 1 of Node 6".into()));
    assert_eq!(test.world.read().unwrap().history(Kind::Node, 5).unwrap().len(), 4);
}

#[test]
fn rights_are_those_of_the_moment() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let auth = basic("alice", PASSWORD);
    let create = || test.send("PUT", "/api/0.6/changeset/create", &[("Authorization", &auth)], "<osm><changeset/></osm>").status;
    let change = |change: &dyn Fn(&mut store::Edit)| {
        let mut edit = test.world.write().unwrap();
        change(&mut edit);
        edit.commit().unwrap();
    };
    assert_eq!(create(), 200);
    change(&|edit| edit.set_role(alice, Role::Viewer).unwrap());
    assert_eq!(create(), 403);
    change(&|edit| edit.set_role(alice, Role::Editor).unwrap());
    assert_eq!(create(), 200);
    change(&|edit| edit.set_disabled(alice, true).unwrap());
    assert_eq!(create(), 401);
}

/// Run by hand: `cargo test --release -p server --test writing -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn a_large_upload() {
    let test = start();
    let send = |name: &str, changes: String| {
        let id = open(&test);
        let start = std::time::Instant::now();
        let reply = upload(&test, id, &changes);
        println!("{name}: {} kB sent, {} kB back, in {:?}", changes.len() / 1000, reply.body.len() / 1000, start.elapsed());
        assert_eq!(reply.status, 200, "{}", reply.text());
    };
    let node = |id: i64, version: u32, i: i64| format!("<node id='{id}' version='{version}' changeset='CS' lat='43.{:07}' lon='3.8{:06}'/>", 5_000_000 + i / 100 * 100, i % 100 * 1000);
    send("10,000 new nodes", format!("<create>{}</create>", (1..=10_000).map(|i| node(-i, 0, i)).collect::<String>()));
    send("10,000 moved nodes", format!("<modify>{}</modify>", (5..=10_004).map(|i| node(i, 1, i + 7)).collect::<String>()));
    let ways: String = (1..=2_000).map(|i| format!("<way id='-{i}' changeset='CS'>{}<tag k='highway' v='residential'/><tag k='name' v='Rue des Lices'/></way>", (0..9).map(|k| format!("<nd ref='-{}'/>", (i * 4 - 4 + k % 8) % 8_000 + 1)).collect::<String>())).collect();
    send("8,000 new nodes and 2,000 ways", format!("<create>{}{ways}</create>", (1..=8_000).map(|i| node(-i, 0, i)).collect::<String>()));
}

/// Two worlds served in turn on the same port: what was drawn in one must not go to the other.
#[test]
fn an_editor_that_expects_another_world_is_refused() {
    let test = start();
    let id = test.world.id().to_string();
    assert_eq!(id.len(), 32);
    assert_ne!(id, start().world.id());
    // also without an account, and when refused
    assert_eq!(test.get("capabilities").header("landleft-world"), Some(&*id));
    assert_eq!(test.get("node/99").header("landleft-world"), Some(&*id));
    let token = server::create_key(&test.world, 1).unwrap();
    let create = |world: &str| test.send("PUT", &format!("/k/{token}/api/0.6/changeset/create"), &[("Landleft-World", world)], "<osm><changeset/></osm>");
    let refused = create("another");
    assert_eq!((refused.status, refused.header("landleft-world")), (421, Some(&*id)));
    assert_eq!(create(&id).status, 200);
    // a token of the other world: that is what is wrong, not the token
    let login = |world: &str| test.send("PUT", "/api/0.6/changeset/create", &[("Authorization", "Bearer of-another-world"), ("Landleft-World", world)], "<osm><changeset/></osm>");
    let (elsewhere, here) = (login("another"), login(&id));
    assert_eq!((elsewhere.status, elsewhere.header("landleft-world")), (421, Some(&*id)));
    assert_eq!((here.status, here.header("landleft-world")), (401, Some(&*id)));
    // a body that is not even read
    let form = "x".repeat(70_000);
    let too_large = test.send("POST", "/oauth2/token", &[], &form);
    assert_eq!((too_large.status, too_large.header("landleft-world")), (413, Some(&*id)));
}
