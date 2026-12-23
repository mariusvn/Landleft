//! The Lore tab: what the map cannot say. The notes, their documents and those of The World, in a list, on the map and along the
//! years.
//!
//! - Nothing is read before it is shown. The list, the map and the Chronicle are read at once, and again when something changed.
//! - What is written in a note or a document only goes through its live copy (`App::live`), so that everybody writes together.
//! - A panel that saw a click asks for a `Wish`, which is granted once it is drawn.

mod chronicle;
mod document;
mod files;
mod list;
mod markdown;
mod new_note;
mod note;
mod on_map;
mod property;

pub use files::is_document;
pub use property::{label as property_name, text as property_text};

use crate::action::Action;
use crate::app::App;
use crate::panels::{Layout, Panel};
use crate::tool::Tool;
use crate::view::{from_place, Spot};
use egui::{pos2, vec2, Color32, Context, Id, ImageSource, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};
use i18n::tr;
use session::{AddLoreDocuments, AddLoreNote, Asked, DocumentKey, LiveNote, Lore, LoreId, LoreToExport, LoreValue, MoveLoreDocument, News, ReadLore, ReadLoreNote, Refusal, RemoveLore, Shared};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, PoisonError};
use store::{fold, lore_kind, LoreNote, LoreNoteDetails, Right, LORE_KINDS};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::ModeNewNote],
    unavailable: |app, _| app.lore_refusal(),
    panels: &[Panel::Lore, Panel::Note, Panel::Chronicle],
    panel: |app, ui, panel| match panel {
        Panel::Lore => app.lore_list(ui),
        Panel::Note => app.lore_note(ui),
        _ => app.chronicle(ui),
    },
    note: |app, panel| app.lore_panel_note(panel),
    footers: &[Panel::Lore],
    footer: |app, ui, _| app.lore_list_footer(ui),
    frame,
    on_map: on_map::show,
    on_world: |app, _| {
        let is_overlay_on = app.tools.lore.is_overlay_on;
        app.tools.lore = State { is_overlay_on, ..Default::default() };
    },
    on_news: |app, news| app.hear_lore(news),
    is_busy: |app| app.live.unsafe_changes() > 0 || app.tools.lore.is_busy(app.world.is_some() && app.is_lore_shown()),
    restore: |app, storage| app.tools.lore.is_overlay_on = storage.get_string("lore_overlay").as_deref() == Some("on"),
    save: |app, storage| storage.set_string("lore_overlay", if app.tools.lore.is_overlay_on { "on" } else { "off" }.into()),
    ..Tool::NONE
};

/// What the panel Note shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Chosen {
    #[default]
    Nothing,
    World,
    Note(i64),
}

impl Chosen {
    /// As `LoreDocument::note` says it.
    fn note(self) -> Option<i64> {
        if let Chosen::Note(note) = self { Some(note) } else { None }
    }
}

/// What a click or a key asks for, done once the panel that saw it is drawn.
enum Wish {
    Choose(Chosen),
    /// Puts a note in the middle of the map.
    GoTo(i64),
    /// None: of The World.
    Open { note: Option<i64>, document: i64 },
    CloseDocument,
    /// Opens it and goes to its spot.
    Show { note: Option<i64>, document: Option<i64> },
    /// With its name, for the status bar.
    Remove(LoreId, String),
    TakeBack(LoreId),
    AddDocument,
    /// The documents it was before, and that it goes before; None: last.
    MoveDocument { document: i64, from: Option<i64>, to: Option<i64> },
    Import,
    /// With the name to give to the file or the folder.
    Export(LoreToExport, String),
    FollowLink(String),
}

enum Deed {
    /// Or added, or taken back.
    Removed { what: Vec<LoreId>, is_removed: bool },
    /// As in `Wish::MoveDocument`.
    Moved { document: i64, from: Option<i64>, to: Option<i64> },
}

/// Something done to notes or documents, for `Ctrl+Z`. What is written in them has its steps in `App::live`.
struct Step {
    deed: Deed,
    /// How many steps of `App::live` there were before this one: it comes after them, and before the next ones.
    live_steps: usize,
}

