//! Words that are not in the world file: a world is not left with them without a question, and those that were not taken are given back.

use crate::app::App;
use crate::lore::{property_name, property_text};
use crate::reading::Reading;
use crate::serving::Leaving;
use crate::timeline::time_text;
use crate::tool::Tool;
use crate::world_styles::style_label;
use egui::{pos2, vec2, Align2, Context, ImageSource, Key, Margin, Rect, Sense, Stroke, Ui, Vec2};
use i18n::tr;
use session::{read_entry, DocumentKey, Documents, LiveEntry, LoreValue, Unsent};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use store::lore_kind;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text};
use ui::theme;

/// For a writing that was asked for, before the dialog opens: it usually takes a few milliseconds.
const PATIENCE: Duration = Duration::from_millis(1500);
/// Characters shown of some words. What is copied or saved is whole.
const SHOWN: usize = 600;

pub const TOOL: Tool = Tool { frame: |app, ctx| app.unsent_frame(ctx), on_world: |app, _| app.tools.unsent = State::default(), ..Tool::NONE };

#[derive(Default)]
pub struct State {
    /// To be done once every word is written, and when the last try began.
    leaving: Option<(Leaving, Instant)>,
    /// The host is to be told to write, after the last changes.
    pub must_hurry: bool,
    is_asking: bool,
    /// Changes the host has not answered for, and that the user no longer waits for.
    given_up: usize,
    /// Why the last writing failed, and when.
    failure: Option<(String, Instant)>,
    /// Why the host did not take the last changes.
    pub refusal: Option<String>,
    /// Words that have no other place any more.
    lost: Vec<Unsent>,
    /// A sentence: what happened to them.
    why: String,
    /// Among `lost`: copied, or saved.
    kept: BTreeSet<usize>,
    saving: Reading<Result<PathBuf, String>>,
}

impl State {
    /// Its dialogs are, or will be, over the window.
    pub fn is_leaving(&self) -> bool {
        self.leaving.is_some() || !self.lost.is_empty()
    }
}

enum Choice {
    TryAgain,
    CopyAll,
    Copy(usize),
    Save,
    /// The words are given up.
    Leave,
}

/// What is said of some words. Those of a style are its whole text file: copied or saved, but not shown.
struct Told {
    icon: ImageSource<'static>,
    label: String,
    time: String,
    words: String,
}

/// What a value of the dictionary is about, and what it says; its name is the tag, a line break, then one of those of `session::dictionary`.
fn told_of_tag(name: &str, value: &str) -> (String, String) {
    let (tag, part) = name.split_once('\n').unwrap_or((name, ""));
    let (part, words) = match part {
        "geometry" => (tr!("Drawn on"), match value {
            "point" => tr!("Point").to_string(),
            "line" => tr!("Line").to_string(),
            _ => tr!("Area").to_string(),
        }),
        "similar_to" => (tr!("Similar to"), value.to_string()),
        "first_zoom" => (tr!("First zoom"), value.to_string()),
        "description" => (tr!("Description"), value.to_string()),
        "hidden" => return (tag.into(), tr!("Hide it from editors").into()),
        // the key of each, then its kind
        "fields" => (tr!("Fields to fill in"), value.split('\n').step_by(2).collect::<Vec<_>>().join(", ")),
        _ => match part.strip_prefix("name/") {
            Some(language) => return (format!("{tag} {} ({language})", tr!("Name")), value.into()),
            // of a later version of this program
            None => return (tag.into(), value.into()),
        },
    };
    (format!("{tag} {part}"), words)
}

