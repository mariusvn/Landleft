//! The window of the dictionary: its table on the left, one entry on the right, and the tags to sort out.

use super::entry::{Look, LOOK_SIZE};
use super::{read_tag, tag_text, NewTag, State};
use crate::app::App;
use egui::{pos2, vec2, Align, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke, TextEdit, Ui, UiBuilder};
use i18n::{group_digits, tr, translate};
use session::{ApplyDictionary, CorrectTag, DocumentKey};
use store::{is_area, is_known, known_tag, models, DictionaryEntry, Geometry, Kind, Right, Shape, Tag, KNOWN_TAGS};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};
use ui::panels::fit_text;
use ui::theme;

const SIZE: [f32; 2] = [1180.0, 728.0];
/// Of the entry, on the right.
const ENTRY_WIDTH: f32 = 420.0;
const TOP_HEIGHT: f32 = 41.0;
const ROW: f32 = 24.0;
/// Of the unknown tags, at most.
const UNKNOWN_HEIGHT: f32 = 150.0;
/// Where the columns start, as a part of the table.
const COLUMNS: [f32; 5] = [0.0, 0.281, 0.482, 0.616, 0.885];

fn filters() -> [&'static str; 5] {
    [tr!("All"), tr!("Invented"), tr!("Changed from OSM"), tr!("Hidden"), tr!("Unused")]
}

pub fn geometry_name(geometry: Geometry) -> &'static str {
    [tr!("point"), tr!("line"), tr!("area")][geometry as usize]
}

/// A row of the table: an entry of the world, or a tag of OpenStreetMap as it is.
struct Line {
    tag: Tag,
    name: String,
    geometry: Geometry,
    similar_to: String,
    is_hidden: bool,
}

fn line_of(entry: &DictionaryEntry) -> Line {
    let is_named = entry.names.iter().any(|name| !name.1.is_empty());
    let usual = known_tag(&entry.tag.0, &entry.tag.1).filter(|_| !is_named).map(|known| translate(known.name).to_string());
    Line {
        tag: entry.tag.clone(),
        name: usual.unwrap_or_else(|| entry.name(i18n::language().code())),
        geometry: entry.geometry,
        similar_to: entry.similar_to.as_ref().map(tag_text).unwrap_or_default(),
        is_hidden: entry.is_hidden,
    }
}

/// The default entry of a tag that has none yet.
pub fn usual_entry(tag: &Tag) -> DictionaryEntry {
    let geometry = known_tag(&tag.0, &tag.1).map_or(if is_area(std::slice::from_ref(tag)) { Geometry::Area } else { Geometry::Line }, |known| known.geometry);
    DictionaryEntry::new(tag.clone(), geometry)
}

/// Why whoever is in front of this window may not do something; None: they may.
struct Refusals {
    /// Writing in the dictionary and applying it.
    writing: Option<String>,
    /// Correcting a tag, which changes the map.
    correcting: Option<String>,
}

/// Clicked in the footer.
struct Clicked {
    closes: bool,
    applies: bool,
    discards: bool,
    cancels: bool,
}

impl State {
    fn uses_of(&self, tag: &Tag) -> u64 {
        self.uses.get(tag).copied().unwrap_or(0)
    }

    fn passes(&self, line: &Line, is_own: bool) -> bool {
        let is_invented = || !is_known(&line.tag.0, &line.tag.1);
        let is_kind = match self.shown {
            1 => is_invented(),
            2 => is_own && !is_invented(),
            3 => line.is_hidden,
            4 => self.uses_of(&line.tag) == 0,
            _ => true,
        };
        let filter = self.filter.trim().to_lowercase();
        is_kind && (filter.is_empty() || tag_text(&line.tag).to_lowercase().contains(&filter) || line.name.to_lowercase().contains(&filter))
    }

