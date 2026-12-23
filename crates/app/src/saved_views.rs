//! The Saved views panel: places with a small picture that follows the style, to see what a change does elsewhere.

use crate::app::App;
use crate::map_ui::picture_scale;
use crate::panels::Panel;
use crate::tool::Tool;
use crate::view::{lat_lon, spot_of, MapView, LAST_ZOOM};
use egui::{pos2, vec2, ColorImage, Context, Id, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use i18n::tr;
use session::{Asked, DrawSavedView, FindSights, KeepSavedViews, News, ReadSavedViews, Shared, SAVED_VIEW_PICTURE};
use store::{Revision, Right, SavedView, Sights};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

const PICTURE: Vec2 = vec2(SAVED_VIEW_PICTURE[0] as f32, SAVED_VIEW_PICTURE[1] as f32);
const CAPTION_HEIGHT: f32 = 24.0;

pub const TOOL: Tool = Tool {
    panels: &[Panel::SavedViews],
    panel: |app, ui, _| app.saved_views_panel(ui),
    note: |app, _| if app.styles().is_some_and(|styles| styles.shown().draft.is_some()) { tr!("drawn with the draft").into() } else { String::new() },
    frame: |app, ctx| app.follow_saved_views(ctx),
    on_world: |app, _| {
        let reading = app.world.as_ref().map(|world| world.session.ask(ReadSavedViews)).unwrap_or_default();
        app.tools.saved_views = State { reading, ..Default::default() };
    },
    on_news: |app, news| app.tools.saved_views.is_old |= *news == News::ReadAgain(Shared::SavedViews),
    is_busy: |app| {
        let state = &app.tools.saved_views;
        state.reading.is_running() || state.finding.is_running() || state.drawing.is_running() || state.saving.is_running()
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

impl Card {
    fn new(view: SavedView) -> Card {
        Card { view, picture: None, drawn: None }
    }
}

#[derive(Default)]
pub struct State {
    reading: Asked<Option<Vec<SavedView>>>,
    /// Nothing is suggested nor kept before: those that are there would be lost.
    was_read: bool,
    /// They changed in the world file, by this window or by another.
    is_old: bool,
    /// False while they are only suggested.
    is_kept: bool,
    cards: Vec<Card>,
    /// Looked for once: a world that has just been read has the same places.
    was_searched: bool,
    finding: Asked<Sights>,
    drawing: Asked<map::Image>,
    /// What `drawing` is the picture of.
    drawn_view: Option<(SavedView, Look)>,
    saving: Asked<()>,
    /// Changed since the last writing.
    is_dirty: bool,
    /// The card whose name is being typed.
    renaming: Option<(usize, String)>,
}

impl State {
    /// Pictures stay with their places.
    fn receive(&mut self, views: Vec<SavedView>) {
        let mut before = std::mem::take(&mut self.cards);
        let is_same_place = |card: &Card, view: &SavedView| (card.view.zoom, card.view.lat, card.view.lon) == (view.zoom, view.lat, view.lon);
        for view in views {
            let known = before.iter().position(|card| is_same_place(card, &view)).map(|at| before.remove(at));
            self.cards.push(known.map_or_else(|| Card::new(view.clone()), |card| Card { view: view.clone(), ..card }));
        }
    }
}

enum Change {
    GoTo(usize),
    Rename(usize, String),
    Delete(usize),
    Add,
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
    fn is_saved_views_shown(&self) -> bool {
        let panel = self.layouts[self.layout as usize].state(Panel::SavedViews as usize);
        panel.open && !panel.collapsed
    }

    fn follow_saved_views(&mut self, ctx: &Context) {
        let is_shown = self.is_saved_views_shown();
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.saved_views;
        match state.reading.finished() {
            Some(Ok(views)) => {
                state.was_read = true;
                // what was changed here meanwhile is on its way
                if let Some(views) = views.filter(|_| !state.is_dirty) {
                    state.is_kept = true;
                    state.receive(views);
                }
            }
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        if let Some(sights) = state.finding.finished() {
            match sights {
                Ok(sights) if !state.is_kept => state.cards = suggested(&sights, world.content.area).into_iter().map(Card::new).collect(),
                Ok(_) => {}
                Err(e) => log::error!("places to suggest: {e}"),
            }
        }
        if let Some(picture) = state.drawing.finished()
            && let Some((view, look)) = state.drawn_view.take()
        {
            // it may have been renamed or removed meanwhile
            if let Some(card) = state.cards.iter_mut().find(|card| (card.view.zoom, card.view.lat, card.view.lon) == (view.zoom, view.lat, view.lon) && card.drawn.as_ref() != Some(&look)) {
                card.drawn = Some(look);
                match picture {
                    Ok(picture) => {
                        let image = ColorImage::from_rgba_unmultiplied([picture.width as usize, picture.height as usize], &picture.rgba);
                        match &mut card.picture {
                            Some(texture) => texture.set(image, TextureOptions::LINEAR),
                            None => card.picture = Some(ctx.load_texture("saved view", image, TextureOptions::LINEAR)),
                        }
                    }
                    Err(e) => log::error!("picture of a saved view: {e}"),
                }
            }
        }
        if let Some(Err(e)) = state.saving.finished() {
            self.status = Some((tr!("The saved views were not written: {error}", error = e), true));
        }
        if state.is_dirty && !state.saving.is_running() {
            state.is_dirty = false;
            state.saving = world.session.change(KeepSavedViews { views: state.cards.iter().map(|card| card.view.clone()).collect() });
        }
        if state.is_old && !state.is_dirty && !state.saving.is_running() && !state.reading.is_running() && state.renaming.is_none() {
            (state.is_old, state.reading) = (false, world.session.ask(ReadSavedViews));
        }
        if !is_shown {
            return;
        }
        if state.was_read && !state.is_kept && !state.was_searched && !world.content.is_empty {
            state.was_searched = true;
            state.finding = world.session.ask(FindSights);
        }
        // one picture at a time: the last look counts, whatever changed while the others were drawn
        let look = Look { style: world.styles.version, revision: world.content.uploads.last().map_or(0, |upload| upload.0), scale: picture_scale(ctx) };
        let late = state.cards.iter().find(|card| card.drawn.as_ref() != Some(&look));
        if let Some(card) = late.filter(|_| !state.drawing.is_running()) {
            state.drawing = world.session.ask(DrawSavedView { view: card.view.clone(), style: world.styles.style().clone(), scale: look.scale });
            state.drawn_view = Some((card.view.clone(), look));
        }
    }

    fn saved_views_panel(&mut self, ui: &mut Ui) {
        let Some(world) = &self.world else { return };
        if world.content.is_empty && self.tools.saved_views.cards.is_empty() {
            return message(ui, tr!("Nothing here yet"));
        }
        if !self.tools.saved_views.was_read {
            return;
        }
        let background = world.background();
        let refusal = world.session.check(Right::Styles).err().map(|refusal| refusal.to_string());
        let mut change = None;
        let state = &mut self.tools.saved_views;
        egui::Frame::new().inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(12.0);
                for at in 0..state.cards.len() {
                    change = card(ui, &state.cards[at], at, background, &mut state.renaming, refusal.as_deref()).or(change.take());
                }
                if state.finding.is_running() {
                    ui.label(tr!("Looking for places to suggest…"));
                }
                let (rect, response) = ui.allocate_exact_size(vec2(90.0, PICTURE.y + CAPTION_HEIGHT), if refusal.is_none() { Sense::click() } else { Sense::hover() });
                let is_lit = refusal.is_none() && response.hovered();
                let colour = if is_lit { theme::HOVER_BORDER } else { theme::GROUP_SEP };
                ui.painter().rect(rect, 2.0, if is_lit { theme::HOVER } else { egui::Color32::TRANSPARENT }, Stroke::new(1.0_f32, colour), StrokeKind::Inside);
                icons::paint(ui, icon!("add"), rect.center() - vec2(0.0, 10.0), 16.0, if refusal.is_none() { theme::ICON } else { theme::DISABLED });
                ui.painter().text(rect.center() + vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, tr!("Add"), body_font(), if refusal.is_none() { theme::TEXT } else { theme::DISABLED });
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, refusal.is_none(), tr!("Keep this view")));
                if response.on_hover_text(refusal.as_deref().unwrap_or(tr!("Keep this view"))).clicked() {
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
                state.cards.push(Card::new(SavedView { name: name.clone(), zoom: view.zoom, lat, lon }));
                state.renaming = Some((state.cards.len() - 1, name));
            }
        }
        // the suggested ones that stay are now chosen ones
        (state.is_kept, state.is_dirty) = (true, true);
    }
}

/// `refusal`: why the views cannot be changed.
fn card(ui: &mut Ui, card: &Card, at: usize, background: egui::Color32, renaming: &mut Option<(usize, String)>, refusal: Option<&str>) -> Option<Change> {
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
            if icons::button_at(ui, place, Id::new(("saved view button", at, is_delete)), icon, refusal.unwrap_or(tooltip), refusal.is_none(), false).clicked() {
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
    fn a_world_suggests_what_it_has() {
        let sights = Sights { densest: Some([43.6, 3.87]), coast: None, crossing: Some([43.5, 3.8]) };
        let views = suggested(&sights, Some([spot_of(44.0, 3.0), spot_of(43.0, 4.0)]));
        assert_eq!(views.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Densest place", "Large crossing", "Whole world"]);
        assert!((views[2].lat - 43.5).abs() < 0.1 && (5.0..9.0).contains(&views[2].zoom), "{:?}", views[2]);
        assert!(suggested(&Sights::default(), None).is_empty());
    }
}
