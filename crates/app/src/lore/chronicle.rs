//! The Chronicle panel: the events and the dated documents along the years of the world.

use super::{years_text, Chosen, Notes, Wish};
use crate::app::App;
use crate::timeline::{follow_mouse, Span};
use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align2, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use i18n::tr;
use std::collections::HashSet;
use store::ChronicleEntry;
use ui::panels::{body_font, message};
use ui::theme;

const LANE: f32 = 22.0;
/// Under the axis, for the years.
const UNDER: f32 = 26.0;
/// From the edges of the panel to the first and to the last year.
const SIDE: f32 = 34.0;
/// Between two things of the same lane.
const GAP: f32 = 8.0;
/// Half of the mark of a single year.
const DOT: f32 = 4.0;
/// From a mark to its name.
const TO_NAME: f32 = 6.0;
/// From a name to its date.
const TO_DATE: f32 = 6.0;
/// Around a name inside its bar.
const IN_BAR: f32 = 7.0;
/// At least, from an end of the axis to the other.
const FEWEST_YEARS: f64 = 10.0;
/// Between two years written under the axis.
const YEAR_WIDTH: f32 = 64.0;

#[derive(Default)]
pub struct State {
    /// None: all the years there are.
    span: Option<Span>,
    /// What was read changed since things were placed.
    pub is_old: bool,
    /// Of the name and the date of each entry.
    widths: Vec<f32>,
    placed: Vec<Placed>,
    /// The span and the size they were placed for.
    placed_for: Option<(Span, egui::Vec2)>,
}

/// Where something is, from the left of the panel.
#[derive(Clone, PartialEq, Debug)]
struct Placed {
    /// In `Lore::chronicle`.
    at: usize,
    /// 0: just above the axis.
    lane: usize,
    mark: (f32, f32),
    /// Where its name starts. None: there is no room for it.
    name: Option<f32>,
    is_name_inside: bool,
}

/// "13 dates, 1180 to 2026".
pub fn summary(entries: &[ChronicleEntry]) -> String {
    let (Some(first), Some(last)) = (entries.iter().map(|entry| entry.year).min(), entries.iter().map(|entry| entry.last_year).max()) else { return String::new() };
    let years = years_text((first, last));
    if i18n::is_plural(entries.len()) { tr!("{count} dates, {years}", count = entries.len(), years = years) } else { tr!("{count} date, {years}", count = entries.len(), years = years) }
}

/// All the years there are, and a little more around a single one.
fn whole_span(entries: &[ChronicleEntry]) -> Option<Span> {
    let first = entries.iter().map(|entry| entry.year).min()? as f64;
    let last = entries.iter().map(|entry| entry.last_year).max()? as f64;
    let missing = (FEWEST_YEARS - (last - first)).max(0.0) / 2.0;
    Some((first - missing, last + missing))
}

/// Gives each thing the first lane where its mark and its name find room; without any, where its mark does. `marks`: from the left of
/// the panel, with the width of the name, by year.
/// Marks without a name that would cover each other exactly are one.
fn place(marks: &[(usize, (f32, f32), f32)], lanes: usize, width: f32) -> Vec<Placed> {
    let mut nameless: HashSet<(usize, i32, i32)> = HashSet::new();
    let mut taken: Vec<Vec<(f32, f32)>> = vec![Vec::new(); lanes.max(1)];
    let mut free_lane = |from: f32, to: f32| {
        let lane = taken.iter().position(|taken| taken.iter().rev().all(|other| other.1 + GAP <= from || other.0 - GAP >= to))?;
        taken[lane].push((from, to));
        Some(lane)
    };
    let place = |&(at, mark, name_width): &(usize, (f32, f32), f32)| {
        let is_name_inside = mark.1 - mark.0 >= name_width + 2.0 * IN_BAR;
        let (name, from, to) = if is_name_inside {
            // where the bar shows
            (mark.0.max(0.0) + IN_BAR, mark.0, mark.1)
        } else if mark.1 + TO_NAME + name_width <= width - TO_NAME {
            (mark.1 + TO_NAME, mark.0, mark.1 + TO_NAME + name_width)
        } else {
            let start = mark.0 - TO_NAME - name_width;
            (start, start, mark.1)
        };
        if let Some(lane) = free_lane(from, to) {
            return Some(Placed { at, lane, mark, name: Some(name), is_name_inside });
        }
        // the marks may cover each other rather than disappear
        let lane = free_lane(mark.0, mark.1).unwrap_or(lanes.max(1) - 1);
        nameless.insert((lane, mark.0.round() as i32, mark.1.round() as i32)).then_some(Placed { at, lane, mark, name: None, is_name_inside: false })
    };
    marks.iter().filter_map(place).collect()
}

