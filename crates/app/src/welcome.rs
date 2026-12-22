//! The welcome card: how to start, and the last worlds.

use crate::action::Action;
use crate::app::App;
use i18n::tr;
use ui::icons::icon;
use ui::splash::{self, Card, Choice, StartItem, Welcome};

pub const LOGO: egui::ImageSource<'static> = egui::include_image!("../../../assets/landleft.svg");

/// Picture behind the title: a coast drawn by the trials' engine.
pub fn load_backdrop(ctx: &egui::Context) -> egui::TextureHandle {
    let picture = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/welcome.png")).expect("embedded picture");
    let image = egui::ColorImage::from_rgba_unmultiplied([picture.width as usize, picture.height as usize], &picture.rgba);
    ctx.load_texture("welcome", image, egui::TextureOptions::LINEAR)
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(backdrop) = &app.welcome else { return };
    let start = |action: Action, label| StartItem {
        icon: action.icon().unwrap_or(icon!("open")),
        label,
        shortcut: app.keymap.text(ctx, action),
        choice: action,
        unavailable: app.unavailable(action),
    };
    let welcome = Welcome {
        starts: vec![start(Action::NewWorld, tr!("New World…")), start(Action::OpenWorld, tr!("Open World…")), start(Action::Import, tr!("Import .osm or .pbf…"))],
        backdrop: Some(backdrop.id()),
        recent_heading: tr!("Recent worlds"),
        no_recent: tr!("No recent worlds"),
        recent_files: &app.recent_worlds,
        recent_icon: icon!("database"),
        hide_extension: true,
        links: &[(tr!("Release notes"), "https://github.com/mariusvn/Landleft/releases"), (tr!("Report a bug"), "https://github.com/mariusvn/Landleft/issues")],
        show_at_startup: &mut app.welcome_at_start,
    };
    match splash::show(ctx, &LOGO, Card::Welcome(welcome)) {
        Some(Choice::Start(action)) => app.pending.push(action),
        Some(Choice::OpenRecent(path)) => app.open_file(ctx, &path),
        Some(Choice::Dismiss) => {}
        None => return,
    }
    app.welcome = None;
}
