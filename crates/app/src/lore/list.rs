//! The Lore panel: The World, the notes by type, and what was removed.

use super::{caret, note_icon, row_colours, years_text, Chosen, Notes, Wish};
use crate::action::Action;
use crate::app::App;
use crate::timeline::short_date_text;
use egui::{pos2, vec2, Id, Rect, Sense, Ui};
use i18n::tr;
use session::{LoreId, LoreToExport};
use std::collections::HashSet;
use store::{fold, LORE_KINDS};
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

const ROW_HEIGHT: f32 = 24.0;
/// The word of the last group among those that can be folded.
const REMOVED: &str = "removed";

pub struct State {
    filter: String,
    /// Words of the types whose notes are hidden.
    folded: HashSet<&'static str>,
    rows: Vec<Row>,
    /// The notes, the filter or what is folded changed since the rows were made.
    pub is_old: bool,
}

impl Default for State {
    fn default() -> State {
        State { filter: String::new(), folded: HashSet::from([REMOVED]), rows: Vec::new(), is_old: true }
    }
}

/// One line of the list. All have the same height: only those that show are looked at.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    World,
    /// The place of the type in `LORE_KINDS`, and how many notes it has.
    Kind(usize, usize),
    /// Its place in `Lore::notes`.
    Note(usize),
    /// How many there are.
    Removed(usize),
    /// Its place in `Lore::removed`.
    RemovedOne(usize),
}

fn rows(notes: &Notes, filter: &str, folded: &HashSet<&str>) -> Vec<Row> {
    let filter = fold(filter.trim());
    let is_found = |name: &str| filter.is_empty() || fold(name).contains(&filter);
    let is_open = |word: &str| !filter.is_empty() || !folded.contains(word);
    let mut rows = Vec::with_capacity(notes.lore.notes.len() + LORE_KINDS.len() + 2);
    if is_found(tr!("The World")) {
        rows.push(Row::World);
    }
    // they come by type
    let found: Vec<usize> = (0..notes.lore.notes.len()).filter(|&at| is_found(&notes.lore.notes[at].name)).collect();
    for of_kind in found.chunk_by(|&a, &b| notes.places[a].1 == notes.places[b].1) {
        let kind = notes.places[of_kind[0]].1;
        rows.push(Row::Kind(kind, of_kind.len()));
        if is_open(LORE_KINDS[kind].word) {
            rows.extend(of_kind.iter().map(|&at| Row::Note(at)));
        }
    }
    let removed: Vec<usize> = (0..notes.lore.removed.len()).filter(|&at| is_found(&notes.lore.removed[at].thing.name)).collect();
    if !removed.is_empty() {
        rows.push(Row::Removed(removed.len()));
        if is_open(REMOVED) {
            rows.extend(removed.into_iter().map(Row::RemovedOne));
        }
    }
    rows
}

