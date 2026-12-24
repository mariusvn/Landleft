//! The Timeline panel: which moment of the world the map shows.

use crate::app::App;
use crate::navigation::Navigation;
use crate::panels::Panel;
use crate::reading::Reading;
use crate::tool::Tool;
use egui::{pos2, Align2, Context, FontId, Rect, Sense, Stroke, Ui};
use i18n::tr;
use store::{Millis, Revision};
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::theme;

/// The upload before or after the one shown (None: the present, which is the last one).
fn step(uploads: &[(Revision, Millis)], shown: Option<Revision>, by: isize) -> Option<Revision> {
    let last = uploads.len().checked_sub(1)?;
    let at = shown.map_or(last, |shown| uploads.partition_point(|upload| upload.0 < shown));
    let at = at.saturating_add_signed(by).min(last);
    (at < last).then(|| uploads[at].0)
}

/// The last upload made at this moment or before; the first one before it.
fn at_moment(uploads: &[(Revision, Millis)], moment: Millis) -> Option<Revision> {
    let at = uploads.partition_point(|upload| upload.1 <= moment).saturating_sub(1);
    (at + 1 < uploads.len()).then(|| uploads[at].0)
}

fn local(at: Millis) -> Option<jiff::ZonedDateTime> {
    Some(jiff::Timestamp::from_millisecond(at).ok()?.to_zoned_datetime(jiff::tz::TimeZone::system()))
}

fn month_name(at: &jiff::ZonedDateTime) -> &'static str {
    match at.month() {
        1 => tr!("January"),
        2 => tr!("February"),
        3 => tr!("March"),
        4 => tr!("April"),
        5 => tr!("May"),
        6 => tr!("June"),
        7 => tr!("July"),
        8 => tr!("August"),
        9 => tr!("September"),
        10 => tr!("October"),
        11 => tr!("November"),
        _ => tr!("December"),
    }
}

/// In the time of this computer, as all that follow.
pub fn date_text(at: Millis) -> String {
    let Some(date) = local(at) else { return String::new() };
    tr!("{day} {month} {year}, {time}", day = date.day(), month = month_name(&date), year = date.year(), time = time_text(at))
}

/// Without the time, and without the year when it is this one.
pub fn day_text(at: Millis) -> String {
    let (Some(at), Some(now)) = (local(at), local(store::now())) else { return String::new() };
    let day = format!("{} {}", at.day(), month_name(&at));
    if at.year() == now.year() { day } else { format!("{day} {}", at.year()) }
}

pub fn time_text(at: Millis) -> String {
    local(at).map_or(String::new(), |at| format!("{:02}:{:02}", at.hour(), at.minute()))
}

/// As short as it can be told: "Today 16:38", "18 December 22:31".
pub fn short_date_text(at: Millis) -> String {
    let (Some(date), Some(now)) = (local(at), local(store::now())) else { return String::new() };
    let time = time_text(at);
    if date.date() == now.date() {
        tr!("Today {time}", time = time)
    } else if now.date().yesterday().is_ok_and(|yesterday| date.date() == yesterday) {
        tr!("Yesterday {time}", time = time)
    } else if date.year() == now.year() {
        tr!("{day} {month} {time}", day = date.day(), month = month_name(&date), time = time)
    } else {
        date_text(at)
    }
}

/// The same after other words: "today 16:38".
pub fn date_in_a_sentence(at: Millis) -> String {
    let date = short_date_text(at);
    let mut letters = date.chars();
    letters.next().map_or(String::new(), |first| first.to_lowercase().chain(letters).collect())
}

/// "2 minutes ago" for what is recent.
pub fn ago_text(at: Millis) -> String {
    match (store::now() - at) / 60_000 {
        ..1 => tr!("just now").into(),
        1 => tr!("a minute ago").into(),
        minutes @ 2..60 => tr!("{count} minutes ago", count = minutes),
        _ => short_date_text(at),
    }
}

/// The part of an axis that shows: first and last moments. In milliseconds here, in years in the Chronicle.
pub type Span = (f64, f64);

/// A minute from an end to the other.
const SHORTEST_SPAN: f64 = 60_000.0;

/// `factor` times as long, where what is at `anchor` (0 to 1 along the axis) stays there; never out of `whole`.
pub fn zoomed(span: Span, whole: Span, factor: f64, anchor: f64, shortest: f64) -> Span {
    let length = ((span.1 - span.0) * factor).max(shortest).min(whole.1 - whole.0);
    let first = span.0 + (span.1 - span.0 - length) * anchor;
    moved((first, first + length), whole, 0.0)
}

