//! landleft without its window: `landleft serve world.landleft`. Usage errors stay in English, as everywhere.

use i18n::tr;
use map::{Fonts, Icons, Style, TileLimits, Tiles};
use server::{Extras, Options, Reach, Server};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use store::{Base, ImportReport, NewWorld, Step, World};

pub const USAGE: &str = "       landleft new <world.landleft> [--name N] [--land] [--owner NAME]
       landleft import <world.landleft> <file.osm|.osm.gz|.osm.bz2|.osm.pbf>
       landleft serve <world.landleft> [--port 8080] [--network] [--style <atlas|chart|night|file.style>]
       landleft password <world.landleft> <user>";

#[derive(PartialEq, Debug)]
pub enum Command {
    New { world: PathBuf, name: Option<String>, base: Base, owner: Option<String> },
    Import { world: PathBuf, file: PathBuf },
    Serve { world: PathBuf, port: u16, reach: Reach, style: Option<String> },
    Password { world: PathBuf, user: String },
}

/// The words after `landleft`; None if they are those of the window. Also gives the language asked for.
pub fn parse(words: &[String]) -> Option<Result<(Command, Option<i18n::Language>), String>> {
    let (name, words) = words.split_first()?;
    matches!(name.as_str(), "new" | "import" | "serve" | "password").then(|| parse_command(name, words))
}

fn parse_command(name: &str, words: &[String]) -> Result<(Command, Option<i18n::Language>), String> {
    let mut places = Vec::new();
    let (mut world_name, mut base, mut owner, mut port, mut reach, mut style, mut language) = (None, Base::Ocean, None, 8080, Reach::ThisComputer, None, None);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let mut value = || words.next().cloned().ok_or(format!("{word}: value expected"));
        match (name, word.as_str()) {
            (_, "--lang") => language = Some(i18n::Language::from_code(&value()?).ok_or("--lang en|fr")?),
            ("new", "--name") => world_name = Some(value()?),
            ("new", "--owner") => owner = Some(value()?),
            ("new", "--land") => base = Base::Land,
            ("serve", "--port") => port = value()?.parse().map_err(|_| "--port: a number from 0 to 65535 expected")?,
            ("serve", "--network") => reach = Reach::Network,
            ("serve", "--style") => style = Some(value()?),
            (_, option) if option.starts_with("--") => return Err(format!("{name}: unknown option {option}")),
            _ => places.push(word.clone()),
        }
    }
    let command = match (name, &places[..]) {
        ("new", [world]) => Command::New { world: world.into(), name: world_name, base, owner },
        ("import", [world, file]) => Command::Import { world: world.into(), file: file.into() },
        ("serve", [world]) => Command::Serve { world: world.into(), port, reach, style },
        ("password", [world, user]) => Command::Password { world: world.into(), user: user.clone() },
        _ => return Err(format!("{name}: wrong number of arguments")),
    };
    Ok((command, language))
}

type Outcome = Result<(), Box<dyn std::error::Error>>;

