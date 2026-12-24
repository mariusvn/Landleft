//! Compare: a vertical line to drag across the map, each side of which shows something else.

pub mod xyz;

use crate::action::Action;
use crate::afar_map::{self, AfarMap};
use crate::app::App;
use crate::map_ui::{self, Near, Pictures, Wanted};
use crate::open_world::OpenWorld;
use crate::timeline::date_text;
use crate::tool::Tool;
use crate::view::MapView;
use crate::world_styles::WorldStyle;
use egui::{pos2, vec2, Align2, Context, Id, Painter, Rect, Sense, Stroke, StrokeKind, Ui};
use i18n::tr;
use map::{Engine, Fonts, Icons, MapLook, Style, TileLimits, Tiles};
use session::News;
use std::sync::Arc;
use std::thread::JoinHandle;
use store::{Millis, Revision, World};
use ui::icons::{self, icon};
use ui::theme;

/// A second map takes less room than the one of the window.
const MEMORY: u64 = 256 << 20;
/// Dates to choose from: the last ones.
const DATES: usize = 200;

pub const TOOL: Tool = Tool {
    on_map: |app, ui, _, view| app.compare(ui, view),
    frame: |app, _| {
        if app.mode != Action::ModeCompare || app.world.is_none() {
            app.close_compare();
        }
    },
    on_world: |app, _| {
        app.close_compare();
        app.tools.compare = State::default();
    },
    on_news: |app, news| {
        if *news == News::StartAgain {
            for map in app.tools.compare.sides.iter_mut().filter_map(|side| side.map.as_mut()) {
                if let OtherSource::Afar(map) = &mut map.source {
                    map.start_again();
                }
            }
        }
    },
    is_busy: |app| app.mode == Action::ModeCompare && app.tools.compare.sides.iter().any(Side::is_busy),
    ..Tool::NONE
};

/// What a side shows.
#[derive(Clone, PartialEq, Debug, Default)]
enum Shown {
    /// What the window shows out of this mode.
    #[default]
    Window,
    /// The style of the window, as others receive it.
    Published,
    /// Another style of the world, by its word.
    Style(String),
    /// The world after an upload.
    Past(Revision),
    /// Another map, at the address that was typed.
    Xyz,
}

#[derive(Default)]
struct Side {
    shown: Shown,
    map: Option<OtherMap>,
    xyz: Option<xyz::Layer>,
    /// Being typed.
    address: String,
}

/// Pictures of the same world, in another style or at another date.
struct OtherMap {
    source: OtherSource,
    pictures: Pictures,
    failure: Option<String>,
}

enum OtherSource {
    Near(OtherTiles),
    Afar(AfarMap),
}

struct OtherTiles {
    opening: Option<JoinHandle<store::Result<Tiles>>>,
    tiles: Option<Tiles>,
    wanted: Wanted,
    /// What `tiles` was last told to show, and `WorldStyles::version` then.
    told: Option<(Shown, u64)>,
}

pub struct State {
    sides: [Side; 2],
    /// Where the line is, from 0 to 1.
    line: f32,
    is_open: bool,
}

impl Default for State {
    fn default() -> State {
        State { sides: Default::default(), line: 0.5, is_open: false }
    }
}

impl Side {
    fn is_busy(&self) -> bool {
        self.map.as_ref().is_some_and(|map| map.failure.is_none() && map.pictures.is_busy()) || self.xyz.as_ref().is_some_and(xyz::Layer::is_busy)
    }
}

impl OtherMap {
    /// `side`: 0 or 1.
    fn open(side: usize, world: &OpenWorld, engine: Option<Arc<Engine>>, ctx: &Context) -> OtherMap {
        let source = match &world.here {
            Some(here) => OtherSource::Near(OtherTiles::open(&here.world, here.tiles.icons(), engine, ctx)),
            // the first one is that of the window
            None => OtherSource::Afar(AfarMap::new(side as u8 + 1, ctx)),
        };
        OtherMap { source, pictures: Pictures::default(), failure: None }
    }