#[derive(Default)]
pub struct State {
    /// The notes are also on the map of the other layouts.
    pub is_overlay_on: bool,
    /// None until it was read.
    notes: Option<Notes>,
    reading: Asked<Lore>,
    /// Grows at each change that was made: what was read before is then read again.
    changes: u64,
    /// `changes` when it was last read.
    read_at: Option<u64>,
    /// Something was read since the panels were drawn.
    is_just_read: bool,
    list: list::State,
    chosen: Chosen,
    /// Of the chosen note, or of the one before while it is being read. Its properties are those of its live copy.
    details: Option<LoreNoteDetails>,
    details_reading: Asked<Option<LoreNoteDetails>>,
    /// Grows when only the details of a note changed.
    details_changes: u64,
    /// The note that was last read, with `changes` and `details_changes` at that time.
    details_for: Option<(i64, u64, u64)>,
    note: note::State,
    document: Option<document::Open>,
    /// The note of each document that was opened: where to go when a change of its text is undone.
    opened: HashMap<i64, Option<i64>>,
    /// Documents whose text was changed here, until it is in the file.
    typed_in: BTreeSet<i64>,
    /// The frame when one was: what was typed in it is not on its way yet.
    typed_at: u64,
    adding_note: Asked<i64>,
    adding_documents: Asked<Vec<i64>>,
    /// The document being added is opened, to be written.
    opens_added: bool,
    changing: Vec<Asked<()>>,
    done: Vec<Step>,
    undone: Vec<Step>,
    /// The message of the status bar that has an Undo beside it.
    undoable: Option<String>,
    new_note: Option<new_note::Dialog>,
    on_map: on_map::State,
    chronicle: chronicle::State,
    files: files::State,
    /// An address of the web, until it is known whether to open it.
    asked_link: Option<String>,
}

/// The lore as it was read, ready to be shown.
struct Notes {
    lore: Lore,
    /// Of each note: where it is, and the place of its type in `LORE_KINDS`.
    places: Vec<(Spot, usize)>,
    /// Of each note, by its number.
    ranks: HashMap<i64, usize>,
    /// Of the events that have one: first and last years.
    years: HashMap<i64, (i64, i64)>,
    /// A name or a type changed since: a note is no longer where it should be in the list.
    is_out_of_order: bool,
}

fn kind_rank(word: &str) -> usize {
    LORE_KINDS.iter().position(|kind| kind.word == word).unwrap_or(LORE_KINDS.len() - 1)
}

fn spot(lat: i32, lon: i32) -> Spot {
    store::project(lat, lon).map(from_place)
}

/// The name, the type and the spot of a note that is open.
fn listed(id: i64, note: LiveNote) -> LoreNote {
    LoreNote { id, kind: note.kind, name: note.name, lat: note.lat, lon: note.lon }
}

/// Those of an event, as `Db::chronicle` finds them.
fn years_of(note: &LiveNote) -> Option<(i64, i64)> {
    let year = |word: &str| match note.properties.get(word) {
        Some(LoreValue::Text(text)) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    let (from, to) = (year("from_year"), year("to_year"));
    let (first, last) = (from.or(to)?, to.or(from)?);
    (note.kind == "event").then_some((first.min(last), first.max(last)))
}

fn set_property(note: &mut LiveNote, word: String, value: Option<LoreValue>) {
    match value {
        Some(value) => drop(note.properties.insert(word, value)),
        None => drop(note.properties.remove(&word)),
    }
}

/// A sentence that lives as long as the program, as the tooltips of the actions must. There are only a few: one for each owner.
pub fn lasting(sentence: String) -> &'static str {
    static SAID: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&known) = said.get(sentence.as_str()) {
        return known;
    }
    let sentence: &'static str = sentence.leak();
    said.insert(sentence);
    sentence
}

