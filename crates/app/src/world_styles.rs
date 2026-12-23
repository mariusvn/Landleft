//! The styles of the open world, as this window shows them. Each has one draft, which everybody changes live (`session::Documents`).
//! What this window changes shows at once, and joins the live draft a moment later.

use i18n::tr;
use map::{Icons, MapLook, Style};
use session::{AddStyle, Asked, DocumentKey, Documents, LiveCopy, News, PublishStyle, ReadIcons, ReadPublication, ReadStyles, RemoveStyle, Session, Shared, SharedStyle, ShowStyle, Styles};
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};
use store::{Millis, Revision};

/// Between two parts of a change that goes on, such as a slider that is held: some thirty a second.
const SENDING_PERIOD: Duration = Duration::from_millis(30);

pub struct WorldStyle {
    /// Its identity, also its word in the addresses of tiles.
    pub word: String,
    /// What others receive. None: never published.
    pub published: Option<Style>,
    /// None: it is what was published.
    pub draft: Option<Style>,
    /// Numbers and dates, the oldest first.
    pub publications: Vec<(i64, Millis)>,
    /// The names of those who changed the draft.
    writers: Vec<String>,
    /// Somebody else changed the draft, and `writers` may not say so yet: the world file is late, by seconds during a long writing.
    is_changed_from_afar: bool,
    /// What it was before the changes of this window that are not in the live draft yet.
    unsent: Option<Style>,
}

/// The styles of the program are named in the language of the window.
pub fn style_label(name: &str) -> &str {
    match name {
        "Atlas" => tr!("Atlas"),
        "Old chart" => tr!("Old chart"),
        "Night" => tr!("Night"),
        name => name,
    }
}

impl WorldStyle {
    fn new(read: SharedStyle) -> WorldStyle {
        let SharedStyle { word, published, draft, publications, writers } = read;
        WorldStyle { word, published, draft, publications, writers, is_changed_from_afar: false, unsent: None }
    }

    /// As the window shows it.
    pub fn style(&self) -> &Style {
        self.draft.as_ref().or(self.published.as_ref()).expect("a style that was never published has a draft")
    }

    pub fn label(&self) -> &str {
        style_label(&self.style().name)
    }

    /// As a host draws it for this window.
    pub fn look(&self, at: Option<Revision>) -> MapLook {
        MapLook { style: self.word.clone(), is_draft: self.draft.is_some(), at }
    }

    fn document(&self) -> DocumentKey {
        DocumentKey::Draft(self.word.clone())
    }
}

pub struct WorldStyles {
    list: Vec<WorldStyle>,
    shown: usize,
    /// The word of the style given to who asks for none.
    served: String,
    /// What the styles can name. From another computer, those of the world come once each.
    pub icons: Icons,
    /// The icons that the world has of its own, by name.
    offered_icons: Vec<String>,
    /// `version` when the ones that are missing here were last looked for. None: since then, there may be others.
    icons_looked_for: Option<u64>,
    reading_icons: Asked<Vec<(String, Option<String>)>>,
    /// Named by a style, but the world has none of that name.
    unknown_icons: HashSet<String>,
    /// Another one after each change of what the window shows.
    pub version: u64,
    /// `version` after the last change made in this window.
    pub own_version: u64,
    /// The name of whoever this window speaks for.
    myself: String,
    /// Something was changed here since the mouse was last released.
    is_dirty: bool,
    /// The undo step being made while the mouse is held, and whether a part of it is in the live draft.
    gesture: Option<&'static str>,
    is_step_begun: bool,
    sent_at: Instant,
    /// `list` must be read again.
    is_old: bool,
    reading: Asked<Styles>,
    adding: Asked<String>,
    add_asked_at: Instant,
    /// The word of one that was made here, to be shown once it is in `list`.
    added: Option<String>,
    removing: Asked<Option<String>>,
    /// A publication, to become the draft of the style on screen.
    older: Asked<Option<Style>>,
    writes: Vec<Asked<()>>,
}

fn answer<T>(asked: &mut Asked<T>, problem: &mut Option<String>) -> Option<T> {
    asked.finished()?.map_err(|refusal| *problem = Some(refusal.to_string())).ok()
}