    /// The rows by group; the world's own tags first.
    fn groups(&self) -> Vec<(&'static str, Vec<Line>)> {
        let own = |is_right: &dyn Fn(&Tag) -> bool| self.entries.iter().filter(|entry| is_right(&entry.tag)).map(line_of).filter(|line| self.passes(line, true)).collect::<Vec<_>>();
        let is_usual = |tag: &Tag| known_tag(&tag.0, &tag.1).is_some();
        let mut groups = vec![("Invented tags", own(&|tag| !is_known(&tag.0, &tag.1))), ("Other tags", own(&|tag| is_known(&tag.0, &tag.1) && !is_usual(tag)))];
        for (group, tags) in KNOWN_TAGS {
            let line = |known: &store::KnownTag| {
                let tag = (known.key.to_string(), known.value.to_string());
                let entry = self.entry(&tag);
                let line = entry.map_or_else(|| Line { tag, name: translate(known.name).into(), geometry: known.geometry, similar_to: String::new(), is_hidden: false }, line_of);
                self.passes(&line, entry.is_some()).then_some(line)
            };
            groups.push((group, tags.iter().filter_map(line).collect()));
        }
        groups.retain(|group| !group.1.is_empty());
        groups
    }

    /// `steps`: how many can be undone, and redone.
    fn top(&mut self, ui: &mut Ui, steps: (usize, usize), refusals: &Refusals) {
        ui.add(TextEdit::singleline(&mut self.filter).hint_text(tr!("Filter by tag or name")).desired_width(212.0));
        dialog::segmented(ui, &mut self.shown, &filters());
        ui.add_space(4.0);
        for (icon, tooltip, is_redo, is_possible) in [(icon!("undo"), tr!("Undo"), false, steps.0 > 0), (icon!("redo"), tr!("Redo"), true, steps.1 > 0)] {
            if icons::button(ui, 24.0, icon, tooltip, is_possible, false).clicked() {
                self.step = Some(is_redo);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let new = dialog::button(ui, tr!("New Tag…"), ButtonKind::Primary, refusals.writing.is_none());
            if new.on_disabled_hover_text(refusals.writing.as_deref().unwrap_or_default()).clicked() {
                self.new_tag = Some(NewTag::default());
            }
        });
    }

