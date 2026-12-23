//! What is being made of a style, drawn for others than the window of this computer: at its own address, and for guests. Each is only
//! kept while somebody asks for it; alone, there is none.

use super::{lock, Asked, Drawn, Key, Look, Png, Shared, State, Tiles};
use crate::Style;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// After somebody asked for a tile of it.
const KEPT: Duration = Duration::from_secs(60);

pub(super) struct Draft {
    /// Of its style, in addresses.
    word: String,
    pub number: u32,
    /// None: it is being read in the world file.
    pub look: Option<Look>,
    /// The number of the look that shows it: the one that is served as long as nothing is different.
    shown_as: u32,
    /// What it has become since `look`, and its rank among the versions.
    news: Option<(u64, BTreeMap<String, String>)>,
    asked_at: Instant,
}

impl State {
    pub(super) fn is_draft(&self, number: u32) -> bool {
        self.drafts.iter().any(|draft| draft.number == number)
    }

    /// The look to draw for a draft. None: there is no such style.
    pub(super) fn draft_number(&self, word: &str) -> Option<u32> {
        self.drafts.iter().find(|draft| draft.word == word && draft.look.is_some()).map(|draft| draft.shown_as)
    }

    /// The last version of a draft; 0 for what is served.
    pub(super) fn version_of(&self, number: u32) -> u64 {
        let draft = self.drafts.iter().find(|draft| draft.number == number);
        draft.map_or(0, |draft| draft.news.as_ref().map(|news| news.0).or(draft.look.as_ref().map(|look| look.version)).unwrap_or(0))
    }

    pub(super) fn has_draft_news(&self) -> bool {
        self.drafts.iter().any(|draft| draft.news.is_some())
    }

    /// One that changed: its number, its version and what it is now. To be made a style without the lock, then given to `set_draft`.
    pub(super) fn take_draft_news(&mut self) -> Option<(u32, u64, BTreeMap<String, String>)> {
        self.drafts.iter_mut().find_map(|draft| draft.news.take().map(|(version, entries)| (draft.number, version, entries)))
    }

    /// Several threads can make styles of one draft: the last version stays.
    pub(super) fn set_draft(&mut self, number: u32, version: u64, style: Style) {
        let Some(draft) = self.drafts.iter_mut().find(|draft| draft.number == number) else { return };
        if let Some(look) = &mut draft.look {
            if look.version >= version {
                return;
            }
            if *look.style == style {
                look.version = version;
                return;
            }
        }
        draft.look = Some(Look { number, address: draft.word.clone(), style: Arc::new(style), version, kept: None });
        self.pictures.iter_mut().filter(|(key, _)| key.look == number).for_each(|(_, drawn)| drawn.picture.is_current = false);
        self.failed.retain(|key, _| key.look != number);
        self.make_due(|key| key.look == number);
        self.settle_drafts();
    }

    /// To be called when a draft or a style that is served changed.
    pub(super) fn settle_drafts(&mut self) {
        for draft in &mut self.drafts {
            if let Some(look) = &draft.look {
                draft.shown_as = self.looks.iter().find(|served| served.address == draft.word && served.style == look.style).map_or(draft.number, |served| served.number);
            }
        }
        self.settle_viewers();
    }

    /// Lets those go that nobody asks for any more: they would no longer follow what is made of them. Gives back their pictures.
    #[must_use]
    fn leave_drafts(&mut self) -> Vec<Drawn> {
        let State { drafts, viewers, waiters, .. } = self;
        let is_asked = |draft: &Draft| {
            let is_seen = draft.asked_at.elapsed() < KEPT || viewers.iter().any(|viewed| viewed.shows_draft(&draft.word));
            is_seen || waiters.iter().any(|waiter| waiter.key.look == draft.number)
        };
        let gone: Vec<u32> = drafts.extract_if(.., |draft| !is_asked(draft)).map(|draft| draft.number).collect();
        if gone.is_empty() { Vec::new() } else { self.let_go(|key: &Key| gone.contains(&key.look)) }
    }