impl WorldStyles {
    pub fn new(read: Styles) -> WorldStyles {
        let list: Vec<WorldStyle> = read.all.into_iter().map(WorldStyle::new).collect();
        let shown = read.shown.unwrap_or_else(|| read.served.clone());
        let shown = list.iter().position(|style| style.word == shown).unwrap_or(0);
        WorldStyles {
            list,
            shown,
            served: read.served,
            icons: Icons::default(),
            offered_icons: read.icons,
            icons_looked_for: None,
            reading_icons: Asked::default(),
            unknown_icons: HashSet::new(),
            version: 0,
            own_version: 0,
            myself: String::new(),
            is_dirty: false,
            gesture: None,
            is_step_begun: false,
            sent_at: Instant::now(),
            is_old: false,
            reading: Asked::default(),
            adding: Asked::default(),
            add_asked_at: Instant::now(),
            added: None,
            removing: Asked::default(),
            older: Asked::default(),
            writes: Vec::new(),
        }
    }

    pub fn all(&self) -> &[WorldStyle] {
        &self.list
    }

    pub fn shown(&self) -> &WorldStyle {
        &self.list[self.shown]
    }

    pub fn style(&self) -> &Style {
        self.shown().style()
    }

    /// Whether others receive it without asking for it.
    pub fn is_served(&self) -> bool {
        self.shown().word == self.served
    }

    pub fn served(&self) -> &WorldStyle {
        &self.list[self.served_at()]
    }

    fn served_at(&self) -> usize {
        self.list.iter().position(|style| style.word == self.served).unwrap_or(0)
    }

    /// The names of the others who changed the draft on screen since it was last published. Empty: nobody did.
    pub fn other_writers(&self) -> String {
        let shown = self.shown();
        let others: Vec<&str> = shown.writers.iter().filter(|name| shown.draft.is_some() && **name != self.myself).map(String::as_str).collect();
        if others.is_empty() && shown.draft.is_some() && shown.is_changed_from_afar { tr!("somebody else").into() } else { others.join(", ") }
    }

    // ---------------- the draft ----------------

    /// One undo step, or a part of the last one if it has the same name and the mouse was not released since.
    pub fn edit(&mut self, live: &mut Documents, step: &'static str, change: impl FnOnce(&mut Style)) {
        let mut after = self.style().clone();
        change(&mut after);
        if after == *self.style() {
            return;
        }
        // nothing of theirs is left: they took it back, maybe before the world file knew of it
        self.list[self.shown].is_changed_from_afar &= self.shown().draft.is_some();
        if self.gesture != Some(step) {
            self.send(live);
            (self.gesture, self.is_step_begun) = (Some(step), false);
        }
        if self.shown().unsent.is_none() {
            self.list[self.shown].unsent = Some(self.style().clone());
        }
        self.set_style(self.shown, after);
        (self.is_dirty, self.own_version) = (true, self.version);
    }

    fn set_style(&mut self, at: usize, style: Style) {
        let known = &mut self.list[at];
        known.draft = (known.published.as_ref() != Some(&style)).then_some(style);
        self.version += 1;
    }

    /// Gives to the live draft what was changed in this window. Also before the world closes.
    pub fn send(&mut self, live: &mut Documents) {
        self.is_step_begun |= self.send_of(self.shown, live, self.is_step_begun);
    }

    /// True: something of it was new. Waits as long as the live draft is not there.
    fn send_of(&mut self, at: usize, live: &mut Documents, goes_on: bool) -> bool {
        let style = &mut self.list[at];
        let Some(copy) = live.copy(&style.document()) else { return false };
        let Some(before) = style.unsent.take() else { return false };
        self.sent_at = Instant::now();
        copy.change_entries(style.style().changes_since(&before, copy.entries()), goes_on)
    }

    /// At the start of each frame, once `live` has the news: what others changed.
    pub fn hear(&mut self, live: &mut Documents) {
        for at in 0..self.list.len() {
            let document = self.list[at].document();
            if at == self.shown || self.list[at].unsent.is_some() {
                live.open(&document);
            }
            if !live.copy(&document).is_some_and(LiveCopy::take_is_read_again) {
                continue;
            }
            // first what this window did meanwhile
            if at == self.shown {
                self.send(live);
            } else {
                self.send_of(at, live, false);
            }
            let Some(copy) = live.copy(&document) else { continue };
            let style = Style::from_entries(copy.entries());
            if style != *self.list[at].style() {
                self.set_style(at, style);
                self.list[at].is_changed_from_afar = true;
            }
        }
    }

