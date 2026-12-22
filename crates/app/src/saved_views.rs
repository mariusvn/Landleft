//! The Saved views panel: places with a small picture that follows the style, to see what a change does elsewhere.

use crate::app::App;
use crate::map_ui::picture_scale;
use crate::panels::Panel;
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{lat_lon, spot_of, MapView, LAST_ZOOM};
use egui::{pos2, vec2, ColorImage, Context, Id, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use i18n::tr;
use map::{Fonts, Icons, Painter, Style, View};
use store::{Base, Revision, SavedView, Sights, World};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

const PICTURE: Vec2 = vec2(216.0, 112.0);
const CAPTION_HEIGHT: f32 = 24.0;

pub const TOOL: Tool = Tool {
    panels: &[Panel::SavedViews],
    panel: |app, ui, _| app.saved_views_panel(ui),
    note: |app, _| if app.styles().is_some_and(|styles| styles.shown().draft.is_some()) { tr!("drawn with the draft").into() } else { String::new() },
    frame: |app, ctx| app.follow_saved_views(ctx),
    on_world: |app, _| {
        // reading fonts takes time: the painter is for all worlds
        let painter = std::mem::take(&mut app.tools.saved_views.painter);
        app.tools.saved_views = State { painter, ..Default::default() };
        app.read_saved_views();
    },
    is_busy: |app| {
        let state = &app.tools.saved_views;
        state.finding.is_running() || state.drawing.is_running() || state.saving.is_running()
    },
    ..Tool::NONE
};

/// All that decides what a picture looks like.
#[derive(Clone, PartialEq, Debug)]
struct Look {
    /// `WorldStyles::version`.
    style: u64,
    revision: Revision,
    scale: u32,
}

struct Card {
    view: SavedView,
    picture: Option<TextureHandle>,
    drawn: Option<Look>,
}

struct Drawn {
    painter: Painter,
    view: SavedView,
    look: Look,
    picture: store::Result<ColorImage>,
}

#[derive(Default)]
pub struct State {
    /// None while they are only suggested.
    is_kept: bool,
    cards: Vec<Card>,
    /// Looked for once: a world that has just been read has the same places.
    was_searched: bool,
    finding: Reading<store::Result<Sights>>,
    painter: Option<Painter>,
    drawing: Reading<Drawn>,
    saving: Reading<Result<(), String>>,
    /// Changed since the last writing.
    is_dirty: bool,
    /// The card whose name is being typed.
    renaming: Option<(usize, String)>,
}

enum Change {
    GoTo(usize),
    Rename(usize, String),
    Delete(usize),
    Add,
}

/// The rectangle of the world around a view that fits in a picture.
fn picture_view(view: &SavedView, scale: u32) -> View {
    let zoom = view.zoom.round().clamp(0.0, store::LAST_ZOOM as f64) as u8;
    let side = map::TILE << zoom;
    let center = spot_of(view.lat, view.lon).map(|axis| axis * side as f64);
    let (width, height) = ((PICTURE.x as u32).min(side), (PICTURE.y as u32).min(side));
    let start = |center: f64, length: u32| ((center - length as f64 / 2.0).max(0.0) as u32).min(side - length);
    View { zoom, left: start(center[0], width), top: start(center[1], height), width, height, scale }
}

fn draw(painter: &mut Painter, world: &World, style: &Style, base: Base, view: View) -> store::Result<ColorImage> {
    let mut shapes = Vec::new();
    world.read()?.shapes(view.frame(style), view.zoom, None, &mut |shape| {
        shapes.push(shape);
        Ok(())
    })?;
    let image = painter.draw(style, base, view, &shapes, 1);
    Ok(ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba))
}

/// Those a world gets before anyone chooses: a style must hold in all of them.
fn suggested(sights: &Sights, whole: Option<[crate::view::Spot; 2]>) -> Vec<SavedView> {
    let at = |name: &str, zoom: f64, place: Option<[f64; 2]>| place.map(|[lat, lon]| SavedView { name: name.into(), zoom, lat, lon });
    let around = whole.map(|corners| {
        let mut view = MapView::whole_world(Rect::from_min_size(egui::Pos2::ZERO, PICTURE));
        view.fit(corners);
        let (lat, lon) = lat_lon(view.center);
        SavedView { name: tr!("Whole world").into(), zoom: view.zoom.floor(), lat, lon }
    });
    [at(tr!("Densest place"), 16.0, sights.densest), at(tr!("Coast"), 12.0, sights.coast), at(tr!("Large crossing"), 13.0, sights.crossing), around].into_iter().flatten().collect()
}

impl App {
    fn read_saved_views(&mut self) {
        let Some(world) = &self.world else { return };
        match world.world.read().and_then(|snapshot| snapshot.saved_views()) {
            Ok(Some(views)) => {
                self.tools.saved_views.is_kept = true;
                self.tools.saved_views.cards = views.into_iter().map(|view| Card { view, picture: None, drawn: None }).collect();
            }
            Ok(None) => {}
            Err(e) => self.status = Some((e.to_string(), true)),
        }
    }

