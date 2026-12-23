//! The real program, run without its window.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Output, Stdio};

/// Not in the cache of whoever runs the tests.
fn program() -> Command {
    let mut program = Command::new(env!("CARGO_BIN_EXE_landleft"));
    program.envs(["LOCALAPPDATA", "XDG_CACHE_HOME", "HOME"].map(|variable| (variable, std::env::temp_dir().join("landleft-tests"))));
    program
}

fn landleft(words: &[&str], typed: &str) -> Output {
    let mut program = program().args(words).args(["--lang", "en"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // refused before it reads: nobody listens any more
    let _ = program.stdin.take().unwrap().write_all(typed.as_bytes());
    program.wait_with_output().unwrap()
}

/// Exit code, standard output, standard error.
fn run(words: &[&str], typed: &str) -> (i32, String, String) {
    let output = landleft(words, typed);
    (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap())
}

#[test]
fn a_world_from_its_making_to_its_server() {
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str| directory.path().join(name).to_str().unwrap().to_string();
    let (world, file) = (path("town.landleft"), path("town.osm"));
    std::fs::write(&file, "<osm version='0.6'><node id='1' version='1' lat='1' lon='1'/><node id='2' version='1' lat='2' lon='2'/><way id='1' version='1'><nd ref='1'/><nd ref='2'/><nd ref='3'/></way></osm>").unwrap();

    let (code, _, error) = run(&["serve"], "");
    assert!(code == 2 && error.contains("usage: landleft") && error.contains("landleft serve <world.landleft>"), "{error}");
    let (code, _, error) = run(&["serve", &world], "");
    assert!(code == 1 && !error.is_empty() && !std::path::Path::new(&world).exists());

    // a file that cannot be read leaves no world behind
    std::fs::write(path("broken.osm"), "<osm><node").unwrap();
    assert_eq!((run(&["import", &world, &path("broken.osm")], "").0, run(&["import", &world, &path("absent.osm")], "").0), (1, 1));
    assert!(!std::path::Path::new(&world).exists());
    let (code, text, error) = run(&["import", &world, &file], "");
    assert!(code == 0 && text.contains("2 nodes, 1 ways and 0 relations imported\n1 references"), "{text} {error}");
    assert_eq!(run(&["import", &world, &file], "").0, 1, "it is not empty any more");
    let base = |world: &str| store::World::open(world.as_ref()).unwrap().read().unwrap().settings().unwrap().base;
    assert_eq!(base(&world), store::Base::Land, "no coast: the town is not in the sea");
    let (island, file) = (path("island.landleft"), path("island.osm"));
    let nodes: String = (1..=3).map(|id| format!("<node id='{id}' version='1' lat='{}' lon='{}'/>", id % 2, id)).collect();
    std::fs::write(&file, format!("<osm version='0.6'>{nodes}<way id='1' version='1'><nd ref='1'/><nd ref='2'/><nd ref='3'/><nd ref='1'/><tag k='natural' v='coastline'/></way></osm>")).unwrap();
    assert_eq!((run(&["import", &island, &file], "").0, base(&island)), (0, store::Base::Ocean));

    let other = path("other.landleft");
    assert_eq!(run(&["new", &other, "--name", "Bréval", "--land", "--owner", "mvan"], "").0, 0);
    assert_eq!(run(&["new", &other], "").0, 1, "never overwritten");
    assert_eq!((run(&["password", &other, "nobody"], "correct horse\n").0, run(&["password", &other, "mvan"], "short\n").0), (1, 1));
    assert_eq!(run(&["password", &other, "mvan"], "correct horse\n").0, 0);

    // a style with a mistake: told, and served without it
    let style = path("mine.style");
    std::fs::write(&style, "style Mine\nrule all All\n  for area *\n  fill #ff0000\n  glow #fff\n").unwrap();
    std::fs::write(path("not.style"), "hello").unwrap();
    assert_eq!((run(&["serve", &other, "--style", &path("not.style")], "").0, run(&["serve", &other, "--style", "absent"], "").0), (1, 1));
    let mut server = program().args(["serve", &other, "--port", "0", "--lang", "en", "--style", &style]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    // kept to the end: a program whose output nobody reads any more stops
    let mut output = BufReader::new(server.stdout.take().unwrap());
    output.read_line(&mut line).unwrap();
    let address = line.trim().strip_prefix("Bréval is served at http://").unwrap_or_else(|| panic!("{line}")).to_string();
    let get = |path: &str| {
        let mut stream = std::net::TcpStream::connect(&address).unwrap();
        stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    };
    let (answer, page, tile) = (get("/api/0.6/user/1"), get("/"), get("/tiles/mine/3/1/2.png"));
    // someone gets an account meanwhile
    let (code, _, error) = run(&["users", &other, "add", "alice", "--role", "viewer"], "correct horse\n");
    assert!(code == 0 && error.contains("also open in another landleft"), "{error}");
    let mut said = String::new();
    BufReader::new(server.stderr.take().unwrap()).read_line(&mut said).unwrap();
    assert!(said.contains("mine.style: line 5: \"glow\" is not known"), "{said}");
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK") && answer.contains("display_name=\"mvan\""), "{answer}");
    assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("<title>Bréval</title>") && page.contains(">Mine</option>"), "{page}");
    assert!(tile.starts_with("HTTP/1.1 200 OK") && tile.contains("content-type: image/png"), "{tile}");

    let (code, text, error) = run(&["users", &other, "disable", "mvan"], "");
    assert!(code == 1 && text.is_empty() && error.contains("the last owner"), "{error}");
    let (_, text, error) = run(&["users", &other], "");
    assert!(text.lines().count() == 2 && text.contains("alice") && text.contains("Member, only looks") && error.is_empty(), "{text} {error}");
    let (code, text, error) = run(&["users", &other, "rights", "alice", "lore,styles"], "");
    assert!(code == 0 && text.trim() == "alice is now: Member: Lore, Styles", "{text} {error}");
    assert!(run(&["info", &world], "").1.contains("2 nodes, 1 ways, 0 relations"));
    let tiles = path("town.pmtiles");
    let (code, text, error) = run(&["export", &world, &tiles, "--zoom", "0-2"], "");
    assert!(code == 0 && text.starts_with("3 tiles exported") && std::fs::read(&tiles).unwrap().starts_with(b"PMTiles"), "{text} {error}");
    assert!(run(&["export", &world, &tiles, "--zoom", "0-2", "--estimate"], "").1.starts_with("3 tiles\nabout "));
    let (code, text, _) = run(&["help"], "");
    assert!(code == 0 && ["new", "import", "info", "serve", "export", "users", "password"].iter().all(|command| text.contains(&format!("landleft {command} <world.landleft>"))), "{text}");
}