impl Notes {
    fn new(lore: Lore) -> Notes {
        let years: HashMap<i64, (i64, i64)> = lore.chronicle.iter().filter(|entry| entry.thing.document.is_none()).filter_map(|entry| Some((entry.thing.note?, (entry.year, entry.last_year)))).collect();
        let places = lore.notes.iter().map(|note| (spot(note.lat, note.lon), kind_rank(&note.kind))).collect();
        let ranks = lore.notes.iter().enumerate().map(|(rank, note)| (note.id, rank)).collect();
        Notes { lore, places, ranks, years, is_out_of_order: false }
    }

    fn note(&self, id: i64) -> Option<&LoreNote> {
        self.lore.notes.get(*self.ranks.get(&id)?)
    }

    /// Also of a removed one.
    fn name_of(&self, id: i64) -> Option<&str> {
        let removed = || self.lore.removed.iter().find(|removed| removed.thing.document.is_none() && removed.thing.note == Some(id)).map(|removed| removed.thing.name.as_str());
        self.note(id).map(|note| note.name.as_str()).or_else(removed)
    }

    fn spot(&self, id: i64) -> Option<Spot> {
        Some(self.places.get(*self.ranks.get(&id)?)?.0)
    }

    /// The note, else the document of The World, of this name. `[[Old Bridge]]` finds "old bridge" too.
    fn named(&self, name: &str) -> Option<LoreId> {
        let name = fold(name.trim());
        let note = self.lore.notes.iter().find(|note| fold(&note.name) == name).map(|note| LoreId::Note(note.id));
        note.or_else(|| self.lore.world_documents.iter().find(|document| fold(&document.title) == name).map(|document| LoreId::Document(document.id)))
    }

    /// While it is being changed. Its place in the list is found again at the next reading: it does not jump under the pointer.
    fn replace(&mut self, note: &LoreNote) {
        if let Some(&rank) = self.ranks.get(&note.id) {
            self.places[rank] = (spot(note.lat, note.lon), kind_rank(&note.kind));
            let before = std::mem::replace(&mut self.lore.notes[rank], note.clone());
            self.is_out_of_order |= before.name != note.name || before.kind != note.kind;
        }
    }
}

impl State {
    fn is_busy(&self, is_shown: bool) -> bool {
        let is_document_busy = self.document.as_ref().is_some_and(document::Open::is_busy);
        self.reading.is_running() || self.details_reading.is_running() || is_document_busy || self.is_changing() || self.is_just_read || !self.typed_in.is_empty() || is_shown && self.is_behind()
    }

    /// Something was done since the last reading, which may have added what is not known here yet.
    fn is_behind(&self) -> bool {
        self.is_changing() || self.reading.is_running() || self.read_at != Some(self.changes)
    }

    fn is_changing(&self) -> bool {
        self.adding_note.is_running() || self.adding_documents.is_running() || !self.changing.is_empty()
    }
}

/// The icon of a type of notes, by its word.
pub fn note_icon(kind: &str) -> ImageSource<'static> {
    let name = lore_kind(kind).icon;
    ImageSource::Bytes { uri: format!("bytes://icons/{name}.svg").into(), bytes: egui::load::Bytes::Static(icons::svg(name)) }
}

/// "1214", "1437 to 1462".
fn years_text((first, last): (i64, i64)) -> String {
    if first == last { first.to_string() } else { tr!("{first} to {last}", first = first, last = last) }
}

/// Down when open, right when folded, as in the titles of the panels.
fn caret(ui: &Ui, at: Pos2, is_open: bool) {
    let points = if is_open { [vec2(-3.5, -2.0), vec2(3.5, -2.0), vec2(0.0, 2.5)] } else { [vec2(-2.0, -3.5), vec2(2.5, 0.0), vec2(-2.0, 3.5)] };
    ui.painter().add(Shape::convex_polygon(points.map(|point| at + point).to_vec(), theme::WEAK, Stroke::NONE));
}

