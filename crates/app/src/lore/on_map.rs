//! The notes over the map: a small plate with the icon of its type on each spot, and its name where there is room for it.

use super::{kind_rank, note_icon, Chosen, Notes, Wish};
use crate::action::Action;
use crate::app::App;
use crate::panels::Layout;
use crate::view::{lat_lon, MapView, Spot};
use egui::load::TexturePoll;
use egui::{pos2, vec2, FontId, Galley, Id, PointerButton, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureId, Ui, Vec2};
use std::collections::HashSet;
use std::sync::Arc;
use store::LORE_KINDS;
use ui::theme;

/// Height of a plate, and width of one without a name.
const SIDE: f32 = 20.0;
const NAME_LEFT: f32 = 21.0;
const NAME_RIGHT: f32 = 7.0;
const ICON: f32 = 13.0;
/// Points around the map where notes are still laid out: names do not come and go at its edges.
const MARGIN: f32 = 240.0;
/// Two icons closer than this would only cover each other.
const CELL: f64 = 12.0;
/// The same when there are too many for names: thousands of icons would take longer to draw than the map.
const CROWDED_CELL: f64 = 24.0;
/// With more notes than this in the view, only their icons can be told apart.
const MOST_NAMES: usize = 300;
/// With more, only those around the pointer are ready to be clicked.
const MOST_READY: usize = 500;

#[derive(Default)]
pub struct State {
    moving: Option<Moving>,
}

/// A note held by the mouse, or let go of before its live copy was there.
struct Moving {
    note: i64,
    /// From the pointer to its spot.
    grip: Vec2,
    /// Where it must go, as the coordinates of a node.
    to: Option<(i32, i32)>,
    is_over: bool,
}

struct Plate {
    /// The place of its note in `Lore::notes`.
    at: usize,
    centre: Pos2,
    name: Option<Arc<Galley>>,
}

impl Plate {
    fn rect(&self) -> Rect {
        let width = self.name.as_ref().map_or(SIDE, |name| NAME_LEFT + name.size().x + NAME_RIGHT);
        Rect::from_min_size(self.centre - Vec2::splat(SIDE / 2.0), vec2(width, SIDE))
    }
}

/// `spots`: the most important first. Gives the places of those whose icon shows, one in each cell. `cells`: how many there are along
/// the world, to which they are tied: icons do not come and go while the map is moved.
fn apart(spots: &[(usize, Spot)], cells: f64) -> Vec<(usize, Spot)> {
    let mut taken = HashSet::new();
    spots.iter().filter(|(_, spot)| taken.insert(spot.map(|axis| (axis * cells) as i64))).copied().collect()
}

/// Which plates can have their name, of the widths given, without covering another plate; the first ones choose first.
/// `is_first_sure`: the first one has its name whatever it covers.
fn named(centres: &[Pos2], widths: &[f32], is_first_sure: bool) -> Vec<bool> {
    let icon = |centre: Pos2| Rect::from_center_size(centre, Vec2::splat(SIDE));
    let mut taken: Vec<Rect> = centres.iter().map(|&centre| icon(centre)).collect();
    let mut is_named = vec![false; centres.len()];
    for (at, (&centre, &width)) in centres.iter().zip(widths).enumerate() {
        let plate = Rect::from_min_size(icon(centre).min, vec2(width, SIDE)).expand(1.0);
        if at == 0 && is_first_sure || taken.iter().enumerate().all(|(other, rect)| other == at || !rect.intersects(plate)) {
            taken[at] = plate;
            is_named[at] = true;
        }
    }
    is_named
}

