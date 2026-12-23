//! The Tag Dictionary: the world's own tags and OpenStreetMap's, in a wide window. What is typed is a live document, that others see and
//! that the world keeps; **Apply** makes it the dictionary that the map and the editors follow.

mod entry;
mod window;

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use egui::Context;
use i18n::tr;
use session::{read_tag, tag_text, Applying, Asked, DictionaryReport, DocumentKey, LiveCopy, LongWork, News, ReadDictionary, Refusal, Say, Shared};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};
use store::{DictionaryEntry, Tag, KNOWN_TAGS};

pub const TOOL: Tool = Tool {
    actions: &[Action::TagDictionary],
    run: |app, _, _| {
        let state = &mut app.tools.dictionary;
        // uploads may have changed what is used
        (state.is_open, state.is_old) = (true, true);
    },
    frame: |app, ctx| {
        app.follow_dictionary();
        app.follow_cancelling(ctx);
        app.say_long_work(ctx);
        app.dictionary_window(ctx);
    },
    // the session gives up a change that has begun, and what was typed is in the world
    on_world: |app, ctx| {
        app.tools.dictionary.applied_by = None;
        app.say_long_work(ctx);
        app.tools.dictionary = State::default();
    },
    on_news: |app, news| {
        let state = &mut app.tools.dictionary;
        match news {
            News::Applying(applying) => {
                state.applied_since = applying.as_ref().map(|_| state.applied_since.unwrap_or_else(Instant::now));
                state.applied_by.clone_from(applying);
            }
            News::ReadAgain(Shared::Dictionary) => state.is_old = true,
            News::StartAgain => (state.is_old, state.applied_by, state.applied_since) = (true, None, None),
            _ => {}
        }
    },
    is_busy: |app| {
        let state = &app.tools.dictionary;
        let is_coming = state.is_old || state.reading.is_running() || !state.has_document && state.error.is_none();
        state.is_open && is_coming || state.applying.is_running() || state.correcting.is_running()
    },
    ..Tool::NONE
};

/// What takes less is not told in the status bar: nobody could read it.
const LONG: Duration = Duration::from_secs(1);

/// Something that takes long: the window of whoever does it, None for this one, and what it is, both as in `Applying`.
pub type Work = (Option<u64>, LongWork);

#[derive(Default)]
pub struct State {
    is_open: bool,
    /// The live document is there. It is only open while the window is, but what it said stays shown until it is there again.
    has_document: bool,
    /// What it held when `entries` was read.
    seen: BTreeMap<String, String>,
    /// By tag.
    entries: Vec<DictionaryEntry>,
    /// The window changed `entries`, and the document does not know yet.
    is_changed: bool,
    /// This change is a step of undo by itself.
    is_apart: bool,
    /// Asked for by the window: to undo, or to redo.
    step: Option<bool>,

    reading: Asked<DictionaryReport>,
    /// What the world has is to be read again.
    is_old: bool,
    /// The tags of `entries` when it was asked for.
    asked_tags: Vec<Tag>,
    /// What the world has; None: never read. See `unknown`.
    report: Option<DictionaryReport>,
    uses: HashMap<Tag, u64>,
    /// The first tags that nobody knows, not even `entries`, and how many there are.
    unknown: Vec<(Tag, u64)>,
    unknown_count: usize,

    applying: Asked<()>,
    /// What it makes the dictionary of the world.
    sent: Vec<DictionaryEntry>,
    /// Somebody applies it, in this window or in another, or changes much of the map at once.
    applied_by: Option<Applying>,
    applied_since: Option<Instant>,
    /// The sentence of the status bar about it: it goes away once it is no longer true.
    said: Option<String>,
    /// Asked to stop, but not over yet; and when it was last asked.
    cancelling: Vec<(Work, Instant)>,
    correcting: Asked<u64>,
    /// What went wrong, until the next change.
    error: Option<String>,

