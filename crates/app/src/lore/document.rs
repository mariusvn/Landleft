//! A document: read, written with the others, looked at as it was; in the panel, or large in the place of the map.

use super::markdown::{Reader, Writer};
use super::note::date_text;
use super::{strip, Chosen, Wish};
use crate::app::App;
use crate::panels::Layout;
use crate::timeline::short_date_text;
use egui::text::CCursor;
use egui::{pos2, vec2, Align, Context, FontId, Frame, Id, Key, Margin, Modifiers, Rect, Sense, Stroke, TextEdit, Ui, UiBuilder};
use i18n::tr;
use session::{Asked, DocumentKey, LiveCopy, LiveText, LoreId, LoreToExport, ReadLoreVersion, ReadLoreVersions};
use store::LoreVersion;
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, button_bar, fit_text, message, BAR_HEIGHT};
use ui::theme;

const ROW_HEIGHT: f32 = 32.0;
const LARGE_ROW_HEIGHT: f32 = 36.0;
/// Of the letters, in the panel and large.
const SIZE: f32 = 12.0;
const LARGE_SIZE: f32 = 13.0;
/// A line that is longer is tiring to read.
const LARGE_COLUMN: f32 = 680.0;
const VERSION_HEIGHT: f32 = 24.0;
/// Of the letters of a year: five digits, or a minus and four, in any font.
const YEAR_WIDTH: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Read,
    Write,
    Versions,
}

/// The document that takes the place of its note.
pub struct Open {
    id: i64,
    view: View,
    pub is_large: bool,
    /// Its live copy is not there yet.
    is_waiting: bool,
    /// It was being written when the line to the host was cut: it will be again.
    was_written: bool,
    /// The text takes the keyboard as soon as it shows.
    takes_keys: bool,
    reader: Reader,
    writer: Writer,
    /// The title and the two years while they are typed: they may make no sense for a moment.
    title: Option<String>,
    years: [Option<String>; 2],
    /// Its text, its title or its date was changed here, in this frame.
    is_changed: bool,
    versions: Versions,
}

#[derive(Default)]
struct Versions {
    all: Vec<LoreVersion>,
    reading: Asked<Vec<LoreVersion>>,
    /// In `all`; the first is the document as it is.
    chosen: usize,
    /// Of the chosen one.
    text: Option<String>,
    text_reading: Asked<Option<String>>,
    reader: Reader,
}

/// What a button does to the open document.
enum Act {
    Show(View),
    Large(bool),
    TakeBack { title: String, text: String },
}

impl Open {
    pub fn new(id: i64) -> Open {
        Open {
            id,
            view: View::Read,
            is_large: false,
            is_waiting: true,
            was_written: false,
            takes_keys: false,
            reader: Reader::default(),
            writer: Writer::default(),
            title: None,
            years: [None, None],
            is_changed: false,
            versions: Versions::default(),
        }
    }

    pub fn to_write(id: i64) -> Open {
        Open { view: View::Write, ..Open::new(id) }
    }

    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn is_busy(&self) -> bool {
        self.is_waiting || self.versions.reading.is_running() || self.versions.text_reading.is_running()
    }
}

fn text_id(document: i64) -> Id {
    Id::new(("text of document", document))
}

/// The years that a date written in words most likely speaks of: "around 1280", "1214 to 1462".
fn years_in(date: &str) -> [Option<i64>; 2] {
    let mut years = date.split(|c: char| !c.is_ascii_digit()).filter(|digits| (3..=5).contains(&digits.len())).filter_map(|digits| digits.parse().ok());
    [years.next(), years.next()]
}

/// Words that a sitting added or took away.
fn difference_text(words: usize, before: Option<usize>) -> String {
    match before.map(|before| words as i64 - before as i64) {
        None => tr!("first version").into(),
        Some(0) => tr!("as many words").into(),
        Some(1) => tr!("1 word more").into(),
        Some(-1) => tr!("1 word less").into(),
        Some(more @ 1..) => tr!("{count} words more", count = more),
        Some(less) => tr!("{count} words less", count = -less),
    }
}

/// Who else is writing: "alice is writing too".
fn others_text(cursors: &[(String, usize)]) -> String {
    match cursors {
        [] => String::new(),
        [(name, _)] => tr!("{name} is writing too", name = name),
        _ => tr!("{count} others are writing", count = cursors.len()),
    }
}

