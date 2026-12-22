//! The Tag Dictionary: the world's own tags and OpenStreetMap's, in a wide window. What changes there is written in the world a
//! moment later, by a thread: some objects may have to be prepared again for the map.

mod entry;
mod window;

use crate::action::Action;
use crate::app::App;
use crate::open_world::in_words;
use crate::tool::Tool;
use egui::Context;
use i18n::tr;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{DictionaryEntry, Refusal, Tag, World, KNOWN_TAGS};

pub const TOOL: Tool = Tool {
    actions: &[Action::TagDictionary],
    run: |app, ctx, _| {
        app.tools.dictionary.is_open = true;
        app.start_dictionary_work(ctx, Order::Load);
    },
    frame: |app, ctx| {
        app.follow_dictionary_work(ctx);
        app.dictionary_window(ctx);
    },
    on_world: |app, _| app.tools.dictionary = State::default(),
    is_busy: |app| {
        let state = &app.tools.dictionary;
        state.work.is_some() || state.unsaved_since.is_some()
    },
    ..Tool::NONE
};

/// Between the last change and its writing: a word is typed in several.
const PAUSE: Duration = Duration::from_millis(800);
const MOST_STEPS: usize = 200;

#[derive(Default)]
pub struct State {
    is_open: bool,
    entries: Vec<DictionaryEntry>,
    uses: HashMap<Tag, u64>,
    unknown: Vec<(Tag, u64)>,
    /// None until the world was read.
    selected: Option<Tag>,
    unsaved_since: Option<Instant>,
    work: Option<Work>,
    /// What went wrong, until the next change.
    error: Option<String>,
    undo: Vec<Vec<DictionaryEntry>>,
    redo: Vec<Vec<DictionaryEntry>>,
    /// What the last change was about: changing it again is the same step.
    last_step: Option<(Tag, &'static str)>,
    filter: String,
    /// One of `window::FILTERS`.
    shown: usize,
    folded: HashSet<&'static str>,
    new_tag: Option<NewTag>,
    /// A tag of `unknown`, and what is typed as the right one.
    mistake: Option<(Tag, String)>,
}

#[derive(Default)]
struct NewTag {
    tag: String,
    name: String,
    similar_to: String,
}

enum Order {
    Load,
    Save(Vec<DictionaryEntry>),
    Replace(Tag, Tag),
}

struct Loaded {
    entries: Vec<DictionaryEntry>,
    uses: HashMap<Tag, u64>,
    unknown: Vec<(Tag, u64)>,
    message: Option<String>,
}

struct Work {
    thread: Option<JoinHandle<Result<Loaded, String>>>,
    /// Percent of the objects to prepare again.
    progress: Arc<AtomicU8>,
}

/// What was typed is written before the program ends.
impl Drop for Work {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn load(world: &World, message: Option<String>) -> store::Result<Loaded> {
    let snapshot = world.read()?;
    let entries = snapshot.dictionary()?;
    let known = KNOWN_TAGS.iter().flat_map(|group| group.1).map(|known| (known.key.to_string(), known.value.to_string()));
    let uses = known.chain(entries.iter().map(|entry| entry.tag.clone())).map(|tag| Ok((tag.clone(), snapshot.tag_uses(&tag.0, &tag.1)?))).collect::<store::Result<_>>()?;
    Ok(Loaded { uses, unknown: snapshot.unknown_tags()?, entries, message })
}

/// The one who made the world: the window speaks for them.
fn owner(world: &World) -> store::Result<i64> {
    Ok(world.read()?.users()?.first().map_or(1, |user| user.id))
}

fn run(world: &World, tiles: &map::Tiles, order: Order, progress: &AtomicU8) -> Result<Loaded, String> {
    let explain = |e: store::Error| in_words(e, world.path());
    let mut message = None;
    match order {
        Order::Load => {}
        Order::Save(entries) => {
            let save = || {
                let owner = owner(world)?;
                let mut edit = world.write()?;
                edit.set_dictionary(owner, &entries, &mut |done| {
                    progress.store((done * 100.0) as u8, Ordering::Relaxed);
                    true
                })?;
                edit.commit()?;
                tiles.world_changed()
            };
            save().map_err(explain)?;
        }
        Order::Replace(from, to) => {
            let owner = owner(world).map_err(explain)?;
            let mut edit = world.write().map_err(explain)?;
            let count = edit.replace_tag(owner, &from, &to).map_err(|refusal| match refusal {
                Refusal::Store(e) => explain(e),
                Refusal::TooManyNodes { way, .. } => tr!("way {id} has too many nodes to be changed: nothing was", id = way),
                other => format!("{other:?}"),
            })?;
            edit.commit().and_then(|_| tiles.world_changed()).map_err(explain)?;
            message = Some(tr!("{count} objects changed", count = i18n::group_digits(count as i64)));
        }
    }
    load(world, message).map_err(explain)
}

/// "highway=canal_street"; None: not a tag.
fn read_tag(text: &str) -> Option<Tag> {
    let (key, value) = text.split_once('=')?;
    let (key, value) = (key.trim(), value.trim());
    let is_right = |part: &str| !part.is_empty() && part.chars().count() <= store::MAX_TEXT && !part.chars().any(char::is_control);
    (is_right(key) && is_right(value)).then(|| (key.into(), value.into()))
}

fn tag_text(tag: &Tag) -> String {
    format!("{}={}", tag.0, tag.1)
}

/// Letters to add, remove or change to go from a word to another.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, letter) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, other) in b.iter().enumerate() {
            let changed = corner + (letter != *other) as usize;
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

impl State {
    /// The tag an unknown one was probably meant to be: with the same key, almost the same value.
    fn meant(&self, tag: &Tag) -> Option<Tag> {
        let known = KNOWN_TAGS.iter().flat_map(|group| group.1).map(|known| (known.key, known.value));
        let all = self.entries.iter().map(|entry| (entry.tag.0.as_str(), entry.tag.1.as_str())).chain(known);
        let near = all.filter(|(key, _)| *key == tag.0).map(|(key, value)| (distance(value, &tag.1), key, value)).min()?;
        (near.0 <= 2 && near.0 * 3 <= tag.1.chars().count()).then(|| (near.1.into(), near.2.into()))
    }