    /// None until one is chosen.
    selected: Option<Tag>,
    filter: String,
    /// One of `window::filters`.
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
        self.entries.binary_search_by(|entry| entry.tag.cmp(tag)).ok().map(|at| &self.entries[at])
    }

    /// Shown at once; the document takes it at the end of the frame.
    fn change(&mut self, change: impl FnOnce(&mut Vec<DictionaryEntry>)) {
        change(&mut self.entries);
        self.entries.sort_by(|a, b| a.tag.cmp(&b.tag));
        (self.is_changed, self.error) = (true, None);
    }

    pub fn is_cancelling(&self, (window, what): Work) -> bool {
        self.cancelling.iter().any(|(work, _)| work.0 == window && work.1.is_same_kind(what))
    }

    /// What the window and the status bar tell of.
    fn told_work(&self) -> Option<Work> {
        let own = self.applying.is_running().then_some((None, LongWork::Dictionary { percent: 0 }));
        self.applied_by.as_ref().map(|applying| (applying.window, applying.what)).or(own)
    }

    /// This window is changing something, or waits for its turn to do it.
    pub fn is_changing(&self) -> bool {
        self.applying.is_running() || self.correcting.is_running()
    }

    /// What is written is not what the map and the editors follow.
    fn is_to_apply(&self) -> bool {
        self.has_document && self.report.as_ref().is_some_and(|report| report.applied != self.entries)
    }

    fn is_working(&self) -> bool {
        self.is_changing() || self.applied_by.is_some()
    }

    /// What somebody is doing, for those who wait.
    fn told(&self, Applying { by, window, what }: &Applying) -> String {
        if self.is_cancelling((*window, *what)) {
            return tr!("Cancelling…").into();
        }
        match *what {
            LongWork::Dictionary { percent } if window.is_none() => tr!("Preparing the map again: {percent} %. Uploads wait until it is done.", percent = percent),
            LongWork::Dictionary { percent } => tr!("{name} is applying the dictionary: {percent} %. Uploads wait until it is done.", name = by, percent = percent),
            LongWork::Tag => tr!("{name} is correcting a tag everywhere. Uploads wait until it is done.", name = by),
            LongWork::Undo => tr!("{name} is undoing changes. Uploads wait until it is done.", name = by),
        }
    }

    /// Takes what the document holds now.
    fn follow(&mut self, document: &LiveCopy) {
        self.has_document = true;
        self.seen.clone_from(document.entries());
        self.entries = document.dictionary();
        self.sort_out();
        // nobody has counted a new one
        self.is_old |= !self.entries.iter().map(|entry| &entry.tag).eq(&self.asked_tags);
    }

    fn receive(&mut self, report: DictionaryReport) {
        self.uses = report.uses.iter().chain(&report.unknown).cloned().collect();
        self.report = Some(report);
        self.sort_out();
    }

    /// A tag that is being added is no longer unknown.
    fn sort_out(&mut self) {
        let Some(report) = &self.report else { return };
        let unknown: Vec<(Tag, u64)> = report.unknown.iter().filter(|unknown| self.entry(&unknown.0).is_none()).cloned().collect();
        self.unknown_count = (report.unknown_count as usize + unknown.len()).saturating_sub(report.unknown.len());
        self.unknown = unknown;
    }
}

