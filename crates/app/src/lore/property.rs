//! One property of a note: a line that becomes a field when it is clicked.

use super::{note_icon, Notes};
use egui::{pos2, vec2, Color32, Id, Key, KeyboardShortcut, Modifiers, Rect, Response, Sense, TextEdit, Ui, UiBuilder};
use i18n::tr;
use session::LoreValue;
use store::{fold, lore_field, LoreField, LoreFieldKind};
use ui::dialog;
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, list_row};
use ui::theme;

const LABEL_LEFT: f32 = 8.0;
const LABEL_WIDTH: f32 = 112.0;
const VALUE_LEFT: f32 = 128.0;
const ROW_HEIGHT: f32 = 24.0;
/// Notes proposed at once for a link: what is typed finds the others.
const MOST_OPTIONS: usize = 10;

/// The property being written.
pub struct Editing {
    pub word: String,
    typed: String,
    /// What was in the field at first.
    first_typed: String,
    /// What Escape puts back.
    before: Option<LoreValue>,
    was_focused: bool,
    options: Vec<Choice>,
    /// What was typed when they were looked for.
    options_for: Option<String>,
    /// The option the arrows are on.
    selected: Option<usize>,
}

/// One of those proposed under the field.
struct Choice {
    /// The type of a note, for its icon.
    kind: Option<String>,
    name: String,
    value: LoreValue,
}

#[derive(Default)]
pub struct Outcome {
    /// Its new value; None: it is no longer filled in.
    pub set: Option<Option<LoreValue>>,
    pub is_finished: bool,
    pub goes_to: Option<i64>,
    /// It was clicked, to be written.
    pub starts: bool,
}

impl Editing {
    pub fn new(word: &str, value: Option<&LoreValue>, notes: &Notes) -> Editing {
        let typed = match value {
            None => String::new(),
            Some(LoreValue::Link(note)) => notes.name_of(*note).unwrap_or_default().to_string(),
            Some(LoreValue::Text(value)) => text(word, value),
        };
        Editing { word: word.into(), first_typed: typed.clone(), typed, before: value.cloned(), was_focused: false, options: Vec::new(), options_for: None, selected: None }
    }

    fn find_options(&mut self, field: &LoreField, notes: &Notes, own_note: i64) {
        if self.options_for.as_ref() == Some(&self.typed) {
            return;
        }
        // before anything is typed, the value there is does not hide the others
        let wanted = if self.options_for.is_none() { String::new() } else { fold(self.typed.trim()) };
        self.options = match field.kind {
            LoreFieldKind::Choice(choices) => {
                let named = choices.iter().map(|(word, name)| Choice { kind: None, name: i18n::translate(name).into(), value: LoreValue::Text(word.to_string()) });
                named.filter(|choice| fold(&choice.name).contains(&wanted)).collect()
            }
            _ => {
                let mut found: Vec<((bool, bool), &store::LoreNote)> = Vec::new();
                for note in notes.lore.notes.iter().filter(|note| note.id != own_note) {
                    let name = fold(&note.name);
                    if name.contains(&wanted) {
                        found.push(((name != wanted, !name.starts_with(&wanted)), note));
                    }
                }
                found.sort_by_key(|found| found.0);
                found.into_iter().take(MOST_OPTIONS).map(|(_, note)| Choice { kind: Some(note.kind.clone()), name: note.name.clone(), value: LoreValue::Link(note.id) }).collect()
            }
        };
        self.selected = None;
        self.options_for = Some(self.typed.clone());
    }

    /// What the field says and was not kept yet: a text or a number is, at each letter.
    pub fn unkept(&self) -> Option<Option<LoreValue>> {
        let has_options = lore_field(&self.word).is_some_and(|field| has_options(field.kind));
        has_options.then(|| self.value()).filter(|value| *value != self.before)
    }

    /// What the field says once it is left: one of the options if it is its name, else a text.
    fn value(&self) -> Option<LoreValue> {
        if self.selected.is_none() && self.typed == self.first_typed {
            return self.before.clone();
        }
        let typed = self.typed.trim();
        if typed.is_empty() {
            return None;
        }
        let chosen = self.selected.and_then(|at| self.options.get(at)).or_else(|| self.options.iter().find(|choice| fold(&choice.name) == fold(typed)));
        Some(chosen.map_or_else(|| LoreValue::Text(typed.into()), |choice| choice.value.clone()))
    }
}

fn has_options(kind: LoreFieldKind) -> bool {
    matches!(kind, LoreFieldKind::Choice(_) | LoreFieldKind::Link)
}