/// A line of buttons and fields, as high as asked. `add` fills it from the left.
fn bar(ui: &mut Ui, height: f32, fill: egui::Color32, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, fill);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
    let mut row = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(Align::Center)));
    row.spacing_mut().item_spacing.x = 4.0;
    add(&mut row);
}

fn title_field(ui: &mut Ui, open: &mut Open, about: &LiveText, copy: &mut LiveCopy, width: f32) {
    let mut title = open.title.clone().unwrap_or_else(|| about.title.clone());
    let field = TextEdit::singleline(&mut title).id(Id::new(("title of document", open.id))).font(theme::semibold(12.0)).text_color(theme::SEL_TEXT).margin(Margin::symmetric(7, 4)).desired_width(width);
    let response = ui.add(field);
    if response.changed() {
        if !title.trim().is_empty() {
            copy.edit_about(|about| about.title = title.clone());
            open.is_changed = true;
        }
        open.title = Some(title);
    }
    if response.lost_focus() && open.title.take().is_some() {
        copy.end_step();
    }
}

/// What the date leaves to the rest of its line.
const DATE_ROOM: f32 = 2.0 * (YEAR_WIDTH + 14.0) + 94.0;

/// The date as it is read, and the years that sort it.
fn date_fields(ui: &mut Ui, open: &mut Open, about: &LiveText, copy: &mut LiveCopy, width: f32) {
    let label = |ui: &mut Ui, text: &str| ui.label(egui::RichText::new(text).color(theme::WEAK));
    label(ui, tr!("Date"));
    let mut date = about.date.text.clone();
    let response = ui.add(TextEdit::singleline(&mut date).id(Id::new(("date of document", open.id))).hint_text(tr!("around 1280")).margin(Margin::symmetric(7, 4)).desired_width(width));
    if response.changed() {
        // the years follow the words, unless they were written otherwise
        let follow = [about.date.year, about.date.last_year] == years_in(&about.date.text);
        copy.edit_about(|about| {
            if follow {
                [about.date.year, about.date.last_year] = years_in(&date);
            }
            about.date.text = date;
        });
        open.is_changed = true;
    }
    if response.lost_focus() {
        copy.end_step();
    }
    ui.add_space(4.0);
    label(ui, tr!("Years"));
    for at in 0..2 {
        if at == 1 {
            label(ui, tr!("to"));
        }
        let known = if at == 0 { about.date.year } else { about.date.last_year };
        let mut typed = open.years[at].clone().unwrap_or_else(|| known.map_or(String::new(), |year| year.to_string()));
        let response = ui.add(TextEdit::singleline(&mut typed).id(Id::new(("year of document", open.id, at))).margin(Margin::symmetric(7, 4)).desired_width(YEAR_WIDTH + 14.0));
        let year = Some(typed.trim()).filter(|typed| !typed.is_empty()).map(str::parse::<i64>);
        if matches!(year, Some(Err(_))) {
            dialog::mark_invalid(ui, &response);
        }
        if response.changed() {
            if let Ok(year) = year.transpose() {
                copy.edit_about(|about| if at == 0 { about.date.year = year } else { about.date.last_year = year });
                open.is_changed = true;
            }
            open.years[at] = Some(typed);
        }
        if response.lost_focus() && open.years[at].take().is_some() {
            copy.end_step();
        }
    }
}

/// Read or Write.
fn view_switch(ui: &mut Ui, view: View, act: &mut Option<Act>) {
    let mut chosen = match view {
        View::Read => 0,
        View::Write => 1,
        View::Versions => usize::MAX,
    };
    if dialog::segmented(ui, &mut chosen, &[tr!("Read"), tr!("Write")]) {
        *act = Some(Act::Show(if chosen == 0 { View::Read } else { View::Write }));
    }
}

fn versions_button(ui: &mut Ui, view: View, act: &mut Option<Act>) {
    if icons::button(ui, 24.0, icon!("history"), tr!("Versions"), true, view == View::Versions).clicked() {
        *act = Some(Act::Show(if view == View::Versions { View::Read } else { View::Versions }));
    }
}