    /// How many can be undone, and done again.
    pub fn steps(&self, live: &Documents) -> (usize, usize) {
        let document = self.shown().document();
        (live.undo_steps(Some(&document)), live.redo_steps(Some(&document)))
    }

    /// Takes back the last change of this window to the style on screen, or does it again; never what others did.
    pub fn step_back(&mut self, live: &mut Documents, is_redo: bool) {
        self.send(live);
        self.gesture = None;
        let document = self.shown().document();
        let done = if is_redo { live.redo(Some(&document)) } else { live.undo(Some(&document)) };
        if done.is_some() {
            // what others did was heard before: all that differs is ours
            let is_changed_from_afar = self.shown().is_changed_from_afar && self.shown().draft.is_some();
            self.hear(live);
            self.list[self.shown].is_changed_from_afar = is_changed_from_afar;
            (self.is_dirty, self.own_version) = (true, self.version);
        }
    }

    /// Back to what others receive; a style they never received leaves.
    pub fn discard(&mut self, session: &Session, live: &mut Documents) {
        if let Some(published) = self.shown().published.clone() {
            return self.edit(live, "Discard Changes", |style| *style = published);
        }
        let removed = self.list.remove(self.shown);
        live.forget(&removed.document());
        self.removing = session.change(RemoveStyle { word: removed.word });
        self.shown = self.served_at();
        self.show(session);
    }

    /// A publication becomes the draft; None: what the program came with.
    pub fn take_back(&mut self, session: &Session, live: &mut Documents, number: Option<i64>) {
        if let Some(number) = number {
            self.older = session.ask(ReadPublication { number });
        } else if let Some((_, original)) = map::built_in_styles().into_iter().find(|style| style.0 == self.shown().word) {
            self.edit(live, "Publications", |style| *style = original);
        }
    }

    // ---------------- the list ----------------

    pub fn choose(&mut self, session: &Session, live: &mut Documents, at: usize) {
        if at != self.shown && at < self.list.len() {
            self.send(live);
            self.shown = at;
            self.show(session);
        }
    }

    fn show(&mut self, session: &Session) {
        (self.gesture, self.is_dirty) = (None, false);
        self.older = Asked::default();
        self.version += 1;
        if let Some(here) = session.here() {
            self.writes.push(here.change(ShowStyle { word: self.shown().word.clone() }));
        }
    }

    pub fn free_name(&self, name: &str) -> String {
        session::free_name(name, |name| !self.list.iter().any(|style| style.style().name == name))
    }

    /// Adds a draft, shown once it is in the world. `drawings`: the icons it brings from another one.
    pub fn add(&mut self, session: &Session, mut style: Style, drawings: Vec<(String, String)>) {
        style.name = if style.name.trim().is_empty() { tr!("Style").into() } else { style.name.trim().to_string() };
        (self.adding, self.add_asked_at) = (session.change(AddStyle { style, drawings }), Instant::now());
    }

    // ---------------- icons ----------------

    pub fn offered_icons(&self) -> &[String] {
        &self.offered_icons
    }

    /// Those that the style on screen names, and that are still on their way.
    fn missing_icons(&self) -> impl Iterator<Item = &str> {
        self.style().own_icons().filter(move |name| !self.icons.has(name) && !self.unknown_icons.contains(*name))
    }

    pub fn is_missing_icons(&self) -> bool {
        self.missing_icons().next().is_some()
    }

    fn follow_icons(&mut self, session: &Session) {
        match self.reading_icons.finished() {
            Some(Ok(read)) => {
                let is_shown = read.iter().any(|(name, svg)| svg.is_some() && self.style().own_icons().any(|shown| shown == name));
                for (name, svg) in read {
                    match svg {
                        Some(svg) => self.icons.add_own(&name, &svg),
                        None => drop(self.unknown_icons.insert(name)),
                    }
                }
                self.version += u64::from(is_shown);
                self.icons_looked_for = None;
            }
            // asked again when the styles are, or when this one changes
            Some(Err(e)) => log::warn!("reading the icons of the world: {e}"),
            None => {}
        }
        if self.icons_looked_for == Some(self.version) || self.reading_icons.is_running() {
            return;
        }
        self.icons_looked_for = Some(self.version);
        let offered = self.offered_icons.iter().map(String::as_str).filter(|name| !self.icons.has(name));
        // first those that show
        let mut asked = BTreeSet::new();
        let names: Vec<String> = self.missing_icons().chain(offered).filter(|name| asked.insert(*name)).map(str::to_string).collect();
        if !names.is_empty() {
            self.reading_icons = session.ask(ReadIcons { names });
        }
    }