/// A number as one types it, without what groups its digits. None: it is not one.
fn number(typed: &str, kind: LoreFieldKind) -> Option<String> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace() && *c != '\u{a0}' && *c != '\u{202f}').collect();
    let digits = if kind == LoreFieldKind::Number && !digits.contains('.') && digits.matches(',').count() == 1 && digits.rsplit(',').next().is_some_and(|end| end.len() != 3) {
        // a decimal comma
        digits.replace(',', ".")
    } else {
        digits.replace(',', "")
    };
    let is_right = if kind == LoreFieldKind::Year { digits.parse::<i64>().is_ok() } else { digits.parse::<f64>().is_ok_and(f64::is_finite) };
    (is_right || digits.is_empty()).then_some(digits)
}

/// How a value is read, its colour, and the note it leads to.
fn shown(word: &str, value: Option<&LoreValue>, notes: &Notes) -> (String, Color32, Option<i64>) {
    match value {
        None => (tr!("not filled in").into(), theme::DISABLED, None),
        Some(LoreValue::Link(note)) => match (notes.note(*note), notes.name_of(*note)) {
            (Some(linked), _) => (linked.name.clone(), theme::LINK, Some(*note)),
            (None, Some(removed)) => (removed.into(), theme::DISABLED, None),
            (None, None) => (tr!("not there any more").into(), theme::DISABLED, None),
        },
        Some(LoreValue::Text(value)) => (text(word, value), theme::TEXT, None),
    }
}

/// How the text of a value is read: the name of a choice, the groups of a number.
pub fn text(word: &str, value: &str) -> String {
    let field = lore_field(word);
    if let Some(name) = field.and_then(|field| field.choice_name(value)) {
        return i18n::translate(name).into();
    }
    match value.parse() {
        Ok(number) if field.is_some_and(|field| field.kind == LoreFieldKind::Number) => i18n::group_digits(number),
        _ => value.into(),
    }
}

/// The name of a property as it is read.
pub fn label(word: &str) -> &str {
    lore_field(word).map_or(word, |field| i18n::translate(field.name))
}

/// `refusal`: why it cannot be changed.
pub fn row(ui: &mut Ui, word: &str, value: Option<&LoreValue>, notes: &Notes, refusal: Option<&str>) -> Outcome {
    let mut outcome = Outcome::default();
    let (text, colour, link) = shown(word, value, notes);
    let width = ui.available_width();
    let text = ui.painter().layout(text, body_font(), colour, width - VALUE_LEFT - LABEL_LEFT);
    let (rect, _) = ui.allocate_exact_size(vec2(width, (text.size().y + 8.0).max(ROW_HEIGHT)), Sense::hover());
    let can_be_written = refusal.is_none();
    let line = ui.interact(rect, Id::new(("property", word)), if can_be_written { Sense::click() } else { Sense::hover() });
    if can_be_written && line.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::HOVER);
    }
    fit_text(ui, pos2(rect.left() + LABEL_LEFT, rect.top() + ROW_HEIGHT / 2.0), label(word), body_font(), theme::WEAK, LABEL_WIDTH);
    let place = Rect::from_min_size(pos2(rect.left() + VALUE_LEFT, rect.top() + (ROW_HEIGHT - 16.0) / 2.0), text.size());
    line.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{}: {}", label(word), text.text())));
    ui.painter().galley(place.min, text, colour);
    if let Some(note) = link {
        let on_link = ui.interact(place, Id::new(("property link", word)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr!("Open this note"));
        if on_link.clicked() {
            outcome.goes_to = Some(note);
        }
        if can_be_written && ui.rect_contains_pointer(rect) {
            let button = Rect::from_center_size(pos2(rect.right() - 16.0, rect.top() + ROW_HEIGHT / 2.0), vec2(20.0, 20.0));
            outcome.starts = icons::button_at(ui, button, Id::new(("edit property", word)), icon!("edit"), tr!("Change"), true, false).clicked();
        }
    }
    outcome.starts |= line.clicked();
    if can_be_written {
        line.on_hover_cursor(egui::CursorIcon::Text);
    }
    outcome
}

