//! The map as browsers and map programs get it.

mod common;

use base64::prelude::*;
use common::*;
use sha2::{Digest, Sha256};
use server::{Options, Reach, Server};
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use store::*;

/// Over the small world, at zoom 14.
const TILE: &str = "/tiles/atlas/14/8368/5982.png";
const LONG: Duration = Duration::from_secs(60);

fn open_changeset(test: &Test, login: &str) -> i64 {
    let body = "<osm><changeset><tag k=\"comment\" v=\"x\"/></changeset></osm>";
    test.send("PUT", "/api/0.6/changeset/create", &[("Authorization", login)], body).text().parse().unwrap()
}

fn upload(test: &Test, login: &str, changeset: i64, change: &str) {
    let reply = test.send("POST", &format!("/api/0.6/changeset/{changeset}/upload"), &[("Authorization", login)], format!("<osmChange version=\"0.6\">{change}</osmChange>"));
    assert_eq!(reply.status, 200, "{}", reply.text());
}

#[test]
fn tiles_and_their_addresses() {
    let (test, _tiles) = start_with_map(Options::default(), |_| ());
    let get = |path: &str, headers: &[(&str, &str)]| test.send("GET", path, headers, "");
    let tile = get(TILE, &[]);
    assert_eq!((tile.status, tile.header("content-type"), tile.header("cache-control")), (200, Some("image/png"), Some("private, no-cache")));
    assert!(tile.body.starts_with(b"\x89PNG") && tile.header("access-control-allow-origin") == Some("*") && tile.header("landleft-world") == Some(test.world.id()));
    // the usual style, and a finer picture
    assert_eq!(get("/14/8368/5982.png", &[]).body, tile.body);
    assert_ne!(get("/tiles/night/14/8368/5982.png", &[]).body, tile.body);
    let side = |png: &[u8]| u32::from_be_bytes(png[16..20].try_into().unwrap());
    assert_eq!((side(&tile.body), side(&get("/tiles/atlas/14/8368/5982@2x.png", &[]).body)), (256, 512));
    // asked again: nothing is sent, unless it changed
    let tag = tile.header("etag").unwrap();
    let again = get(TILE, &[("If-None-Match", tag)]);
    assert!(again.status == 304 && again.body.is_empty() && again.header("etag") == Some(tag));
    for absent in ["/tiles/none/14/8368/5982.png", "/tiles/atlas/14/99999/5982.png", "/tiles/atlas/21/0/0.png", "/tiles/atlas/14/8368/5982.jpg", "/tiles/atlas", "/x"] {
        assert_eq!(get(absent, &[]).status, 404, "{absent}");
    }
    assert_eq!((test.send("POST", TILE, &[], "").status, test.send("OPTIONS", TILE, &[], "").status), (405, 200));
    assert_eq!(get(TILE, &[("Landleft-World", "another")]).status, 421);

    // without pictures, there is no map
    let bare = start();
    for path in [TILE, "/", "/live"] {
        assert_eq!(bare.send("GET", path, &[], "").status, 404, "{path}");
    }
}

#[test]
fn who_may_look() {
    let (test, _tiles) = start_with_map(Options { reach: Reach::Network, ..Default::default() }, |_| ());
    let paths = [TILE, "/", "/live"];
    let status = |path: &str, headers: &[(&str, &str)]| {
        let mut line = String::new();
        // `/live` has no end
        BufReader::new(test.start_sending("GET", path, headers, 0)).read_line(&mut line).unwrap();
        line.split(' ').nth(1).unwrap().parse::<u16>().unwrap()
    };
    let viewer = test.add("vera", Role::Viewer, Some(PASSWORD));
    let key = server::create_key(&test.world, viewer).unwrap();
    for path in paths {
        assert_eq!(status(path, &[]), 401, "{path}");
        assert_eq!(status(path, &[("Authorization", &test.login("vera"))]), 200, "{path}");
        assert_eq!(status(path, &[BASIC]), 401, "{path}");
        assert_eq!(status(&format!("/k/{key}{path}"), &[]), 200, "{path}");
        assert_eq!(status(&format!("/k/x{path}"), &[]), 403, "{path}");
    }
    let details = test.send("GET", &format!("/k/{key}/api/0.6/user/details"), &[BASIC], "");
    assert!(details.status == 200 && details.text().contains("vera"));
    let db = test.world.read().unwrap();
    assert!(server::is_key_of(&db, &key, viewer).unwrap() && !server::is_key_of(&db, &key, 1).unwrap() && !server::is_key_of(&db, "x", viewer).unwrap());
    drop(db);
    assert!(test.send("GET", "/", &[], "").text().contains("This map is private"), "for a human");
    let place = test.send("GET", &format!("/k/{key}"), &[], "");
    assert_eq!((place.status, place.header("location")), (308, Some(format!("{key}/").as_str())));

    let (open, _tiles) = start_with_map(Options { reach: Reach::Network, open_reading: true, ..Default::default() }, |_| ());
    assert_eq!((open.send("GET", TILE, &[], "").status, open.send("GET", "/", &[], "").status), (200, 200));
    // on this computer, a page of another site does not get in
    let (local, _tiles) = start_with_map(Options::default(), |_| ());
    assert_eq!(local.send("GET", TILE, &[("Origin", "https://example.org")], "").status, 401);
}