pub fn moved(span: Span, whole: Span, by: f64) -> Span {
    let length = span.1 - span.0;
    let first = (span.0 + by).min(whole.1 - length).max(whole.0);
    (first, first + length)
}

/// What the wheel, the trackpad and the right button do to the part of an axis that shows. The panel does not scroll with it.
/// `under_pointer`: what takes the wheel, when things on the axis take the clicks.
pub fn follow_mouse(ui: &Ui, response: &egui::Response, under_pointer: &egui::Response, axis: Rect, span: Span, whole: Span, shortest: f64) -> Span {
    let mut span = span;
    let along = |points: f32, span: Span| moved(span, whole, -(points / axis.width()) as f64 * (span.1 - span.0));
    if let Some(at) = under_pointer.hover_pos() {
        let navigation = Navigation::read(ui);
        // up and down, two fingers scroll the panel
        let is_sideways = navigation.scroll.x.abs() > navigation.scroll.y.abs();
        if is_sideways {
            span = along(navigation.scroll.x, span);
        }
        let enlargement = navigation.enlargement();
        if enlargement != 1.0 {
            let anchor = ((at.x - axis.left()) / axis.width()).clamp(0.0, 1.0) as f64;
            span = zoomed(span, whole, 1.0 / enlargement, anchor, shortest);
        }
        if is_sideways || enlargement != 1.0 {
            ui.ctx().input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
        }
    }
    if response.dragged_by(egui::PointerButton::Secondary) {
        span = along(response.drag_delta().x, span);
    }
    span
}