    fn table(&mut self, ui: &mut Ui) {
        let columns = |rect: Rect| COLUMNS.map(|part| rect.left() + part * rect.width());
        let separators = |ui: &Ui, rect: Rect| {
            for x in &columns(rect)[1..] {
                ui.painter().vline(*x, rect.y_range(), Stroke::new(1.0_f32, theme::BORDER));
            }
        };
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        ui.painter().rect_filled(head, 0.0, theme::TABLE_HEAD);
        let lefts = columns(head);
        for (i, title) in [tr!("Tag"), tr!("Name"), tr!("Drawn on"), tr!("Similar to")].into_iter().enumerate() {
            fit_text(ui, pos2(lefts[i] + 8.0, head.center().y), title, FontId::proportional(12.0), theme::WEAK, lefts[i + 1] - lefts[i] - 16.0);
        }
        ui.painter().text(pos2(head.right() - 8.0, head.center().y), egui::Align2::RIGHT_CENTER, tr!("Uses"), FontId::proportional(12.0), theme::WEAK);
        separators(ui, head);

        enum Row<'l> {
            Group(&'static str, usize),
            Line(&'l Line),
        }
        let groups = self.groups();
        let mut rows = Vec::new();
        for (name, lines) in &groups {
            rows.push(Row::Group(name, lines.len()));
            if !self.folded.contains(name) {
                rows.extend(lines.iter().map(Row::Line));
            }
        }
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, rows.len(), |ui, range| {
            for row in &rows[range] {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                match row {
                    Row::Group(name, count) => {
                        if section_title(ui, rect, translate(name), &count.to_string(), !self.folded.contains(name)) && response.clicked() && !self.folded.remove(name) {
                            self.folded.insert(name);
                        }
                    }
                    Row::Line(line) => {
                        let is_selected = self.selected.as_ref() == Some(&line.tag);
                        let fill = if is_selected { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { theme::PANEL };
                        ui.painter().rect_filled(rect, 0.0, fill);
                        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
                        separators(ui, rect);
                        let lefts = columns(rect);
                        let colour = if is_selected { theme::SEL_TEXT } else if line.is_hidden { theme::DISABLED } else { theme::TEXT };
                        let weak = if is_selected { theme::SEL_TEXT } else { theme::WEAK };
                        let (tag, mono, plain) = (tag_text(&line.tag), FontId::monospace(11.5), FontId::proportional(12.0));
                        for (i, (text, font, colour)) in
                            [(tag.as_str(), mono.clone(), colour), (&line.name, plain.clone(), colour), (geometry_name(line.geometry), plain.clone(), weak), (&line.similar_to, mono, colour)].into_iter().enumerate()
                        {
                            fit_text(ui, pos2(lefts[i] + 8.0, rect.center().y), text, font, colour, lefts[i + 1] - lefts[i] - 16.0);
                        }
                        ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, group_digits(self.uses_of(&line.tag) as i64), plain, colour);
                        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_selected, format!("{tag} {}", line.name)));
                        if response.clicked() {
                            self.selected = Some(line.tag.clone());
                        }
                    }
                }
            }
        });
    }

    /// The tags nobody knows, each to add or to correct.
    fn unknown_list(&mut self, ui: &mut Ui, refusals: &Refusals) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        section_title(ui, rect, tr!("Not in the dictionary"), &group_digits(self.unknown_count as i64), true);
        let (mut added, mut mistaken) = (None, None);
        egui::ScrollArea::vertical().id_salt("unknown").auto_shrink([false, true]).show_rows(ui, 30.0, self.unknown.len(), |ui, range| {
            for (tag, uses) in &self.unknown[range] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
                let mut row = ui.new_child(UiBuilder::new().id_salt(tag).max_rect(rect.shrink2(vec2(8.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
                row.spacing_mut().item_spacing.x = 5.0;
                let meant = self.meant(tag);
                let label = meant.as_ref().map_or_else(|| tr!("It is a mistake for…").to_string(), |meant| tr!("It is a mistake for {tag}", tag = tag_text(meant)));
                let correct = dialog::button(&mut row, &label, ButtonKind::Plain, refusals.correcting.is_none() && !self.is_working());
                if correct.on_disabled_hover_text(refusals.correcting.as_deref().unwrap_or(tr!("Another change is being made"))).clicked() {
                    mistaken = Some((tag.clone(), meant.as_ref().map(tag_text).unwrap_or_default()));
                }
                let add = dialog::button(&mut row, tr!("Add"), ButtonKind::Plain, refusals.writing.is_none());
                if add.on_disabled_hover_text(refusals.writing.as_deref().unwrap_or_default()).clicked() {
                    added = Some(NewTag { tag: tag_text(tag), ..Default::default() });
                }
                let count = if i18n::is_plural(*uses as usize) { tr!("{count} uses", count = group_digits(*uses as i64)) } else { tr!("{count} use", count = uses) };
                let width = row.available_width();
                let shown = fit_text(ui, rect.left_center() + vec2(8.0, 0.0), &tag_text(tag), FontId::monospace(11.5), theme::TEXT, width - 80.0);
                ui.painter().text(shown.right_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, count, FontId::proportional(12.0), theme::WEAK);
            }
        });
        self.new_tag = added.or(self.new_tag.take());
        self.mistake = mistaken.or(self.mistake.take());
    }

    /// Asks for a tag, its name and what it is similar to. Enter adds it.
    fn new_tag_dialog(&mut self, ctx: &Context) {
        let Some(mut new) = self.new_tag.take() else { return };
        let (tag, similar_to) = (read_tag(&new.tag), read_tag(&new.similar_to));
        let exists = tag.as_ref().is_some_and(|tag| self.entry(tag).is_some());
        let is_right = tag.is_some() && !exists && (similar_to.is_some() || new.similar_to.trim().is_empty()) && similar_to != tag;
        let ((add, cancel), x_clicked) = dialog::modal(ctx, "new_tag", 400.0, DialogHeader::new(tr!("New Tag")).icon(icon!("tag-add"), dialog::ICON_BLUE), |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("new_tag").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                    let mut line = |label: &str, text: &mut String, hint: &str, is_tag: bool| {
                        dialog::label(ui, label);
                        let edit = TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY);
                        let response = ui.add(if is_tag { edit.font(FontId::monospace(11.5)) } else { edit });
                        ui.end_row();
                        response
                    };
                    let field = line(tr!("Tag"), &mut new.tag, "highway=canal_street", true);
                    if new.tag.is_empty() && ctx.memory(|memory| memory.focused().is_none()) {
                        field.request_focus();
                    }
                    line(tr!("Name"), &mut new.name, tr!("Canal street"), false);
                    line(tr!("Similar to"), &mut new.similar_to, "highway=residential", true);
                });
                dialog::hint(ui, if exists { tr!("This tag is already in the dictionary") } else { tr!("The map draws it like the similar tag, and editors ask for the same fields.") });
            });
            dialog::footer(ui, |ui| {
                let cancel = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, tr!("Add"), ButtonKind::Primary, is_right).clicked(), cancel)
            })
        });
        let enter = ctx.input(|input| input.key_pressed(Key::Enter));
        if let Some(tag) = tag.filter(|_| is_right && (add || enter)) {
            let like = similar_to.as_ref().map(|like| self.entry(like).cloned().unwrap_or_else(|| usual_entry(like)));
            let name = new.name.trim();
            let entry = DictionaryEntry {
                geometry: like.map_or_else(|| usual_entry(&tag).geometry, |like| like.geometry),
                names: if name.is_empty() { Vec::new() } else { vec![(i18n::language().code().into(), name.into())] },
                similar_to,
                ..usual_entry(&tag)
            };
            self.change(|entries| entries.push(entry));
            self.is_apart = true;
            (self.selected, self.shown) = (Some(tag), 0);
            self.filter.clear();
        } else if !(cancel || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape))) {
            self.new_tag = Some(new);
        }
    }

    /// Says how many objects a correction changes, and what to change them to. Gives the change once confirmed.
    fn mistake_dialog(&mut self, ctx: &Context) -> Option<CorrectTag> {
        let (wrong, mut text) = self.mistake.take()?;
        let uses = self.unknown.iter().find(|unknown| unknown.0 == wrong).map_or(0, |unknown| unknown.1);
        let right = read_tag(&text).filter(|right| *right != wrong);
        let ((replace, cancel), x_clicked) = dialog::modal(ctx, "mistake", 440.0, DialogHeader::new(tr!("Correct a Tag")).icon(icon!("fix"), dialog::ICON_BLUE), |ui| {
            dialog::body(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tag_text(&wrong)).monospace());
                    dialog::label(ui, tr!("is a mistake for"));
                });
                let field = ui.add(TextEdit::singleline(&mut text).font(FontId::monospace(11.5)).hint_text("highway=residential").desired_width(f32::INFINITY));
                if text.is_empty() && ctx.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                let count = group_digits(uses as i64);
                ui.label(if i18n::is_plural(uses as usize) { tr!("{count} objects will change.", count = count) } else { tr!("{count} object will change.", count = count) });
                dialog::hint(ui, tr!("It is a changeset like any other, in the history of the world."));
            });
            dialog::footer(ui, |ui| {
                let cancel = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, tr!("Correct"), ButtonKind::Primary, right.is_some() && !self.is_working()).clicked(), cancel)
            })
        });
        if let Some(right) = right.filter(|_| replace) {
            return Some(CorrectTag { from: wrong, to: right });
        }
        if !(cancel || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape))) {
            self.mistake = Some((wrong, text));
        }
        None
    }
}