/// The title of a part of a panel; a click folds it. `add`: the tooltip of a button that adds something to it.
fn strip(ui: &mut Ui, title: &str, count: Option<usize>, add: Option<(&str, bool)>, is_open: bool) -> (Response, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    ui.painter().rect_filled(rect, 0.0, if response.hovered() { theme::HOVER } else { ui.visuals().faint_bg_color });
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
    caret(ui, pos2(rect.left() + 10.5, rect.center().y), is_open);
    let mut right = rect.right() - 8.0;
    let mut is_adding = false;
    if let Some((tooltip, is_enabled)) = add {
        let button = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(20.0, 20.0));
        is_adding = icons::button_at(ui, button, ui.id().with(("add", title)), icon!("add"), tooltip, is_enabled, false).clicked();
        right = button.left() - 4.0;
    }
    if let Some(count) = count {
        right = ui.painter().text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, count, body_font(), theme::WEAK).left() - 8.0;
    }
    fit_text(ui, pos2(rect.left() + 21.0, rect.center().y), title, body_font(), theme::MENU_TEXT, right - rect.left() - 21.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, title));
    (response, is_adding)
}

/// A strip that remembers whether it is folded. Returns whether what is under it shows, and whether its button was clicked.
fn folding_strip(ui: &mut Ui, title: &str, count: Option<usize>, add: Option<(&str, bool)>) -> (bool, bool) {
    let id = Id::new(("lore strip", title));
    let is_folded = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    let (response, is_adding) = strip(ui, title, count, add, !is_folded);
    let is_folded = if is_adding { false } else { is_folded != response.clicked() };
    ui.data_mut(|data| data.insert_temp(id, is_folded));
    (!is_folded, is_adding)
}

/// Colours of a row that can be chosen: its background, its text and its note.
pub fn row_colours(is_chosen: bool, is_hovered: bool) -> (Color32, Color32, Color32) {
    if is_chosen { (theme::SEL_BG, theme::SEL_TEXT, theme::SEL_NOTE) } else { (if is_hovered { theme::HOVER } else { Color32::TRANSPARENT }, theme::TEXT, theme::WEAK) }
}

impl App {
    /// Something of the lore shows: it must be read, and kept as it is.
    fn is_lore_shown(&self) -> bool {
        let panels = &self.layouts[self.layout as usize];
        self.is_lore_on_map() || [Panel::Lore, Panel::Note, Panel::Chronicle].into_iter().any(|panel| panels.state(panel as usize).open)
    }

    fn is_lore_on_map(&self) -> bool {
        self.layout == Layout::Lore || self.tools.lore.is_overlay_on
    }

