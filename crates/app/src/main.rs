// Release builds are a Windows GUI program: no console window opens with them (debug builds keep theirs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action;
mod activity_log;
mod addresses;
mod afar_map;
mod app;
mod card;
mod claim;
mod closing;
mod command;
mod compare;
mod connect;
mod connection;
mod dictionary;
mod editor;
mod export;
mod find;
mod follow;
mod french;
mod guide;
mod job;
mod join;
mod live;
mod logins;
mod lore;
#[cfg(target_os = "macos")]
mod mac;
mod map_image;
mod map_ui;
mod measure;
mod my_password;
mod navigation;
mod network;
mod new_world;
mod object;
mod object_panel;
mod open_world;
#[cfg(target_os = "macos")]
mod opened_files;
mod outline;
mod palette_panel;
mod panels;
mod pick;
mod problems;
mod reading;
mod restore;
mod rule_panel;
mod samples;
mod saved_views;
mod scale_helper;
mod search;
mod serving;
mod style_panel;
mod styling;
mod textures;
mod tile_grid;
mod timeline;
mod tool;
mod tray;
mod unsent;
mod users;
mod view;
mod welcome;
mod world_panels;
mod world_properties;
mod world_styles;

use std::collections::HashMap;
use std::path::PathBuf;
use ui::startup;

/// From the `VERSION` file at the root of the repository (bumped at each release).
const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

#[derive(Default)]
pub struct Args {
    /// The world to open: a file, or the address of a host.
    world: Option<PathBuf>,
    /// Zoom, latitude and longitude to show it at (visual checks).
    view: Option<[f64; 3]>,
    /// Draw the window, save a PNG of it and quit (visual checks).
    screenshot: Option<PathBuf>,
    /// Synthetic input (see `ui::automation`).
    script: Option<String>,
    /// Actions to run at start (names of keymap.txt).
    exec: Vec<String>,
    size: Option<[f32; 2]>,
    /// Show the welcome card in an automated run; it stays off there otherwise.
    welcome: bool,
    language: Option<i18n::Language>,
}

const USAGE: &str = "usage: landleft [world.landleft | http://host:8080] [--view zoom/lat/lon] [--lang en|fr] [--size WxH] [--screenshot out.png] [--script \"click 10 10; key F11\"] [--exec Action,Action] [--welcome]";

fn parse_args(mut words: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or(format!("{word}: value expected"));
        match word.as_str() {
            "--screenshot" => args.screenshot = Some(value()?.into()),
            "--script" => args.script = Some(value()?),
            "--exec" => args.exec = value()?.split(',').map(str::to_string).collect(),
            "--lang" => args.language = Some(i18n::Language::from_code(&value()?).ok_or("--lang en|fr")?),
            "--view" => {
                let numbers: Vec<f64> = value()?.split('/').filter_map(|number| number.parse().ok()).collect();
                args.view = Some(numbers.try_into().ok().filter(|view: &[f64; 3]| (0.0..=view::LAST_ZOOM).contains(&view[0])).ok_or("--view 14/43.41/3.7")?);
            }
            "--welcome" => args.welcome = true,
            "--size" => {
                let size = value()?;
                let (width, height) = size.split_once('x').ok_or("--size 1600x960")?;
                args.size = Some([width.parse().map_err(|_| "--size: bad width")?, height.parse().map_err(|_| "--size: bad height")?]);
            }
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            _ if args.world.is_some() => return Err("only one world".into()),
            _ => args.world = Some(word.into()),
        }
    }
    Ok(args)
}

fn main() -> std::process::ExitCode {
    // started from a terminal: print there; started from the Start menu: nothing to attach to
    #[cfg(all(windows, not(debug_assertions)))]
    // SAFETY: plain Win32 call without pointers
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
    // an AppImage starts its program from inside itself, and says where the user was
    if let Some(directory) = std::env::var_os("OWD").filter(|_| std::env::var_os("APPIMAGE").is_some()) {
        let _ = std::env::set_current_dir(directory);
    }
    env_logger::init();
    osm::set_program(osm::Program { name: "landleft", version: VERSION, description: "Your own OpenStreetMap server" });
    i18n::add_french(french::CATALOGS);
    let refuse = |e: String| -> ! {
        eprintln!("landleft: {e}\n{USAGE}\n{}", command::usage());
        std::process::exit(2);
    };
    let words: Vec<String> = std::env::args().skip(1).collect();
    let saved_language = |settings: &HashMap<String, String>| settings.get("language").and_then(|code| i18n::Language::from_code(code));
    if let Some(parsed) = command::parse(&words) {
        let (command, language) = parsed.unwrap_or_else(|e| refuse(e));
        i18n::set_language(language.or_else(|| saved_language(&startup::saved_settings())).unwrap_or_default());
        return command::run(command);
    }
    let args = parse_args(words.into_iter()).unwrap_or_else(|e| refuse(e));
    let automated = args.screenshot.is_some() || args.script.is_some();
    let settings = if automated { Default::default() } else { startup::saved_settings() };
    // before any text is drawn, the native loading card included; the first call wins
    i18n::set_language(args.language.or(saved_language(&settings)).unwrap_or_default());
    let window = startup::MainWindow {
        icon: include_bytes!("../../../assets/landleft-256.png"),
        logo: welcome::LOGO,
        size: args.size.unwrap_or([1500.0, 950.0]),
        min_size: [800.0, 500.0],
        splash: !automated,
        automated,
    };
    #[cfg(target_os = "macos")]
    opened_files::listen();
    match eframe::run_native("landleft", startup::options(window, &settings), Box::new(move |cc| Ok(Box::new(app::App::new(cc, args))))) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("landleft: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_command_line() {
        let parse = |line: &str| parse_args(line.split_whitespace().map(str::to_string));
        let args = parse("--size 1600x960 --lang fr --exec LayoutStyle,Shortcuts").unwrap();
        assert_eq!((args.size, args.language, args.exec.len()), (Some([1600.0, 960.0]), Some(i18n::Language::French), 2));
        assert!(parse("--size 1600").is_err() && parse("--lang xx").is_err() && parse("--screenshot").is_err() && parse("a.landleft b.landleft").is_err() && parse("--word").is_err());
        let args = parse("w.landleft --view 14.5/43.41/-3.7").unwrap();
        assert_eq!((args.world, args.view), (Some("w.landleft".into()), Some([14.5, 43.41, -3.7])));
        assert!(parse("--view 14/43").is_err() && parse("--view 30/0/0").is_err() && parse("--view a/0/0").is_err());
    }
}