    fn draw(&mut self, shown: &Shown, world: &OpenWorld, painter: &Painter, view: &MapView) {
        let (style, is_published, at) = to_show(shown, world);
        let look = MapLook { is_draft: style.draft.is_some() && !is_published, ..style.look(at) };
        let style = style.published.as_ref().filter(|_| is_published).unwrap_or(style.style());
        let background = world.background_of(style);
        match &mut self.source {
            OtherSource::Near(near) => match near.show(shown, style, at, world.styles.version) {
                Ok(true) => {
                    if let Some(tiles) = &near.tiles {
                        self.pictures.draw(&mut Near::new(tiles, &mut near.wanted), painter, view, background);
                    }
                }
                Ok(false) => {}
                Err(e) => self.failure = Some(e),
            },
            OtherSource::Afar(map) => {
                if let Some(remote) = world.session.afar() {
                    self.pictures.draw(&mut afar_map::Shown { map, remote, look }, painter, view, background);
                }
            }
        }
    }
}

impl OtherTiles {
    fn open(world: &Arc<World>, icons: &Icons, engine: Option<Arc<Engine>>, ctx: &Context) -> OtherTiles {
        let (world, icons, ctx) = (world.clone(), icons.clone(), ctx.clone());
        // fonts and files are read: not for the window's thread
        let opening = std::thread::spawn(move || {
            let limits = TileLimits { file: if cfg!(test) { None } else { crate::command::tile_file() }, memory: MEMORY, ..Default::default() };
            let tiles = Tiles::with(world, None, Fonts::usual(), icons, limits);
            if let Ok(tiles) = &tiles {
                tiles.draw_window_with(engine);
                tiles.on_picture({
                    let ctx = ctx.clone();
                    move || ctx.request_repaint()
                });
            }
            ctx.request_repaint();
            tiles
        });
        OtherTiles { opening: Some(opening), tiles: None, wanted: Wanted::default(), told: None }
    }

    /// Makes it show that. False: it is still being opened.
    fn show(&mut self, shown: &Shown, style: &Style, at: Option<Revision>, version: u64) -> Result<bool, String> {
        if let Some(opening) = self.opening.take_if(|opening| opening.is_finished()) {
            match opening.join() {
                Ok(tiles) => self.tiles = Some(tiles.map_err(|e| e.to_string())?),
                Err(_) => return Err(tr!("an unexpected error").into()),
            }
        }
        let Some(tiles) = &self.tiles else { return Ok(false) };
        let told = (shown.clone(), version);
        if self.told.as_ref() != Some(&told) {
            tiles.show_style(Some(style.clone()));
            if self.told.as_ref().is_none_or(|before| before.0 != told.0) {
                tiles.show_at(at).map_err(|e| e.to_string())?;
            }
            self.told = Some(told);
        }
        Ok(true)
    }
}

/// The style and the date of a map of this world; true: as others receive this style.
fn to_show<'a>(shown: &Shown, world: &'a OpenWorld) -> (&'a WorldStyle, bool, Option<Revision>) {
    let window = world.styles.shown();
    match shown {
        Shown::Published => (window, true, world.past),
        Shown::Style(word) => (world.styles.all().iter().find(|style| style.word == *word).unwrap_or(window), false, world.past),
        Shown::Past(revision) => (window, false, Some(*revision)),
        Shown::Window | Shown::Xyz => (window, false, world.past),
    }
}

fn label(shown: &Shown, world: &OpenWorld) -> String {
    let styles = &world.styles;
    let date = |revision: Revision| world.content.uploads.iter().find(|upload| upload.0 == revision).map(|upload| date_text(upload.1)).unwrap_or_default();
    match shown {
        Shown::Window if styles.shown().draft.is_some() => tr!("My changes").into(),
        Shown::Window => world.past.map_or_else(|| tr!("Style: {name}", name = styles.shown().label()), date),
        Shown::Published => tr!("As published").into(),
        Shown::Style(word) => tr!("Style: {name}", name = styles.all().iter().find(|style| style.word == *word).map_or(word.as_str(), |style| style.label())),
        Shown::Past(revision) => date(*revision),
        Shown::Xyz => tr!("Another map").into(),
    }
}