pub fn run(command: Command) -> ExitCode {
    let outcome = match command {
        Command::New { world, name, base, owner } => create(&world, name, base, owner).map(|_| println!("{}", tr!("{path} was created", path = world.display()))),
        Command::Import { world, file } => import(&world, &file),
        Command::Serve { world, port, reach, style } => serve(&world, port, reach, style.as_deref()),
        Command::Password { world, user } => password(&world, &user),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("landleft: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Named after its file, and owned by whoever is logged in to the computer, unless told otherwise.
pub fn create(path: &Path, name: Option<String>, base: Base, owner: Option<String>) -> Result<World, Box<dyn std::error::Error>> {
    let name = name.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let user = || std::env::var("USERNAME").or_else(|_| std::env::var("USER")).ok().filter(|user| !user.is_empty());
    let owner = owner.or_else(user).unwrap_or_else(|| "owner".into());
    Ok(World::create(path, &NewWorld { name: &name, base, owner: &owner })?)
}

/// Imports a file into a world, made if it does not exist; then a failure leaves nothing behind.
pub fn fill(path: &Path, file: &Path, progress: &mut dyn FnMut(Step, f32) -> bool) -> Result<ImportReport, Box<dyn std::error::Error>> {
    // before a world is made for nothing
    std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let is_new = !path.exists();
    let world = if is_new { create(path, None, Base::Ocean, None)? } else { World::open(path)? };
    let owner = world.read()?.users()?.first().map(|user| user.id).ok_or_else(|| tr!("this world has no owner"))?;
    let mut import = || {
        let report = world.import(file, owner, progress)?;
        if is_new {
            let mut edit = world.write()?;
            edit.set_base(report.base)?;
            edit.commit()?;
        }
        Ok(report)
    };
    let report: store::Result<ImportReport> = import();
    if report.is_err() && is_new {
        drop(world);
        let _ = std::fs::remove_file(path);
    }
    Ok(report?)
}

pub fn step_name(step: Step) -> &'static str {
    match step {
        Step::Reading => tr!("Reading"),
        Step::Writing => tr!("Writing"),
        Step::Preparing => tr!("Preparing the map"),
        Step::Finishing => tr!("Finishing"),
    }
}

pub fn imported(report: &ImportReport) -> String {
    let count = |number: u64| i18n::group_digits(number as i64);
    let imported = report.imported;
    tr!("{nodes} nodes, {ways} ways and {relations} relations imported", nodes = count(imported.nodes), ways = count(imported.ways), relations = count(imported.relations))
}

fn import(path: &Path, file: &Path) -> Outcome {
    // progress is for someone who watches, not for a log
    let is_watched = std::io::stdout().is_terminal();
    let mut shown = None;
    let report = fill(path, file, &mut |step, done| {
        let now = (step, (done * 100.0) as u32);
        if is_watched && shown.replace(now) != Some(now) {
            print!("\r{} {:3} %    ", step_name(step), now.1);
            let _ = std::io::stdout().flush();
        }
        true
    });
    if is_watched {
        println!();
    }
    let report = report?;
    println!("{}", imported(&report));
    if report.missing > 0 {
        println!("{}", tr!("{count} references to objects that are not in the file were left out", count = i18n::group_digits(report.missing as i64)));
    }
    println!("{}", tr!("If this data comes from OpenStreetMap, its licence (ODbL) also applies to this world."));
    Ok(())
}

/// Where this user's programs keep what they can make again. None on a computer that does not say.
fn cache_folder() -> Option<PathBuf> {
    let folder = |variable: &str| std::env::var_os(variable).filter(|value| !value.is_empty()).map(PathBuf::from);
    let home = |rest: &str| Some(folder("HOME")?.join(rest));
    let caches = match std::env::consts::OS {
        "windows" => folder("LOCALAPPDATA"),
        "macos" => home("Library/Caches"),
        _ => folder("XDG_CACHE_HOME").or_else(|| home(".cache")),
    };
    Some(caches?.join("landleft"))
}

/// The tiles of all worlds, for the window and for `serve`.
pub fn tile_file() -> Option<PathBuf> {
    Some(cache_folder()?.join("tiles.sqlite"))
}

/// A style of the program, by its name, or one in a file. Lines of the file that cannot be used are shown, and left out.
fn read_style(name: Option<&str>) -> Result<Style, Box<dyn std::error::Error>> {
    let file = match name {
        None | Some("atlas") => return Ok(Style::atlas()),
        Some("chart") => return Ok(Style::chart()),
        Some("night") => return Ok(Style::night()),
        Some(file) => file,
    };
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let (style, errors) = Style::parse(&text);
    errors.iter().for_each(|error| eprintln!("{file}: {error}"));
    if style.rules().is_empty() { Err(tr!("{path} is not a map style", path = file).into()) } else { Ok(style) }
}

fn serve(path: &Path, port: u16, reach: Reach, style: Option<&str>) -> Outcome {
    let style = read_style(style)?;
    let world = Arc::new(World::open(path)?);
    let limits = TileLimits { file: tile_file(), ..Default::default() };
    let tiles = Arc::new(Tiles::with(world.clone(), style, Fonts::usual(), Icons::default(), limits)?);
    let (name, open_owners) = {
        let snapshot = world.read()?;
        let owners: Vec<String> = snapshot.users()?.into_iter().filter(server::needs_no_password).map(|user| user.name).collect();
        (snapshot.settings()?.name, owners)
    };
    let server = Server::start_with(world, Options { port, reach, ..Default::default() }, Extras { tiles: Some(tiles), ..Default::default() })?;
    println!("{}", tr!("{world} is served at {address}", world = name, address = server.address()));
    if reach == Reach::Network {
        match server.network_address() {
            Some(address) => println!("{}", tr!("For the other computers: {address}", address = address)),
            None => println!("{}", tr!("This computer has no network: nobody else can reach it")),
        }
        for owner in open_owners {
            println!("{}", tr!("{name} has no password and can only log in from this computer. To set one: landleft password", name = owner));
        }
    }
    println!("{}", tr!("Press Ctrl+C to stop"));
    server.run_until_interrupted()?;
    println!("{}", tr!("Server stopped"));
    Ok(())
}

fn password(path: &Path, user: &str) -> Outcome {
    let world = World::open(path)?;
    let Some(user) = world.read()?.user_named(user)? else { return Err(tr!("there is no user named {name}", name = user).into()) };
    let password = read_secret(&tr!("New password for {name}: ", name = user.name))?;
    if std::io::stdin().is_terminal() && read_secret(tr!("Once more: "))? != password {
        return Err(tr!("the two passwords are different").into());
    }
    server::set_password(&world, user.id, &password)?;
    println!("{}", tr!("Password set. Programs already logged in as {name} must log in again.", name = user.name));
    Ok(())
}

/// A line of the terminal, which does not show it, or of the standard input.
fn read_secret(question: &str) -> std::io::Result<String> {
    let is_terminal = std::io::stdin().is_terminal();
    if is_terminal {
        eprint!("{question}");
        show_typing(false);
    }
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    if is_terminal {
        show_typing(true);
        eprintln!();
    }
    read?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// Best effort: a terminal that cannot hide what is typed still works.
#[cfg(windows)]
fn show_typing(shown: bool) {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
    // SAFETY: the handle belongs to this process, `mode` outlives the call, and errors are reported by the results
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(input, &mut mode) != 0 {
            SetConsoleMode(input, if shown { mode | ENABLE_ECHO_INPUT } else { mode & !ENABLE_ECHO_INPUT });
        }
    }
}

#[cfg(not(windows))]
fn show_typing(shown: bool) {
    // acts on the terminal of its standard input, which is ours
    let _ = std::process::Command::new("stty").arg(if shown { "echo" } else { "-echo" }).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Option<Result<Command, String>> {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        parse(&words).map(|parsed| parsed.map(|parsed| parsed.0))
    }

    #[test]
    fn commands_are_read() {
        assert_eq!(read("new w.landleft --name Bréval --land --owner mvan"), Some(Ok(Command::New { world: "w.landleft".into(), name: Some("Bréval".into()), base: Base::Land, owner: Some("mvan".into()) })));
        assert_eq!(read("import w.landleft a.osm.pbf"), Some(Ok(Command::Import { world: "w.landleft".into(), file: "a.osm.pbf".into() })));
        assert_eq!(read("serve w.landleft"), Some(Ok(Command::Serve { world: "w.landleft".into(), port: 8080, reach: Reach::ThisComputer, style: None })));
        assert_eq!(read("serve --network --port 81 --style my.style w.landleft"), Some(Ok(Command::Serve { world: "w.landleft".into(), port: 81, reach: Reach::Network, style: Some("my.style".into()) })));
        assert_eq!(read("password w.landleft alice"), Some(Ok(Command::Password { world: "w.landleft".into(), user: "alice".into() })));
        for window in ["", "--welcome", "--lang fr", "world.landleft"] {
            assert_eq!(read(window), None, "{window}");
        }
        // an option of another command, a missing or superfluous word
        for wrong in ["new", "new a b", "import a", "serve a --land", "serve a --port x", "serve a --style", "serve a --port", "serve a --port 70000", "password a", "password a b c", "new a --lang xx"] {
            assert!(matches!(read(wrong), Some(Err(_))), "{wrong}");
        }
    }
}
