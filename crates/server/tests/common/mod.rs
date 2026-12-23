//! A small world behind a real server, and requests written by hand.

// each test program uses its own part of it
#![allow(dead_code)]

use base64::prelude::*;
use server::{Options, Server};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use store::*;

pub struct Test {
    pub server: Server,
    pub world: Arc<World>,
    _directory: tempfile::TempDir,
}

pub fn tags(pairs: &[(&str, &str)]) -> Tags {
    pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
}

pub fn object(id: i64, version: u32, pairs: &[(&str, &str)], data: Data) -> Object {
    Object { id, version, revision: 0, visible: true, tags: tags(pairs), data }
}

pub fn node(id: i64, lat: i32, lon: i32) -> Object {
    object(id, 1, &[], Data::Node { lat, lon })
}

pub fn deleted(object: &Object, empty: Data) -> Object {
    Object { version: object.version + 1, visible: false, tags: vec![], data: empty, ..object.clone() }
}

/// In a changeset of its own, closed at once.
pub fn save(world: &World, user: i64, objects: &[Object]) -> i64 {
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(user, &tags(&[("comment", "a <b> & \"c\"")])).unwrap();
    edit.begin_upload(changeset).unwrap();
    for object in objects {
        edit.save(object).unwrap();
    }
    edit.close_changeset(changeset, now()).unwrap();
    edit.commit().unwrap();
    changeset
}

pub const LAT: i32 = 436_000_000;
pub const LON: i32 = 38_700_000;
pub const MAP: &str = "map?bbox=3.86,43.59,3.88,43.61";

/// Changeset 1: nodes 1 to 4, ways 10 (nodes 1, 2) and 11 (nodes 2, 3), relations 20 (way 10, node 4, relation 21) and 21 (way
/// 10). Changeset 2: way 11 and node 4 deleted, node 1 moved. Node 3 is outside `MAP`.
pub fn start_with(options: Options) -> Test {
    let directory = tempfile::tempdir().unwrap();
    let world = Arc::new(World::create(&directory.path().join("test.landleft"), &NewWorld { name: "Bréval & co", base: Base::Ocean, owner: "Zoé <z>" }).unwrap());
    let member = |kind, id, role: &str| Member { kind, id, role: role.into() };
    let old_way = object(11, 1, &[], Data::Way(vec![2, 3]));
    let old_node = node(4, LAT + 5, LON);
    save(
        &world,
        1,
        &[
            node(1, LAT, LON),
            object(2, 1, &[("name", "Café \"l'Été\"\n& co"), ("highway", "stop")], Data::Node { lat: LAT + 1_000, lon: LON - 1 }),
            node(3, -LAT, -5),
            old_node.clone(),
            object(10, 1, &[("highway", "canal_street")], Data::Way(vec![1, 2, 1])),
            old_way.clone(),
            object(21, 1, &[], Data::Relation(vec![member(Kind::Way, 10, "")])),
            object(20, 1, &[("type", "site")], Data::Relation(vec![member(Kind::Way, 10, "l'entrée"), member(Kind::Node, 4, ""), member(Kind::Relation, 21, ""), member(Kind::Relation, 20, "self")])),
        ],
    );
    save(&world, 1, &[deleted(&old_way, Data::Way(vec![])), deleted(&old_node, old_node.data.clone()), object(1, 2, &[], Data::Node { lat: LAT + 7, lon: LON })]);
    let server = Server::start_with(world.clone(), Options { port: 0, ..options }, server::Extras { is_kept_local: true, ..Default::default() }).unwrap();
    Test { server, world, _directory: directory }
}

pub fn start() -> Test {
    start_with(Options::default())
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|header| header.0.eq_ignore_ascii_case(name)).map(|header| header.1.as_str())
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.text()))
    }
}

impl Test {
    pub fn around(server: Server, world: Arc<World>, directory: tempfile::TempDir) -> Test {
        Test { server, world, _directory: directory }
    }

    /// Stops everything before the files are deleted.
    pub fn close(self) {
        self.server.stop();
    }