    fn entry(&self, tag: &Tag) -> Option<&DictionaryEntry> {
        self.entries.iter().find(|entry| entry.tag == *tag)
    }

    /// Changes the entries as one step of undo, or as part of the last one if it was about the same thing.
    fn change(&mut self, step: Option<(Tag, &'static str)>, change: impl FnOnce(&mut Vec<DictionaryEntry>)) {
        if step.is_none() || step != self.last_step {
            self.undo.push(self.entries.clone());
            if self.undo.len() > MOST_STEPS {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_step = step;
        change(&mut self.entries);
        self.entries.sort_by(|a, b| a.tag.cmp(&b.tag));
        self.has_changed();
    }

    fn has_changed(&mut self) {
        self.unsaved_since = Some(Instant::now());
        self.error = None;
    }

    fn step_back(&mut self, is_redo: bool) {
        let (from, to) = if is_redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        if let Some(entries) = from.pop() {
            to.push(std::mem::replace(&mut self.entries, entries));
            self.last_step = None;
            self.has_changed();
        }
    }
}

impl App {
    fn start_dictionary_work(&mut self, ctx: &Context, order: Order) {
        let (Some(world), state) = (&self.world, &mut self.tools.dictionary) else { return };
        if state.work.is_some() {
            return;
        }
        let (world, tiles, ctx, progress) = (world.world.clone(), world.tiles.clone(), ctx.clone(), Arc::new(AtomicU8::new(0)));
        let thread = std::thread::spawn({
            let progress = progress.clone();
            move || {
                let done = run(&world, &tiles, order, &progress);
                ctx.request_repaint();
                done
            }
        });
        state.work = Some(Work { thread: Some(thread), progress });
    }

    fn follow_dictionary_work(&mut self, ctx: &Context) {
        let state = &mut self.tools.dictionary;
        if state.work.as_ref().and_then(|work| work.thread.as_ref()).is_some_and(|thread| !thread.is_finished()) {
            // for the percentage, and in case it ends just after its call
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        if let Some(thread) = state.work.take().and_then(|mut work| work.thread.take()) {
            match thread.join().unwrap_or_else(|_| Err(tr!("an unexpected error").into())) {
                Ok(Loaded { entries, uses, unknown, message }) => {
                    (state.uses, state.unknown) = (uses, unknown);
                    if state.unsaved_since.is_none() && state.entries != entries {
                        // another program wrote them
                        state.entries = entries;
                        (state.undo, state.redo, state.last_step) = Default::default();
                    }
                    self.check_tags_again();
                    if let Some(message) = message {
                        self.status = Some((message, false));
                    }
                }
                Err(e) => {
                    self.status = Some((e.clone(), true));
                    state.error = Some(e);
                }
            }
        }
        let state = &mut self.tools.dictionary;
        if let Some(since) = state.unsaved_since {
            if since.elapsed() >= PAUSE || !state.is_open {
                state.unsaved_since = None;
                let entries = state.entries.clone();
                self.start_dictionary_work(ctx, Order::Save(entries));
            } else {
                ctx.request_repaint_after(PAUSE - since.elapsed());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Geometry;

    #[test]
    fn reads_tags_and_finds_what_was_meant() {
        assert_eq!(read_tag(" highway = canal_street ").map(|tag| tag_text(&tag)).as_deref(), Some("highway=canal_street"));
        assert!(["", "highway", "=x", "highway=", "a\nb=c"].iter().all(|text| read_tag(text).is_none()));
        assert_eq!([distance("steet", "street"), distance("", "abc"), distance("abc", "abc"), distance("abcd", "xbcd")], [1, 3, 0, 1]);
        let state = State { entries: vec![DictionaryEntry::new(read_tag("highway=canal_street").unwrap(), Geometry::Line)], ..Default::default() };
        let meant = |text: &str| state.meant(&read_tag(text).unwrap()).map(|tag| tag_text(&tag));
        assert_eq!([meant("highway=canal_steet"), meant("highway=residental"), meant("amenity=bathhouse"), meant("highway=pa")], [Some("highway=canal_street".into()), Some("highway=residential".into()), None, None]);
    }

    #[test]
    fn usual_tags_have_a_french_name() {
        let french: HashSet<&str> = crate::french::CATALOGS.iter().flat_map(|entries| entries.iter()).map(|entry| entry.0).collect();
        for (group, tags) in KNOWN_TAGS {
            assert!(french.contains(group) && tags.iter().all(|known| french.contains(known.name)), "{group}");
        }
    }

    #[test]
    fn typing_a_name_is_one_step() {
        let tag = read_tag("a=b").unwrap();
        let mut state = State::default();
        state.change(None, |entries| entries.push(DictionaryEntry::new(read_tag("a=b").unwrap(), Geometry::Line)));
        for text in ["N", "Na", "Nam"] {
            state.change(Some((tag.clone(), "description")), |entries| entries[0].description = text.into());
        }
        state.change(Some((tag.clone(), "hidden")), |entries| entries[0].is_hidden = true);
        state.step_back(false);
        assert_eq!((state.entries[0].description.as_str(), state.entries[0].is_hidden), ("Nam", false));
        state.step_back(false);
        assert_eq!(state.entries[0].description, "");
        state.step_back(true);
        assert_eq!((state.entries[0].description.as_str(), state.undo.len(), state.redo.len()), ("Nam", 2, 1));
    }
}