fn told(unsent: &Unsent) -> Told {
    if let DocumentKey::Draft(_) = unsent.document {
        let label = tr!("Changes to the style {name}", name = style_label(&unsent.title));
        return Told { icon: icon!("list"), label, time: time_text(unsent.at), words: unsent.words.clone() };
    }
    let title = match &unsent.document {
        DocumentKey::Dictionary => tr!("Dictionary"),
        _ if unsent.title.trim().is_empty() => tr!("Untitled"),
        _ => unsent.title.trim(),
    };
    let (part, words) = match unsent.entry.as_ref().map(|name| read_entry(name, &unsent.words)) {
        None => (None, unsent.words.clone()),
        Some(LiveEntry::Other) if unsent.document == DocumentKey::Dictionary => {
            let (part, words) = told_of_tag(unsent.entry.as_deref().unwrap_or_default(), &unsent.words);
            (Some(part), words)
        }
        Some(LiveEntry::Name(name)) => (Some(tr!("Name").to_string()), name),
        Some(LiveEntry::Kind(kind)) => (Some(tr!("Type").into()), i18n::translate(lore_kind(&kind).name).into()),
        Some(LiveEntry::Spot(lat, lon)) => (Some(tr!("Position").into()), {
            let [lat, lon] = [lat, lon].map(|axis| axis as f64 / store::DEGREE);
            format!("{lat:.6}, {lon:.6}")
        }),
        Some(LiveEntry::Property(name, LoreValue::Text(text))) => (Some(property_name(&name).into()), property_text(&name, &text)),
        Some(LiveEntry::Property(name, LoreValue::Link(note))) => (Some(property_name(&name).into()), format!("{} {note}", tr!("Note"))),
        Some(LiveEntry::Title(title)) => (Some(tr!("Title").into()), title),
        Some(LiveEntry::Date(date)) => (Some(tr!("Date").into()), date),
        Some(LiveEntry::Other) => (None, unsent.words.clone()),
    };
    let label = part.map_or_else(|| title.to_string(), |part| tr!("{title}: {part}", title = title, part = part.to_lowercase()));
    let icon = if let DocumentKey::Note(_) = unsent.document { icon!("pin") } else { icon!("list") };
    Told { icon, label, time: time_text(unsent.at), words }
}

/// For a file: the whole of a text, since its words alone may mean nothing.
fn as_file(unsent: &[Unsent]) -> String {
    let part = |unsent: &Unsent| {
        let Told { label, words, .. } = told(unsent);
        format!("# {label}\n\n{}\n", if unsent.whole.is_empty() { &words } else { &unsent.whole })
    };
    unsent.iter().map(part).collect::<Vec<_>>().join("\n")
}

fn as_text(unsent: &[Unsent]) -> String {
    unsent.iter().map(told).map(|told| format!("{}\n{}\n", told.label, told.words)).collect::<Vec<_>>().join("\n")
}

impl App {
    /// `failure`: why the world file could not be written; None once it can be again.
    pub fn follow_saving(&mut self, failure: Option<String>) {
        let line = |failure: &str| tr!("What was written could not be saved, landleft tries again: {error}", error = failure);
        let before = self.tools.unsent.failure.take();
        if let Some(failure) = failure {
            self.status = Some((line(&failure), true));
            self.tools.unsent.failure = Some((failure, Instant::now()));
        } else if let Some((failure, _)) = before
            && self.status.as_ref().is_some_and(|status| status.0 == line(&failure))
        {
            self.status = None;
        }
    }

    /// Of a guest: the host may have made them or not. Those of the host itself are waited for when the world closes.
    pub fn unanswered_changes(&self) -> usize {
        self.world.as_ref().filter(|_| self.is_guest()).map_or(0, |world| world.session.unanswered_changes())
    }

    fn is_all_kept(&self) -> bool {
        self.live.unsafe_changes() == 0 && self.unanswered_changes() <= self.tools.unsent.given_up
    }

    /// Ok: every word of this window is in the world file, nothing it asked for is without an answer, and nothing has to be copied. Otherwise
    /// the words are written at once, and `leaving` is done afterwards, unless the user stays.
    pub fn wait_for_words(&mut self, leaving: Leaving) -> Result<(), ()> {
        if self.is_all_kept() && self.tools.unsent.lost.is_empty() {
            return Ok(());
        }
        let state = &mut self.tools.unsent;
        state.leaving = Some((leaving, Instant::now()));
        state.must_hurry = true;
        Err(())
    }