    /// Its style left the world.
    #[must_use]
    fn remove_draft(&mut self, word: &str) -> Vec<Drawn> {
        let Some(at) = self.drafts.iter().position(|draft| draft.word == word) else { return Vec::new() };
        let number = self.drafts.swap_remove(at).number;
        let usual = self.looks[0].number;
        self.waiters.iter_mut().filter(|waiter| waiter.key.look == number).for_each(|waiter| waiter.key.look = usual);
        self.settle_viewers();
        self.let_go(|key| key.look == number)
    }
}

impl Shared {
    /// Makes a draft ready to be asked for, and keeps it so. False: there is no such style. Reads the world file the first time.
    pub(super) fn open_draft(&self, word: &str) -> store::Result<bool> {
        let (is_there, gone) = {
            let mut state = lock(&self.state);
            let gone = state.leave_drafts();
            let is_there = match state.drafts.iter_mut().find(|draft| draft.word == word) {
                Some(draft) => {
                    draft.asked_at = Instant::now();
                    draft.look.is_some()
                }
                None => {
                    // before it is read: from now on its changes are given here, and none is missed
                    state.last_look += 1;
                    let number = state.last_look;
                    state.drafts.push(Draft { word: word.into(), number, look: None, shown_as: number, news: None, asked_at: Instant::now() });
                    false
                }
            };
            (is_there, gone)
        };
        drop(gone);
        if is_there {
            return Ok(true);
        }
        let text = if self.is_style_given { None } else { self.world.read()?.styles()?.into_iter().find(|style| style.word == word).and_then(|style| style.draft) };
        let style = text.map(|text| Style::parse(&text).0);
        let mut state = lock(&self.state);
        let style = style.or_else(|| state.look_of(word).map(|look| (*look.style).clone()));
        let Some(number) = state.drafts.iter().find(|draft| draft.word == word).map(|draft| draft.number) else { return Ok(false) };
        match style {
            Some(style) => state.set_draft(number, 0, style),
            None => drop(state.remove_draft(word)),
        }
        Ok(state.draft_number(word).is_some())
    }
}

impl Tiles {
    /// Whether somebody asks for the tiles of a draft: only then is it worth giving to `show_draft`.
    pub fn wants_draft(&self, word: &str) -> bool {
        let mut state = lock(&self.shared.state);
        let gone = state.leave_drafts();
        let is_wanted = state.drafts.iter().any(|draft| draft.word == word);
        drop(state);
        drop(gone);
        is_wanted
    }

    /// What a draft is now, as `Style::entries`; None: its style left the world. Never waits: of versions that follow each other, those that
    /// come while pictures are drawn are skipped, and the last one always shows.
    pub fn show_draft(&self, word: &str, entries: Option<BTreeMap<String, String>>) {
        let mut state = lock(&self.shared.state);
        let version = state.number();
        let gone = match entries {
            None => state.remove_draft(word),
            Some(entries) => {
                if let Some(draft) = state.drafts.iter_mut().find(|draft| draft.word == word) {
                    draft.news = Some((version, entries));
                }
                Vec::new()
            }
        };
        self.shared.wake(&mut state);
        drop(state);
        drop(gone);
    }

    /// As `ask_png`, for the draft of a style, or what was published while there is none. A draft that goes on changing does not make anyone
    /// wait: the tile is as recent as the question, at least. May read the world file.
    pub fn ask_draft_png(&self, style: &str, zoom: u8, x: u32, y: u32, scale: u32, call: impl FnOnce(Png) + Send + 'static) -> store::Result<Option<Asked>> {
        if !self.shared.open_draft(style)? {
            return Ok(None);
        }
        let look = lock(&self.shared.state).draft_number(style);
        Ok(look.map(|look| self.ask(look, zoom, x, y, scale, call)))
    }
}
