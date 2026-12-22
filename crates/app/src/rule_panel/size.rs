//! A size that changes with the zoom: a curve whose points are dragged, and its table to type in.

use super::{number, number_field, row, Around};
use egui::{pos2, vec2, Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui};
use i18n::tr;
use map::style::{Size, Stop, Unit, LAST_ZOOM};
use ui::dialog;
use ui::icons::{self, icon};
use ui::theme;

const HEIGHT: f32 = 100.0;
/// The zooms a curve shows at least.
const USUAL_ZOOMS: (u8, u8) = (6, 18);

/// Three figures: enough for a size, and short to read.
fn round(value: f64) -> f64 {
    if value <= 0.0 {
        return 0.0;
    }
    let unit = 10f64.powi(2 - value.log10().floor() as i32);
    (value * unit).round() / unit
}

fn in_unit(stop: Stop, unit: Unit, around: &Around, zoom: u8) -> Stop {
    let value = match (stop.unit, unit) {
        (Unit::Pixels, Unit::Metres) => round(stop.value / around.pixels_per_metre(zoom)),
        (Unit::Metres, Unit::Pixels) => round(stop.value * around.pixels_per_metre(zoom)),
        _ => stop.value,
    };
    Stop { value, unit, ..stop }
}

/// Adds a point where the curve passes, so that nothing changes until it is moved. None: every zoom has one.
fn add_stop(size: &mut Size, zoom: u8, around: &Around) -> Option<usize> {
    // as near as possible to where it was asked
    let is_free = |zoom: &u8| !size.0.iter().any(|stop| stop.zoom == *zoom);
    let zoom = (0..=LAST_ZOOM).filter(is_free).min_by_key(|free| free.abs_diff(zoom))?;
    let unit = size.0.first().map_or(Unit::Pixels, |stop| stop.unit);
    let stop = Stop { zoom, value: round(size.at(zoom, around.pixels_per_metre(zoom))), unit: Unit::Pixels };
    let at = size.0.partition_point(|stop| stop.zoom < zoom);
    size.0.insert(at, in_unit(stop, unit, around, zoom));
    Some(at)
}

/// Moves a point without passing its neighbours.
fn move_stop(size: &mut Size, at: usize, zoom: u8, pixels: f64, around: &Around) {
    let first = at.checked_sub(1).map_or(0, |before| size.0[before].zoom + 1);
    let last = size.0.get(at + 1).map_or(LAST_ZOOM, |after| after.zoom - 1);
    let zoom = zoom.clamp(first, last);
    let unit = size.0[at].unit;
    size.0[at] = in_unit(Stop { zoom, value: round(pixels.max(0.0)), unit: Unit::Pixels }, unit, around, zoom);
}

/// 1, 2 or 5 times a power of ten, so that at most four lines fit under `highest`.
fn grid_step(highest: f64) -> f64 {
    let power = 10f64.powf((highest / 4.0).log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|multiple| multiple * power).find(|step| highest / step <= 4.0).unwrap_or(highest)
}

fn unit_word(unit: Unit) -> &'static str {
    if unit == Unit::Metres { "m" } else { "px" }
}

/// `published`: the same size as others receive it, drawn dashed if it is another one.
pub fn editor(ui: &mut Ui, label: &str, size: &mut Size, published: Option<&Size>, around: &Around) {
    ui.push_id(label, |ui| editor_inside(ui, label, size, published, around));
}

fn editor_inside(ui: &mut Ui, label: &str, size: &mut Size, published: Option<&Size>, around: &Around) {
    if let [only] = &mut size.0[..] {
        let mut is_by_zoom = false;
        row(ui, label, |ui| {
            number(ui, &mut only.value, 0.0..=100_000.0, 0.05);
            let word = unit_word(only.unit);
            if ui.button(word).on_hover_text(tr!("Pixels, or real metres")).clicked() {
                let other = if only.unit == Unit::Pixels { Unit::Metres } else { Unit::Pixels };
                *only = in_unit(*only, other, around, around.zoom);
            }
            is_by_zoom = ui.button(tr!("By zoom")).on_hover_text(tr!("Another size at each zoom")).clicked();
        });
        if is_by_zoom {
            let only = size.0[0];
            let at = |zoom| Stop { zoom, ..only };
            size.0 = vec![at(around.zoom.saturating_sub(4)), at((around.zoom + 2).min(LAST_ZOOM))];
        }
        return;
    }
    row(ui, label, |ui| {
        let units: Vec<Unit> = size.0.iter().map(|stop| stop.unit).collect();
        // points of both kinds: neither is lit
        let mut chosen = if units.iter().all(|unit| *unit == Unit::Pixels) { 0 } else if units.contains(&Unit::Pixels) { 2 } else { 1 };
        if dialog::segmented(ui, &mut chosen, &[tr!("Pixels"), tr!("Real metres")]) {
            let unit = [Unit::Pixels, Unit::Metres][chosen];
            size.0.iter_mut().for_each(|stop| *stop = in_unit(*stop, unit, around, stop.zoom));
        }
    });
    curve(ui, size, published, around);
    table(ui, size, around);
    let now = i18n::format_decimal(size.at(around.zoom, around.pixels_per_metre(around.zoom)), 1);
    let now = tr!("At zoom {zoom} now: {size} px.", zoom = around.zoom, size = now);
    let is_other = published.is_some_and(|published| published != size);
    dialog::hint(ui, if is_other { format!("{} {now}", tr!("Dashed: as published.")) } else { now });
}

