//! The Note panel: the name, the type and the properties of the chosen note, its documents, and what is linked to it; or only the
//! documents of The World.

use super::property::{self, Editing};
use super::{folding_strip, note_icon, row_colours, set_property, years_text, Chosen, Notes, Wish};
use crate::app::App;
use crate::timeline::date_in_a_sentence;
use egui::{pos2, vec2, Id, Key, PointerButton, Rect, Sense, Stroke, TextEdit, Ui};
use i18n::tr;
use session::{DocumentKey, LiveNote, LoreId, LoreToExport, LoreValue};
use store::{fold, lore_kind, LoreDate, LoreDocument, LoreNote, LORE_KINDS};
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, button_bar, fit_text, list_row, message, BAR_HEIGHT};
use ui::theme;

const DOCUMENT_HEIGHT: f32 = 38.0;

#[derive(Default)]
pub struct State {
    /// The name while it is being typed: it may be empty for a moment.
    name: Option<String>,
    editing: Option<Editing>,
    /// The name of a property to add.
    adding: Option<String>,
    /// The document whose row is held by the mouse.
    dragged: Option<i64>,
    /// A document to open once what is being changed is there.
    pub opens_next: Option<i64>,
    pub opens_to_write: bool,
}

impl State {
    /// The property being written, if leaving its field would change it.
    pub fn take_property(&mut self) -> Option<(String, Option<LoreValue>)> {
        let editing = self.editing.take()?;
        let value = editing.unkept()?;
        Some((editing.word, value))
    }
}