impl State {
    /// On the left of the footer: what goes wrong, else what is going on, else where editors find the tags.
    fn news_line(&self, ui: &mut Ui, address: Option<&str>) {
        if let Some(error) = &self.error {
            dialog::error_line(ui, error);
        } else if let Some(applying) = &self.applied_by {
            dialog::hint(ui, self.told(applying));
        } else if self.told_work().is_some_and(|work| self.is_cancelling(work)) {
            dialog::hint(ui, tr!("Cancelling…"));
        } else if self.applying.is_running() {
            dialog::hint(ui, tr!("Applying…"));
        } else if self.is_to_apply() {
            ui.label(RichText::new(tr!("Not applied yet: the map and the editors do not follow these changes.")).color(theme::WARN));
        } else if let Some(address) = address {
            dialog::hint(ui, tr!("Editors see these changes once they reload their presets:"));
            ui.label(RichText::new(address).font(FontId::monospace(11.5)).color(theme::MENU_TEXT));
            if icons::button(ui, 24.0, icon!("copy"), tr!("Copy"), true, false).clicked() {
                ui.ctx().copy_text(address.into());
            }
        } else {
            dialog::hint(ui, tr!("Editors learn these tags at /presets.xml, once the server is started."));
        }
    }

    /// `can_cancel`: what is told on the left can be stopped from this window.
    fn footer(&self, ui: &mut Ui, address: Option<&str>, refusals: &Refusals, can_cancel: bool) -> Clicked {
        let is_possible = refusals.writing.is_none() && self.is_to_apply() && !self.is_working();
        let reason = || match &refusals.writing {
            Some(refusal) => refusal.clone(),
            None if self.is_working() => tr!("Another change is being made").into(),
            None => tr!("Everything is applied").into(),
        };
        let closes = dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked();
        let applies = dialog::button(ui, tr!("Apply"), ButtonKind::Primary, is_possible)
            .on_hover_text(tr!("Makes it the dictionary that the map and the editors follow. In a large world, the map may be prepared again for half a minute; uploads wait meanwhile."))
            .on_disabled_hover_text(reason())
            .clicked();
        let discards = dialog::button(ui, tr!("Discard Changes"), ButtonKind::Plain, is_possible)
            .on_hover_text(tr!("Goes back to the applied dictionary, also for what others changed"))
            .on_disabled_hover_text(reason())
            .clicked();
        let news = ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let cancels = can_cancel && dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).on_hover_text(tr!("Nothing will have changed")).clicked();
            self.news_line(ui, address);
            cancels
        });
        Clicked { closes, applies, discards, cancels: news.inner }
    }
}