    /// Shows words that nobody took, until they were copied, saved or given up. `why`: a sentence that says what happened to them.
    pub fn show_unsent(&mut self, why: String, unsent: Vec<Unsent>) {
        let state = &mut self.tools.unsent;
        state.lost.extend(unsent.into_iter().filter(|unsent| !unsent.words.trim().is_empty()));
        state.why = why;
    }

    fn unsent_frame(&mut self, ctx: &Context) {
        if self.live.is_reading() {
            // it is there a few milliseconds later, and nothing else says so
            ctx.request_repaint();
        }
        match self.tools.unsent.saving.finished() {
            Some(Ok(path)) => {
                let state = &mut self.tools.unsent;
                state.kept = (0..state.lost.len()).collect();
                self.status = Some((tr!("Saved as {path}", path = path.display()), false));
            }
            Some(Err(e)) => self.status = Some((e, true)),
            None => {}
        }
        let came = self.live.take_unsent();
        if !came.is_empty() {
            let why = match self.tools.unsent.refusal.take() {
                Some(reason) => tr!("Your last changes were not taken: {reason}. Copy or save what you want to keep.", reason = reason),
                None if self.is_guest() => tr!("{host} has started this world again, and these words had not arrived. Copy or save what you want to keep.", host = self.host()),
                None => tr!("landleft read the world file again before your last words arrived. Copy or save what you want to keep.").into(),
            };
            self.show_unsent(why, came);
        }
        if !self.tools.unsent.lost.is_empty() {
            return self.lost_dialog(ctx);
        }
        // answers that came since
        self.tools.unsent.given_up = self.tools.unsent.given_up.min(self.unanswered_changes());
        let (is_written, is_cut) = (self.is_all_kept(), self.line_refusal().is_some());
        let state = &mut self.tools.unsent;
        if is_written {
            state.is_asking = false;
            if let Some((leaving, _)) = state.leaving.take() {
                self.leave(ctx, leaving);
            }
            return;
        }
        let Some(since) = state.leaving.as_ref().map(|leaving| leaving.1) else { return };
        let has_failed = state.failure.as_ref().is_some_and(|failure| failure.1 > since);
        state.is_asking |= has_failed || is_cut || since.elapsed() >= PATIENCE;
        if state.is_asking {
            self.unwritten_dialog(ctx, has_failed);
        } else {
            ctx.request_repaint_after(PATIENCE.saturating_sub(since.elapsed()));
        }
    }