impl App {
    pub(super) fn lore_list(&mut self, ui: &mut Ui) {
        let refusal = self.lore_refusal();
        let state = &mut self.tools.lore;
        let list = &mut state.list;
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 4 }).show(ui, |ui| {
            let field = egui::TextEdit::singleline(&mut list.filter).hint_text(tr!("Filter notes")).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(7, 4));
            list.is_old |= ui.add(field).changed();
        });
        let Some(notes) = &state.notes else { return };
        if std::mem::take(&mut list.is_old) {
            list.rows = rows(notes, &list.filter, &list.folded);
        }
        if list.rows.is_empty() {
            return message(ui, tr!("Nothing found"));
        }
        let mut wish = None;
        let mut turned = None;
        let (all, folded, chosen) = (&list.rows, &list.folded, state.chosen);
        egui::ScrollArea::vertical().id_salt("notes").auto_shrink(false).max_height(ui.available_height().max(60.0)).show_rows(ui, ROW_HEIGHT, all.len(), |ui, shown| {
            for &row in &all[shown] {
                let asked = match row {
                    Row::Kind(kind, count) => {
                        let kind = &LORE_KINDS[kind];
                        if group_row(ui, i18n::translate(kind.group), count, !folded.contains(kind.word), false) {
                            turned = Some(kind.word);
                        }
                        None
                    }
                    Row::Removed(count) => {
                        if group_row(ui, tr!("Removed"), count, !folded.contains(REMOVED), true) {
                            turned = Some(REMOVED);
                        }
                        None
                    }
                    Row::World => world_row(ui, notes, chosen == Chosen::World),
                    Row::Note(at) => note_row(ui, notes, at, chosen),
                    Row::RemovedOne(at) => removed_row(ui, notes, at, refusal),
                };
                if asked.is_some() {
                    wish = asked;
                }
            }
        });
        // while there is a filter, all that it finds shows
        if let Some(word) = turned.filter(|_| list.filter.trim().is_empty()) {
            if !list.folded.remove(word) {
                list.folded.insert(word);
            }
            list.is_old = true;
            ui.ctx().request_repaint();
        }
        if let Some(wish) = wish {
            self.grant_lore(ui.ctx(), wish);
        }
    }

    pub(super) fn lore_list_footer(&mut self, ui: &mut Ui) {
        let refusal = self.lore_refusal();
        // room for the icon, which this button cannot show by itself
        let button = dialog::button(ui, &format!("      {}", tr!("New Note")), ButtonKind::Plain, refusal.is_none()).on_disabled_hover_text(refusal.unwrap_or_default());
        icons::paint(ui, icon!("pin"), button.rect.left_center() + vec2(17.0, 0.0), 14.0, if refusal.is_none() { theme::ICON } else { theme::DISABLED });
        if button.clicked() {
            self.pending.push(Action::ModeNewNote);
        }
        let has_notes = self.tools.lore.notes.is_some();
        let (mut is_importing, mut is_exporting) = (false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            is_exporting = icons::button(ui, 24.0, icon!("export"), tr!("Export all documents as .md files, in folders"), has_notes, false).clicked();
            is_importing = icons::button(ui, 24.0, icon!("import"), refusal.unwrap_or(tr!("Import .md files into The World")), refusal.is_none(), false).clicked();
        });
        if is_exporting {
            let name = self.world.as_ref().map(|world| world.name.clone()).unwrap_or_default();
            self.grant_lore(ui.ctx(), Wish::Export(LoreToExport::All, name));
        }
        if is_importing {
            self.choose_lore(Chosen::World);
            self.grant_lore(ui.ctx(), Wish::Import);
        }
    }
}

/// Returns whether it was clicked.
fn group_row(ui: &mut Ui, name: &str, count: usize, is_open: bool, is_weak: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::HOVER);
    }
    caret(ui, pos2(rect.left() + 12.5, rect.center().y), is_open);
    let count = ui.painter().text(pos2(rect.right() - 9.0, rect.center().y), egui::Align2::RIGHT_CENTER, count, body_font(), theme::WEAK);
    fit_text(ui, pos2(rect.left() + 25.0, rect.center().y), name, body_font(), if is_weak { theme::WEAK } else { theme::MENU_TEXT }, count.left() - rect.left() - 33.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, name));
    response.clicked()
}

fn world_row(ui: &mut Ui, notes: &Notes, is_chosen: bool) -> Option<Wish> {
    let count = notes.lore.world_documents.len();
    let count = if i18n::is_plural(count) { tr!("{count} documents", count = count) } else { tr!("{count} document", count = count) };
    ui::panels::list_row(ui, is_chosen, Some(icon!("north")), tr!("The World"), &count).clicked().then_some(Wish::Choose(Chosen::World))
}

/// What a row under a type shows, but for its place.
struct InnerRow<'a> {
    icon: egui::ImageSource<'static>,
    name: &'a str,
    /// On the right.
    told: &'a str,
    is_chosen: bool,
    is_weak: bool,
}