fn curve(ui: &mut Ui, size: &mut Size, published: Option<&Size>, around: &Around) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT + 18.0), Sense::click());
    let plot = Rect::from_min_max(rect.min + vec2(24.0, 6.0), pos2(rect.right() - 6.0, rect.top() + HEIGHT));
    let (first, last) = (USUAL_ZOOMS.0.min(size.0[0].zoom), USUAL_ZOOMS.1.max(size.0[size.0.len() - 1].zoom));
    let pixels = |size: &Size, zoom: u8| size.at(zoom, around.pixels_per_metre(zoom));
    let highest_now = (first..=last).map(|zoom| pixels(size, zoom)).fold(1.0, f64::max) * 1.15;
    // while a point is held the scale stays: it would run away from the mouse
    let id = ui.id().with("scale");
    let highest = ui.data(|data| data.get_temp::<f64>(id)).filter(|_| ui.input(|input| input.pointer.any_down())).unwrap_or(highest_now);
    ui.data_mut(|data| data.insert_temp(id, highest));

    let x_of = |zoom: f64| plot.left() + ((zoom - first as f64) / (last - first) as f64) as f32 * plot.width();
    let y_of = |pixels: f64| plot.bottom() - (pixels / highest) as f32 * plot.height();
    let zoom_at = |at: Pos2| (first as f64 + ((at.x - plot.left()) / plot.width()) as f64 * (last - first) as f64).round().clamp(0.0, LAST_ZOOM as f64) as u8;
    let pixels_at = |at: Pos2| ((plot.bottom() - at.y) / plot.height()) as f64 * highest;

    let painter = ui.painter_at(rect);
    let small = FontId::proportional(10.5);
    let step = grid_step(highest);
    for line in (0..).map(|line| line as f64 * step).take_while(|line| *line <= highest) {
        painter.hline(plot.x_range(), y_of(line), Stroke::new(1.0_f32, theme::GROUP_SEP));
        let text = i18n::format_decimal(line, usize::from(step < 1.0) + usize::from(step < 0.1));
        painter.text(pos2(plot.left() - 5.0, y_of(line)), Align2::RIGHT_CENTER, text, small.clone(), theme::STATUS_TEXT);
    }
    for zoom in (first..=last).filter(|zoom| (zoom - first).is_multiple_of(3) && zoom.abs_diff(around.zoom) > 1 || *zoom == around.zoom) {
        let colour = if zoom == around.zoom { theme::SEL_ICON } else { theme::STATUS_TEXT };
        painter.text(pos2(x_of(zoom as f64), plot.bottom() + 4.0), Align2::CENTER_TOP, zoom, small.clone(), colour);
    }
    if (first..=last).contains(&around.zoom) {
        painter.vline(x_of(around.zoom as f64), plot.y_range(), Stroke::new(1.0_f32, theme::ACCENT));
    }
    let line = |size: &Size| (first..=last).map(|zoom| pos2(x_of(zoom as f64), y_of(pixels(size, zoom)))).collect::<Vec<Pos2>>();
    let painter = painter.with_clip_rect(plot.expand(5.0));
    if let Some(published) = published.filter(|published| *published != size) {
        painter.extend(Shape::dashed_line(&line(published), Stroke::new(1.0_f32, theme::DISABLED), 3.0, 3.0));
    }
    painter.add(Shape::line(line(size), Stroke::new(1.5_f32, theme::TEXT)));

    let mut removed = None;
    for at in 0..size.0.len() {
        let stop = size.0[at];
        let place = pos2(x_of(stop.zoom as f64), y_of(pixels(size, stop.zoom)));
        let point = ui.interact(Rect::from_center_size(place, vec2(16.0, 16.0)), id.with(at), Sense::click_and_drag());
        let is_held = point.hovered() || point.dragged();
        painter.circle(place, if is_held { 5.0 } else { 4.0 }, theme::PANEL, Stroke::new(1.5_f32, if is_held { theme::SEL_ICON } else { theme::TEXT }));
        if let Some(mouse) = point.interact_pointer_pos().filter(|_| point.dragged()) {
            move_stop(size, at, zoom_at(mouse), pixels_at(mouse), around);
        }
        removed = stop_menu(&point, size, at, around).then_some(at).or(removed);
        point.on_hover_cursor(egui::CursorIcon::Grab);
    }
    if let Some(at) = removed {
        size.0.remove(at);
    }
    if response.double_clicked() && let Some(mouse) = response.interact_pointer_pos() {
        add_stop(size, zoom_at(mouse), around);
    }
    response.on_hover_text(tr!("Drag the points. Double-click adds one, a right click on it removes it."));
}