pub const TOOL: Tool = Tool {
    panels: &[Panel::Timeline],
    panel: |app, ui, _| app.timeline(ui),
    frame: |app, ctx| app.show_wanted_past(ctx),
    on_world: |app, _| app.tools.timeline = State::default(),
    is_busy: |app| app.tools.timeline.showing.is_running(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// None: the whole history.
    span: Option<Span>,
    /// The date the pictures were last asked for: they follow `OpenWorld::past`.
    shown: Option<Revision>,
    showing: Reading<store::Result<Option<Revision>>>,
}

impl App {
    /// Shows the map as it was after an upload; None: as it is.
    pub fn show_past(&mut self, revision: Option<Revision>) {
        if let Some(world) = &mut self.world {
            world.past = revision;
        }
    }

    /// What changed since a date takes a moment to read: one date at a time, and the last one wanted next.
    fn show_wanted_past(&mut self, ctx: &Context) {
        let Some(world) = &mut self.world else { return };
        let state = &mut self.tools.timeline;
        match state.showing.finished() {
            Some(Ok(shown)) => state.shown = shown,
            Some(Err(e)) => (world.past, self.status) = (state.shown, Some((e.to_string(), true))),
            None => {}
        }
        let Some(here) = &world.here else {
            // the host is told with the tiles that show
            state.shown = world.past;
            return;
        };
        if world.past != state.shown && !state.showing.is_running() {
            let (tiles, past) = (here.tiles.clone(), world.past);
            state.showing = Reading::start(ctx, move || tiles.show_at(past).map(|()| past));
        }
    }

    pub fn timeline(&mut self, ui: &mut Ui) {
        let Some(world) = &self.world else { return };
        let uploads = &world.content.uploads;
        let (Some(first), Some(last)) = (uploads.first(), uploads.last()) else {
            ui::panels::message(ui, tr!("Nothing here yet"));
            return;
        };
        let shown = world.past;
        let shown_at = shown.and_then(|shown| uploads.iter().find(|upload| upload.0 == shown)).unwrap_or(last).1;
        let mut wanted = shown;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (icon, tooltip, by) in [(icon!("chevron-left"), tr!("Previous changeset"), -1), (icon!("chevron-right"), tr!("Next changeset"), 1)] {
                let next = step(uploads, shown, by);
                if icons::button(ui, 24.0, icon, tooltip, next != shown, false).clicked() {
                    wanted = next;
                }
            }
            ui.label(date_text(shown_at));
            if dialog::button(ui, tr!("Back to Now"), ButtonKind::Plain, shown.is_some()).clicked() {
                wanted = None;
            }
            dialog::hint(ui, tr!("Editors keep receiving the present"));
        });

        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), Sense::click_and_drag());
        let axis = Rect::from_min_max(pos2(rect.left() + 14.0, rect.top() + 16.0), pos2(rect.right() - 14.0, rect.bottom() - 18.0));
        let whole = (first.1 as f64, store::now().max(last.1).max(first.1 + 1) as f64);
        let along = |at: egui::Pos2| ((at.x - axis.left()) / axis.width()).clamp(0.0, 1.0) as f64;
        let span = follow_mouse(ui, &response, &response, axis, self.tools.timeline.span.unwrap_or(whole), whole, SHORTEST_SPAN);
        let is_whole = span.1 - span.0 >= whole.1 - whole.0;
        self.tools.timeline.span = (!is_whole).then_some(span);
        let x_of = |at: Millis| axis.left() + ((at as f64 - span.0) / (span.1 - span.0)) as f32 * axis.width();
        let is_chosen = response.is_pointer_button_down_on() && ui.input(|input| input.pointer.primary_down());
        if let Some(at) = response.interact_pointer_pos().filter(|_| is_chosen) {
            wanted = at_moment(uploads, (span.0 + along(at) * (span.1 - span.0)) as Millis);
        }
        let painter = ui.painter_at(rect);
        painter.hline(axis.x_range(), axis.bottom(), Stroke::new(1.0_f32, theme::GROUP_SEP));
        // a long history has more uploads than the axis has pixels
        let mut drawn = f32::NEG_INFINITY;
        for upload in &uploads[uploads.partition_point(|upload| (upload.1 as f64) < span.0)..] {
            let x = x_of(upload.1);
            if x > axis.right() + 0.5 {
                break;
            }
            if x - drawn >= 1.0 {
                painter.vline(x, axis.bottom() - 14.0..=axis.bottom(), Stroke::new(1.0_f32, theme::STATUS_TEXT));
                drawn = x;
            }
        }
        let small = FontId::proportional(10.5);
        painter.text(pos2(axis.left(), axis.bottom() + 4.0), Align2::LEFT_TOP, date_text(span.0 as Millis), small.clone(), theme::STATUS_TEXT);
        let end = if span.1 < whole.1 { date_text(span.1 as Millis) } else { tr!("Now").into() };
        painter.text(pos2(axis.right(), axis.bottom() + 4.0), Align2::RIGHT_TOP, end, small, theme::STATUS_TEXT);
        let x = x_of(if shown.is_some() { shown_at } else { whole.1 as Millis });
        if shown.is_some() && x < axis.right() {
            painter.rect_filled(Rect::from_x_y_ranges(x.max(axis.left())..=axis.right(), axis.y_range()), 0.0, theme::WARN.gamma_multiply(0.12));
        }
        if (axis.left() - 0.5..=axis.right() + 0.5).contains(&x) {
            painter.vline(x, axis.y_range(), Stroke::new(2.0_f32, theme::WARN));
            painter.circle_filled(pos2(x, axis.top()), 4.0, theme::WARN);
        }
        response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if let Some(revision) = self.restore_flags(ui, axis, x_of) {
            wanted = (revision < last.0).then_some(revision);
        }
        if wanted != shown {
            self.show_past(wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_history_is_looked_at_closely() {
        let whole = (0.0, 1e9);
        let half = zoomed(whole, whole, 0.5, 0.25, SHORTEST_SPAN);
        assert_eq!(half, (1.25e8, 6.25e8), "a quarter of the way stays there");
        assert_eq!((zoomed(half, whole, 8.0, 0.9, SHORTEST_SPAN), zoomed(half, whole, 1e-9, 0.0, SHORTEST_SPAN)), (whole, (1.25e8, 1.25e8 + SHORTEST_SPAN)));
        assert_eq!((moved(half, whole, -1e9), moved(half, whole, 1e9)), ((0.0, 5e8), (5e8, 1e9)));
        // shorter than the shortest
        assert_eq!(zoomed((5.0, 6.0), (5.0, 6.0), 0.5, 0.5, SHORTEST_SPAN), (5.0, 6.0));
    }

    #[test]
    fn goes_from_upload_to_upload() {
        // two uploads can have the same time
        let uploads = [(1, 100), (2, 200), (3, 200), (4, 900)];
        assert_eq!([step(&uploads, None, -1), step(&uploads, Some(3), -1), step(&uploads, Some(1), -1)], [Some(3), Some(2), Some(1)]);
        assert_eq!([step(&uploads, Some(1), 1), step(&uploads, Some(3), 1), step(&uploads, None, 1)], [Some(2), None, None]);
        assert_eq!([0, 100, 199, 200, 899, 900, 5000].map(|moment| at_moment(&uploads, moment)), [Some(1), Some(1), Some(1), Some(3), Some(3), None, None]);
        assert_eq!((step(&[], None, -1), at_moment(&[], 5), step(&uploads[..1], None, -1)), (None, None, None));
    }
}