#[test]
fn a_draft_is_not_for_the_public() {
    // whoever comes may read this world, but not what is being made of its styles
    let options = Options { reach: Reach::Network, open_reading: true, ..Default::default() };
    let mut test = start_with(options);
    let mut edit = test.world.write().unwrap();
    edit.set_style_draft("atlas", Some(&map::Style::night().to_string())).unwrap();
    edit.publish_style("île-d-ys", Some(&map::Style::chart().to_string()), false).unwrap();
    edit.commit().unwrap();
    let tiles = std::sync::Arc::new(map::Tiles::new(test.world.clone(), None, map::Fonts::new(), map::Icons::default()).unwrap());
    let extras = server::Extras { tiles: Some(tiles.clone()), is_kept_local: true, ..Default::default() };
    test.server = Server::start_with(test.world.clone(), Options { port: 0, ..options }, extras).unwrap();
    let draft = "/tiles/atlas/draft/14/8368/5982.png";
    assert_eq!((test.send("GET", TILE, &[], "").status, test.send("GET", draft, &[], "").status), (200, 401));

    let vera = test.add("vera", Role::Viewer, Some(PASSWORD));
    let key = server::create_key(&test.world, vera).unwrap();
    let login = test.login("vera");
    let get = |path: &str| {
        let tile = test.send("GET", path, &[("Authorization", &login)], "");
        assert_eq!((tile.status, tile.header("content-type")), (200, Some("image/png")), "{path}");
        tile.body
    };
    let published = |style: &str| get(&format!("/tiles/{style}/14/8368/5982.png"));
    let [atlas, chart, night] = ["atlas", "chart", "night"].map(published);
    assert!(atlas != night && atlas != chart);
    assert!(get(draft) == night && test.send("GET", &format!("/k/{key}{draft}"), &[], "").body == night);
    // a name with an accent, as programs write it
    assert!(published("%C3%AEle-d-ys") == chart && get("/tiles/%C3%AEle-d-ys/draft/14/8368/5982.png") == chart);
    // no draft: what was published
    assert!(get("/tiles/chart/draft/14/8368/5982.png") == chart);
    assert_eq!(test.send("GET", "/tiles/none/draft/14/8368/5982.png", &[("Authorization", &login)], "").status, 404);

    // while somebody looks at it, it follows what is made of it
    assert!(tiles.wants_draft("atlas") && !tiles.wants_draft("night"));
    tiles.show_draft("atlas", Some(map::Style::chart().entries()));
    let since = Instant::now();
    while get(draft) != chart {
        assert!(since.elapsed() < LONG, "it never comes");
    }
    assert!(published("atlas") == atlas);
}

#[test]
fn the_page_needs_nothing_from_outside() {
    let (test, _tiles) = start_with_map(Options::default(), |_| ());
    let page = test.send("GET", "/", &[], "");
    let text = page.text();
    assert!(text.contains("<title>Bréval &amp; co</title>") && text.contains("<option value=\"chart\"") && text.contains("data-ground=\"#a9cfe0\""), "{text}");
    assert!(!text.contains("http:") && !text.contains("https:") && !text.contains("src=\""));
    // the browser runs what is announced, byte for byte once the line ends are its own
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.starts_with("default-src 'none';") && !text.contains('\r'));
    for (directive, element) in [("style-src", "style"), ("script-src", "script")] {
        let inside = text.split_once(&format!("<{element}>")).unwrap().1.split_once(&format!("</{element}>")).unwrap().0;
        assert!(policy.contains(&format!("{directive} 'sha256-{}'", BASE64_STANDARD.encode(Sha256::digest(inside)))), "{element}");
    }
    // the first view: from node 3 in the south to node 1
    let frame: Vec<u32> = text.split("data-frame=\"").nth(1).unwrap().split('"').next().unwrap().split(' ').map(|place| place.parse().unwrap()).collect();
    let [x, y] = project(LAT, LON);
    assert!(frame[0].abs_diff(x) < 100_000 && frame[1].abs_diff(y) < 100_000, "{frame:?}");
}

