//! landleft without its window: `landleft serve world.landleft`. One file per command, but for the shortest ones. Usage errors stay in
//! English, as everywhere.

mod export;
mod info;
mod serve;
mod users;
mod words;

use i18n::tr;
use map::{Icons, Style, StyleFile};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use store::{Base, ImportReport, NewWorld, Step, World};
use words::Words;

const NEW_USAGE: &str = "       landleft new <world.landleft> [--name N] [--land] [--owner NAME]
       landleft import <world.landleft> <file.osm|.osm.gz|.osm.bz2|.osm.pbf>";

pub fn usage() -> String {
    [NEW_USAGE, info::USAGE, serve::USAGE, export::USAGE, users::USAGE, "       landleft help"].join("\n")
}

#[derive(PartialEq, Debug)]
pub enum Command {
    New { world: PathBuf, name: Option<String>, base: Base, owner: Option<String> },
    Import { world: PathBuf, file: PathBuf },
    Info { world: PathBuf },
    Serve(serve::Serve),
    Export(export::Export),
    /// None: tells who they are.
    Users { world: PathBuf, change: Option<users::Change> },
    Help,
}

/// The words after `landleft`; None if they are those of the window. Also gives the language asked for.
pub fn parse(words: &[String]) -> Option<Result<(Command, Option<i18n::Language>), String>> {
    let (name, words) = words.split_first()?;
    let words = Words::new(name, words);
    let parse: fn(Words) -> Result<Command, String> = match name.as_str() {
        "help" | "--help" | "-h" => |_| Ok(Command::Help),
        "new" => parse_new,
        "import" => |words| words.exactly().map(|[world, file]| Command::Import { world: world.into(), file: file.into() }),
        "info" => info::parse,
        "serve" => serve::parse,
        "export" => export::parse,
        "users" => users::parse,
        "password" => users::parse_password,
        _ => return None,
    };
    let read = |mut words: Words| {
        let language = words.value("--lang")?.map(|code| i18n::Language::from_code(&code).ok_or("--lang en|fr")).transpose()?;
        Ok((parse(words)?, language))
    };
    Some(read(words))
}

fn parse_new(mut words: Words) -> Result<Command, String> {
    let (name, owner) = (words.value("--name")?, words.value("--owner")?);
    let base = if words.flag("--land") { Base::Land } else { Base::Ocean };
    let [world] = words.exactly()?;
    Ok(Command::New { world: world.into(), name, base, owner })
}

type Outcome = Result<(), Box<dyn std::error::Error>>;