/// The text while it is written, with where the others are. `margin`: around it, inside what scrolls.
fn write(ui: &mut Ui, open: &mut Open, copy: &mut LiveCopy, size: f32, margin: Margin) {
    let id = text_id(open.id);
    let ctx = ui.ctx().clone();
    // what others wrote before the cursor must not move it from its word
    let moves = copy.take_moves();
    if !moves.is_empty()
        && let Some(mut state) = TextEdit::load_state(&ctx, id)
        && let Some(mut range) = state.cursor.char_range()
    {
        for step in moves {
            range.primary.index = step.follow(range.primary.index);
            range.secondary.index = step.follow(range.secondary.index);
        }
        state.cursor.set_char_range(Some(range));
        state.store(&ctx, id);
    }
    let (writer, height) = (&mut open.writer, ui.available_height());
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| writer.layout(ui, text.as_str(), width, size);
    let field = TextEdit::multiline(copy.field()).id(id).frame(Frame::new().inner_margin(margin)).desired_width(f32::INFINITY).min_size(vec2(0.0, height)).lock_focus(true).layouter(&mut layouter);
    let output = field.show(ui);
    let cursor = output.cursor_range.map(|range| range.primary.index);
    if output.response.changed() {
        copy.typed(cursor.unwrap_or_else(|| copy.text().chars().count()));
        open.is_changed = true;
    }
    let has_keys = output.response.has_focus();
    copy.set_cursor(cursor.filter(|_| has_keys));
    if output.response.lost_focus() {
        copy.end_step();
    }
    if std::mem::take(&mut open.takes_keys) {
        output.response.request_focus();
    }
    for (name, at) in copy.cursors() {
        let place = output.galley.pos_from_cursor(CCursor::new(at)).translate(output.galley_pos.to_vec2());
        let line = Rect::from_center_size(place.center(), vec2(2.0, 15.0));
        ui.painter().rect_filled(line, 0.0, theme::ICON);
        let name = ui.painter().layout_no_wrap(name, FontId::proportional(11.0), theme::APP_BG);
        let label = Rect::from_min_size(line.left_top() - vec2(0.0, 15.0), vec2(name.size().x + 10.0, 15.0));
        ui.painter().rect_filled(label, 2.0, theme::ICON);
        ui.painter().galley(label.min + vec2(5.0, (15.0 - name.size().y) / 2.0), name, theme::APP_BG);
    }
}

/// The versions, the chosen one as it reads, and how to take it back. Returns a link that was clicked.
fn show_versions(ui: &mut Ui, versions: &mut Versions, size: f32, refusal: Option<&str>, act: &mut Option<Act>) -> Option<String> {
    let body = ui.available_height() - BAR_HEIGHT;
    strip(ui, tr!("Versions"), Some(versions.all.len()), None, true);
    let rows = (versions.all.len() as f32 * VERSION_HEIGHT).min((body * 0.4).max(VERSION_HEIGHT));
    let mut chosen = versions.chosen;
    egui::ScrollArea::vertical().id_salt("versions").auto_shrink(false).max_height(rows).show_rows(ui, VERSION_HEIGHT, versions.all.len(), |ui, shown| {
        for at in shown {
            let version = &versions.all[at];
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), VERSION_HEIGHT), Sense::click());
            let is_chosen = at == versions.chosen;
            let (background, text, told) = super::row_colours(is_chosen, response.hovered());
            ui.painter().rect_filled(rect, 0.0, background);
            let date = short_date_text(version.at);
            fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), &date, body_font(), text, 130.0);
            let words = ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, difference_text(version.words, versions.all.get(at + 1).map(|before| before.words)), body_font(), told);
            fit_text(ui, pos2(rect.left() + 144.0, rect.center().y), &version.author, body_font(), text, words.left() - rect.left() - 152.0);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_chosen, &date));
            if response.clicked() {
                chosen = at;
            }
        }
    });
    if chosen != versions.chosen {
        (versions.chosen, versions.text, versions.text_reading) = (chosen, None, Asked::default());
    }
    let mut link = None;
    if let Some(version) = versions.all.get(versions.chosen) {
        strip(ui, &format!("{}, {}", short_date_text(version.at), version.author), None, None, true);
        let height = (ui.available_height() - BAR_HEIGHT).max(40.0);
        let (reader, text) = (&mut versions.reader, versions.text.as_deref().unwrap_or_default());
        egui::ScrollArea::vertical().id_salt(("version", version.at)).auto_shrink(false).max_height(height).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| link = reader.show(ui, text, size));
        });
        button_bar(ui, |ui| {
            let reason = refusal.or((versions.chosen == 0).then_some(tr!("This is the document as it is")));
            let button = dialog::button(ui, tr!("Take This One Back"), ButtonKind::Plain, reason.is_none() && versions.text.is_some());
            if let Some(text) = versions.text.clone().filter(|_| button.on_disabled_hover_text(reason.unwrap_or_default()).clicked()) {
                *act = Some(Act::TakeBack { title: version.title.clone(), text });
            }
        });
    }
    link
}