    /// Since when a new one is on its way to the world file. None: there is none. What is changed meanwhile would go to the one before.
    pub fn adding_since(&self) -> Option<Instant> {
        (self.adding.is_running() || self.added.is_some()).then_some(self.add_asked_at)
    }

    /// Others receive it from now on, once it is in the world file. `is_direct`: nobody asked, and what somebody else changed too waits
    /// until somebody does.
    pub fn publish(&mut self, session: &Session, live: &mut Documents, is_direct: bool) {
        self.send(live);
        self.is_dirty = false;
        if is_direct && !self.other_writers().is_empty() {
            return;
        }
        let shown = self.shown();
        if shown.draft.is_some() || !self.is_served() {
            let publish = PublishStyle { word: shown.word.clone(), style: shown.draft.clone(), is_direct };
            self.writes.push(session.change(publish));
            // whoever publishes was asked about what came until now
            self.list[self.shown].is_changed_from_afar = false;
        }
    }

    pub fn came(&mut self, news: &News) {
        match news {
            News::Account(myself) => self.myself.clone_from(&myself.name),
            News::ReadAgain(Shared::Styles) | News::StartAgain => self.is_old = true,
            _ => {}
        }
    }

    /// At the end of each frame. `is_direct`: changes are published without being asked. Gives what went wrong.
    pub fn follow(&mut self, ctx: &egui::Context, session: &Session, live: &mut Documents, is_mouse_held: bool, is_direct: bool) -> Option<String> {
        let mut problem = None;
        if let Some(word) = answer(&mut self.adding, &mut problem) {
            (self.added, self.is_old) = (Some(word), true);
        }
        self.is_old |= answer(&mut self.removing, &mut problem).is_some();
        let mut is_written = false;
        self.writes.retain_mut(|write| {
            is_written |= answer(write, &mut problem).is_some();
            write.is_running()
        });
        self.is_old |= is_written;
        if self.shown().unsent.is_some() && let Some(refusal) = live.failure(&self.shown().document()) {
            problem = Some(refusal.to_string());
        }
        let mut problem = problem.map(|e| tr!("The style could not be saved: {error}", error = e));

        if let Some(Some(older)) = answer(&mut self.older, &mut problem) {
            self.edit(live, "Publications", |style| *style = older);
        }
        if let Some(read) = answer(&mut self.reading, &mut problem) {
            problem = self.receive(session, live, read).or(problem);
        }
        if let Some(at) = self.added.as_ref().and_then(|added| self.list.iter().position(|style| style.word == *added)) {
            self.added = None;
            self.choose(session, live, at);
            self.is_dirty = true;
        } else if !self.is_old && !self.reading.is_running() {
            // somebody removed it at once
            self.added = None;
        }
        if self.is_old && !self.reading.is_running() {
            (self.is_old, self.reading) = (false, session.ask(ReadStyles));
        }
        self.follow_icons(session);

        if !is_mouse_held {
            self.send(live);
            self.gesture = None;
            if std::mem::take(&mut self.is_dirty) && is_direct {
                self.publish(session, live, true);
            }
        } else if self.shown().unsent.is_some() {
            let wait = SENDING_PERIOD.saturating_sub(self.sent_at.elapsed());
            if wait.is_zero() { self.send(live) } else { ctx.request_repaint_after(wait) }
        }
        problem
    }

    /// Gives what to tell when the style on screen is no longer there.
    fn receive(&mut self, session: &Session, live: &mut Documents, read: Styles) -> Option<String> {
        let mut list: Vec<WorldStyle> = read.all.into_iter().map(WorldStyle::new).collect();
        let mut is_other_look = list.len() != self.list.len();
        for style in &mut list {
            let Some(known) = self.list.iter_mut().find(|known| known.word == style.word) else {
                is_other_look = true;
                continue;
            };
            // the world file is late on what this window has open
            if known.unsent.is_some() || live.copy(&known.document()).is_some() {
                let now = known.style().clone();
                // once all of it is in the file, `writers` are right
                style.is_changed_from_afar = known.is_changed_from_afar && *style.style() != now;
                style.draft = (style.published.as_ref() != Some(&now)).then_some(now);
                style.unsent = known.unsent.take();
            }
            is_other_look |= known.style() != style.style();
        }
        let (word, name) = (self.shown().word.clone(), self.shown().label().to_string());
        (self.list, self.served, self.offered_icons) = (list, read.served, read.icons);
        self.icons_looked_for = None;
        self.unknown_icons.clear();
        let Some(at) = self.list.iter().position(|style| style.word == word) else {
            self.shown = self.served_at();
            self.show(session);
            return Some(tr!("{name} was removed from this world", name = name));
        };
        self.shown = at;
        if is_other_look {
            self.version += 1;
        }
        None
    }