pub fn run(command: Command) -> ExitCode {
    let outcome = match command {
        Command::New { world, name, base, owner } => create(&world, name, base, owner).map(|_| println!("{}", tr!("{path} was created", path = world.display()))),
        Command::Import { world, file } => import(&world, &file),
        Command::Info { world } => info::run(&world),
        Command::Serve(serve) => serve::run(serve),
        Command::Export(export) => export::run(export),
        Command::Users { world, change } => users::run(world, change),
        Command::Help => {
            println!("{}\n{}", crate::USAGE, usage());
            Ok(())
        }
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
    let made = if is_new { Some(create(path, None, Base::Ocean, None)?) } else { None };
    // nobody may open it before it is full
    let _claim = crate::claim::claim(path)?;
    let world = match made {
        Some(world) => world,
        None => World::open(path)?,
    };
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

/// Progress is for someone who watches, not for a log.
fn is_watched() -> bool {
    std::io::stdout().is_terminal()
}

/// Writes how much is done over what it wrote before.
fn show_progress() -> impl FnMut(&str, f32) {
    let mut shown = None;
    move |step, done| {
        let now = (step.to_string(), (done * 100.0) as u32);
        if is_watched() && shown.as_ref() != Some(&now) {
            print!("\r{} {:3} %    ", now.0, now.1);
            let _ = std::io::stdout().flush();
            shown = Some(now);
        }
    }
}

fn import(path: &Path, file: &Path) -> Outcome {
    let mut show = show_progress();
    let report = fill(path, file, &mut |step, done| {
        show(step_name(step), done);
        true
    });
    if is_watched() {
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
pub fn cache_folder() -> Option<PathBuf> {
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

/// A style of the program, by its name, or one in a file, with the icons it comes with; None: there is no such option. Lines of the file that
/// cannot be used are shown, and left out.
fn read_style(file: Option<&str>) -> Result<(Option<Style>, Icons), Box<dyn std::error::Error>> {
    let icons = Icons::default();
    let Some(file) = file else { return Ok((None, icons)) };
    if let Some((_, style)) = map::built_in_styles().into_iter().find(|style| style.0 == file) {
        return Ok((Some(style), icons));
    }
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let (StyleFile { style, drawings }, errors) = StyleFile::parse(&text);
    errors.iter().for_each(|error| eprintln!("{file}: {error}"));
    if style.rules().is_empty() {
        return Err(tr!("{path} is not a map style", path = file).into());
    }
    for (name, svg) in &drawings {
        match map::simplified(svg.as_bytes()) {
            Ok(svg) => icons.add_own(name, &svg),
            Err(problem) => eprintln!("{file}: {name}: {problem}"),
        }
    }
    Ok((Some(style), icons))
}

/// Asked twice to someone who types it; the first line of the standard input otherwise.
fn new_password(user: &str) -> Result<String, Box<dyn std::error::Error>> {
    let password = read_secret(&tr!("New password for {name}: ", name = user))?;
    if std::io::stdin().is_terminal() && read_secret(tr!("Once more: "))? != password {
        return Err(tr!("the two passwords are different").into());
    }
    Ok(password)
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
    use server::{Limits, Options, Reach};
    use store::{Right, Rights, Role};

    fn read(line: &str) -> Option<Result<Command, String>> {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        parse(&words).map(|parsed| parsed.map(|parsed| parsed.0))
    }

    #[test]
    fn commands_are_read() {
        assert_eq!(read("new w.landleft --name Bréval --land --owner mvan"), Some(Ok(Command::New { world: "w.landleft".into(), name: Some("Bréval".into()), base: Base::Land, owner: Some("mvan".into()) })));
        assert_eq!(read("import w.landleft a.osm.pbf"), Some(Ok(Command::Import { world: "w.landleft".into(), file: "a.osm.pbf".into() })));
        assert_eq!(read("info w.landleft"), Some(Ok(Command::Info { world: "w.landleft".into() })));
        assert_eq!((read("help"), read("--help")), (Some(Ok(Command::Help)), Some(Ok(Command::Help))));
        for window in ["", "--welcome", "--lang fr", "world.landleft"] {
            assert_eq!(read(window), None, "{window}");
        }
        // an option of another command, a missing or superfluous word
        for wrong in ["new", "new a b", "import a", "serve a --land", "serve a --port x", "serve a --style", "serve a --port", "serve a --port 70000", "password a", "password a b c", "new a --lang xx", "info", "info a --port 1"] {
            assert!(matches!(read(wrong), Some(Err(_))), "{wrong}");
        }
    }

    #[test]
    fn a_server_is_described() {
        let usual = serve::Serve { world: "w.landleft".into(), options: Options::default(), style: None, certificate: None, cores: None, tile_memory: None };
        assert_eq!(read("serve w.landleft"), Some(Ok(Command::Serve(usual.clone()))));
        let line = "serve --network --open-reading --port 81 --style my.style w.landleft --certificate c.pem --key k.pem --cores 2 --tile-memory 64 --max-area 1.5 --max-nodes 9";
        let options = Options { port: 81, reach: Reach::Network, open_reading: true, limits: Limits { area: 1.5, nodes: 9 } };
        let expected = serve::Serve { options, style: Some("my.style".into()), certificate: Some(("c.pem".into(), "k.pem".into())), cores: Some(2), tile_memory: Some(64), ..usual };
        assert_eq!(read(line), Some(Ok(Command::Serve(expected))));
        for wrong in ["--open-reading", "--certificate c.pem", "--key k.pem", "--cores 0", "--max-area -1", "--max-nodes 0", "--tile-memory much"] {
            assert!(matches!(read(&format!("serve w.landleft {wrong}")), Some(Err(_))), "{wrong}");
        }
    }

    #[test]
    fn an_export_is_known_by_the_name_of_its_file() {
        let export = |line: &str| match read(&format!("export w.landleft {line}")) {
            Some(Ok(Command::Export(export))) => Ok(export),
            Some(Err(e)) => Err(e),
            other => panic!("{other:?}"),
        };
        let ending = |line: &str| export(line).map(|export| export.choices.format().extension);
        assert_eq!([ending("a.b/tiles/"), ending("Town.MBTiles"), ending("v1.2.pmtiles")], [Ok(None), Ok(Some("mbtiles")), Ok(Some("pmtiles"))]);
        let all = export("t.pmtiles --what tiles --zoom 3-12 --fine --area -1.5,43,4,44.25 --style night --estimate").unwrap();
        assert_eq!((all.choices.first_zoom, all.choices.last_zoom, all.choices.scale), (3, 12, 2));
        assert_eq!((all.area, all.style.as_deref(), all.is_estimate), (Some([-1.5, 43.0, 4.0, 44.25]), Some("night"), true));
        let vector = export("t.pmtiles --shortbread").unwrap().choices;
        assert!(vector.kind().word == "vector" && vector.is_shortbread);
        assert_eq!(export("t.pmtiles --zoom 7").unwrap().choices.first_zoom, 7);
        for wrong in ["", "t.zip", "t.pmtiles --what nothing", "t.pmtiles --zoom 5-3", "t.pmtiles --zoom 0-21", "t.pmtiles --area 1,2,3", "t.pmtiles --area 4,43,3,44", "t.pmtiles --area 1,-91,3,44"] {
            assert!(export(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn accounts_are_named() {
        use users::Change;
        let users = |line: &str| match read(&format!("users w.landleft {line}")) {
            Some(Ok(Command::Users { change, .. })) => Ok(change),
            Some(Err(e)) => Err(e),
            other => panic!("{other:?}"),
        };
        assert_eq!(users(""), Ok(None));
        assert_eq!(users("add alice"), Ok(Some(Change::Add("alice".into(), Role::Editor))));
        assert_eq!(users("add alice --role viewer"), Ok(Some(Change::Add("alice".into(), Role::Viewer))));
        assert_eq!(users("role alice owner"), Ok(Some(Change::Role("alice".into(), Role::Owner))));
        assert_eq!((users("disable alice"), users("enable alice")), (Ok(Some(Change::Disable("alice".into(), true))), Ok(Some(Change::Disable("alice".into(), false)))));
        assert_eq!(read("password w.landleft alice"), Some(Ok(Command::Users { world: "w.landleft".into(), change: Some(Change::Password("alice".into())) })));
        let rights = |ticks: &[Right]| ticks.iter().fold(Rights::NONE, |rights, &right| rights.with(right, true));
        assert_eq!(users("rights alice styles,map"), Ok(Some(Change::Rights("alice".into(), rights(&[Right::Map, Right::Styles])))));
        assert_eq!(users("rights alice none"), Ok(Some(Change::Rights("alice".into(), Rights::NONE))));
        for wrong in ["add", "rights alice", "rights alice map,ownership", "remove alice", "role alice", "role alice king", "add alice --role king", "disable alice --role owner"] {
            assert!(users(wrong).is_err(), "{wrong}");
        }
    }
}