/// What answers the most likely question when the mode starts.
fn first_sides(world: &OpenWorld, before: [Shown; 2]) -> [Shown; 2] {
    let styles = &world.styles;
    if styles.shown().draft.is_some() && styles.shown().published.is_some() {
        [Shown::Published, Shown::Window]
    } else if before[0] != before[1] && !before.contains(&Shown::Published) {
        before
    } else {
        let other = styles.all().iter().find(|style| style.word != styles.shown().word).map(|style| style.word.clone());
        [Shown::Window, other.map_or(Shown::Window, Shown::Style)]
    }
}

impl App {
    fn close_compare(&mut self) {
        self.tools.compare.is_open = false;
        let maps: Vec<OtherMap> = self.tools.compare.sides.iter_mut().filter_map(|side| side.map.take()).collect();
        self.tools.compare.sides.iter_mut().for_each(|side| side.xyz = None);
        self.let_go(maps);
    }

    /// Closing a map waits for the pictures being drawn: not for the window's thread.
    fn let_go(&mut self, mut maps: Vec<OtherMap>) {
        if let Some(remote) = self.world.as_ref().and_then(|world| world.session.afar()) {
            for map in &mut maps {
                if let OtherSource::Afar(map) = &mut map.source {
                    map.close(remote);
                }
            }
        }
        if !maps.is_empty() {
            self.closing.push(std::thread::spawn(move || drop(maps)));
        }
    }

    fn compare(&mut self, ui: &mut Ui, view: &MapView) {
        if self.mode != Action::ModeCompare {
            return;
        }
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.compare;
        if !state.is_open {
            state.is_open = true;
            let sides = first_sides(world, state.sides.each_ref().map(|side| side.shown.clone()));
            for (side, shown) in state.sides.iter_mut().zip(sides) {
                side.shown = shown;
            }
            self.status = Some((tr!("Drag the line to compare. Esc to leave.").into(), false));
        }
        let x = (view.rect.left() + state.line * view.rect.width()).round();
        let halves = [Rect::from_min_max(view.rect.min, pos2(x, view.rect.bottom())), Rect::from_min_max(pos2(x, view.rect.top()), view.rect.max)];
        let ctx = ui.ctx().clone();
        let mut gone = Vec::new();
        for (at, (side, half)) in state.sides.iter_mut().zip(halves).enumerate() {
            if matches!(side.shown, Shown::Window | Shown::Xyz) {
                gone.extend(side.map.take());
            }
            side.draw(at, ui, world, self.tools.card.engine(), view, half);
        }
        map_ui::corners(&ui.painter_at(view.rect), world, view);

        // the line, and something to hold it by
        ui.painter_at(view.rect).vline(x, view.rect.y_range(), Stroke::new(2.0_f32, theme::STATUS));
        let handle = Rect::from_center_size(pos2(x, view.rect.center().y), vec2(28.0, 28.0));
        let held = Rect::from_x_y_ranges(x - 5.0..=x + 5.0, view.rect.y_range()).intersect(view.rect);
        let response = ui.interact(held, Id::new("compare_line"), Sense::drag()) | ui.interact(handle, Id::new("compare_handle"), Sense::drag());
        let is_held = response.hovered() || response.dragged();
        ui.painter().rect(handle, 3.0, if is_held { theme::HOVER } else { theme::BAR }, Stroke::new(1.0_f32, theme::HOVER_BORDER), StrokeKind::Inside);
        icons::paint(ui, icon!("chevron-left"), handle.center() - vec2(5.0, 0.0), 12.0, theme::ICON);
        icons::paint(ui, icon!("chevron-right"), handle.center() + vec2(5.0, 0.0), 12.0, theme::ICON);
        if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
            state.line = ((at.x - view.rect.left()) / view.rect.width()).clamp(0.02, 0.98);
            ctx.request_repaint();
        }
        response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);

        let [left, right] = &mut state.sides;
        left.choice(ui, world, tr!("Left"), Align2::LEFT_TOP, view.rect);
        right.choice(ui, world, tr!("Right"), Align2::RIGHT_TOP, view.rect);
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) && ctx.memory(|memory| memory.focused().is_none()) && !egui::Popup::is_any_open(&ctx) {
            self.mode = Action::ModeInspect;
            self.status = None;
        }
        self.let_go(gone);
    }
}