fn plates(ui: &Ui, view: &MapView, notes: &Notes, chosen: Option<i64>) -> Vec<Plate> {
    let shown = view.rect.expand(MARGIN);
    let (min, max) = (view.to_spot(shown.min), view.to_spot(shown.max));
    let pixels_per_point = ui.ctx().pixels_per_point();
    let chosen = chosen.and_then(|chosen| notes.ranks.get(&chosen).copied());
    let is_inside = |spot: &Spot| (0..2).all(|axis| (min[axis]..=max[axis]).contains(&spot[axis]));
    let in_view: Vec<(usize, Spot)> = chosen.into_iter().chain((0..notes.places.len()).filter(|&at| Some(at) != chosen)).map(|at| (at, notes.places[at].0)).filter(|(_, spot)| is_inside(spot)).collect();
    let world_width = view.to_points([1.0, 0.0], pixels_per_point)[0] - view.to_points([0.0, 0.0], pixels_per_point)[0];
    let mut shown = apart(&in_view, world_width / CELL);
    let is_crowded = shown.len() > MOST_NAMES;
    if is_crowded {
        shown = apart(&shown, world_width / CROWDED_CELL);
    }
    let in_window = |(at, spot): (usize, Spot)| {
        let [x, y] = view.to_points(spot, pixels_per_point);
        (at, pos2(x as f32, y as f32))
    };
    let shown: Vec<(usize, Pos2)> = shown.into_iter().map(in_window).collect();
    let name = |at: usize| {
        let colour = if Some(at) == chosen { theme::SEL_TEXT } else { theme::TEXT };
        ui.painter().layout_no_wrap(notes.lore.notes[at].name.clone(), FontId::proportional(11.0), colour)
    };
    if is_crowded {
        return shown.into_iter().map(|(at, centre)| Plate { at, centre, name: (Some(at) == chosen).then(|| name(at)) }).collect();
    }
    let names: Vec<Arc<Galley>> = shown.iter().map(|&(at, _)| name(at)).collect();
    let centres: Vec<Pos2> = shown.iter().map(|shown| shown.1).collect();
    let widths: Vec<f32> = names.iter().map(|name| NAME_LEFT + name.size().x + NAME_RIGHT).collect();
    let is_named = named(&centres, &widths, shown.first().is_some_and(|first| Some(first.0) == chosen));
    shown.into_iter().zip(names).zip(is_named).map(|(((at, centre), name), is_named)| Plate { at, centre, name: is_named.then_some(name) }).collect()
}

/// Of each type, in the order of `LORE_KINDS`: found once for all the plates.
fn load_icons(ctx: &egui::Context) -> Vec<Option<TextureId>> {
    let load = |word: &str| match egui::Image::new(note_icon(word)).load_for_size(ctx, Vec2::splat(ICON)) {
        Ok(TexturePoll::Ready { texture }) => Some(texture.id),
        _ => None,
    };
    LORE_KINDS.iter().map(|kind| load(kind.word)).collect()
}

fn draw(painter: &egui::Painter, plate: &Plate, icon_of_kind: Option<TextureId>, is_chosen: bool, is_hovered: bool) {
    let (fill, border, icon) = if is_chosen { (theme::SEL_BG, theme::SEL_BORDER, theme::SEL_ICON) } else { (if is_hovered { theme::HOVER } else { theme::BAR }, theme::GROUP_SEP, theme::ICON) };
    painter.rect(plate.rect(), 3.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    if let Some(texture) = icon_of_kind {
        painter.image(texture, Rect::from_center_size(plate.centre, Vec2::splat(ICON)), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), icon);
    }
    if let Some(name) = &plate.name {
        painter.galley(pos2(plate.rect().left() + NAME_LEFT, plate.centre.y - name.size().y / 2.0), name.clone(), theme::TEXT);
    }
}

