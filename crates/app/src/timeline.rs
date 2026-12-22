//! The Timeline panel: which moment of the world the map shows.

use crate::app::App;
use crate::panels::Panel;
use crate::tool::Tool;
use egui::{pos2, Align2, FontId, Rect, Sense, Stroke, Ui};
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

/// In the time of this computer.
pub fn date_text(at: Millis) -> String {
    let Ok(at) = jiff::Timestamp::from_millisecond(at) else { return String::new() };
    let at = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    let month = match at.month() {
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
    };
    tr!("{day} {month} {year}, {time}", day = at.day(), month = month, year = at.year(), time = format!("{:02}:{:02}", at.hour(), at.minute()))
}

pub const TOOL: Tool = Tool { panels: &[Panel::Timeline], panel: |app, ui, _| app.timeline(ui), ..Tool::NONE };

impl App {
    /// Shows the map as it was after an upload; None: as it is.
    pub fn show_past(&mut self, revision: Option<Revision>) {
        let Some(world) = &mut self.world else { return };
        if let Err(e) = world.show_past(revision) {
            self.status = Some((e.to_string(), true));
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
        let length = (store::now().max(last.1) - first.1).max(1) as f64;
        let x_of = |at: Millis| axis.left() + ((at - first.1) as f64 / length) as f32 * axis.width();
        if let Some(at) = response.interact_pointer_pos().filter(|_| response.is_pointer_button_down_on()) {
            wanted = at_moment(uploads, first.1 + (((at.x - axis.left()) / axis.width()).clamp(0.0, 1.0) as f64 * length) as Millis);
        }
        let painter = ui.painter_at(rect);
        painter.hline(axis.x_range(), axis.bottom(), Stroke::new(1.0_f32, theme::GROUP_SEP));
        // a long history has more uploads than the axis has pixels
        let mut drawn = f32::NEG_INFINITY;
        for upload in uploads {
            let x = x_of(upload.1);
            if x - drawn >= 1.0 {
                painter.vline(x, axis.bottom() - 14.0..=axis.bottom(), Stroke::new(1.0_f32, theme::STATUS_TEXT));
                drawn = x;
            }
        }
        let small = FontId::proportional(10.5);
        painter.text(pos2(axis.left(), axis.bottom() + 4.0), Align2::LEFT_TOP, date_text(first.1), small.clone(), theme::STATUS_TEXT);
        painter.text(pos2(axis.right(), axis.bottom() + 4.0), Align2::RIGHT_TOP, tr!("Now"), small, theme::STATUS_TEXT);
        let x = if shown.is_some() { x_of(shown_at) } else { axis.right() };
        if shown.is_some() {
            painter.rect_filled(Rect::from_x_y_ranges(x..=axis.right(), axis.y_range()), 0.0, theme::WARN.gamma_multiply(0.12));
        }
        painter.vline(x, axis.y_range(), Stroke::new(2.0_f32, theme::WARN));
        painter.circle_filled(pos2(x, axis.top()), 4.0, theme::WARN);
        response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if wanted != shown {
            self.show_past(wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
