//! The map as browsers and map programs get it.

mod common;

use common::*;
use server::{Options, Reach};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};
use store::*;

/// Over the small world, at zoom 14.
const TILE: &str = "/tiles/atlas/14/8368/5982.png";
#[test]
fn tiles_and_their_addresses() {
    let (test, _tiles) = start_with_map(Options::default());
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
    for path in [TILE, "/"] {
        assert_eq!(bare.send("GET", path, &[], "").status, 404, "{path}");
    }
}

#[test]
fn who_may_look() {
    let (test, _tiles) = start_with_map(Options { reach: Reach::Network, ..Default::default() });
    let paths = [TILE, "/"];
    let status = |path: &str, headers: &[(&str, &str)]| {
        let mut line = String::new();
        BufReader::new(test.start_sending("GET", path, headers, 0)).read_line(&mut line).unwrap();
        line.split(' ').nth(1).unwrap().parse::<u16>().unwrap()
    };
    let viewer = test.add("vera", Role::Viewer, Some(PASSWORD));
    let key = server::create_key(&test.world, viewer).unwrap();
    for path in paths {
        assert_eq!(status(path, &[]), 401, "{path}");
        assert_eq!(status(path, &[("Authorization", &basic("vera", PASSWORD))]), 200, "{path}");
        assert_eq!(status(path, &[("Authorization", &basic("vera", "wrong pass"))]), 401, "{path}");
        assert_eq!(status(&format!("/k/{key}{path}"), &[]), 200, "{path}");
        assert_eq!(status(&format!("/k/x{path}"), &[]), 403, "{path}");
    }
    // the browser then asks for a name
    assert!(test.send("GET", "/", &[], "").header("www-authenticate").is_some());
    let place = test.send("GET", &format!("/k/{key}"), &[], "");
    assert_eq!((place.status, place.header("location")), (308, Some(format!("{key}/").as_str())));

    let (open, _tiles) = start_with_map(Options { reach: Reach::Network, open_reading: true, ..Default::default() });
    assert_eq!((open.send("GET", TILE, &[], "").status, open.send("GET", "/", &[], "").status), (200, 200));
    // on this computer, a page of another site does not get in
    let (local, _tiles) = start_with_map(Options::default());
    assert_eq!(local.send("GET", TILE, &[("Origin", "https://example.org")], "").status, 401);
}

#[test]
fn the_page_needs_nothing_from_outside() {
    let (test, _tiles) = start_with_map(Options::default());
    let page = test.send("GET", "/", &[], "");
    let text = page.text();
    assert!(text.contains("<title>Bréval &amp; co</title>") && text.contains("<option value=\"chart\"") && text.contains("data-ground=\"#a9cfe0\""), "{text}");
    assert!(!text.contains("http:") && !text.contains("https:") && !text.contains("src=\""));
    assert!(page.header("content-security-policy").unwrap().starts_with("default-src 'none'; style-src 'sha256-"));
    // the first view: from node 3 in the south to node 1
    let frame: Vec<u32> = text.split("data-frame=\"").nth(1).unwrap().split('"').next().unwrap().split(' ').map(|place| place.parse().unwrap()).collect();
    let [x, y] = project(LAT, LON);
    assert!(frame[0].abs_diff(x) < 100_000 && frame[1].abs_diff(y) < 100_000, "{frame:?}");
}

#[test]
fn what_a_browser_left_is_not_drawn_and_editors_do_not_wait() {
    let (test, tiles) = start_with_map(Options::default());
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