    /// `headers` replace the usual ones, so that a test can lie about its host.
    pub fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: impl AsRef<[u8]>) -> Reply {
        let mut stream = self.start_sending(method, path, headers, body.as_ref().len());
        stream.write_all(body.as_ref()).unwrap();
        read_reply(stream)
    }

    /// Sends what comes before the body.
    pub fn start_sending(&self, method: &str, path: &str, headers: &[(&str, &str)], length: usize) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.server.port())).unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {length}\r\n");
        if !headers.iter().any(|header| header.0 == "Host") {
            request.push_str(&format!("Host: 127.0.0.1:{}\r\n", self.server.port()));
        }
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        stream.write_all(format!("{request}\r\n").as_bytes()).unwrap();
        stream
    }

    pub fn get(&self, path: &str) -> Reply {
        self.send("GET", &format!("/api/0.6/{path}"), &[], "")
    }

    pub fn add(&self, name: &str, role: Role, password: Option<&str>) -> i64 {
        let mut edit = self.world.write().unwrap();
        let user = edit.add_user(&NewUser { name, role, password: None }).unwrap();
        edit.commit().unwrap();
        if let Some(password) = password {
            server::set_password(&self.world, user, password).unwrap();
        }
        user
    }

    /// The header of a program where this user has logged in.
    pub fn login(&self, name: &str) -> String {
        let token = BASE64_URL_SAFE_NO_PAD.encode(name);
        let hash = <sha2::Sha256 as sha2::Digest>::digest(&token);
        if self.world.read().unwrap().token(&hash).unwrap().is_none() {
            let mut edit = self.world.write().unwrap();
            let user = edit.user_named(name).unwrap().unwrap().id;
            edit.add_token(&hash, user, "oauth:test").unwrap();
            edit.commit().unwrap();
        }
        format!("Bearer {token}")
    }

    pub fn post(&self, path: &str, headers: &[(&str, &str)], fields: &[(&str, &str)]) -> Reply {
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        self.send("POST", path, &[headers, &[("Content-Type", "application/x-www-form-urlencoded")]].concat(), &body)
    }

    /// Lets time pass for a changeset: everything about it happened that much earlier.
    pub fn age(&self, changeset: i64, minutes: i64) {
        let file = rusqlite::Connection::open(self.world.path()).unwrap();
        file.execute("UPDATE changeset SET opened=opened-?1*60000 WHERE id=?2", (minutes, changeset)).unwrap();
        file.execute("UPDATE revision SET at=at-?1*60000 WHERE changeset=?2", (minutes, changeset)).unwrap();
    }
}

pub const PASSWORD: &str = "correct horse";

/// What an old editor sends for the name "x" and the password "y".
pub const BASIC: (&str, &str) = ("Authorization", "Basic eDp5");

pub fn read_reply(mut stream: TcpStream) -> Reply {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    let end = bytes.windows(4).position(|window| window == b"\r\n\r\n").expect("an answer with headers");
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.map(|line| line.split_once(": ").unwrap()).map(|(name, value)| (name.to_string(), value.to_string())).collect();
    Reply { status, headers, body: bytes[end + 4..].to_vec() }
}

/// The number of a login page, which its form sends back.
pub fn page_of(reply: &Reply) -> String {
    assert_eq!(reply.status, 200, "{}", reply.text());
    reply.text().split("name=\"page\" value=\"").nth(1).unwrap().split('"').next().unwrap().into()
}

/// What the login page sends in place of a password: SCRAM-SHA-256.
pub fn proof(test: &Test, name: &str, password: &str, page: &str) -> String {
    use aws_lc_rs::{hmac, pbkdf2};
    let sign = |key: &[u8], message: &[u8]| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), message);
    let salt = BASE64_STANDARD.decode(test.post("/oauth2/salt", &[], &[("name", name)]).text()).unwrap();
    let mut salted = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, 600_000.try_into().unwrap(), &salt, password.as_bytes(), &mut salted);
    let key = sign(&salted, b"Client Key");
    let signature = sign(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, key.as_ref()).as_ref(), page.as_bytes());
    BASE64_STANDARD.encode(key.as_ref().iter().zip(signature.as_ref()).map(|(a, b)| a ^ b).collect::<Vec<u8>>())
}

/// rosm's own login, with a browser made of a few requests: the owner's button is pressed. Its port is always the same: one
/// test of a program at most.
pub fn log_in_with_rosm(test: &Test) -> String {
    let click = |address: &str| {
        let path = address.strip_prefix(&test.server.address()).unwrap();
        let page = page_of(&test.send("GET", path, &[], ""));
        let reply = test.post("/oauth2/authorize", &[("Origin", &test.server.address())], &[("page", &page), ("owner", "1")]);
        let back = reply.header("location").unwrap().strip_prefix("http://127.0.0.1:8113").unwrap().to_string();
        // rosm listens already: the connection waits for it
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", api::REDIRECT_PORT)).unwrap();
        std::io::Write::write_all(&mut stream, format!("GET {back} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes()).unwrap();
        std::mem::forget(stream);
    };
    let rosm = api::Server::local(&test.server.address());
    api::login(&rosm, click, &std::sync::atomic::AtomicBool::new(false)).unwrap()
}

/// Pictures without fonts are the same on every computer, and come sooner.
pub fn tiles_of(world: &Arc<World>) -> Arc<map::Tiles> {
    Arc::new(map::Tiles::new(world.clone(), map::Style::atlas(), map::Fonts::new(), map::Icons::default()).unwrap())
}

/// The same small world, whose map is served too.
pub fn start_with_map(options: Options, on_upload: impl Fn(&server::Uploaded) + Send + Sync + 'static) -> (Test, Arc<map::Tiles>) {
    let mut test = start_with(options);
    let tiles = tiles_of(&test.world);
    let extras = server::Extras { tiles: Some(tiles.clone()), on_upload: Some(Box::new(on_upload)), is_kept_local: true, ..Default::default() };
    test.server = Server::start_with(test.world.clone(), Options { port: 0, ..options }, extras).unwrap();
    (test, tiles)
}