impl App {
    /// Before the window is drawn: what others typed, and the answers of the host.
    fn follow_dictionary(&mut self) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.dictionary;
        match state.applying.finished() {
            Some(Ok(())) => {
                // until it is read again
                if let Some(report) = &mut state.report {
                    report.applied = std::mem::take(&mut state.sent);
                }
                self.status = Some((tr!("The dictionary is applied: the map and the editors follow it").into(), false));
            }
            // what is written is still to be applied
            Some(Err(e @ Refusal::Cancelled)) => self.status = Some((e.to_string(), false)),
            Some(Err(e)) => state.error = Some(e.to_string()),
            None => {}
        }
        match state.correcting.finished() {
            Some(Ok(count)) => self.status = Some((tr!("{count} objects changed", count = i18n::group_digits(count as i64)), false)),
            Some(Err(e @ Refusal::Cancelled)) => self.status = Some((e.to_string(), false)),
            Some(Err(e)) => state.error = Some(e.to_string()),
            None => {}
        }
        match state.reading.finished() {
            Some(Ok(report)) => state.receive(report),
            Some(Err(e)) => state.error = Some(e.to_string()),
            None => {}
        }
        if let Some(e) = &state.error
            && !state.is_open
        {
            self.status = Some((e.clone(), true));
            state.error = None;
        }
        if !state.is_open {
            state.has_document = false;
            return;
        }
        match self.live.open(&DocumentKey::Dictionary) {
            Some(document) if !state.has_document || *document.entries() != state.seen => {
                let has_entry = |state: &State| state.selected.as_ref().is_some_and(|tag| state.entry(tag).is_some());
                let had_entry = has_entry(state);
                state.follow(document);
                // somebody else renamed or removed it: the next letter would bring it back
                if had_entry && !has_entry(state) {
                    state.selected = None;
                }
            }
            Some(_) => {}
            // it is being opened, or cannot be
            None => {
                state.has_document = false;
                if let Some(refusal) = self.live.failure(&DocumentKey::Dictionary) {
                    state.error = Some(refusal.to_string());
                }
            }
        }
        // with the tags that are being written; and one asked for before the end of a change would show the dictionary as it was
        let is_ready = state.has_document || state.error.is_some();
        if state.is_old && is_ready && !state.reading.is_running() && !state.applying.is_running() {
            let tags: Vec<Tag> = state.entries.iter().map(|entry| entry.tag.clone()).collect();
            (state.is_old, state.asked_tags) = (false, tags.clone());
            state.reading = world.session.ask(ReadDictionary { tags });
        }
    }

    /// What the window and the status bar tell of, if it can be stopped from here and is not being yet: only the computer that has the
    /// world stops what another window does.
    fn work_to_cancel(&self) -> Option<Work> {
        let state = &self.tools.dictionary;
        let work = state.told_work()?;
        let may_cancel = work.0.is_none() || self.world.as_ref()?.session.here().is_some();
        (may_cancel && !state.is_cancelling(work)).then_some(work)
    }

    /// None when the status bar says something else.
    pub fn work_to_cancel_in_status(&self) -> Option<Work> {
        let state = &self.tools.dictionary;
        let is_told = state.said.is_some() && self.status.as_ref().map(|status| &status.0) == state.said.as_ref();
        self.work_to_cancel().filter(|_| is_told)
    }

    /// This work, and nothing else.
    pub fn cancel_work(&mut self, work: Work) {
        if let Some(world) = &self.world {
            world.session.say(Say::CancelWork { window: work.0, what: work.1 });
            self.tools.dictionary.cancelling.push((work, Instant::now()));
        }
    }

    fn is_going_on(&self, (window, what): Work) -> bool {
        let state = &self.tools.dictionary;
        match (window, what) {
            (Some(_), _) => state.applied_by.as_ref().is_some_and(|applying| applying.window == window && applying.what.is_same_kind(what)),
            (None, LongWork::Dictionary { .. }) => state.applying.is_running(),
            (None, LongWork::Tag) => state.correcting.is_running(),
            (None, LongWork::Undo) => self.tools.restore.is_undoing(),
        }
    }

    fn follow_cancelling(&mut self, ctx: &Context) {
        for (work, asked_at) in std::mem::take(&mut self.tools.dictionary.cancelling) {
            if !self.is_going_on(work) {
                continue;
            }
            // the host may not have begun it when it was asked; that of another window has, since it is told
            if work.0.is_none() && asked_at.elapsed() >= LONG {
                self.cancel_work(work);
            } else {
                self.tools.dictionary.cancelling.push((work, asked_at));
            }
            ctx.request_repaint_after(LONG);
        }
    }

    /// In the status bar, for whoever does not have the window open: why uploads wait, and changes do not come.
    fn say_long_work(&mut self, ctx: &Context) {
        let state = &mut self.tools.dictionary;
        let mut sentence = None;
        if let (Some(applying), Some(since), false) = (&state.applied_by, state.applied_since, state.is_open) {
            let wait = LONG.saturating_sub(since.elapsed());
            if wait.is_zero() { sentence = Some(state.told(applying)) } else { ctx.request_repaint_after(wait) }
        }
        if sentence == state.said {
            return;
        }
        let before = std::mem::replace(&mut state.said, sentence.clone());
        // what was said by others since then stays
        if before.is_none() || self.status.as_ref().map(|status| &status.0) == before.as_ref() {
            self.status = sentence.map(|sentence| (sentence, false));
        }
    }

    /// Once the window was drawn: what was typed in it goes to the document.
    fn say_dictionary(&mut self) {
        let state = &mut self.tools.dictionary;
        let (is_changed, is_apart, step) = (std::mem::take(&mut state.is_changed), std::mem::take(&mut state.is_apart), state.step.take());
        if !is_changed && step.is_none() {
            return;
        }
        if is_changed && let Some(document) = self.live.open(&DocumentKey::Dictionary) {
            if is_apart {
                document.end_step();
            }
            document.set_dictionary(&state.entries);
            if is_apart {
                document.end_step();
            }
        }
        match step {
            Some(false) => drop(self.live.undo(Some(&DocumentKey::Dictionary))),
            Some(true) => drop(self.live.redo(Some(&DocumentKey::Dictionary))),
            None => {}
        }
        // also when it did not take it
        if let Some(document) = self.live.open(&DocumentKey::Dictionary) {
            state.follow(document);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Geometry;

    #[test]
    fn finds_what_was_meant() {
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
    fn a_tag_that_is_being_added_is_no_longer_unknown() {
        let [street, quay] = ["highway=canal_street", "place=quay"].map(|text| read_tag(text).unwrap());
        let mut state = State { has_document: true, ..Default::default() };
        state.receive(DictionaryReport { unknown: vec![(street.clone(), 12), (quay.clone(), 3)], unknown_count: 900, ..Default::default() });
        assert!((state.unknown.len(), state.unknown_count) == (2, 900) && !state.is_to_apply());
        state.change(|entries| entries.push(DictionaryEntry::new(street.clone(), Geometry::Line)));
        state.sort_out();
        assert!((&state.unknown, state.unknown_count, state.uses[&street]) == (&vec![(quay, 3)], 899, 12) && state.is_to_apply());
    }
}