/// Says whether the point is to be removed.
fn stop_menu(response: &egui::Response, size: &mut Size, at: usize, around: &Around) -> bool {
    let mut is_removed = false;
    response.context_menu(|ui| {
        let stop = size.0[at];
        let (label, unit) = if stop.unit == Unit::Pixels { (tr!("In real metres"), Unit::Metres) } else { (tr!("In pixels"), Unit::Pixels) };
        if ui.button(label).clicked() {
            size.0[at] = in_unit(stop, unit, around, stop.zoom);
        }
        is_removed = ui.add_enabled(size.0.len() > 1, egui::Button::new(tr!("Remove this zoom"))).clicked();
    });
    is_removed
}

fn table(ui: &mut Ui, size: &mut Size, around: &Around) {
    let mut removed = None;
    let cell = vec2(54.0, 40.0);
    // the button is one more cell
    let count = size.0.len() + 1;
    let per_line = ((ui.available_width() + 4.0) / (cell.x + 4.0)).floor().max(1.0) as usize;
    let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), count.div_ceil(per_line) as f32 * (cell.y + 4.0) - 4.0), Sense::hover());
    let cell_at = |at: usize| Rect::from_min_size(place.min + vec2((at % per_line) as f32 * (cell.x + 4.0), (at / per_line) as f32 * (cell.y + 4.0)), cell);
    for at in 0..size.0.len() {
        let limits = (at.checked_sub(1).map_or(0, |before| size.0[before].zoom + 1), size.0.get(at + 1).map_or(LAST_ZOOM, |after| after.zoom - 1));
        let [top, bottom] = [cell_at(at).with_max_y(cell_at(at).top() + 16.0), cell_at(at).with_min_y(cell_at(at).top() + 18.0)];
        let stop = &mut size.0[at];
        let zoom = ui
            .scope(|ui| {
                ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
                ui.spacing_mut().button_padding.x = 0.0;
                ui.put(top, egui::DragValue::new(&mut stop.zoom).range(limits.0..=limits.1).speed(0.05).prefix(tr!("zoom ")).update_while_editing(false))
            })
            .inner;
        let suffix = if stop.unit == Unit::Metres { " m" } else { "" };
        let value = ui.put(bottom, number_field(&mut stop.value, 0.0..=100_000.0, 0.05).suffix(suffix));
        for field in [zoom, value] {
            removed = stop_menu(&field, size, at, around).then_some(at).or(removed);
        }
    }
    let button = Rect::from_min_size(cell_at(count - 1).min + vec2(0.0, 17.0), vec2(24.0, 24.0));
    if icons::button_at(ui, button, ui.id().with("add"), icon!("add"), tr!("Add this zoom"), true, false).clicked() {
        add_stop(size, around.zoom, around);
    }
    if let Some(at) = removed {
        size.0.remove(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AROUND: Around = Around { zoom: 15, row: 1 << 31 };

    #[test]
    fn points_move_between_their_neighbours() {
        let stop = |zoom, value, unit| Stop { zoom, value, unit };
        let mut size = Size(vec![stop(9, 1.0, Unit::Pixels), stop(12, 2.0, Unit::Pixels), stop(16, 32.0, Unit::Metres)]);
        move_stop(&mut size, 1, 20, 5.123456, &AROUND);
        assert_eq!(size.0[1], stop(15, 5.12, Unit::Pixels));
        move_stop(&mut size, 1, 3, -2.0, &AROUND);
        assert_eq!(size.0[1], stop(10, 0.0, Unit::Pixels));
        // one in metres stays so
        let before = size.at(16, AROUND.pixels_per_metre(16));
        move_stop(&mut size, 2, 16, before * 2.0, &AROUND);
        assert_eq!(size.0[2], stop(16, 64.0, Unit::Metres));
        // the curve does not move when a point is added on it
        let mut size = Size(vec![stop(10, 1.0, Unit::Pixels), stop(14, 16.0, Unit::Pixels)]);
        assert_eq!(add_stop(&mut size, 12, &AROUND), Some(1));
        assert_eq!(size.0[1], stop(12, 4.0, Unit::Pixels));
        assert_eq!((add_stop(&mut size, 12, &AROUND), size.0[1].zoom), (Some(1), 11));
        assert_eq!([0.0, 0.123456, 1234.5].map(round), [0.0, 0.123, 1230.0]);
        assert_eq!([30.0, 0.9, 7.0].map(grid_step), [10.0, 0.5, 2.0]);
    }
}