#[test]
fn an_upload_is_told_and_shows() {
    let (told, uploads) = channel();
    let (test, _tiles) = start_with_map(Options::default(), move |uploaded| told.send(uploaded.clone()).unwrap());
    let login = {
        test.add("zoe", Role::Editor, None);
        test.login("zoe")
    };
    let mut events = BufReader::new(test.start_sending("GET", "/live", &[], 0));
    let mut next_event = || loop {
        let mut line = String::new();
        assert!(events.read_line(&mut line).unwrap() > 0, "the line was cut");
        if let Some(data) = line.strip_prefix("data: ") {
            return serde_json::from_str::<serde_json::Value>(data).unwrap();
        }
    };
    assert_eq!(next_event(), serde_json::json!({ "now": 2 }));
    let before = test.send("GET", TILE, &[], "");
    let changeset = open_changeset(&test, &login);
    let node = |id: i64, lat: f64, lon: f64| format!("<node id=\"{id}\" changeset=\"{changeset}\" lat=\"{lat}\" lon=\"{lon}\"/>");
    let way = format!("<way id=\"-9\" changeset=\"{changeset}\"><nd ref=\"-1\"/><nd ref=\"-2\"/><tag k=\"highway\" v=\"motorway\"/></way>");
    upload(&test, &login, changeset, &format!("<create>{}{}{way}</create>", node(-1, 43.598, 3.862), node(-2, 43.602, 3.878)));

    let uploaded = uploads.recv_timeout(LONG).unwrap();
    assert_eq!((uploaded.revision, uploaded.changeset, uploaded.user.as_str(), uploaded.objects), (3, changeset, "zoe", 3));
    let event = next_event();
    assert_eq!(event["revision"], 3);
    let (area, frame) = (&event["areas"][0], uploaded.areas[0].frame);
    assert_eq!([&area[0], &area[1], &area[2], &area[3]].map(|value| value.as_u64().unwrap() as u32), [frame.min[0], frame.min[1], frame.max[0], frame.max[1]]);
    let after = test.send("GET", TILE, &[("If-None-Match", before.header("etag").unwrap())], "");
    assert!(after.status == 200 && after.body != before.body);

    // another program, on the same file: noticed by whoever asks for a tile, then by those who only wait
    save(&World::open(test.world.path()).unwrap(), 1, &[node_at(900, LAT, LON), object(900, 1, &[("building", "yes")], Data::Way(vec![1, 2, 900, 1]))]);
    let asked = Instant::now();
    assert_eq!(next_event()["revision"], 4);
    assert!(asked.elapsed() < Duration::from_secs(10));
    // the server stops although the page stays open
    let stopping = Instant::now();
    test.server.stop();
    assert!(stopping.elapsed() < Duration::from_secs(2), "{:?}", stopping.elapsed());
}

fn node_at(id: i64, lat: i32, lon: i32) -> Object {
    node(id, lat + 9_000, lon + 9_000)
}