    /// Why nothing can be written.
    pub fn lore_refusal(&self) -> Option<&'static str> {
        match &self.world {
            None => Some(tr!("Open a world first")),
            Some(_) if self.line_refusal().is_some() => self.line_refusal(),
            Some(world) => world.session.check(Right::Lore).err().map(|refusal| lasting(refusal.to_string())),
        }
    }

    fn lore_panel_note(&self, panel: Panel) -> String {
        let state = &self.tools.lore;
        let Some(notes) = &state.notes else { return String::new() };
        match panel {
            Panel::Lore if i18n::is_plural(notes.lore.notes.len()) => tr!("{count} notes", count = notes.lore.notes.len()),
            Panel::Lore => tr!("{count} note", count = notes.lore.notes.len()),
            Panel::Note => match state.chosen {
                Chosen::Nothing => String::new(),
                Chosen::World => tr!("The World").into(),
                Chosen::Note(note) => notes.note(note).map(|note| note.name.clone()).unwrap_or_default(),
            },
            _ => chronicle::summary(&notes.lore.chronicle),
        }
    }

    /// Opens a note, a document of it, or one of The World, in the panel Note of any layout.
    pub fn open_lore(&mut self, note: Option<i64>, document: Option<i64>) {
        self.choose_lore(note.map_or(Chosen::World, Chosen::Note));
        let state = &mut self.tools.lore;
        state.opened.extend(document.map(|document| (document, note)));
        state.document = document.map(document::Open::new);
    }

    /// The same, and the map goes there.
    fn show_lore(&mut self, note: Option<i64>, document: Option<i64>) {
        self.open_lore(note, document);
        if let Some(note) = note {
            self.go_to_note(note);
        }
    }

    /// Before its field goes away: the text of a link or of a choice is only taken once it is left.
    pub fn keep_lore_property(&mut self) {
        let state = &mut self.tools.lore;
        if let Some(note) = state.chosen.note()
            && let Some((word, value)) = state.note.take_property()
        {
            self.edit_note(note, |note| set_property(note, word, value));
            self.end_note_step(note);
        }
    }

    fn choose_lore(&mut self, chosen: Chosen) {
        if self.tools.lore.chosen != chosen {
            self.keep_lore_property();
        }
        let state = &mut self.tools.lore;
        state.document = None;
        if state.chosen != chosen {
            state.chosen = chosen;
            state.note = Default::default();
        }
        self.layouts[self.layout as usize].show(Panel::Note as usize);
    }

    fn go_to_note(&mut self, note: i64) {
        let Some(spot) = self.tools.lore.notes.as_ref().and_then(|notes| notes.spot(note)) else { return };
        if let Some(view) = self.world.as_mut().and_then(|world| world.view.as_mut()) {
            view.center = spot;
            view.zoom = view.zoom.max(CLOSE_ZOOM);
        }
    }

    fn remove_lore(&mut self, what: &[LoreId], is_removed: bool) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.lore;
        state.changing.extend(what.iter().map(|&what| world.session.change(RemoveLore { what, is_removed })));
        if is_removed {
            if state.document.as_ref().is_some_and(|open| what.contains(&LoreId::Document(open.id()))) {
                state.document = None;
            }
            if state.chosen.note().is_some_and(|note| what.contains(&LoreId::Note(note))) {
                (state.chosen, state.document) = (Chosen::Nothing, None);
            }
        }
    }

    fn move_lore_document(&mut self, document: i64, before: Option<i64>) {
        if let Some(world) = &self.world {
            self.tools.lore.changing.push(world.session.change(MoveLoreDocument { document, before }));
        }
    }

    fn done_in_lore(&mut self, deed: Deed) {
        let live_steps = self.live.undo_steps(None);
        self.tools.lore.undone.clear();
        self.tools.lore.done.push(Step { deed, live_steps });
    }

    /// The text of a document changed here, in this frame.
    fn typed_in_lore(&mut self, ctx: &Context, document: i64) {
        let state = &mut self.tools.lore;
        state.typed_in.insert(document);
        state.typed_at = ctx.cumulative_frame_nr();
    }

    fn grant_lore(&mut self, ctx: &Context, wish: Wish) {
        match wish {
            Wish::Choose(chosen) => self.choose_lore(chosen),
            Wish::GoTo(note) => self.go_to_note(note),
            Wish::Open { note, document } => {
                let is_large = self.is_document_large();
                self.open_lore(note, Some(document));
                // from the panel beside it, the next one takes its place
                if let Some(open) = &mut self.tools.lore.document {
                    open.is_large = is_large;
                }
            }
            Wish::CloseDocument => self.tools.lore.document = None,
            Wish::Show { note, document } => self.show_lore(note, document),
            Wish::Remove(what, name) => {
                self.remove_lore(&[what], true);
                self.done_in_lore(Deed::Removed { what: vec![what], is_removed: true });
                let told = tr!("{name} was removed", name = name);
                self.tools.lore.undoable = Some(told.clone());
                self.status = Some((told, false));
            }
            Wish::TakeBack(what) => {
                self.remove_lore(&[what], false);
                self.done_in_lore(Deed::Removed { what: vec![what], is_removed: false });
            }
            Wish::AddDocument => self.add_lore_documents(vec![(tr!("New document").into(), String::new())], true),
            Wish::MoveDocument { document, from, to } => {
                self.move_lore_document(document, to);
                self.done_in_lore(Deed::Moved { document, from, to });
            }
            Wish::Import => self.ask_lore_files(ctx),
            Wish::Export(what, name) => self.export_lore(ctx, what, &name),
            Wish::FollowLink(link) => self.follow_lore_link(link),
        }
        ctx.request_repaint();
    }

    fn add_lore_documents(&mut self, documents: Vec<(String, String)>, opens: bool) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.lore;
        state.opens_added = opens;
        state.adding_documents = world.session.change(AddLoreDocuments { note: state.chosen.note(), documents });
        if state.chosen == Chosen::Nothing {
            state.chosen = Chosen::World;
        }
    }

    fn follow_lore_link(&mut self, link: String) {
        let Some(name) = link.strip_prefix(markdown::LORE_LINK) else {
            if link.starts_with("https://") || link.starts_with("http://") || link.starts_with("mailto:") {
                self.tools.lore.asked_link = Some(link);
            } else {
                self.status = Some((tr!("{link} leads to nothing here", link = link), false));
            }
            return;
        };
        match self.tools.lore.notes.as_ref().and_then(|notes| notes.named(name)) {
            Some(LoreId::Note(note)) => self.show_lore(Some(note), None),
            Some(LoreId::Document(document)) => self.show_lore(None, Some(document)),
            None => self.status = Some((tr!("No note is called {name}", name = name), false)),
        }
    }

    /// Changes a note once its live copy is there. False: not yet, ask again at the next frame.
    fn edit_note(&mut self, note: i64, edit: impl FnOnce(&mut LiveNote)) -> bool {
        let Some(copy) = self.live.open(&DocumentKey::Note(note)) else { return false };
        copy.edit_note(edit);
        let now = copy.note();
        self.tools.lore.undone.clear();
        if let Some(notes) = &mut self.tools.lore.notes {
            notes.replace(&listed(note, now));
        }
        true
    }

    /// What was typed or moved until now is one step for `Ctrl+Z`.
    fn end_note_step(&mut self, note: i64) {
        if let Some(copy) = self.live.open(&DocumentKey::Note(note)) {
            copy.end_step();
        }
    }

    // ---------------- undo ----------------

    pub fn lore_undo_unavailable(&self, action: Action) -> Option<&'static str> {
        let (can_step, reason) = match action {
            Action::Undo => (!self.tools.lore.done.is_empty() || self.live.undo_steps(None) > 0, tr!("Nothing to undo")),
            _ => (!self.tools.lore.undone.is_empty() || self.live.redo_steps(None) > 0, tr!("Nothing to redo")),
        };
        self.lore_refusal().or((!can_step).then_some(reason))
    }

    /// Takes back the last thing done, or does it again: what was written, or what was added or removed.
    pub fn undo_lore(&mut self, ctx: &Context, action: Action) {
        let is_undo = action == Action::Undo;
        let live_steps = if is_undo { self.live.undo_steps(None) } else { self.live.redo_steps(None) };
        let state = &mut self.tools.lore;
        let steps = if is_undo { &mut state.done } else { &mut state.undone };
        let Some(step) = steps.pop_if(|step| step.live_steps >= live_steps) else {
            let changed = if is_undo { self.live.undo(None) } else { self.live.redo(None) };
            // nothing changes where it cannot be seen
            match changed {
                Some(DocumentKey::Note(id)) => {
                    if self.tools.lore.chosen != Chosen::Note(id) {
                        self.choose_lore(Chosen::Note(id));
                    }
                    let now = self.live.notes().find(|(other, _)| *other == id);
                    if let (Some((_, note)), Some(notes)) = (now, &mut self.tools.lore.notes) {
                        notes.replace(&listed(id, note));
                    }
                }
                Some(DocumentKey::Text(id)) => {
                    self.typed_in_lore(ctx, id);
                    let state = &self.tools.lore;
                    if state.document.as_ref().is_none_or(|open| open.id() != id) && let Some(&note) = state.opened.get(&id) {
                        self.open_lore(note, Some(id));
                    }
                }
                // `undo(None)` is only about the lore
                Some(DocumentKey::Draft(_) | DocumentKey::Dictionary) | None => {}
            }
            return;
        };
        match &step.deed {
            Deed::Removed { what, is_removed } => self.remove_lore(what, *is_removed != is_undo),
            &Deed::Moved { document, from, to } => self.move_lore_document(document, if is_undo { from } else { to }),
        }
        // the other way, it comes back before the live steps that were there to do again
        let other_steps = if is_undo { self.live.redo_steps(None) } else { self.live.undo_steps(None) };
        let state = &mut self.tools.lore;
        let other_way = if is_undo { &mut state.undone } else { &mut state.done };
        other_way.push(Step { live_steps: other_steps, ..step });
        if state.undoable.take().is_some_and(|told| self.status.as_ref().is_some_and(|status| status.0 == told)) {
            self.status = None;
        }
    }

    /// The message of the status bar says that something was removed, and it can still be taken back.
    pub fn status_has_undo(&self) -> bool {
        let state = &self.tools.lore;
        !state.done.is_empty() && state.undoable.as_ref().is_some_and(|told| self.status.as_ref().is_some_and(|status| status.0 == *told))
    }

    // ---------------- at each frame ----------------

    fn hear_lore(&mut self, news: &News) {
        let state = &mut self.tools.lore;
        let open = |id: i64| self.live.notes().find(|(other, _)| *other == id).map(|(_, note)| note);
        match news {
            News::Note(note) => {
                // an open one is ahead of what was just written
                let note = open(note.id).map_or_else(|| note.clone(), |now| listed(note.id, now));
                if let Some(notes) = &mut state.notes {
                    notes.replace(&note);
                }
            }
            News::ReadAgain(Shared::LoreNote(note)) => {
                state.details_changes += 1;
                // of all the properties, the Chronicle only shows the years of events
                let known = state.notes.as_ref().and_then(|notes| notes.years.get(note).copied());
                let is_event = || state.notes.as_ref().and_then(|notes| notes.note(*note)).is_some_and(|note| note.kind == "event");
                let is_out_of_order = state.notes.as_ref().is_some_and(|notes| notes.is_out_of_order);
                if is_out_of_order || open(*note).map_or_else(|| known.is_some() || is_event(), |now| years_of(&now) != known) {
                    state.changes += 1;
                }
            }
            News::ReadAgain(Shared::LoreNotes | Shared::LoreDocuments(_)) | News::StartAgain => state.changes += 1,
            _ => {}
        }
    }

    fn follow_lore_changes(&mut self) {
        let state = &mut self.tools.lore;
        let mut failure: Option<Refusal> = None;
        let mut finished = 0;
        state.changing.retain_mut(|change| match change.finished() {
            Some(result) => {
                finished += 1;
                failure = result.err().or(failure.take());
                false
            }
            None => true,
        });
        let mut added = None;
        let mut choose = None;
        match state.adding_note.finished() {
            Some(Ok(note)) => {
                finished += 1;
                added = Some(vec![LoreId::Note(note)]);
                choose = Some(note);
            }
            Some(Err(e)) => failure = Some(e),
            None => {}
        }
        match state.adding_documents.finished() {
            Some(Ok(documents)) => {
                finished += 1;
                state.note.opens_next = documents.first().copied().filter(|_| state.opens_added);
                state.note.opens_to_write = state.opens_added;
                added = Some(documents.into_iter().map(LoreId::Document).collect());
            }
            Some(Err(e)) => failure = Some(e),
            None => {}
        }
        if finished > 0 || failure.is_some() {
            // also after a failure: what was shown at once is not there
            state.changes += 1;
        }
        if let Some(note) = choose {
            self.choose_lore(Chosen::Note(note));
        }
        if let Some(what) = added {
            self.done_in_lore(Deed::Removed { what, is_removed: false });
        }
        if let Some(e) = failure {
            self.status = Some((e.to_string(), true));
        }
    }

    fn read_lore(&mut self, ctx: &Context) {
        let is_shown = self.is_lore_shown();
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.lore;
        state.is_just_read = false;
        match state.reading.finished() {
            Some(Ok(lore)) => {
                let mut notes = Notes::new(lore);
                // what is being written is not in the file yet
                self.live.notes().for_each(|(id, note)| notes.replace(&listed(id, note)));
                state.notes = Some(notes);
                state.is_just_read = true;
                state.list.is_old = true;
                state.chronicle.is_old = true;
            }
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        match state.details_reading.finished() {
            Some(Ok(details)) => (state.details, state.is_just_read) = (details, true),
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        if state.is_just_read {
            // the panels of this frame are already drawn
            ctx.request_repaint();
        }
        if !is_shown || state.is_changing() {
            return;
        }
        if state.read_at != Some(state.changes) && !state.reading.is_running() {
            state.read_at = Some(state.changes);
            state.reading = world.session.ask(ReadLore);
        }
        let wanted = state.chosen.note().map(|note| (note, state.changes, state.details_changes));
        if wanted != state.details_for && !state.details_reading.is_running() {
            state.details_for = wanted;
            if let Some((note, ..)) = wanted {
                state.details_reading = world.session.ask(ReadLoreNote { note });
            }
        }
        if let Some(document) = state.note.opens_next.take() {
            state.opened.insert(document, state.chosen.note());
            state.document = Some(if std::mem::take(&mut state.note.opens_to_write) { document::Open::to_write(document) } else { document::Open::new(document) });
        }
    }

    /// A link to the web is only opened once it was read.
    fn ask_link(&mut self, ctx: &Context) {
        use ui::dialog::{self, ButtonKind, DialogHeader};
        let Some(link) = self.tools.lore.asked_link.clone() else { return };
        let ((is_opened, is_cancelled), x_clicked) = dialog::modal(ctx, "lore_link", 420.0, DialogHeader::new(tr!("Open a Link")), |ui| {
            dialog::body(ui, |ui| {
                ui.label(tr!("This link leaves landleft and opens in your browser:"));
                ui.label(egui::RichText::new(&link).color(dialog::STRONG));
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, tr!("Open the Link"), ButtonKind::Primary, true).clicked() || ui.input(|input| input.key_pressed(egui::Key::Enter)), is_cancelled)
            })
        });
        if is_opened {
            ctx.open_url(egui::OpenUrl::new_tab(link));
        }
        if is_opened || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.tools.lore.asked_link = None;
        }
    }

    fn add_lore_note(&mut self, kind: &str, name: String, lat: i32, lon: i32) {
        if let Some(world) = &self.world {
            self.tools.lore.adding_note = world.session.change(AddLoreNote { kind: kind.into(), name, lat, lon });
        }
    }
}