/// `what`: its identity, so that a list that changes under the pointer does not mix the clicks.
fn inner_row(ui: &mut Ui, what: LoreId, row: InnerRow) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, Id::new(("lore row", what, row.is_weak)), Sense::click());
    let (background, text, told) = row_colours(row.is_chosen, response.hovered());
    ui.painter().rect_filled(rect, 0.0, background);
    let icon_colour = if row.is_chosen { theme::SEL_ICON } else if row.is_weak { theme::WEAK } else { theme::ICON };
    icons::paint(ui, row.icon, pos2(rect.left() + 32.0, rect.center().y), 14.0, icon_colour);
    let mut right = rect.right() - 9.0;
    if !row.told.is_empty() {
        right = ui.painter().text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, row.told, body_font(), told).left() - 8.0;
    }
    fit_text(ui, pos2(rect.left() + 47.0, rect.center().y), row.name, body_font(), if row.is_weak { theme::WEAK } else { text }, right - rect.left() - 47.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, row.is_chosen, row.name));
    response
}

fn note_row(ui: &mut Ui, notes: &Notes, at: usize, chosen: Chosen) -> Option<Wish> {
    let note = &notes.lore.notes[at];
    let years = notes.years.get(&note.id).map(|&years| years_text(years)).unwrap_or_default();
    let row = InnerRow { icon: note_icon(&note.kind), name: &note.name, told: &years, is_chosen: chosen == Chosen::Note(note.id), is_weak: false };
    let response = inner_row(ui, LoreId::Note(note.id), row);
    if response.double_clicked() {
        Some(Wish::GoTo(note.id))
    } else {
        response.clicked().then_some(Wish::Choose(Chosen::Note(note.id)))
    }
}

fn removed_row(ui: &mut Ui, notes: &Notes, at: usize, refusal: Option<&str>) -> Option<Wish> {
    let removed = &notes.lore.removed[at];
    let what = match (removed.thing.document, removed.thing.note) {
        (Some(document), _) => LoreId::Document(document),
        (None, Some(note)) => LoreId::Note(note),
        (None, None) => return None,
    };
    let of_note = removed.thing.document.and(removed.thing.note).and_then(|note| notes.note(note));
    let name = of_note.map_or(removed.thing.name.clone(), |note| format!("{}: {}", note.name, removed.thing.name));
    let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), ROW_HEIGHT));
    let is_under_pointer = ui.rect_contains_pointer(place);
    let told = if is_under_pointer { String::new() } else { short_date_text(removed.at) };
    let icon = removed.kind.as_ref().map_or(icon!("list"), |kind| note_icon(kind));
    inner_row(ui, what, InnerRow { icon, name: &name, told: &told, is_chosen: false, is_weak: true });
    if !is_under_pointer {
        return None;
    }
    let place = Rect::from_min_max(pos2(place.right() - 160.0, place.top()), pos2(place.right() - 6.0, place.bottom()));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt(("take back", what)).max_rect(place).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let button = dialog::button(&mut row, tr!("Take Back"), ButtonKind::Plain, refusal.is_none()).on_disabled_hover_text(refusal.unwrap_or_default());
    button.clicked().then_some(Wish::TakeBack(what))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lore::kind_rank;
    use crate::lore::tests::notes;
    use store::{LoreThing, RemovedLore};

    #[test]
    fn what_a_filter_finds_is_unfolded() {
        let mut notes = notes(&[("town", "Agde"), ("town", "Sète"), ("event", "Charter"), ("event", "Fire")]);
        notes.lore.removed.push(RemovedLore { thing: LoreThing { note: Some(9), document: None, name: "Town walls".into() }, kind: Some("building".into()), at: 0 });
        let folded = HashSet::from(["event", REMOVED]);
        let (town, event) = (kind_rank("town"), kind_rank("event"));
        assert_eq!(rows(&notes, "", &folded), [Row::World, Row::Kind(town, 2), Row::Note(0), Row::Note(1), Row::Kind(event, 2), Row::Removed(1)]);
        assert_eq!(rows(&notes, " TÉ", &folded), [Row::Kind(town, 1), Row::Note(1), Row::Kind(event, 1), Row::Note(2)]);
        assert_eq!(rows(&notes, "wall", &folded), [Row::Removed(1), Row::RemovedOne(0)]);
        assert!(rows(&notes, "xyz", &folded).is_empty());
    }
}
