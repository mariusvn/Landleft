//! The World and Changesets panels.

use crate::action::Action;
use crate::app::App;
use crate::open_world::Changesets;
use crate::panels::Panel;
use crate::timeline::{ago_text, short_date_text};
use crate::tool::Tool;
use crate::view::{self, MapView};
use crate::world_properties;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui};
use i18n::{group_digits, tr};
use session::{Asked, ReadChangesets, MOST_CHANGESETS};
use store::{Base, Changeset, Kind, Right};
use ui::dialog;
use ui::icons::{self, icon};
use ui::panels;
use ui::theme;

const ROW_HEIGHT: f32 = 38.0;
/// Of each of the three columns of numbers.
const NUMBER_WIDTH: f32 = 26.0;

pub const TOOL: Tool = Tool {
    actions: &[Action::WorldProperties],
    run: |app, _, _| app.open_properties(),
    unavailable: |app, _| world_properties::unavailable(app),
    panels: &[Panel::World, Panel::Changesets],
    panel: |app, ui, panel| if panel == Panel::World { app.world_panel(ui) } else { app.changesets_panel(ui) },
    footers: &[Panel::World, Panel::Changesets],
    footer: |app, ui, panel| app.world_panels_footer(ui, panel),
    note: |app, panel| if panel == Panel::Changesets { app.changesets_note() } else { String::new() },
    frame: |app, ctx| {
        app.follow_changesets();
        world_properties::show(app, ctx);
    },
    on_map: |app, ui, _, view| {
        if let Some(changeset) = app.tools.world_panels.hovered.take() {
            app.outline_changeset(ui, view, changeset);
        }
    },
    on_world: |app, _| app.tools.world_panels = State::default(),
    on_news: world_properties::hear,
    is_busy: |app| app.tools.world_panels.reading.is_running() || app.tools.world_panels.properties.is_busy(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// The changeset under the pointer, for this frame only.
    hovered: Option<i64>,
    /// The last one clicked.
    pub chosen: Option<i64>,
    /// Changesets that are about to show.
    reading: Asked<Vec<Changeset>>,
    /// What was asked for last: not again at each frame if it could not be read.
    asked: Option<ReadChangesets>,
    /// Those of a lower rank are still to be read in advance. None: all are.
    unread: Option<u32>,
    pub properties: world_properties::State,
}

pub fn count_text(count: u64) -> String {
    group_digits(count as i64)
}

/// "None", or the kinds there are: "1,204 nodes, 96 ways".
fn objects_text(counts: &store::Counts) -> String {
    let said = [(Kind::Node, counts.nodes), (Kind::Way, counts.ways), (Kind::Relation, counts.relations)].into_iter().filter(|(_, count)| *count > 0).map(|(kind, count)| {
        let is_plural = i18n::is_plural(count as usize);
        let count = count_text(count);
        match kind {
            Kind::Node if is_plural => tr!("{count} nodes", count = count),
            Kind::Node => tr!("{count} node", count = count),
            Kind::Way if is_plural => tr!("{count} ways", count = count),
            Kind::Way => tr!("{count} way", count = count),
            Kind::Relation if is_plural => tr!("{count} relations", count = count),
            Kind::Relation => tr!("{count} relation", count = count),
        }
    });
    let said = said.collect::<Vec<_>>().join(", ");
    if said.is_empty() { tr!("None").into() } else { said }
}

/// "124 KB", "2.5 GB".
pub fn size_text(bytes: u64) -> String {
    let units = [tr!("KB"), tr!("MB"), tr!("GB")];
    let mut size = bytes as f64 / 1000.0;
    let mut unit = 0;
    while size >= 999.5 && unit < 2 {
        size /= 1000.0;
        unit += 1;
    }
    format!("{} {}", i18n::format_decimal(size, usize::from(unit > 0 && size < 9.95)), units[unit])
}

pub fn comment(changeset: &Changeset) -> Option<&str> {
    changeset.tags.iter().find(|tag| tag.0 == "comment").map(|tag| tag.1.trim()).filter(|comment| !comment.is_empty())
}

impl App {
    fn world_panel(&self, ui: &mut Ui) {
        let Some(world) = &self.world else { return };
        let content = &world.content;
        let rows = [
            (tr!("Name"), world.name.clone()),
            (tr!("Starts as"), if world.base == Base::Land { tr!("Land") } else { tr!("Ocean") }.into()),
            (tr!("Objects"), objects_text(&content.counts)),
            (tr!("File"), match &world.afar {
                None => tr!("{size} on this computer", size = size_text(content.file_size)),
                Some(afar) => tr!("{size} on the computer of {host}", size = size_text(content.file_size), host = afar.host),
            }),
            (tr!("Last change"), content.last_upload.as_ref().map_or(tr!("None").into(), |last| tr!("{when}, by {name}", when = ago_text(last.at), name = last.user_name))),
        ];
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0 + 20.0 * rows.len() as f32), Sense::hover());
        for (i, (label, value)) in rows.iter().enumerate() {
            let y = rect.top() + 14.0 + 20.0 * i as f32;
            panels::fit_text(ui, pos2(rect.left() + 8.0, y), label, panels::body_font(), theme::WEAK, 90.0);
            panels::fit_text(ui, pos2(rect.left() + 108.0, y), value, panels::body_font(), theme::TEXT, rect.right() - rect.left() - 116.0);
        }
    }

    /// The buttons under a panel of this file.
    fn world_panels_footer(&mut self, ui: &mut Ui, panel: Panel) {
        if panel == Panel::World {
            self.footer_button(ui, Action::WorldProperties);
            self.footer_button(ui, Action::TagDictionary);
            return;
        }
        let Some(world) = &self.world else { return };
        let chosen = self.tools.world_panels.chosen.and_then(|id| world.content.changesets.find(id).cloned());
        let refusal = world.session.check(Right::History).err().map(|refusal| refusal.to_string());
        let undo = dialog::button(ui, tr!("Undo This Changeset…"), dialog::ButtonKind::Danger, chosen.is_some() && refusal.is_none());
        let undo = undo.on_disabled_hover_text(refusal.unwrap_or_else(|| tr!("Click a changeset first").into()));
        if let Some(changeset) = chosen.filter(|_| undo.clicked()) {
            self.ask_undo(changeset);
        }
        if dialog::button(ui, tr!("Open History"), dialog::ButtonKind::Plain, self.layout != crate::panels::Layout::History).clicked() {
            self.pending.push(Action::LayoutHistory);
        }
    }

    /// Beside the title of the Changesets panel.
    fn changesets_note(&self) -> String {
        let today = self.world.as_ref().map_or(0, |world| count_of_today(&world.content.changesets));
        if today > 0 { tr!("{count} today", count = today) } else { String::new() }
    }

    fn follow_changesets(&mut self) {
        let (Some(world), state) = (&mut self.world, &mut self.tools.world_panels) else { return };
        match (state.reading.finished(), &state.asked) {
            (Some(Ok(changesets)), Some(asked)) => world.content.changesets.keep((asked.first..).zip(changesets)),
            (Some(Err(e)), _) => self.status = Some((e.to_string(), true)),
            _ => {}
        }
    }

    fn changesets_panel(&mut self, ui: &mut Ui) {
        self.follow_changesets();
        let Some(world) = &self.world else { return };
        let changesets = &world.content.changesets;
        let count = changesets.count;
        if count == 0 {
            return panels::message(ui, tr!("No upload yet"));
        }
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        panels::fit_text(ui, pos2(head.left() + 8.0, head.center().y), tr!("Comment"), panels::body_font(), theme::WEAK, 200.0);
        let column = |rect: Rect, index: usize| rect.right() - 8.0 - NUMBER_WIDTH * (2 - index) as f32;
        for (i, (icon, color, tooltip)) in [(icon!("add"), dialog::OK, tr!("Created")), (icon!("edit"), theme::SEL_ICON, tr!("Modified")), (icon!("delete"), dialog::DANGER, tr!("Deleted"))].into_iter().enumerate() {
            let at = pos2(column(head, i) - 6.0, head.center().y);
            icons::paint(ui, icon, at, 12.0, color);
            ui.interact(Rect::from_center_size(at, vec2(NUMBER_WIDTH, 22.0)), ui.id().with(("changes", i)), Sense::hover()).on_hover_text(tooltip);
        }
        // a world may have thousands: only those that show are laid out
        let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT * count as f32), Sense::hover());
        let row_at = |y: f32| ((y - list.top()) / ROW_HEIGHT).max(0.0) as u32;
        let mut clicked = None;
        let shown = row_at(ui.clip_rect().top())..(row_at(ui.clip_rect().bottom()) + 1).min(count);
        for index in shown.clone() {
            let rect = Rect::from_min_size(pos2(list.left(), list.top() + ROW_HEIGHT * index as f32), vec2(list.width(), ROW_HEIGHT));
            // not read yet: its place stays empty for a frame or two
            let Some(changeset) = changesets.latest(index) else {
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
                continue;
            };
            let response = ui.interact(rect, ui.id().with(("changeset", changeset.id)), Sense::click());
            let is_chosen = self.tools.world_panels.chosen == Some(changeset.id);
            let background = if is_chosen { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(rect, 0.0, background);
            ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
            let width = column(rect, 0) - NUMBER_WIDTH - rect.left();
            let (text, color) = match comment(changeset) {
                Some(comment) if is_chosen => (comment, theme::SEL_TEXT),
                Some(comment) => (comment, theme::TEXT),
                None => (tr!("No comment"), theme::WEAK),
            };
            panels::fit_text(ui, rect.left_top() + vec2(8.0, 11.0), text, panels::body_font(), color, width);
            let when = format!("{}, {}", short_date_text(changeset.last_change), changeset.user_name);
            panels::fit_text(ui, rect.left_top() + vec2(8.0, 27.0), &when, panels::body_font(), if is_chosen { theme::SEL_NOTE } else { theme::WEAK }, width);
            for (i, count) in [changeset.created, changeset.modified, changeset.deleted].into_iter().enumerate() {
                let color = if count == 0 { theme::DISABLED } else { theme::TEXT };
                ui.painter().text(pos2(column(rect, i), rect.center().y), Align2::RIGHT_CENTER, short_count(count), FontId::proportional(12.0), color);
            }
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_chosen, text));
            if response.hovered() {
                self.tools.world_panels.hovered = Some(changeset.id);
            }
            if response.clicked() {
                clicked = Some((changeset.id, changeset.area));
            }
        }
        let state = &mut self.tools.world_panels;
        if !state.reading.is_running() {
            // all those of today are counted beside the title
            let today = count_of_today(changesets);
            let mut wanted = changesets.to_read(shown).or_else(|| changesets.to_read(today..(today + 1).min(count)));
            let unread = state.unread.unwrap_or(count);
            if wanted.is_none() && unread > 0 && world.session.here().is_some() {
                // all of them, little by little: the list has no empty rows while its scrollbar is dragged
                let first = unread.saturating_sub(MOST_CHANGESETS);
                (wanted, state.unread) = (Some(ReadChangesets { first, count: unread - first }), Some(first));
            }
            if wanted.is_some() && wanted != state.asked {
                state.reading = wanted.clone().map(|wanted| world.session.ask(wanted)).unwrap_or_default();
                state.asked = wanted;
            }
        }
        if let Some((id, area)) = clicked {
            // a second click hides what it did
            let is_shown = self.tools.world_panels.chosen == Some(id);
            self.tools.world_panels.chosen = (!is_shown).then_some(id);
            if let Some(area) = area.filter(|_| !is_shown) {
                self.go_to(view::corners(area));
            }
        }
    }

    /// Where a changeset is, and in short what it did.
    fn outline_changeset(&self, ui: &Ui, view: &MapView, id: i64) {
        let Some(changeset) = self.world.as_ref().and_then(|world| world.content.changesets.find(id)) else { return };
        let Some(area) = changeset.area else { return };
        let painter = ui.painter_at(view.rect);
        let rect = view.place(view::corners(area), ui.ctx().pixels_per_point()).expand(4.0);
        painter.rect_stroke(rect, 2.0, Stroke::new(2.0_f32, theme::ACCENT), StrokeKind::Outside);
        let changes = tr!("{created} created, {modified} modified, {deleted} deleted", created = count_text(changeset.created.into()), modified = count_text(changeset.modified.into()), deleted = count_text(changeset.deleted.into()));
        let lines = [(comment(changeset).unwrap_or(tr!("No comment")).to_string(), theme::TEXT), (format!("{}, {}", changeset.user_name, ago_text(changeset.last_change)), theme::WEAK), (changes, theme::WEAK)];
        let texts = lines.map(|(text, color)| {
            let wrap = egui::text::TextWrapping::truncate_at_width(300.0);
            painter.layout_job(egui::text::LayoutJob { wrap, ..egui::text::LayoutJob::simple_singleline(text, panels::body_font(), color) })
        });
        let size = vec2(texts.iter().map(|text| text.size().x).fold(0.0, f32::max) + 20.0, 58.0);
        // beside it, wherever there is room
        let shown = view.rect.shrink(10.0);
        let corner = pos2(rect.right() + 8.0, rect.center().y).clamp(shown.min, shown.max - size);
        painter.rect(Rect::from_min_size(corner, size), 3.0, theme::BAR, Stroke::new(1.0_f32, theme::GROUP_SEP), StrokeKind::Inside);
        for (i, text) in texts.into_iter().enumerate() {
            painter.galley(corner + vec2(10.0, 5.0 + 16.0 * i as f32), text, theme::TEXT);
        }
    }
}

/// Among those that were read.
fn count_of_today(changesets: &Changesets) -> u32 {
    let midnight = jiff::ZonedDateTime::now().start_of_day().map_or(i64::MAX, |midnight| midnight.timestamp().as_millisecond());
    (0..changesets.count).take_while(|&place| changesets.latest(place).is_some_and(|changeset| changeset.last_change >= midnight)).count() as u32
}

/// Fits in its column: "9999", "31k", "4M".
fn short_count(count: u32) -> String {
    match count {
        ..10_000 => count.to_string(),
        10_000..1_000_000 => format!("{}k", count / 1000),
        _ => format!("{}M", count / 1_000_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_short() {
        assert_eq!([0, 999, 124_000, 1_230_000, 2_504_000_000, 25_000_000_000].map(size_text), ["0 KB", "1 KB", "124 KB", "1.2 MB", "2.5 GB", "25 GB"]);
        assert_eq!([0, 9999, 31_415, 4_000_000].map(short_count), ["0", "9999", "31k", "4M"]);
        assert_eq!(objects_text(&store::Counts { nodes: 1204, ways: 1, relations: 0 }), "1,204 nodes, 1 way");
        assert_eq!(objects_text(&Default::default()), "None");
    }
}