    fn is_saved_views_shown(&self) -> bool {
        let panel = self.layouts[self.layout as usize].state(Panel::SavedViews as usize);
        panel.open && !panel.collapsed
    }

    fn follow_saved_views(&mut self, ctx: &Context) {
        let is_shown = self.is_saved_views_shown();
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.saved_views;
        if let Some(sights) = state.finding.finished() {
            match sights {
                Ok(sights) if !state.is_kept => state.cards = suggested(&sights, world.content.area).into_iter().map(|view| Card { view, picture: None, drawn: None }).collect(),
                Ok(_) => {}
                Err(e) => log::error!("places to suggest: {e}"),
            }
        }
        if let Some(drawn) = state.drawing.finished() {
            state.painter = Some(drawn.painter);
            if let Some(card) = state.cards.iter_mut().find(|card| (card.view.zoom, card.view.lat, card.view.lon) == (drawn.view.zoom, drawn.view.lat, drawn.view.lon) && card.drawn.as_ref() != Some(&drawn.look)) {
                card.drawn = Some(drawn.look);
                match drawn.picture {
                    Ok(image) => match &mut card.picture {
                        Some(texture) => texture.set(image, TextureOptions::LINEAR),
                        None => card.picture = Some(ctx.load_texture("saved view", image, TextureOptions::LINEAR)),
                    },
                    Err(e) => log::error!("picture of a saved view: {e}"),
                }
            }
        }
        if let Some(Err(e)) = state.saving.finished() {
            self.status = Some((tr!("The saved views were not written: {error}", error = e), true));
        }
        if state.is_dirty && !state.saving.is_running() {
            state.is_dirty = false;
            let (world, views) = (world.world.clone(), state.cards.iter().map(|card| card.view.clone()).collect::<Vec<_>>());
            state.saving = Reading::start(ctx, move || {
                let save = || -> store::Result<()> {
                    let mut edit = world.write()?;
                    edit.set_saved_views(&views)?;
                    edit.commit()
                };
                save().map_err(|e| e.to_string())
            });
        }
        if !is_shown {
            return;
        }
        if !state.is_kept && !state.was_searched && !world.content.is_empty {
            state.was_searched = true;
            let world = world.world.clone();
            state.finding = Reading::start(ctx, move || world.read()?.sights());
        }
        // one picture at a time: the last look counts, whatever changed while the others were drawn
        let look = Look { style: world.styles.version, revision: world.content.uploads.last().map_or(0, |upload| upload.0), scale: picture_scale(ctx) };
        let late = state.cards.iter().find(|card| card.drawn.as_ref() != Some(&look));
        if let Some(card) = late.filter(|_| !state.drawing.is_running()) {
            let (world, style, base, view) = (world.world.clone(), world.styles.style().clone(), world.base, card.view.clone());
            let painter = state.painter.take();
            state.drawing = Reading::start(ctx, move || {
                let mut painter = painter.unwrap_or_else(|| Painter::new(&Fonts::usual(), &Icons::default()));
                let picture = draw(&mut painter, &world, &style, base, picture_view(&view, look.scale));
                Drawn { painter, view, look, picture }
            });
        }
    }

    fn saved_views_panel(&mut self, ui: &mut Ui) {
        let Some(world) = &self.world else { return };
        if world.content.is_empty && self.tools.saved_views.cards.is_empty() {
            return message(ui, tr!("Nothing here yet"));
        }
        let background = world.background();
        let mut change = None;
        let state = &mut self.tools.saved_views;
        egui::Frame::new().inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(12.0);
                for at in 0..state.cards.len() {
                    change = card(ui, &state.cards[at], at, background, &mut state.renaming).or(change.take());
                }
                if state.finding.is_running() {
                    ui.label(tr!("Looking for places to suggest…"));
                }
                let (rect, response) = ui.allocate_exact_size(vec2(90.0, PICTURE.y + CAPTION_HEIGHT), Sense::click());
                let colour = if response.hovered() { theme::HOVER_BORDER } else { theme::GROUP_SEP };
                ui.painter().rect(rect, 2.0, if response.hovered() { theme::HOVER } else { egui::Color32::TRANSPARENT }, Stroke::new(1.0_f32, colour), StrokeKind::Inside);
                icons::paint(ui, icon!("add"), rect.center() - vec2(0.0, 10.0), 16.0, theme::ICON);
                ui.painter().text(rect.center() + vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, tr!("Add"), body_font(), theme::TEXT);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr!("Keep this view")));
                if response.on_hover_text(tr!("Keep this view")).clicked() {
                    change = Some(Change::Add);
                }
            });
        });
        if let Some(change) = change {
            self.change_saved_views(change);
        }
    }

    fn change_saved_views(&mut self, change: Change) {
        let view = self.world.as_mut().and_then(|world| world.view.as_mut());
        let state = &mut self.tools.saved_views;
        match change {
            Change::GoTo(at) => {
                if let (Some(view), Some(card)) = (view, state.cards.get(at)) {
                    (view.center, view.zoom) = (spot_of(card.view.lat, card.view.lon), card.view.zoom.clamp(0.0, LAST_ZOOM));
                }
                return;
            }
            Change::Rename(at, name) => state.cards[at].view.name = name,
            Change::Delete(at) => drop(state.cards.remove(at)),
            Change::Add => {
                let Some(view) = view else { return };
                let (lat, lon) = lat_lon(view.center);
                let name = tr!("View {number}", number = state.cards.len() + 1);
                state.cards.push(Card { view: SavedView { name: name.clone(), zoom: view.zoom, lat, lon }, picture: None, drawn: None });
                state.renaming = Some((state.cards.len() - 1, name));
            }
        }
        // the suggested ones that stay are now chosen ones
        (state.is_kept, state.is_dirty) = (true, true);
    }
}