/// What is asked of the live copy of the note.
enum Edit {
    Name(String),
    Kind(&'static str),
    Property(String, Option<LoreValue>),
}

/// "1214 to today", or the years when nothing else is written.
pub fn date_text(date: &LoreDate) -> String {
    match (date.year.or(date.last_year), date.last_year.or(date.year)) {
        (Some(first), Some(last)) if date.text.is_empty() => years_text((first, last)),
        _ => date.text.clone(),
    }
}

impl App {
    pub(super) fn lore_note(&mut self, ui: &mut Ui) {
        if self.tools.lore.document.is_some() && !self.is_document_large() {
            return self.document_panel(ui);
        }
        let refusal = self.lore_refusal();
        let mut wish = None;
        let state = &mut self.tools.lore;
        let Some(notes) = &state.notes else { return };
        let body = (ui.available_height() - BAR_HEIGHT).max(60.0);
        let open_document = state.document.as_ref().map(|open| open.id());
        match state.chosen {
            Chosen::Nothing => return message(ui, tr!("Choose a note in the list or on the map")),
            Chosen::World => {
                egui::ScrollArea::vertical().id_salt("world documents").auto_shrink(false).max_height(body).show(ui, |ui| {
                    wish = documents(ui, None, &notes.lore.world_documents, open_document, &mut state.note.dragged, refusal);
                });
                button_bar(ui, |ui| footer(ui, None, tr!("The World"), refusal, &mut wish));
            }
            Chosen::Note(id) => {
                let key = DocumentKey::Note(id);
                if notes.note(id).is_none() {
                    if !state.is_behind() {
                        message(ui, tr!("This note was removed"));
                    }
                    return;
                }
                if let Some(refusal) = self.live.failure(&key) {
                    return message(ui, &refusal.to_string());
                }
                let Some(note) = self.live.open(&key).map(|copy| copy.note()) else { return };
                let mut edits: Vec<Edit> = Vec::new();
                let mut ends_step = false;
                let top = ui.cursor().top();
                head(ui, id, &note, &mut state.note.name, refusal, &mut edits, &mut ends_step);
                let body = body - (ui.cursor().top() - top);
                egui::ScrollArea::vertical().id_salt(("note", id)).auto_shrink(false).max_height(body).show(ui, |ui| {
                    wish = properties(ui, id, &note, notes, &mut state.note, refusal, &mut edits, &mut ends_step);
                    let details = state.details.as_ref().filter(|details| details.note.id == id);
                    let asked = documents(ui, Some(id), details.map_or(&[][..], |details| &details.documents[..]), open_document, &mut state.note.dragged, refusal);
                    wish = asked.or(wish.take());
                    if let Some(details) = details.filter(|details| !details.linked_from.is_empty()) {
                        wish = linked_here(ui, &details.linked_from).or(wish.take());
                    }
                });
                button_bar(ui, |ui| footer(ui, Some(id), &note.name, refusal, &mut wish));
                for edit in edits {
                    self.edit_note(id, |note| match edit {
                        Edit::Name(name) => note.name = name,
                        Edit::Kind(kind) => note.kind = kind.into(),
                        Edit::Property(word, value) => set_property(note, word, value),
                    });
                }
                if ends_step {
                    self.end_note_step(id);
                }
            }
        }
        if let Some(wish) = wish {
            self.grant_lore(ui.ctx(), wish);
        }
    }
}

/// The name and the type.
fn head(ui: &mut Ui, id: i64, note: &LiveNote, typed: &mut Option<String>, refusal: Option<&str>, edits: &mut Vec<Edit>, ends_step: &mut bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt(("head", id)).max_rect(rect.shrink2(vec2(8.0, 6.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    row.spacing_mut().item_spacing.x = 6.0;
    row.add_enabled_ui(refusal.is_none(), |ui| {
        ui.spacing_mut().interact_size.y = 24.0;
        let kind = lore_kind(&note.kind);
        // room for the icon, which this list cannot show by itself
        let list = egui::ComboBox::from_id_salt(("kind", id)).width(128.0).selected_text(format!("      {}", i18n::translate(kind.name))).truncate();
        let shown = list.show_ui(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_min_width(190.0);
            for other in LORE_KINDS {
                if list_row(ui, other.word == kind.word, Some(note_icon(other.word)), i18n::translate(other.name), "").clicked() && other.word != kind.word {
                    edits.push(Edit::Kind(other.word));
                    *ends_step = true;
                }
            }
        });
        icons::paint(ui, note_icon(&note.kind), shown.response.rect.left_center() + vec2(14.0, 0.0), 14.0, if refusal.is_none() { theme::ICON } else { theme::DISABLED });
    });
    let mut name = typed.clone().unwrap_or_else(|| note.name.clone());
    let field = TextEdit::singleline(&mut name).id(Id::new(("name of note", id))).font(theme::semibold(12.0)).text_color(theme::SEL_TEXT).margin(egui::Margin::symmetric(7, 4)).desired_width(f32::INFINITY);
    let response = row.add_enabled(refusal.is_none(), field);
    if response.changed() {
        if !name.trim().is_empty() {
            edits.push(Edit::Name(name.clone()));
        }
        *typed = Some(name);
    }
    if response.lost_focus() && typed.take().is_some() {
        *ends_step = true;
    }
}

/// The words of all that the note has, in their order: those of its type, then what was added.
fn words(note: &LiveNote, being_added: Option<&str>) -> Vec<String> {
    let of_kind = lore_kind(&note.kind).fields;
    let mut words: Vec<String> = of_kind.iter().map(|field| field.word.to_string()).collect();
    words.extend(note.properties.keys().filter(|word| !of_kind.iter().any(|field| field.word == **word)).cloned());
    words.extend(being_added.filter(|word| !words.iter().any(|known| known == word)).map(str::to_string));
    words
}

/// What somebody calls a property: the one this program knows by that name, if there is one.
fn word_of(typed: &str) -> String {
    let typed = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    let known = LORE_KINDS.iter().flat_map(|kind| kind.fields).find(|field| fold(i18n::translate(field.name)) == fold(&typed));
    known.map_or(typed, |field| field.word.into())
}

#[allow(clippy::too_many_arguments)]
fn properties(ui: &mut Ui, id: i64, note: &LiveNote, notes: &Notes, state: &mut State, refusal: Option<&str>, edits: &mut Vec<Edit>, ends_step: &mut bool) -> Option<Wish> {
    let mut wish = None;
    let (is_open, is_adding) = folding_strip(ui, tr!("Properties"), None, Some((refusal.unwrap_or(tr!("Add a Property")), refusal.is_none())));
    if is_adding {
        state.adding = Some(String::new());
    }
    if !is_open {
        return None;
    }
    ui.add_space(4.0);
    for word in words(note, state.editing.as_ref().map(|editing| editing.word.as_str())) {
        let value = note.properties.get(&word);
        let is_edited = state.editing.as_ref().is_some_and(|editing| editing.word == word);
        let outcome = match state.editing.as_mut().filter(|_| is_edited) {
            Some(editing) => property::field(ui, editing, notes, id),
            None => property::row(ui, &word, value, notes, refusal),
        };
        if let Some(linked) = outcome.goes_to {
            wish = Some(Wish::Choose(Chosen::Note(linked)));
        } else if outcome.starts {
            state.editing = Some(Editing::new(&word, value, notes));
        }
        if let Some(value) = outcome.set {
            edits.push(Edit::Property(word, value));
        }
        if outcome.is_finished {
            state.editing = None;
            *ends_step = true;
        }
    }
    add_row(ui, state, notes);
    ui.add_space(4.0);
    wish
}

/// The name of a property to add; its value is then written like that of the others.
fn add_row(ui: &mut Ui, state: &mut State, notes: &Notes) {
    let Some(name) = &mut state.adding else { return };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("add property").max_rect(rect.shrink2(vec2(8.0, 1.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let response = row.add(TextEdit::singleline(name).id(Id::new("name of property")).hint_text(tr!("Name of the property, then Enter")).margin(egui::Margin::symmetric(7, 4)).desired_width(f32::INFINITY));
    let [enter, escape] = ui.input(|input| [input.key_pressed(Key::Enter), input.key_pressed(Key::Escape)]);
    if escape || enter || response.lost_focus() {
        let word = word_of(name);
        state.adding = None;
        if !escape && !word.is_empty() {
            state.editing = Some(Editing::new(&word, None, notes));
        }
    } else if !response.has_focus() {
        response.request_focus();
    }
}

/// `note`: None for The World.
fn documents(ui: &mut Ui, note: Option<i64>, documents: &[LoreDocument], open: Option<i64>, dragged: &mut Option<i64>, refusal: Option<&str>) -> Option<Wish> {
    let mut wish = None;
    let (is_open, is_adding) = folding_strip(ui, tr!("Documents"), Some(documents.len()), Some((refusal.unwrap_or(tr!("Add a document")), refusal.is_none())));
    if is_adding {
        wish = Some(Wish::AddDocument);
    }
    if !is_open {
        return wish;
    }
    let mut places = Vec::with_capacity(documents.len());
    for document in documents {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), DOCUMENT_HEIGHT), Sense::hover());
        places.push(rect);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let response = ui.interact(rect, Id::new(("lore document", document.id)), Sense::click_and_drag());
        if response.drag_started_by(PointerButton::Primary) && refusal.is_none() {
            *dragged = Some(document.id);
        }
        if response.clicked() {
            wish = Some(Wish::Open { note, document: document.id });
        }
        let is_chosen = open == Some(document.id);
        let (background, text, told) = row_colours(is_chosen, response.hovered());
        ui.painter().rect_filled(rect, 0.0, background);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
        let date = date_text(&document.date);
        let date = ui.painter().layout_no_wrap(date, body_font(), told);
        let width = rect.width() - 24.0 - date.size().x;
        ui.painter().galley(pos2(rect.right() - 8.0 - date.size().x, rect.center().y - date.size().y / 2.0), date, told);
        fit_text(ui, rect.left_top() + vec2(8.0, 11.0), &document.title, body_font(), text, width);
        let written = tr!("{name}, {when}", name = document.author, when = date_in_a_sentence(document.written));
        fit_text(ui, rect.left_top() + vec2(8.0, 27.0), &written, body_font(), told, width);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_chosen, &document.title));
    }
    drop_document(ui, documents, &places, dragged).or(wish)
}

/// While a row is held: where it would go, then its new place.
fn drop_document(ui: &Ui, documents: &[LoreDocument], places: &[Rect], dragged: &mut Option<i64>) -> Option<Wish> {
    let held = documents.iter().position(|document| Some(document.id) == *dragged)?;
    let pointer = ui.input(|input| input.pointer.latest_pos())?;
    let at = places.iter().filter(|place| place.center().y < pointer.y).count();
    let y = places.get(at).map_or(places[places.len() - 1].bottom(), |place| place.top());
    ui.painter().hline(places[0].x_range(), y, Stroke::new(2.0_f32, theme::ACCENT));
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    if ui.input(|input| input.pointer.primary_down()) {
        return None;
    }
    *dragged = None;
    // before itself or before the next one is where it is
    let is_moved = at != held && at != held + 1;
    let id_at = |at: usize| documents.get(at).map(|document| document.id);
    is_moved.then(|| Wish::MoveDocument { document: documents[held].id, from: id_at(held + 1), to: id_at(at) })
}

fn linked_here(ui: &mut Ui, linked_from: &[(LoreNote, String)]) -> Option<Wish> {
    let (is_open, _) = folding_strip(ui, tr!("Linked here"), Some(linked_from.len()), None);
    let mut wish = None;
    for (note, word) in linked_from.iter().filter(|_| is_open) {
        if list_row(ui, false, Some(note_icon(&note.kind)), &note.name, &property::label(word).to_lowercase()).clicked() {
            wish = Some(Wish::Choose(Chosen::Note(note.id)));
        }
    }
    wish
}

/// `note`: None for The World.
fn footer(ui: &mut Ui, note: Option<i64>, name: &str, refusal: Option<&str>, wish: &mut Option<Wish>) {
    if let Some(note) = note && dialog::button(ui, tr!("Go There"), ButtonKind::Plain, true).clicked() {
        *wish = Some(Wish::GoTo(note));
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if let Some(note) = note && icons::button(ui, 24.0, icon!("delete"), refusal.unwrap_or(tr!("Remove this note")), refusal.is_none(), false).clicked() {
            *wish = Some(Wish::Remove(LoreId::Note(note), name.into()));
        }
        if icons::button(ui, 24.0, icon!("export"), tr!("Export these documents as .md files"), true, false).clicked() {
            *wish = Some(Wish::Export(LoreToExport::DocumentsOf(note), name.into()));
        }
        if icons::button(ui, 24.0, icon!("import"), refusal.unwrap_or(tr!("Import .md files here")), refusal.is_none(), false).clicked() {
            *wish = Some(Wish::Import);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_type_does_not_have_stays_below() {
        let text = |text: &str| LoreValue::Text(text.into());
        let properties = [("Patron saint", "Loup"), ("population", "12"), ("built", "1280")].into_iter().map(|(word, value)| (word.to_string(), text(value))).collect();
        let note = LiveNote { kind: "village".into(), name: "Salvenac".into(), lat: 0, lon: 0, properties };
        assert_eq!(words(&note, Some("motto")), ["population", "founded", "part_of", "lives_from", "reason", "Patron saint", "built", "motto"]);
        assert_eq!(words(&note, Some("built")).len(), 7);
        assert_eq!([word_of(" Part  of "), word_of("patron saint"), word_of(" ")], ["part_of", "patron saint", ""]);
    }

    #[test]
    fn years_are_a_date_too() {
        let date = |text: &str, year, last_year| date_text(&LoreDate { text: text.into(), year, last_year });
        assert_eq!([date("around 1280", Some(1280), None), date("", Some(1348), Some(1352)), date("", None, Some(3)), date("", None, None)], ["around 1280", "1348 to 1352", "3", ""]);
    }
}