impl Side {
    /// `at`: 0 on the left, 1 on the right.
    fn draw(&mut self, at: usize, ui: &Ui, world: &OpenWorld, engine: Option<Arc<Engine>>, view: &MapView, half: Rect) {
        let ctx = ui.ctx();
        let painter = ui.painter_at(half);
        // the map of the window is already there
        if self.shown == Shown::Xyz {
            painter.rect_filled(half, 0.0, theme::MAP_BG);
            if let Some(xyz) = &mut self.xyz {
                xyz.draw(ctx, &painter, view);
            }
        } else if self.shown != Shown::Window {
            painter.rect_filled(half, 0.0, theme::MAP_BG);
            self.map.get_or_insert_with(|| OtherMap::open(at, world, engine, ctx)).draw(&self.shown, world, &painter, view);
        }
        if self.shown != Shown::Xyz {
            self.xyz = None;
        }
    }

    /// The box in a corner that says what the side shows, and lets it be changed.
    fn choice(&mut self, ui: &mut Ui, world: &OpenWorld, name: &str, corner: Align2, map: Rect) {
        let place = corner.pos_in_rect(&map.shrink(12.0));
        let area = egui::Area::new(Id::new(("compare_side", name))).order(egui::Order::Middle).constrain_to(map).pivot(corner).fixed_pos(place);
        area.show(ui.ctx(), |ui| {
            let frame = egui::Frame::new().fill(theme::BAR).stroke(Stroke::new(1.0_f32, theme::GROUP_SEP)).corner_radius(3).inner_margin(egui::Margin::symmetric(10, 6));
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(name);
                    let list = egui::ComboBox::from_id_salt("shown").width(150.0).height(420.0).selected_text(label(&self.shown, world));
                    list.show_ui(ui, |ui| self.choices(ui, world));
                });
                if self.shown == Shown::Xyz {
                    self.address_field(ui);
                }
                let failure = self.map.as_ref().and_then(|map| map.failure.as_ref()).or(self.xyz.as_ref().and_then(|xyz| xyz.failure.as_ref()));
                if let Some(failure) = failure {
                    ui.set_max_width(320.0);
                    ui.colored_label(theme::ERROR, failure);
                }
            });
        });
    }

    fn choices(&mut self, ui: &mut Ui, world: &OpenWorld) {
        let styles = &world.styles;
        let mut choice = |ui: &mut Ui, shown: Shown| {
            let label = label(&shown, world);
            ui.selectable_value(&mut self.shown, shown, label);
        };
        choice(ui, Shown::Window);
        if styles.shown().draft.is_some() && styles.shown().published.is_some() {
            choice(ui, Shown::Published);
        }
        for style in styles.all().iter().filter(|style| style.word != styles.shown().word) {
            choice(ui, Shown::Style(style.word.clone()));
        }
        choice(ui, Shown::Xyz);
        let uploads: &[(Revision, Millis)] = &world.content.uploads;
        if uploads.len() > 1 {
            ui.separator();
            // the last one is the present
            for (revision, _) in uploads.iter().rev().skip(1).take(DATES) {
                choice(ui, Shown::Past(*revision));
            }
        }
    }

    fn address_field(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut self.address).font(egui::TextStyle::Monospace).hint_text("https://example.org/{z}/{x}/{y}.png").desired_width(250.0);
            let response = ui.add(field);
            let checked = xyz::check(self.address.trim());
            let is_asked = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let button = ui.add_enabled(checked.is_ok(), egui::Button::new(tr!("Show"))).on_disabled_hover_text(checked.err().unwrap_or_default());
            if checked.is_ok() && (is_asked || button.clicked()) {
                self.xyz = Some(xyz::Layer::new(self.address.trim().into(), None, ui.ctx()));
            }
        });
    }
}