/// Round years, far enough from each other to be written: the first one that shows, and the step.
fn round_years(span: Span, width: f32) -> (i64, i64) {
    let least = (span.1 - span.0) * (YEAR_WIDTH / width.max(YEAR_WIDTH)) as f64;
    let mut step = 1;
    'found: loop {
        for factor in [1, 2, 5] {
            if (step * factor) as f64 >= least {
                step *= factor;
                break 'found;
            }
        }
        step *= 10;
    }
    let first = (span.0 / step as f64).ceil() as i64 * step;
    (first, step)
}

/// What is read of an entry: its name, then its date.
fn words(entry: &ChronicleEntry, notes: &Notes) -> (String, String) {
    let note = entry.thing.note.and_then(|note| notes.note(note)).map(|note| note.name.as_str());
    let name = match (note, entry.thing.document) {
        (Some(note), Some(_)) => format!("{note}: {}", entry.thing.name),
        (Some(note), None) => note.into(),
        (None, _) => entry.thing.name.clone(),
    };
    let date = if entry.date.is_empty() { years_text((entry.year, entry.last_year)) } else { entry.date.clone() };
    (name, date)
}

fn job(entry: &ChronicleEntry, notes: &Notes, is_chosen: bool) -> LayoutJob {
    let (name, date) = words(entry, notes);
    let (text, told) = if is_chosen { (theme::SEL_TEXT, theme::SEL_NOTE) } else { (theme::TEXT, theme::WEAK) };
    let mut job = LayoutJob::default();
    job.append(&name, 0.0, TextFormat::simple(body_font(), text));
    job.append(&date, TO_DATE, TextFormat::simple(body_font(), told));
    job
}