/// Where a note is looked at from, at least: from farther, its place would not be recognised.
pub const CLOSE_ZOOM: f64 = 13.0;

fn frame(app: &mut App, ctx: &Context) {
    if app.world.is_none() {
        return;
    }
    app.follow_lore_changes();
    app.read_lore(ctx);
    app.follow_lore_document(ctx);
    app.follow_lore_files(ctx);
    app.new_note_dialog(ctx);
    app.ask_link(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{ChronicleEntry, LoreThing};

    pub(super) fn notes(names: &[(&str, &str)]) -> Notes {
        let notes = names.iter().enumerate().map(|(i, (kind, name))| LoreNote { id: i as i64 + 1, kind: kind.to_string(), name: name.to_string(), lat: 0, lon: 0 }).collect();
        let event = |note: i64, year: i64| ChronicleEntry { thing: LoreThing { note: Some(note), document: None, name: String::new() }, date: String::new(), year, last_year: year };
        Notes::new(Lore { notes, chronicle: vec![event(1, 1640), event(3, 1214)], ..Default::default() })
    }

    #[test]
    fn notes_are_found_by_name() {
        let notes = notes(&[("event", "Fire"), ("town", "Sète"), ("event", "Charter")]);
        assert_eq!((notes.named(" sete "), notes.named("Set"), notes.ranks[&2]), (Some(LoreId::Note(2)), None, 1));
    }

    #[test]
    fn an_event_has_the_years_the_file_would_give() {
        let years = |kind: &str, from: &str, to: &str| {
            let properties = [("from_year", from), ("to_year", to)].map(|(word, year)| (word.to_string(), LoreValue::Text(year.into()))).into();
            years_of(&LiveNote { kind: kind.into(), properties, ..Default::default() })
        };
        assert_eq!([years("event", " 1640 ", ""), years("event", "1300", "1290"), years("event", "long ago", "-20"), years("town", "1640", "")], [Some((1640, 1640)), Some((1290, 1300)), Some((-20, -20)), None]);
    }
}