    /// `has_failed`: the last try did.
    fn unwritten_dialog(&mut self, ctx: &Context, has_failed: bool) {
        let unsent = self.live.unsafe_words();
        let why = match &self.tools.unsent.failure {
            _ if self.line_refusal().is_some() => tr!("These words have not reached {host}: the connection is lost. Copy or save what you want to keep.", host = self.host()),
            Some((error, _)) => tr!("The world file cannot be written: {error}. Copy or save what you want to keep, or try again.", error = error),
            None => tr!("The world file is busy, after a large upload for instance. landleft goes on as soon as your words are in it.").into(),
        };
        let why = match self.unanswered_changes() {
            0 => why,
            _ => {
                let unknown = if self.line_refusal().is_some() {
                    tr!("The connection was lost before {host} answered: your last change may have been made or not. Look once you are back.", host = self.host())
                } else {
                    tr!("{host} has not answered yet: your last change may have been made or not. landleft goes on as soon as the answer comes.", host = self.host())
                };
                if unsent.is_empty() { unknown } else { format!("{why}\n{unknown}") }
            }
        };
        let header = DialogHeader::new(tr!("What you wrote is not saved yet")).icon(icon!("warning"), theme::WARN);
        let (choice, x_clicked) = dialog::modal(ctx, "unwritten", 460.0, header, |ui| {
            let copied = words(ui, &why, &unsent);
            dialog::footer(ui, |ui| {
                let again = dialog::button(ui, tr!("Try Again"), ButtonKind::Primary, has_failed).clicked().then_some(Choice::TryAgain);
                let left = dialog::button(ui, tr!("Close Anyway"), ButtonKind::Danger, true).clicked().then_some(Choice::Leave);
                copied.or(again).or(left).or(keep_buttons(ui, !unsent.is_empty()))
            })
        });
        if x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            (self.tools.unsent.leaving, self.tools.unsent.is_asking) = (None, false);
            self.tools.serving.closing.is_exit = false;
            return;
        }
        match choice {
            Some(Choice::TryAgain) => {
                let state = &mut self.tools.unsent;
                state.must_hurry = true;
                state.leaving.iter_mut().for_each(|leaving| leaving.1 = Instant::now());
            }
            Some(Choice::Leave) => {
                self.live = Documents::default();
                self.tools.unsent.given_up = self.unanswered_changes();
                ctx.request_repaint();
            }
            Some(choice) => self.keep(ctx, &unsent, &choice),
            None => {}
        }
    }

    fn lost_dialog(&mut self, ctx: &Context) {
        let state = &self.tools.unsent;
        let (count, is_kept) = (state.lost.len(), state.kept.len() == state.lost.len());
        let title = if count > 1 { tr!("{count} changes could not be kept", count = count) } else { tr!("1 change could not be kept").into() };
        let header = DialogHeader::new(&title).icon(icon!("conflict"), dialog::ICON_BLUE).no_close();
        let (choice, _) = dialog::modal(ctx, "unsent", 460.0, header, |ui| {
            let copied = words(ui, &state.why, &state.lost);
            dialog::footer(ui, |ui| {
                let (label, kind) = if is_kept { (tr!("Close"), ButtonKind::Primary) } else { (tr!("Discard"), ButtonKind::Danger) };
                let left = dialog::button(ui, label, kind, true).clicked().then_some(Choice::Leave);
                copied.or(left).or(keep_buttons(ui, true))
            })
        });
        match choice {
            Some(Choice::Leave) => {
                let state = &mut self.tools.unsent;
                state.lost.clear();
                state.kept.clear();
                ctx.request_repaint();
            }
            Some(choice) => {
                let lost = self.tools.unsent.lost.clone();
                self.keep(ctx, &lost, &choice);
                match choice {
                    Choice::Copy(at) => drop(self.tools.unsent.kept.insert(at)),
                    Choice::CopyAll => self.tools.unsent.kept = (0..lost.len()).collect(),
                    _ => {}
                }
            }
            None => {}
        }
    }

    fn keep(&mut self, ctx: &Context, unsent: &[Unsent], choice: &Choice) {
        match choice {
            Choice::CopyAll => ctx.copy_text(as_text(unsent)),
            Choice::Copy(at) => ctx.copy_text(unsent.get(*at).map(|unsent| told(unsent).words).unwrap_or_default()),
            Choice::Save => {
                let name = format!("{}.md", tr!("Not saved"));
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Markdown documents"), &["md"]).set_file_name(name).save_file() {
                    let text = as_file(unsent);
                    let save = move || std::fs::write(&path, text).map(|()| path.clone()).map_err(|e| format!("{}: {e}", path.display()));
                    self.tools.unsent.saving = Reading::start(ctx, save).left_alone();
                }
            }
            Choice::TryAgain | Choice::Leave => {}
        }
    }
}

/// At the left of the footer.
fn keep_buttons(ui: &mut Ui, has_words: bool) -> Option<Choice> {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let saved = dialog::button(ui, tr!("Save as a File…"), ButtonKind::Plain, has_words).clicked().then_some(Choice::Save);
        saved.or(dialog::button(ui, tr!("Copy All"), ButtonKind::Plain, has_words).clicked().then_some(Choice::CopyAll))
    })
    .inner
}