/// The same line while it is being written.
pub fn field(ui: &mut Ui, editing: &mut Editing, notes: &Notes, own_note: i64) -> Outcome {
    let mut outcome = Outcome::default();
    let known = lore_field(&editing.word);
    let kind = known.map_or(LoreFieldKind::Text, |field| field.kind);
    let origin = ui.cursor().min;
    fit_text(ui, pos2(origin.x + LABEL_LEFT, origin.y + ROW_HEIGHT / 2.0), label(&editing.word), body_font(), theme::TEXT, LABEL_WIDTH);
    let width = ui.available_width();
    let place = Rect::from_min_size(pos2(origin.x + VALUE_LEFT - 8.0, origin.y), vec2(width - VALUE_LEFT + 4.0, 400.0));
    let mut cell = ui.new_child(UiBuilder::new().id_salt(("property field", &editing.word)).max_rect(place));
    let text = if kind == LoreFieldKind::Text {
        // Enter ends, as in the other lines
        TextEdit::multiline(&mut editing.typed).desired_rows(1).return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
    } else {
        TextEdit::singleline(&mut editing.typed)
    };
    let response = cell.add(text.id(Id::new(("property text", &editing.word))).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(7, 3)));
    let height = cell.min_rect().height().max(ROW_HEIGHT);
    ui.allocate_space(vec2(width, height));

    if response.changed() {
        match kind {
            LoreFieldKind::Text => outcome.set = Some((!editing.typed.is_empty()).then(|| LoreValue::Text(editing.typed.clone()))),
            LoreFieldKind::Number | LoreFieldKind::Year => outcome.set = number(&editing.typed, kind).map(|digits| (!digits.is_empty()).then_some(LoreValue::Text(digits))),
            _ => {}
        }
    }
    if matches!(kind, LoreFieldKind::Number | LoreFieldKind::Year) && number(&editing.typed, kind).is_none() {
        dialog::mark_invalid(ui, &response);
        response.show_tooltip_text(if kind == LoreFieldKind::Year { tr!("A year is a whole number, negative before the year 1") } else { tr!("This is not a number") });
    }

    let [enter, escape] = ui.input(|input| [input.key_pressed(Key::Enter) && !input.modifiers.shift, input.key_pressed(Key::Escape)]);
    let mut is_on_options = false;
    let mut chosen = None;
    if let Some(known) = known.filter(|_| has_options(kind)) {
        editing.find_options(known, notes, own_note);
        (is_on_options, chosen) = options(ui, &response, editing);
    }
    let is_left = editing.was_focused && !response.has_focus() && !is_on_options;
    if escape {
        outcome.set = Some(editing.before.clone());
        outcome.is_finished = true;
    } else if let Some(value) = chosen {
        outcome.set = Some(Some(value));
        outcome.is_finished = true;
    } else if enter || is_left {
        outcome.set = editing.unkept().or(outcome.set);
        outcome.is_finished = true;
    } else if !response.has_focus() {
        response.request_focus();
    }
    editing.was_focused = response.has_focus();
    outcome
}

/// What can be chosen, under the field. Returns whether the pointer is there, and what was clicked.
fn options(ui: &Ui, field: &Response, editing: &mut Editing) -> (bool, Option<LoreValue>) {
    if editing.options.is_empty() {
        return (false, None);
    }
    let [down, up] = ui.input(|input| [Key::ArrowDown, Key::ArrowUp].map(|key| input.key_pressed(key)));
    let last = editing.options.len() - 1;
    if down {
        editing.selected = Some(editing.selected.map_or(0, |at| (at + 1).min(last)));
    } else if up {
        editing.selected = editing.selected.and_then(|at| at.checked_sub(1));
    }
    let mut chosen = None;
    let popup = egui::Popup::from_response(field).id(Id::new("property options")).open(true).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).width(field.rect.width()).gap(2.0);
    let shown = popup.show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(field.rect.width().max(160.0));
        for (at, choice) in editing.options.iter().enumerate() {
            let icon = choice.kind.as_ref().map(|kind| note_icon(kind));
            if list_row(ui, editing.selected == Some(at), icon, &choice.name, "").clicked() {
                chosen = Some(choice.value.clone());
            }
        }
    });
    (shown.is_some_and(|shown| ui.ctx().rect_contains_pointer(shown.response.layer_id, shown.response.rect)), chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_they_are_typed() {
        use LoreFieldKind::{Number, Year};
        let read = |typed: &str, kind| number(typed, kind);
        assert_eq!([read("18,400", Number), read("18 400", Number), read("1,5", Number), read("1.5", Number), read("", Number)], ["18400", "18400", "1.5", "1.5", ""].map(|digits| Some(digits.to_string())));
        assert_eq!([read("-20", Year), read("1640", Year), read("1640.5", Year), read("long ago", Year), read("inf", Number)], [Some("-20".into()), Some("1640".into()), None, None, None]);
    }

    #[test]
    fn a_link_finds_its_note_or_stays_a_text() {
        let notes = crate::lore::tests::notes(&[("event", "Fire"), ("country", "Vallmoure"), ("town", "Montclar")]);
        let field = lore_field("part_of").unwrap();
        let mut editing = Editing::new("part_of", Some(&LoreValue::Link(3)), &notes);
        editing.find_options(field, &notes, 1);
        assert_eq!((editing.typed.as_str(), editing.options.len()), ("Montclar", 2), "all but the note itself");
        editing.typed = " vallMOURE".into();
        editing.find_options(field, &notes, 1);
        assert_eq!(editing.value(), Some(LoreValue::Link(2)));
        editing.typed = "Elsewhere".into();
        editing.find_options(field, &notes, 1);
        assert_eq!(editing.unkept(), Some(Some(LoreValue::Text("Elsewhere".into()))));
        editing.typed = " ".into();
        assert_eq!(editing.value(), None);
    }
}