pub fn show(app: &mut App, ui: &mut Ui, response: &Response, view: &MapView) {
    if app.mode == Action::ModeNewNote {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if response.clicked_by(PointerButton::Primary) && let Some(spot) = app.pointed && app.lore_refusal().is_none() {
            app.tools.lore.new_note = Some(super::new_note::Dialog::at(spot));
        }
    }
    // elsewhere, `Ctrl+Z` takes back something else
    let can_be_moved = app.layout == Layout::Lore && app.lore_refusal().is_none();
    let is_shown = app.is_lore_on_map();
    let state = &app.tools.lore;
    let Some(notes) = state.notes.as_ref().filter(|_| is_shown) else { return };
    let painter = ui.painter_at(view.rect);
    let chosen = state.chosen.note();
    let mut plates = plates(ui, view, notes, chosen);
    let mut wish = None;
    let mut taken: Option<(i64, Pos2)> = None;
    let mut is_moving = false;
    let mut hovered = None;
    let mut pan = Vec2::ZERO;
    // in the other modes, the map itself is what one clicks
    if app.mode == Action::ModeInspect {
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let is_every_one_ready = plates.len() <= MOST_READY;
        for (at, plate) in plates.iter().enumerate() {
            let rect = plate.rect().intersect(view.rect);
            if !rect.is_positive() || !is_every_one_ready && !pointer.is_some_and(|pointer| rect.expand(SIDE / 2.0).contains(pointer)) {
                continue;
            }
            let note = notes.lore.notes[plate.at].id;
            let on_plate = ui.interact(rect, Id::new(("note on the map", note)), if can_be_moved { Sense::click_and_drag() } else { Sense::click() });
            on_plate.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, chosen == Some(note), &notes.lore.notes[plate.at].name));
            if on_plate.drag_started_by(PointerButton::Primary) {
                taken = Some((note, plate.centre));
            }
            is_moving |= on_plate.dragged_by(PointerButton::Primary);
            if on_plate.dragged_by(PointerButton::Secondary) || on_plate.dragged_by(PointerButton::Middle) {
                // the map does not see what begins on a plate
                pan = if on_plate.drag_started() { on_plate.total_drag_delta().unwrap_or_default() } else { on_plate.drag_delta() };
            }
            if on_plate.hovered() {
                hovered = Some(at);
            }
            if on_plate.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                wish = Some(Wish::Choose(Chosen::Note(note)));
            }
        }
    }
    if let Some(at) = hovered.filter(|&at| plates[at].name.is_none()) {
        plates[at].name = Some(ui.painter().layout_no_wrap(notes.lore.notes[plates[at].at].name.clone(), FontId::proportional(11.0), theme::TEXT));
    }
    // over the others: the first ones, then the one under the pointer
    let icons = load_icons(ui.ctx());
    for (at, plate) in plates.iter().enumerate().rev().filter(|(at, _)| Some(*at) != hovered).chain(hovered.map(|at| (at, &plates[at]))) {
        let note = &notes.lore.notes[plate.at];
        draw(&painter, plate, icons[notes.places[plate.at].1], chosen == Some(note.id), hovered == Some(at));
    }
    if let Some(dialog) = &state.new_note {
        let [x, y] = view.to_points(dialog.spot, ui.ctx().pixels_per_point());
        draw(&painter, &Plate { at: 0, centre: pos2(x as f32, y as f32), name: None }, icons[kind_rank(dialog.kind())], true, false);
    }
    if let Some((note, centre)) = taken {
        let pressed = ui.input(|input| input.pointer.press_origin()).unwrap_or(centre);
        app.tools.lore.on_map.moving = Some(Moving { note, grip: centre - pressed, to: None, is_over: false });
    }
    app.move_note(ui, view, is_moving);
    if pan != Vec2::ZERO && let Some(view) = app.world.as_mut().and_then(|world| world.view.as_mut()) {
        view.pan(pan);
        ui.ctx().request_repaint();
    }
    if let Some(wish) = wish {
        app.grant_lore(ui.ctx(), wish);
    }
}

impl App {
    /// Carries the note held by the mouse, for everybody at once.
    fn move_note(&mut self, ui: &Ui, view: &MapView, is_held: bool) {
        let Some(mut moving) = self.tools.lore.on_map.moving.take() else { return };
        if is_held && let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
            let (lat, lon) = lat_lon(view.to_spot(pointer + moving.grip).map(|axis| axis.clamp(0.0, 1.0)));
            moving.to = Some(((lat * store::DEGREE).round() as i32, (lon * store::DEGREE).round() as i32));
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        moving.is_over |= !is_held;
        if let Some((lat, lon)) = moving.to
            && self.edit_note(moving.note, |note| (note.lat, note.lon) = (lat, lon))
        {
            moving.to = None;
        }
        if !moving.is_over || moving.to.is_some() {
            self.tools.lore.on_map.moving = Some(moving);
        } else {
            self.end_note_step(moving.note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_do_not_cover_other_notes() {
        let centres = [pos2(100.0, 100.0), pos2(150.0, 105.0), pos2(100.0, 150.0), pos2(170.0, 150.0)];
        // the first would cover the icon of the second; the third ends before the fourth
        assert_eq!(named(&centres, &[80.0, 80.0, 50.0, 80.0], false), [false, true, true, true]);
        // the chosen one covers what it must, and nothing is written over it
        assert_eq!(named(&[pos2(0.0, 0.0), pos2(-40.0, 5.0)], &[100.0, 60.0], true), [true, false]);
        let kept = apart(&[(7, [0.51, 0.51]), (8, [0.55, 0.55]), (9, [0.61, 0.51]), (10, [0.49, 0.51])], 10.0);
        assert_eq!(kept.iter().map(|kept| kept.0).collect::<Vec<_>>(), [7, 9, 10]);
    }
}