/// What happened to them, then each with its button to copy it.
fn words(ui: &mut Ui, why: &str, unsent: &[Unsent]) -> Option<Choice> {
    let mut copied = None;
    dialog::body(ui, |ui| {
        ui.add(egui::Label::new(why).wrap());
        if unsent.is_empty() {
            return;
        }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            dialog::list_box(ui, |ui| {
                for (i, unsent) in unsent.iter().enumerate() {
                    let told = told(unsent);
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                    if i > 0 {
                        ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
                    }
                    let middle = rect.center().y;
                    let button = Rect::from_center_size(pos2(rect.right() - 18.0, middle), Vec2::splat(24.0));
                    if icons::button_at(ui, button, ui.id().with(("copy_words", i)), icon!("copy"), tr!("Copy"), true, false).clicked() {
                        copied = Some(Choice::Copy(i));
                    }
                    icons::paint(ui, told.icon, pos2(rect.left() + 15.0, middle), 14.0, dialog::ICON_BLUE);
                    let time = ui.painter().text(pos2(button.left() - 6.0, middle), Align2::RIGHT_CENTER, &told.time, body_font(), theme::WEAK);
                    fit_text(ui, pos2(rect.left() + 30.0, middle), &told.label, body_font(), theme::TEXT, time.left() - rect.left() - 38.0);
                    if let DocumentKey::Draft(_) = unsent.document {
                        continue;
                    }
                    egui::Frame::NONE.inner_margin(Margin { left: 30, right: 34, top: 0, bottom: 8 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut shown: String = told.words.trim().chars().take(SHOWN).collect();
                        if shown.len() < told.words.trim().len() {
                            shown.push('…');
                        }
                        ui.add(egui::Label::new(shown).wrap());
                    });
                }
            });
        });
    });
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unsent(document: DocumentKey, title: &str, entry: Option<&str>, words: &str, whole: &str) -> Unsent {
        Unsent { document, title: title.into(), at: 0, entry: entry.map(str::to_string), words: words.into(), whole: whole.into() }
    }

    #[test]
    fn words_are_told_with_what_they_are_about() {
        let all = [
            unsent(DocumentKey::Text(1), "History", None, "in 1904", "The ferry left in 1904."),
            unsent(DocumentKey::Note(2), "Old Bridge", Some("property/architect"), "text Josse Aubrac", ""),
            unsent(DocumentKey::Note(2), "Old Bridge", Some("spot"), "434100000 37000000", ""),
            unsent(DocumentKey::Note(3), " ", Some("later"), "?", ""),
            unsent(DocumentKey::Dictionary, "", Some("place=quay\ndescription"), "Stone", ""),
            unsent(DocumentKey::Dictionary, "", Some("place=quay\ngeometry"), "line", ""),
            unsent(DocumentKey::Dictionary, "", Some("place=quay\nname/fr"), "Quai", ""),
            unsent(DocumentKey::Dictionary, "", Some("place=quay\nfields"), "depth\nnumber\nowner\ntext", ""),
            unsent(DocumentKey::Draft("night-2".into()), "Night 2", None, "style Night 2\n", ""),
        ];
        let labels: Vec<(String, String)> = all.iter().map(told).map(|told| (told.label, told.words)).collect();
        let expected = [("History", "in 1904"), ("Old Bridge: architect", "Josse Aubrac"), ("Old Bridge: position", "43.410000, 3.700000"), ("Untitled", "?"), ("Dictionary: place=quay description", "Stone"),
            ("Dictionary: place=quay drawn on", "Line"), ("Dictionary: place=quay name (fr)", "Quai"), ("Dictionary: place=quay fields to fill in", "depth, owner"), ("Changes to the style Night 2", "style Night 2\n")];
        assert_eq!(labels, expected.map(|(label, words)| (label.to_string(), words.to_string())));
        assert_eq!(as_file(&all[..2]), "# History\n\nThe ferry left in 1904.\n\n# Old Bridge: architect\n\nJosse Aubrac\n");
    }
}