impl App {
    pub(super) fn chronicle(&mut self, ui: &mut Ui) {
        let state = &mut self.tools.lore;
        let Some(notes) = &state.notes else { return };
        let entries = &notes.lore.chronicle;
        let Some(whole) = whole_span(entries) else {
            return message(ui, tr!("Nothing has a year yet: give one to an event or to a document"));
        };
        let chronicle = &mut state.chronicle;
        let size = vec2(ui.available_width(), ui.available_height().max(LANE + UNDER + 4.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let axis = Rect::from_min_max(pos2(rect.left() + SIDE, rect.top()), pos2(rect.right() - SIDE, rect.bottom() - UNDER));
        if axis.width() < YEAR_WIDTH {
            return;
        }
        // things on it take clicks, not the wheel
        let under_pointer = if ui.rect_contains_pointer(rect) { ui.interact(rect, Id::new("chronicle wheel"), Sense::hover()) } else { response.clone() };
        let before = chronicle.span.unwrap_or(whole);
        let span = follow_mouse(ui, &under_pointer, axis, before, whole, FEWEST_YEARS);
        let span = if span == before { follow_mouse(ui, &response, axis, before, whole, FEWEST_YEARS) } else { span };
        chronicle.span = (span.1 - span.0 < whole.1 - whole.0).then_some(span);
        let x_of = |year: f64| SIDE + ((year - span.0) / (span.1 - span.0)) as f32 * axis.width();

        let is_old = std::mem::take(&mut chronicle.is_old);
        if is_old {
            // laying them all out would take ten times longer
            let font = body_font();
            let width = |entry: &ChronicleEntry| {
                let (name, date) = words(entry, notes);
                ui.fonts_mut(|fonts| name.chars().chain(date.chars()).map(|letter| fonts.glyph_width(&font, letter)).sum::<f32>()) + TO_DATE
            };
            chronicle.widths = entries.iter().map(width).collect();
        }
        if is_old || chronicle.placed_for != Some((span, size)) {
            let shows = |entry: &ChronicleEntry| entry.last_year as f64 >= span.0 && entry.year as f64 <= span.1;
            let marks: Vec<(usize, (f32, f32), f32)> = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| shows(entry))
                .map(|(at, entry)| {
                    let (first, last) = (x_of(entry.year as f64), x_of(entry.last_year as f64));
                    let mark = if entry.year == entry.last_year { (first - DOT, first + DOT) } else { (first, last.max(first + 6.0)) };
                    (at, mark, chronicle.widths[at])
                })
                .collect();
            chronicle.placed = place(&marks, ((axis.height() - 2.0) / LANE) as usize, size.x);
            chronicle.placed_for = Some((span, size));
        }

        let painter = ui.painter_at(rect);
        painter.hline(rect.x_range(), axis.bottom(), Stroke::new(1.0_f32, theme::BORDER));
        let (mut year, step) = round_years(span, axis.width());
        while year as f64 <= span.1 {
            let x = rect.left() + x_of(year as f64);
            painter.vline(x, axis.y_range(), Stroke::new(1.0_f32, theme::HEADER));
            painter.vline(x, axis.bottom()..=axis.bottom() + 4.0, Stroke::new(1.0_f32, theme::GROUP_SEP));
            painter.text(pos2(x, axis.bottom() + 8.0), Align2::CENTER_TOP, year, FontId::proportional(11.0), theme::STATUS_TEXT);
            year += step;
        }

        let open = state.document.as_ref().map(|open| open.id());
        let mut wish = None;
        for placed in &chronicle.placed {
            let entry = &entries[placed.at];
            let is_chosen = match entry.thing.document {
                Some(document) => open == Some(document),
                None => open.is_none() && state.chosen == entry.thing.note.map_or(Chosen::Nothing, Chosen::Note),
            };
            let y = axis.bottom() - 13.0 - LANE * placed.lane as f32;
            let mark = (rect.left() + placed.mark.0, rect.left() + placed.mark.1);
            let name = placed.name.map(|start| (rect.left() + start, painter.layout_job(job(entry, notes, is_chosen))));
            let ends = name.as_ref().map_or(mark, |(start, name)| (mark.0.min(*start), mark.1.max(start + name.size().x)));
            let place = Rect::from_x_y_ranges(ends.0 - 4.0..=ends.1 + 4.0, y - LANE / 2.0..=y + LANE / 2.0).intersect(rect);
            if !place.is_positive() {
                continue;
            }
            let on_it = ui.interact(place, Id::new(("chronicle", entry.thing.note, entry.thing.document)), Sense::click());
            if is_chosen || on_it.hovered() {
                painter.rect_filled(place, 2.0, if is_chosen { theme::SEL_BG } else { theme::HOVER });
            }
            let is_event = entry.thing.document.is_none();
            let border = Stroke::new(1.0_f32, if is_chosen { theme::SEL_ICON } else { theme::STATUS_TEXT });
            if entry.year == entry.last_year {
                let centre = pos2((mark.0 + mark.1) / 2.0, y);
                if is_event { painter.circle_filled(centre, DOT, theme::STATUS_TEXT) } else { painter.circle_stroke(centre, DOT, border) };
            } else {
                let height = if placed.is_name_inside { 17.0 } else { 9.0 };
                let bar = Rect::from_x_y_ranges(mark.0..=mark.1, y - height / 2.0..=y + height / 2.0);
                // a name must be read on it
                let fill = if !is_event { theme::HEADER } else if placed.is_name_inside { theme::HOVER_BORDER } else { theme::STATUS_TEXT };
                painter.rect(bar, 2.0, fill, if is_event { Stroke::NONE } else { border }, StrokeKind::Inside);
            }
            on_it.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, is_chosen, words(entry, notes).0));
            if on_it.clicked() {
                wish = Some(Wish::Show { note: entry.thing.note, document: entry.thing.document });
            }
            match name {
                Some((start, name)) => painter.galley(pos2(start, y - name.size().y / 2.0), name, theme::TEXT),
                None => drop(on_it.on_hover_ui(|ui| {
                    let (name, date) = words(entry, notes);
                    ui.label(format!("{name}\n{date}"));
                })),
            }
        }
        if let Some(wish) = wish {
            self.grant_lore(ui.ctx(), wish);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_find_a_lane_or_leave_only_a_mark() {
        let dot = |at: usize, x: f32, name: f32| (at, (x - DOT, x + DOT), name);
        // the second one meets the name of the first, the third does not
        let placed = place(&[dot(0, 100.0, 50.0), dot(1, 120.0, 50.0), dot(2, 200.0, 50.0), dot(3, 380.0, 50.0)], 2, 400.0);
        assert_eq!(placed.iter().map(|placed| (placed.lane, placed.name)).collect::<Vec<_>>(), [(0, Some(110.0)), (1, Some(130.0)), (0, Some(210.0)), (0, Some(320.0))], "the last one has its name before it");
        let placed = place(&[dot(0, 100.0, 50.0), dot(1, 140.0, 50.0), dot(2, 190.0, 50.0)], 1, 400.0);
        assert_eq!(placed.iter().map(|placed| placed.name.is_some()).collect::<Vec<_>>(), [true, false, true], "the mark stays, over the name if it must");
        // a long time has its name inside, also when it began before what shows
        let long = place(&[(0, (-50.0, 300.0), 80.0)], 1, 400.0);
        assert_eq!((long[0].name, long[0].is_name_inside), (Some(IN_BAR), true));
    }

    #[test]
    fn years_are_round() {
        assert_eq!([round_years((1180.0, 2026.0), 880.0), round_years((1636.0, 1652.0), 880.0), round_years((-30.0, 30.0), 128.0)], [(1200, 100), (1636, 2), (0, 50)]);
    }
}