/// A line that opens and closes what is under it. Always true, for `&&`.
pub fn section_title(ui: &Ui, rect: Rect, title: &str, note: &str, is_open: bool) -> bool {
    ui.painter().rect_filled(rect, 0.0, theme::HEADER);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::BORDER));
    icons::paint(ui, if is_open { icon!("chevron-down") } else { icon!("chevron-right") }, pos2(rect.left() + 12.0, rect.center().y), 10.0, theme::WEAK);
    fit_text(ui, pos2(rect.left() + 22.0, rect.center().y), title, theme::semibold(12.0), theme::TEXT, rect.width() - 80.0);
    ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, note, FontId::proportional(12.0), theme::WEAK);
    true
}

impl App {
    /// Where editors find the presets; None while the server is stopped.
    fn presets_address(&self) -> Option<String> {
        self.server_address().map(|address| format!("{address}/presets.xml"))
    }

    /// Of the style on screen, at a zoom where most things show.
    fn look_of_selected(&mut self, ctx: &Context) -> Option<Look> {
        const ZOOM: u8 = 16;
        let state = &self.tools.dictionary;
        let tag = state.selected.as_ref()?;
        let entry = state.entry(tag).cloned().unwrap_or_else(|| usual_entry(tag));
        let model = models(&entry, &state.entries).last().map(|model| (tag.0.clone(), model.0.clone()));
        let shape = Shape { kind: Kind::Way, id: 0, geometry: entry.geometry, tags: vec![entry.tag.clone()], models: model.into_iter().collect(), parts: Vec::new() };
        let style = self.style()?;
        let rule = style.rules_for(&shape, ZOOM).first().map(|rule| rule.id.clone()).filter(|id| style.rules().iter().any(|rule| rule.id == *id))?;
        Some(Look { picture: self.sample(ctx, &rule, ZOOM, LOOK_SIZE), rule })
    }