    pub fn is_settled(&self) -> bool {
        let is_reading = self.is_old || self.reading.is_running() || self.older.is_running() || self.added.is_some() || self.reading_icons.is_running();
        let is_writing = self.adding.is_running() || self.removing.is_running() || !self.writes.is_empty() || self.list.iter().any(|style| style.unsent.is_some());
        !is_reading && !is_writing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use map::style::{Colour, Paint, Swatch};
    use map::{Fonts, Icons, Tiles};
    use session::{styles_of, Host, Identity};
    use std::path::PathBuf;
    use std::sync::Arc;
    use store::{Base, NewUser, NewWorld, Rights, Role, World};

    /// A window, without what it draws.
    struct Window {
        session: Session,
        live: Documents,
        styles: WorldStyles,
    }

    impl Window {
        fn frame(&mut self, is_mouse_held: bool, is_direct: bool) -> Option<String> {
            for news in self.session.news() {
                if let Some(news) = self.live.came(news) {
                    self.styles.came(&news);
                }
            }
            self.styles.hear(&mut self.live);
            let problem = self.styles.follow(&egui::Context::default(), &self.session, &mut self.live, is_mouse_held, is_direct);
            self.live.outgoing().into_iter().for_each(|say| self.session.say(say));
            problem
        }

        fn until(&mut self, is_done: impl Fn(&mut Window) -> bool) {
            let since = Instant::now();
            loop {
                assert_eq!(self.frame(false, false), None);
                if is_done(self) {
                    return;
                }
                assert!(since.elapsed() < Duration::from_secs(20), "it never comes");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        /// Everything is in the world file.
        fn settle(&mut self) {
            self.until(|window| {
                let document = window.styles.shown().document();
                window.styles.is_settled() && window.live.copy(&document).is_some() && window.live.unsafe_changes() == 0
            });
        }

        fn edit(&mut self, step: &'static str, change: impl FnOnce(&mut Style)) {
            self.styles.edit(&mut self.live, step, change);
        }

        fn discard(&mut self) {
            self.styles.discard(&self.session, &mut self.live);
        }

        fn publish(&mut self) {
            self.styles.publish(&self.session, &mut self.live, false);
        }

        fn choose(&mut self, word: &str) {
            let at = self.styles.all().iter().position(|style| style.word == word).unwrap();
            self.styles.choose(&self.session, &mut self.live, at);
        }
    }

    // deleted last: Windows keeps the files that are open
    struct Test {
        world: Arc<World>,
        host: Arc<Host>,
        tiles: Arc<Tiles>,
        bob: i64,
        path: PathBuf,
        directory: tempfile::TempDir,
    }

    impl Test {
        fn new() -> Test {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("w.landleft");
            let world = World::create(&path, &NewWorld { name: "W", base: Base::Land, owner: "mvan" }).unwrap();
            let mut edit = world.write().unwrap();
            let bob = edit.add_user(&NewUser { name: "bob", role: Role::Editor, password: None }).unwrap();
            edit.set_rights(bob, Rights::ALL).unwrap();
            edit.commit().unwrap();
            let world = Arc::new(world);
            let host = Host::open(world.clone()).unwrap();
            let tiles = Arc::new(Tiles::new(world.clone(), None, Fonts::new(), Icons::default()).unwrap());
            host.follow(&tiles);
            Test { host, tiles, world, bob, path, directory }
        }

        fn window(&self, identity: Identity) -> Window {
            let styles = WorldStyles::new(styles_of(&*self.world.read().unwrap()).unwrap());
            let mut window = Window { session: Session::Here(self.host.join(identity, || ())), live: Documents::default(), styles };
            window.settle();
            window
        }
    }

    fn paint(level: u8) -> impl FnOnce(&mut Style) {
        move |style| style.land = Colour::exact([level; 3])
    }

    #[test]
    fn drafts_last_and_only_publications_are_served() {
        let test = Test::new();
        let mut window = test.window(Identity::Here);
        let served = |word: &str| test.tiles.style(word).map(|style| style.land.clone());
        assert_eq!(window.styles.all().iter().map(|style| style.word.as_str()).collect::<Vec<_>>(), ["atlas", "chart", "night"]);

        // a point that is dragged is one step, until the mouse is released
        for level in 1..5 {
            window.edit("Land", paint(level));
            window.frame(true, false);
            std::thread::sleep(Duration::from_millis(12));
        }
        window.frame(false, false);
        window.edit("Land", paint(9));
        window.styles.step_back(&mut window.live, false);
        assert_eq!(window.styles.style().land, Colour::exact([4; 3]));
        window.styles.step_back(&mut window.live, false);
        assert!(window.styles.steps(&window.live) == (0, 2) && window.styles.shown().draft.is_none() && window.styles.style() == &Style::atlas());
        window.styles.step_back(&mut window.live, true);
        window.settle();
        assert_eq!(served("atlas"), Some(Style::atlas().land));

        drop(window);
        let mut window = test.window(Identity::Here);
        assert_eq!((&window.styles.style().land, served("atlas")), (&Colour::exact([4; 3]), Some(Style::atlas().land)));
        window.publish();
        window.settle();
        assert!(window.styles.shown().draft.is_none() && served("atlas") == Some(Colour::exact([4; 3])));
        // an older one comes back as a draft, and changing one's mind leaves nothing
        window.styles.take_back(&window.session, &mut window.live, None);
        assert!(window.styles.style() == &Style::atlas() && window.styles.shown().draft.is_some());
        window.discard();
        let number = window.styles.shown().publications[0].0;
        window.edit("Land", paint(5));
        window.styles.take_back(&window.session, &mut window.live, Some(number));
        window.settle();
        assert!(window.styles.shown().draft.is_none() && window.styles.steps(&window.live).0 > 0);

        // a new one: nobody else knows of it until it is published
        for level in [20, 30] {
            let mut mine = window.styles.style().clone();
            mine.name = "Atlas".into();
            window.styles.add(&window.session, mine, vec![]);
            window.settle();
            assert_eq!((window.styles.style().name.as_str(), window.styles.shown().word.as_str()), ("Atlas 2", "atlas-2"));
            assert_eq!(window.styles.style().land, Colour::exact([4; 3]), "what was removed under this word does not come back");
            window.edit("Land", paint(level));
            window.settle();
            assert!(served("atlas-2").is_none() && !window.styles.is_served());
            window.discard();
            window.settle();
            assert!(window.styles.all().len() == 3 && window.styles.is_served() && test.world.read().unwrap().styles().unwrap().len() == 1);
        }

        // published without being asked
        window.edit("Land", paint(7));
        window.edit("Land", paint(8));
        window.frame(false, true);
        window.settle();
        assert_eq!(served("atlas"), Some(Colour::exact([8; 3])));
        window.choose("night");
        window.styles.publish(&window.session, &mut window.live, true);
        window.settle();
        assert_eq!((test.tiles.styles()[0].0.as_str(), window.styles.all()[0].publications.len()), ("night", 2));
    }

    #[test]
    fn a_publication_says_who_and_leaves_what_was_not_seen() {
        let test = Test::new();
        let [mut mine, mut bob] = [Identity::Here, Identity::Account(test.bob)].map(|identity| test.window(identity));
        mine.edit("Land", paint(1));
        mine.settle();
        assert_eq!(mine.styles.other_writers(), "");
        bob.until(|bob| bob.styles.style().land == Colour::exact([1; 3]) && bob.styles.other_writers() == "mvan");
        bob.edit("Rule", |style| style.rules_mut()[3].hidden = true);
        bob.settle();
        mine.until(|mine| mine.styles.style().rules()[3].hidden && mine.styles.other_writers() == "bob");
        // each takes back what they did only, and a change that nobody asked to publish waits
        mine.styles.step_back(&mut mine.live, false);
        assert!(mine.styles.style().rules()[3].hidden && mine.styles.style().land == Style::atlas().land);
        mine.styles.publish(&mine.session, &mut mine.live, true);
        assert!(mine.styles.writes.is_empty());
        mine.settle();
        bob.until(|bob| bob.styles.style().land == Style::atlas().land);

        // bob goes on, and this window has not heard of it when it publishes
        bob.edit("Land", paint(2));
        bob.settle();
        mine.publish();
        mine.settle();
        mine.until(|mine| mine.styles.style().land == Colour::exact([2; 3]) && mine.styles.other_writers() == "bob");
        let read = styles_of(&*test.world.read().unwrap()).unwrap().all.swap_remove(0);
        let (published, draft) = (read.published.unwrap(), read.draft.unwrap());
        assert!(published.rules()[3].hidden && published.land == Style::atlas().land && draft.land == Colour::exact([2; 3]));
        mine.publish();
        mine.settle();
        bob.until(|bob| bob.styles.shown().draft.is_none() && bob.styles.other_writers().is_empty());

        // one that leaves while somebody else has it open
        mine.styles.add(&mine.session, Style::night(), vec![]);
        mine.settle();
        bob.until(|bob| bob.styles.all().len() == 4);
        bob.choose("night-2");
        bob.settle();
        bob.edit("Land", paint(9));
        bob.frame(false, false);
        mine.discard();
        mine.settle();
        let since = Instant::now();
        while bob.frame(false, false).is_none() {
            assert!(since.elapsed() < Duration::from_secs(20), "nobody told them");
            std::thread::sleep(Duration::from_millis(2));
        }
        bob.settle();
        assert_eq!((bob.styles.all().len(), bob.styles.shown().word.as_str()), (3, "atlas"));
        assert!(bob.live.take_unsent().is_empty(), "that it left is enough");
        let mut publishing = bob.session.change(PublishStyle { word: "night-2".into(), style: Some(Style::night()), is_direct: false });
        let refused = loop {
            if let Some(answer) = publishing.finished() {
                break answer;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(refused, Err(session::Refusal::Gone), "one that was removed does not come back");
    }

    #[test]
    fn nothing_of_others_is_published_in_silence_while_the_file_is_busy() {
        let test = Test::new();
        let [mut mine, mut bob] = [Identity::Here, Identity::Account(test.bob)].map(|identity| test.window(identity));
        // no name can be written, nor read
        let busy = test.world.write().unwrap();
        // a change that is taken back at once: the file will never tell of it
        bob.edit("Rule", |style| style.rules_mut()[3].hidden = true);
        bob.frame(false, false);
        mine.until(|mine| mine.styles.style().rules()[3].hidden);
        bob.styles.step_back(&mut bob.live, false);
        bob.frame(false, false);
        mine.until(|mine| mine.styles.shown().draft.is_none());
        mine.edit("Land", paint(3));
        assert_eq!(mine.styles.other_writers(), "");
        mine.styles.step_back(&mut mine.live, false);
        assert!(mine.styles.shown().draft.is_none());

        bob.edit("Rule", |style| style.rules_mut()[3].hidden = true);
        bob.frame(false, false);
        mine.until(|mine| mine.styles.style().rules()[3].hidden);
        assert_eq!(mine.styles.other_writers(), "somebody else");
        mine.edit("Land", paint(1));
        mine.frame(false, true);
        assert!(mine.styles.writes.is_empty() && !mine.styles.other_writers().is_empty());
        drop(busy);
        mine.until(|mine| mine.styles.other_writers() == "bob");
        mine.settle();
        mine.publish();
        mine.settle();
        assert!(mine.styles.shown().draft.is_none() && mine.styles.other_writers().is_empty());
        // what one does alone is one's own again
        mine.edit("Land", paint(2));
        mine.settle();
        mine.styles.step_back(&mut mine.live, false);
        assert_eq!(mine.styles.other_writers(), "");
    }

    #[test]
    fn icons_come_to_every_window() {
        let test = Test::new();
        let [mut mine, mut bob] = [Identity::Here, Identity::Account(test.bob)].map(|identity| test.window(identity));
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><path d='M0 0h9v9z'/></svg>";
        let mut style = Style::night();
        style.rules_mut()[0].pattern = Some(map::style::Pattern { icon: "my/mill".into(), ..Default::default() });
        mine.styles.add(&mine.session, style, vec![("my/mill".into(), svg.into())]);
        mine.settle();
        bob.until(|bob| bob.styles.offered_icons() == ["my/mill"] && bob.styles.icons.has("my/mill"));
        assert_eq!(bob.styles.icons.drawings_of(mine.styles.style()).len(), 1);
        assert!(test.tiles.icons().has("my/mill") && !mine.styles.is_missing_icons());
        // one that does not exist is asked for once
        bob.edit("Rule", |style| style.rules_mut()[0].pattern = Some(map::style::Pattern { icon: "my/none".into(), ..Default::default() }));
        assert!(bob.styles.is_missing_icons());
        bob.settle();
        assert!(!bob.styles.is_missing_icons());
    }

    #[test]
    fn a_draft_shows_elsewhere_while_it_changes() {
        let test = Test::new();
        let mut window = test.window(Identity::Here);
        let (told, news) = std::sync::mpsc::channel();
        let far = test.tiles.viewer(move || told.send(()).unwrap_or_default());
        let look = map::MapLook { style: "atlas".into(), is_draft: true, at: None };
        assert!(far.want(1, &look, 1, &[(map::TileId { zoom: 3, x: 4, y: 3 }, None)]).unwrap());
        let next_version = || loop {
            match far.next() {
                Some(tile) if tile.is_current => return tile.version,
                Some(_) => {}
                None => news.recv_timeout(Duration::from_secs(20)).unwrap(),
            }
        };
        let first = next_version();
        // the rule for the ground covers `Style::land`: a change that nobody can see is not told
        window.edit("Palette", |style| style.palette.iter_mut().find(|swatch| swatch.name == "land").unwrap().rgb = [3; 3]);
        window.frame(false, false);
        assert_ne!(next_version(), first);
    }

    /// The same numbers at each run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % sides as u64) as usize
        }
    }

    fn change(style: &mut Style, dice: &mut Dice, step: usize) {
        let (at, to, colour) = (dice.roll(style.rules().len()), dice.roll(style.rules().len()), dice.roll(style.palette.len()));
        match dice.roll(9) {
            0 => style.rules_mut()[at].name = format!("Rule {step}"),
            1 => style.rules_mut()[at].hidden ^= true,
            2 => {
                let rule = style.rules_mut().remove(at);
                style.rules_mut().insert(to, rule);
            }
            3 => {
                let copy = map::Rule { id: format!("copy-{step}"), ..style.rules()[at].clone() };
                style.rules_mut().insert(to, copy);
            }
            4 if style.rules().len() > 20 => drop(style.rules_mut().remove(at)),
            5 => style.palette[colour].rgb = [step as u8; 3],
            6 => {
                let (old, new) = (style.palette[colour].name.clone(), format!("colour-{step}"));
                style.palette[colour].name = new.clone();
                style.repaint(&Paint::Named(old), &Paint::Named(new));
            }
            7 => style.palette.insert(colour, Swatch { name: format!("new-{step}"), rgb: [7; 3], comments: vec!["new".into()] }),
            _ => style.ocean = Colour { opacity: (step % 100) as u8, ..Colour::exact([step as u8; 3]) },
        }
    }

    #[test]
    fn two_people_on_one_style_end_with_the_same() {
        let mut dice = Dice(20_261_223);
        for round in 0..3 {
            let test = Test::new();
            let mut windows = [Identity::Here, Identity::Account(test.bob)].map(|identity| test.window(identity));
            for step in 0..250 {
                let window = &mut windows[dice.roll(2)];
                match dice.roll(8) {
                    // what others did is seen late, and what is done here leaves late
                    0..3 => drop(window.frame(dice.roll(2) == 0, false)),
                    3 => window.styles.step_back(&mut window.live, dice.roll(3) == 0),
                    _ => window.edit(["Rule", "Palette"][dice.roll(2)], |style| change(style, &mut dice, step)),
                }
            }
            windows.iter_mut().for_each(Window::settle);
            // what was told before it was written
            windows.iter_mut().for_each(Window::settle);
            let style = windows[0].styles.style().clone();
            assert!(windows[1].styles.style() == &style, "round {round}");
            for window in &mut windows {
                let document = window.styles.shown().document();
                assert!(Style::from_entries(window.live.copy(&document).unwrap().entries()) == style, "round {round}");
                assert!(window.live.take_unsent().is_empty());
            }
            drop(windows);
            let Test { world, host, tiles, path, directory, .. } = test;
            drop((host, tiles, world));
            let read = styles_of(&*World::open(&path).unwrap().read().unwrap()).unwrap().all.swap_remove(0);
            assert!(read.draft.or(read.published) == Some(style), "round {round}");
            assert_eq!(read.writers, ["mvan", "bob"]);
            drop(directory);
        }
    }
}