#[test]
fn what_a_browser_left_is_not_drawn_and_editors_do_not_wait() {
    let (test, tiles) = start_with_map(Options::default(), |_| ());
    // far more than the threads of the server, each in a block of its own; the lines are then cut
    let asked: Vec<_> = (0..300).map(|x| test.start_sending("GET", &format!("/tiles/atlas/14/{}/16.png", x * 8), &[], 0)).collect();
    let started = Instant::now();
    assert_eq!(test.get("capabilities").status, 200);
    assert!(started.elapsed() < Duration::from_secs(5));
    asked.into_iter().for_each(|mut line| {
        let _ = line.flush();
        drop(line);
    });
    std::thread::sleep(Duration::from_millis(500));
    let drawn = tiles.usage().drawn;
    assert!(drawn < 300, "{drawn}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(tiles.usage().drawn <= drawn + 1, "nobody wants them");
}

#[test]
fn vector_tiles_hold_the_roads() {
    // only the world is needed
    let test = start();
    // node 1 of `start_with` is there at zoom 14
    let place = store::project(LAT, LON).map(|axis| axis >> 18);
    let path = format!("/tiles/14/{}/{}.mvt", place[0], place[1]);
    let reply = test.send("GET", &path, &[], "");
    assert_eq!((reply.status, reply.header("content-type")), (200, Some("application/vnd.mapbox-vector-tile")));
    let holds = |body: &[u8], text: &str| body.windows(text.len()).any(|window| window == text.as_bytes());
    assert!(["roads", "highway", "canal_street"].iter().all(|text| holds(&reply.body, text)));
    let packed = test.send("GET", &path, &[("Accept-Encoding", "gzip")], "");
    assert_eq!(packed.header("content-encoding"), Some("gzip"));
    let tag = reply.header("etag").unwrap();
    assert_eq!(test.send("GET", &path, &[("If-None-Match", tag)], "").status, 304);
    assert!(test.send("GET", "/tiles/14/0/0.mvt", &[], "").body.is_empty());
    for none in ["/tiles/14/x/0.mvt", "/tiles/3/8/0.mvt", "/tiles/3/1.mvt", "/tiles/21/0/0.mvt"] {
        assert_eq!(test.send("GET", none, &[], "").status, 404, "{none}");
    }
    // Shortbread has no canal streets, but sea all around, until its last zoom
    let shortbread = |zoom: u32| test.send("GET", &format!("/tiles/shortbread/{zoom}/{}/{}.mvt", place[0] << 4 >> (18 - zoom), place[1] << 4 >> (18 - zoom)), &[], "");
    assert!(holds(&shortbread(14).body, "ocean") && !holds(&shortbread(14).body, "canal_street"));
    assert_eq!((shortbread(15).status, test.send("GET", "/tiles/atlas/14/0/0.mvt", &[], "").status), (404, 404));
    let description = test.send("GET", "/tiles/shortbread.json", &[], "").json();
    assert_eq!((&description["maxzoom"], &description["vector_layers"][0]["id"]), (&serde_json::json!(14), &serde_json::json!("ocean")));
    assert_eq!(description["tiles"][0], format!("{}/tiles/shortbread/{{z}}/{{x}}/{{y}}.mvt", test.server.address()));
    let description = test.send("GET", "/tiles.json", &[], "").json();
    assert_eq!(description["tiles"][0], format!("{}/tiles/{{z}}/{{x}}/{{y}}.mvt", test.server.address()));
    assert_eq!(description["vector_layers"][3]["id"], "roads");
    test.close();
}

#[test]
fn a_style_for_maplibre_and_all_it_names() {
    let (test, _tiles) = start_with_map(Options { reach: Reach::Network, ..Default::default() }, |_| ());
    let viewer = test.add("vera", Role::Viewer, Some(PASSWORD));
    let key = server::create_key(&test.world, viewer).unwrap();
    assert_eq!(test.send("GET", "/tiles/atlas/style.json", &[], "").status, 401);
    assert_eq!(test.send("GET", &format!("/k/{key}/tiles/none/style.json"), &[], "").status, 404);
    for style in ["atlas", "chart", "night"] {
        let reply = test.send("GET", &format!("/k/{key}/tiles/{style}/style.json"), &[], "");
        assert_eq!((reply.status, reply.header("access-control-allow-origin"), reply.header("content-type")), (200, Some("*"), Some("application/json; charset=utf-8")));
        let made = reply.json();
        // what it names is asked for as MapLibre does, at the same personal address
        let here = test.server.address();
        let get = |address: &str| test.send("GET", address.strip_prefix(&here).unwrap(), &[], "");
        let sprite = made["sprite"].as_str().unwrap();
        for fine in ["", "@2x"] {
            assert!(get(&format!("{sprite}{fine}.json")).json().as_object().unwrap().len() > 20);
            assert!(get(&format!("{sprite}{fine}.png")).body.starts_with(b"\x89PNG"));
        }
        let place = store::project(LAT, LON).map(|axis| axis >> 18);
        let tile = made["sources"]["world"]["tiles"][0].as_str().unwrap().replace("{z}", "14").replace("{x}", &place[0].to_string()).replace("{y}", &place[1].to_string());
        let tile = get(&tile);
        assert!(tile.status == 200 && ["lines", "canal_street"].iter().all(|text| tile.body.windows(text.len()).any(|window| window == text.as_bytes())));
        // it starts where there is something to see
        assert!(made["center"][1].as_f64().unwrap().abs() < 44.0 && made["layers"].as_array().unwrap().len() > 50);
    }
    assert_eq!(test.send("OPTIONS", "/tiles/atlas/style.json", &[], "").status, 200);
}