    pub(super) fn dictionary_window(&mut self, ctx: &Context) {
        if !self.tools.dictionary.is_open {
            return;
        }
        let address = self.presets_address();
        let Some(world) = &self.world else { return };
        let title = tr!("Tag Dictionary — {world}", world = world.name);
        let refusal = |right| world.session.check(right).err().map(|refusal| refusal.to_string());
        // what would be typed in a document that cannot be opened is lost
        let is_closed = || self.live.failure(&DocumentKey::Dictionary).map(|refusal| refusal.to_string());
        let refusals = Refusals { writing: refusal(Right::Styles).or_else(is_closed), correcting: refusal(Right::Map) };
        let key = Some(&DocumentKey::Dictionary);
        let steps = (self.live.undo_steps(key), self.live.redo_steps(key));
        let look = self.look_of_selected(ctx);
        let work_to_cancel = self.work_to_cancel();
        let state = &mut self.tools.dictionary;
        let has_dialog = state.new_tag.is_some() || state.mistake.is_some();
        let screen = ctx.content_rect().size();
        let (width, height) = (SIZE[0].min(screen.x - 24.0), SIZE[1].min(screen.y - 32.0 - 24.0) - 40.0);
        let mut rule_to_open = None;
        let (clicked, x_clicked) = dialog::modal(ctx, "tag_dictionary", width, DialogHeader::new(&title).icon(icon!("tag-table"), dialog::ICON_BLUE), |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let line = Stroke::new(1.0_f32, theme::BORDER);
            let part = |ui: &mut Ui, name: &str, rect: Rect, layout: Layout| {
                let mut part = ui.new_child(UiBuilder::new().id_salt(name).max_rect(rect).layout(layout));
                part.set_clip_rect(rect.intersect(ui.clip_rect()));
                part
            };
            let (top, rest) = rect.split_top_bottom_at_y(rect.top() + TOP_HEIGHT);
            ui.painter().hline(rect.x_range(), top.bottom() - 0.5, line);
            let mut bar = part(ui, "top", top.shrink2(vec2(10.0, 0.0)), Layout::left_to_right(Align::Center));
            bar.spacing_mut().item_spacing.x = 8.0;
            state.top(&mut bar, steps, &refusals);

            let (left, right) = rest.split_left_right_at_x(rest.right() - ENTRY_WIDTH);
            let unknown_height = if state.unknown.is_empty() { 0.0 } else { (ROW + 30.0 * state.unknown.len() as f32).min(UNKNOWN_HEIGHT) };
            let (table, unknown) = left.split_top_bottom_at_y(left.bottom() - unknown_height);
            let mut column = part(ui, "table", table, Layout::top_down(Align::Min));
            column.spacing_mut().item_spacing.y = 0.0;
            state.table(&mut column);
            if unknown_height > 0.0 {
                let mut column = part(ui, "unknown", unknown, Layout::top_down(Align::Min));
                column.spacing_mut().item_spacing.y = 0.0;
                state.unknown_list(&mut column, &refusals);
            }
            ui.painter().vline(right.left(), right.y_range(), line);
            let mut column = part(ui, "entry", right.with_min_x(right.left() + 1.0), Layout::top_down(Align::Min));
            rule_to_open = state.entry_form(&mut column, look, refusals.writing.as_deref());

            dialog::footer(ui, |ui| state.footer(ui, address.as_deref(), &refusals, work_to_cancel.is_some()))
        });
        // while a field is being typed in, it has its own undo
        if !has_dialog && !ctx.egui_wants_keyboard_input() {
            let (undo, redo) = ctx.input(|input| {
                let is_command = input.modifiers.command && input.key_pressed(Key::Z);
                (is_command && !input.modifiers.shift, is_command && input.modifiers.shift || input.modifiers.command && input.key_pressed(Key::Y))
            });
            if undo || redo {
                state.step = Some(redo);
            }
        }
        let is_typing = ctx.egui_wants_keyboard_input();
        state.new_tag_dialog(ctx);
        let correction = state.mistake_dialog(ctx);
        state.is_open = !(clicked.closes || x_clicked || !has_dialog && !is_typing && ctx.input(|input| input.key_pressed(Key::Escape))) && rule_to_open.is_none();
        let is_left_to_apply = !state.is_open && refusals.writing.is_none() && !clicked.applies && !state.is_working() && state.is_to_apply();
        if let Some(world) = &self.world {
            if let Some(correction) = correction {
                state.correcting = world.session.change(correction);
            }
            if clicked.applies {
                (state.sent, state.reading, state.error) = (state.entries.clone(), Default::default(), None);
                state.applying = world.session.change(ApplyDictionary { entries: state.entries.clone() });
            }
        }
        if clicked.discards {
            let applied = state.report.as_ref().map(|report| report.applied.clone()).unwrap_or_default();
            state.change(|entries| *entries = applied);
            state.is_apart = true;
        }
        if is_left_to_apply {
            self.status = Some((tr!("The dictionary has changes that are not applied yet: they are kept").into(), false));
        }
        if let Some(work) = work_to_cancel.filter(|_| clicked.cancels) {
            self.cancel_work(work);
        }
        self.say_dictionary();
        if let Some(rule) = rule_to_open {
            self.select_rule(&rule);
        }
    }
}