impl App {
    pub fn is_document_large(&self) -> bool {
        self.layout == Layout::Lore && self.tools.lore.document.as_ref().is_some_and(|open| open.is_large)
    }

    /// Once what was typed here is in the file: the list says when, without being read again, and the versions are asked again.
    fn follow_typing(&mut self, ctx: &Context) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.lore;
        let is_reading = state.reading.is_running() || state.details_reading.is_running();
        if state.typed_in.is_empty() || state.typed_at == ctx.cumulative_frame_nr() || is_reading || self.live.unsafe_changes() > 0 {
            return;
        }
        let typed_in = std::mem::take(&mut state.typed_in);
        let of_note = state.details.iter_mut().flat_map(|details| &mut details.documents);
        let of_world = state.notes.iter_mut().flat_map(|notes| &mut notes.lore.world_documents);
        for document in of_note.chain(of_world).filter(|document| typed_in.contains(&document.id)) {
            document.written = store::now();
        }
        if let Some(open) = &mut state.document && open.view == View::Versions && typed_in.contains(&open.id) {
            open.versions.reading = world.session.ask(ReadLoreVersions { document: open.id });
        }
        ctx.request_repaint();
    }

    /// What was asked about the versions of the open document.
    pub(super) fn follow_lore_document(&mut self, ctx: &Context) {
        self.follow_typing(ctx);
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.lore;
        let Some(open) = &mut state.document else { return };
        let versions = &mut open.versions;
        match versions.reading.finished() {
            Some(Ok(all)) => {
                let same = |a: &LoreVersion, b: &LoreVersion| (a.at, a.user) == (b.at, b.user);
                let chosen = versions.all.get(versions.chosen).and_then(|chosen| all.iter().position(|version| same(version, chosen)));
                if chosen.is_none() {
                    (versions.text, versions.text_reading) = (None, Asked::default());
                }
                (versions.chosen, versions.all) = (chosen.unwrap_or(0), all);
            }
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        match versions.text_reading.finished() {
            Some(Ok(text)) => versions.text = Some(text.unwrap_or_default()),
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        if open.view == View::Versions && versions.text.is_none() && !versions.text_reading.is_running() && let Some(version) = versions.all.get(versions.chosen) {
            versions.text_reading = world.session.ask(ReadLoreVersion { document: open.id, at: version.at, user: version.user });
            ctx.request_repaint();
        }
    }

    /// `Ctrl+Z` and `Ctrl+Y` while the text is being written.
    fn undo_in_text(&mut self, ui: &Ui, document: i64) {
        if !ui.memory(|memory| memory.has_focus(text_id(document))) {
            return;
        }
        // before the field sees them: its own undo would also take back what the others wrote
        let [redo, undo, redo_too] = ui.input_mut(|input| {
            [(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z), (Modifiers::COMMAND, Key::Z), (Modifiers::COMMAND, Key::Y)].map(|(modifiers, key)| input.consume_key(modifiers, key))
        });
        let key = DocumentKey::Text(document);
        let changed = if undo {
            self.live.undo(Some(&key))
        } else if redo || redo_too {
            self.live.redo(Some(&key))
        } else {
            None
        };
        if changed.is_some() {
            self.typed_in_lore(ui.ctx(), document);
        }
    }

    fn act_on_document(&mut self, act: Act) {
        let Some(world) = &self.world else { return };
        let Some(open) = &mut self.tools.lore.document else { return };
        match act {
            Act::Show(view) => {
                (open.view, open.takes_keys) = (view, view == View::Write);
                open.versions = Versions::default();
                if view == View::Versions {
                    open.versions.reading = world.session.ask(ReadLoreVersions { document: open.id });
                }
            }
            Act::Large(is_large) => (open.is_large, open.takes_keys) = (is_large, open.view == View::Write),
            Act::TakeBack { title, text } => {
                if let Some(copy) = self.live.open(&DocumentKey::Text(open.id)) {
                    copy.take_back(&title, &text);
                    open.is_changed = true;
                }
                open.view = View::Read;
            }
        }
    }

    /// What is under the bars. Returns a link that was clicked.
    fn document_body(&mut self, ui: &mut Ui, open: &mut Open, is_large: bool, refusal: Option<&str>, act: &mut Option<Act>) -> Option<String> {
        let (size, margin, widest) = if is_large { (LARGE_SIZE, Margin::symmetric(14, 20), LARGE_COLUMN + 28.0) } else { (SIZE, Margin::symmetric(14, 12), f32::INFINITY) };
        if open.view == View::Versions {
            return show_versions(ui, &mut open.versions, size, refusal, act);
        }
        let copy = self.live.open(&DocumentKey::Text(open.id))?;
        let mut link = None;
        egui::ScrollArea::vertical().id_salt(("document", open.id, open.view == View::Write)).auto_shrink(false).max_height(ui.available_height().max(60.0)).show(ui, |ui| {
            // in the middle, while the wheel works and the bar shows at the edges
            let all = ui.available_rect_before_wrap();
            let column = Rect::from_center_size(all.center(), vec2(all.width().min(widest), all.height()));
            ui.scope_builder(UiBuilder::new().max_rect(column), |ui| {
                if open.view == View::Write {
                    write(ui, open, copy, size, margin);
                } else {
                    Frame::new().inner_margin(margin).show(ui, |ui| {
                        if copy.text().trim().is_empty() {
                            ui.label(egui::RichText::new(tr!("Nothing is written here yet")).color(theme::WEAK));
                        }
                        link = open.reader.show(ui, copy.text(), size);
                    });
                }
            });
        });
        link
    }

    /// Takes the open document out of the way while it is drawn. None: there is none, or it is not there yet, or it cannot be read; the
    /// panel then says so.
    fn take_document(&mut self, ui: &mut Ui) -> Option<(Open, LiveText)> {
        let mut open = self.tools.lore.document.take()?;
        let key = DocumentKey::Text(open.id);
        self.undo_in_text(ui, open.id);
        open.is_waiting = false;
        let refusal = self.lore_refusal();
        if open.view == View::Write && refusal.is_some() {
            open.view = View::Read;
            open.was_written = self.line_refusal().is_some();
        } else if refusal.is_none() && std::mem::take(&mut open.was_written) && open.view == View::Read {
            open.view = View::Write;
            // where the cursor was, unless something else is being typed
            open.takes_keys = ui.memory(|memory| memory.focused().is_none());
        }
        if let Some(refusal) = self.live.failure(&key) {
            message(ui, &refusal.to_string());
        } else if let Some(copy) = self.live.open(&key) {
            let about = copy.about();
            return Some((open, about));
        } else {
            open.is_waiting = true;
        }
        self.tools.lore.document = Some(open);
        None
    }

    fn put_document_back(&mut self, ui: &Ui, open: Open, act: Option<Act>, link: Option<String>, wish: Option<Wish>) {
        self.tools.lore.document = Some(open);
        if let Some(act) = act {
            self.act_on_document(act);
            ui.ctx().request_repaint();
        }
        if let Some(open) = &mut self.tools.lore.document && std::mem::take(&mut open.is_changed) {
            let document = open.id;
            self.typed_in_lore(ui.ctx(), document);
            self.tools.lore.undone.clear();
        }
        if let Some(wish) = wish.or(link.map(Wish::FollowLink)) {
            self.grant_lore(ui.ctx(), wish);
        }
    }

    pub(super) fn document_panel(&mut self, ui: &mut Ui) {
        let refusal = self.lore_refusal();
        let id = self.tools.lore.document.as_ref().map_or(0, |open| open.id);
        let mut wish = None;
        let mut act = None;
        let taken = self.take_document(ui);
        let Some((mut open, about)) = taken else {
            bar(ui, ROW_HEIGHT, theme::PANEL, |ui| {
                if icons::button(ui, 24.0, icon!("chevron-left"), tr!("Back to the note"), true, false).clicked() {
                    wish = Some(Wish::CloseDocument);
                }
            });
            if let Some(wish) = wish {
                self.grant_lore(ui.ctx(), wish);
            }
            return;
        };
        let is_writing = open.view == View::Write && refusal.is_none();
        if let Some(copy) = self.live.open(&DocumentKey::Text(id)) {
            bar(ui, ROW_HEIGHT, theme::PANEL, |ui| {
                if icons::button(ui, 24.0, icon!("chevron-left"), tr!("Back to the note"), true, false).clicked() {
                    wish = Some(Wish::CloseDocument);
                }
                let width = ui.available_width() - 4.0 * 28.0;
                if is_writing {
                    title_field(ui, &mut open, &about, copy, width);
                } else {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
                    fit_text(ui, rect.left_center() + vec2(4.0, 0.0), &about.title, theme::semibold(12.0), theme::SEL_TEXT, width - 4.0);
                }
                versions_button(ui, open.view, &mut act);
                if icons::button(ui, 24.0, icon!("fullscreen"), tr!("Open Large"), true, false).clicked() {
                    act = Some(Act::Large(true));
                }
                if icons::button(ui, 24.0, icon!("export"), tr!("Export as a .md file"), true, false).clicked() {
                    wish = Some(Wish::Export(LoreToExport::Document(id), about.title.clone()));
                }
                if icons::button(ui, 24.0, icon!("delete"), refusal.unwrap_or(tr!("Remove this document")), refusal.is_none(), false).clicked() {
                    wish = Some(Wish::Remove(LoreId::Document(id), about.title.clone()));
                }
            });
            if open.view != View::Versions {
                bar(ui, ROW_HEIGHT, theme::PANEL, |ui| {
                    if refusal.is_none() {
                        view_switch(ui, open.view, &mut act);
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let others = others_text(&copy.cursors());
                        let told = if others.is_empty() && !is_writing { date_text(&about.date) } else { others };
                        ui.label(egui::RichText::new(told).color(theme::WEAK));
                    });
                });
            }
            if is_writing {
                bar(ui, ROW_HEIGHT, theme::PANEL, |ui| {
                    let width = ui.available_width() - DATE_ROOM;
                    date_fields(ui, &mut open, &about, copy, width.max(60.0));
                });
            }
        }
        if is_writing {
            ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, theme::FIELD);
        }
        let link = self.document_body(ui, &mut open, false, refusal, &mut act);
        self.put_document_back(ui, open, act, link, wish);
    }

    /// In the place of the map.
    pub fn large_document(&mut self, ui: &mut Ui) {
        let refusal = self.lore_refusal();
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::FIELD);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let of = match self.tools.lore.chosen {
            Chosen::Note(note) => self.tools.lore.notes.as_ref().and_then(|notes| notes.name_of(note)).unwrap_or_default().to_string(),
            _ => tr!("The World").to_string(),
        };
        let mut wish = None;
        let mut act = None;
        let Some((mut open, about)) = self.take_document(ui) else { return };
        let is_writing = open.view == View::Write && refusal.is_none();
        if let Some(copy) = self.live.open(&DocumentKey::Text(open.id)) {
            bar(ui, LARGE_ROW_HEIGHT, theme::BAR, |ui| {
                if icons::button(ui, 24.0, icon!("chevron-left"), tr!("Back to the map (Esc)"), true, false).clicked() {
                    act = Some(Act::Large(false));
                }
                if ui.link(of).clicked() {
                    wish = Some(Wish::CloseDocument);
                }
                ui.add_space(2.0);
                if is_writing {
                    title_field(ui, &mut open, &about, copy, 186.0);
                    ui.add_space(8.0);
                    date_fields(ui, &mut open, &about, copy, 116.0);
                } else {
                    ui.label(egui::RichText::new(&about.title).font(theme::semibold(12.0)).color(theme::SEL_TEXT));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(date_text(&about.date)).color(theme::WEAK));
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(ui, 24.0, icon!("close"), tr!("Back to the map (Esc)"), true, false).clicked() {
                        act = Some(Act::Large(false));
                    }
                    versions_button(ui, open.view, &mut act);
                    if refusal.is_none() {
                        view_switch(ui, open.view, &mut act);
                    }
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(others_text(&copy.cursors())).color(theme::WEAK));
                });
            });
        }
        let link = self.document_body(ui, &mut open, true, refusal, &mut act);
        let is_free = ui.ctx().memory(|memory| memory.top_modal_layer().is_none()) && self.tools.search.is_closed();
        if is_free && ui.input(|input| input.key_pressed(Key::Escape)) {
            act = Some(Act::Large(false));
        }
        self.put_document_back(ui, open, act, link, wish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_in_words_gives_its_years() {
        assert_eq!([years_in("around 1280"), years_in("1214 to today"), years_in("18 December 1904"), years_in("1437–1462, then 1500"), years_in("Year 3 of the Bridge")], [[Some(1280), None], [Some(1214), None], [Some(1904), None], [Some(1437), Some(1462)], [None, None]]);
    }

    #[test]
    fn versions_say_what_they_changed() {
        assert_eq!([difference_text(5, None), difference_text(5, Some(5)), difference_text(90, Some(6)), difference_text(3, Some(4)), difference_text(3, Some(9))], ["first version", "as many words", "84 words more", "1 word less", "6 words less"]);
    }
}