fn card(ui: &mut Ui, card: &Card, at: usize, background: egui::Color32, renaming: &mut Option<(usize, String)>) -> Option<Change> {
    let mut change = None;
    let (rect, _) = ui.allocate_exact_size(vec2(PICTURE.x, PICTURE.y + CAPTION_HEIGHT), Sense::hover());
    let picture = Rect::from_min_size(rect.min, PICTURE);
    let response = ui.interact(picture, Id::new(("saved view", at)), Sense::click());
    ui.painter().rect_filled(rect, 2.0, theme::HEADER);
    match &card.picture {
        // the whole of a world seen from afar is smaller than the picture
        Some(texture) => {
            let size = texture.size_vec2();
            let size = size * (PICTURE.x / size.x).min(PICTURE.y / size.y).min(1.0);
            ui.painter().rect_filled(picture, 0.0, background);
            ui.painter().image(texture.id(), Rect::from_center_size(picture.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        None => drop(ui.painter().rect_filled(picture, 0.0, theme::FIELD)),
    }
    if response.hovered() {
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0_f32, theme::ACCENT), StrokeKind::Outside);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &card.view.name));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr!("Go there"));
    if response.clicked() {
        change = Some(Change::GoTo(at));
    }
    let caption = Rect::from_min_max(picture.left_bottom(), rect.max);
    if let Some((_, name)) = renaming.as_mut().filter(|renaming| renaming.0 == at) {
        let field = ui.put(caption.shrink(2.0), egui::TextEdit::singleline(name).id(Id::new(("name of view", at))));
        let is_cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if field.lost_focus() || is_cancelled {
            let name = name.trim().to_string();
            *renaming = None;
            if !is_cancelled && !name.is_empty() && name != card.view.name {
                change = Some(Change::Rename(at, name));
            }
        } else if !field.has_focus() {
            field.request_focus();
        }
        return change;
    }
    let mut right = caption.right() - 8.0;
    if ui.rect_contains_pointer(rect) {
        for (icon, tooltip, is_delete) in [(icon!("delete"), tr!("Delete"), true), (icon!("edit"), tr!("Rename"), false)] {
            let place = Rect::from_center_size(pos2(right - 6.0, caption.center().y), Vec2::splat(20.0));
            if icons::button_at(ui, place, Id::new(("saved view button", at, is_delete)), icon, tooltip, true, false).clicked() {
                if is_delete {
                    change = Some(Change::Delete(at));
                } else {
                    *renaming = Some((at, card.view.name.clone()));
                }
            }
            right -= 22.0;
        }
    } else {
        let zoom = tr!("zoom {zoom}", zoom = i18n::format_decimal(card.view.zoom, usize::from(card.view.zoom.fract() != 0.0)));
        right = ui.painter().text(pos2(right, caption.center().y), egui::Align2::RIGHT_CENTER, zoom, body_font(), theme::WEAK).left();
    }
    fit_text(ui, pos2(caption.left() + 8.0, caption.center().y), &card.view.name, body_font(), theme::TEXT, right - caption.left() - 16.0);
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_stay_in_the_world() {
        let view = |zoom, lat, lon| picture_view(&SavedView { name: String::new(), zoom, lat, lon }, 1);
        let seen = view(16.0, 43.6, 3.87);
        assert_eq!((seen.zoom, seen.width, seen.height), (16, 216, 112));
        assert_eq!(seen.left + 108, (spot_of(43.6, 3.87)[0] * (256u32 << 16) as f64) as u32);
        // a corner, and closer than what is drawn
        let corner = view(22.0, 85.0, -180.0);
        assert_eq!((corner.zoom, corner.left), (store::LAST_ZOOM, 0));
        let corner = view(3.4, -89.0, 180.0);
        assert_eq!((corner.zoom, corner.left + corner.width, corner.top + corner.height), (3, 2048, 2048));
        assert_eq!(view(0.0, 0.0, 0.0).left + 216, 236);
    }

    #[test]
    fn a_world_suggests_what_it_has() {
        let sights = Sights { densest: Some([43.6, 3.87]), coast: None, crossing: Some([43.5, 3.8]) };
        let views = suggested(&sights, Some([spot_of(44.0, 3.0), spot_of(43.0, 4.0)]));
        assert_eq!(views.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Densest place", "Large crossing", "Whole world"]);
        assert!((views[2].lat - 43.5).abs() < 0.1 && (5.0..9.0).contains(&views[2].zoom), "{:?}", views[2]);
        assert!(suggested(&Sights::default(), None).is_empty());
    }
}
