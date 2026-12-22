//! The styles of the open world: the one the window shows, its undo steps, and a thread that writes them in the world file.

use i18n::tr;
use map::{Style, Tiles};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use store::{Millis, World};

/// Of each style, while the world is open.
const UNDO_STEPS: usize = 100;

pub struct WorldStyle {
    /// Its identity, also its word in the addresses of tiles.
    pub word: String,
    /// What others receive. None: never published.
    pub published: Option<Style>,
    /// None: it is what was published.
    pub draft: Option<Style>,
    /// Numbers and dates, the oldest first.
    pub publications: Vec<(i64, Millis)>,
    undo: Vec<Style>,
    redo: Vec<Style>,
}

impl WorldStyle {
    fn new(word: &str, published: Option<Style>, draft: Option<Style>) -> WorldStyle {
        WorldStyle { word: word.into(), published, draft, publications: vec![], undo: vec![], redo: vec![] }
    }

    /// As the window shows it.
    pub fn style(&self) -> &Style {
        self.draft.as_ref().or(self.published.as_ref()).expect("a style that was never published has a draft")
    }

    pub fn label(&self) -> &str {
        match self.style().name.as_str() {
            "Atlas" => tr!("Atlas"),
            "Old chart" => tr!("Old chart"),
            "Night" => tr!("Night"),
            name => name,
        }
    }
}

/// To be written in the world file, in this order.
enum Write {
    Draft { word: String, text: Option<String> },
    /// `style`: None if the text did not change.
    Publish { word: String, style: Option<Style>, is_direct: bool },
    Shown(String),
    Remove(String),
}

/// A style is now what others receive.
struct Publication {
    word: String,
    style: Option<Style>,
    publications: Vec<(i64, Millis)>,
}

pub struct WorldStyles {
    list: Vec<WorldStyle>,
    shown: usize,
    /// The word of the style given to who asks for none.
    served: String,
    /// Another one after each change of what the window shows.
    pub version: u64,
    world: Arc<World>,
    tiles: Arc<Tiles>,
    /// The draft on screen is not written yet.
    is_dirty: bool,
    /// The undo step being made while the mouse is held.
    gesture: Option<&'static str>,
    to_write: Option<Sender<Write>>,
    /// One answer for each.
    written: Receiver<Result<Option<Publication>, String>>,
    waiting: usize,
    writer: Option<JoinHandle<()>>,
}

fn read(text: &str, word: &str) -> Style {
    let (style, errors) = Style::parse(text);
    errors.iter().for_each(|error| log::warn!("style {word}: {error}"));
    style
}

impl WorldStyles {
    pub fn open(world: &Arc<World>, tiles: &Arc<Tiles>, ctx: &egui::Context) -> store::Result<WorldStyles> {
        let snapshot = world.read()?;
        let mut list: Vec<WorldStyle> = map::built_in_styles().map(|(word, style)| WorldStyle::new(word, Some(style), None)).into();
        for stored in snapshot.styles()? {
            let at = list.iter().position(|style| style.word == stored.word).unwrap_or_else(|| {
                list.push(WorldStyle::new(&stored.word, None, None));
                list.len() - 1
            });
            if let Some(&(number, _)) = stored.publications.last() {
                list[at].published = snapshot.publication(number)?.map(|text| read(&text, &stored.word));
            }
            list[at].draft = stored.draft.map(|text| read(&text, &stored.word));
            list[at].publications = stored.publications;
        }
        list.retain(|style| style.published.is_some() || style.draft.is_some());
        let served = tiles.styles().swap_remove(0).0;
        let shown = snapshot.shown_style()?.unwrap_or_else(|| served.clone());
        let shown = list.iter().position(|style| style.word == shown).unwrap_or(0);
        drop(snapshot);
        tiles.show_style(Some(list[shown].style().clone()));

        let (to_write, asked) = channel::<Write>();
        let (tell, written) = channel();
        let writer = std::thread::spawn({
            let (world, tiles, ctx) = (world.clone(), tiles.clone(), ctx.clone());
            move || {
                for write in asked {
                    let result = perform(&world, &tiles, write).map_err(|e| tr!("The style could not be saved: {error}", error = e));
                    if let Err(e) = &result {
                        log::error!("{e}");
                    }
                    let _ = tell.send(result);
                    ctx.request_repaint();
                }
            }
        });
        let (world, tiles) = (world.clone(), tiles.clone());
        Ok(WorldStyles { list, shown, served, version: 0, world, tiles, is_dirty: false, gesture: None, to_write: Some(to_write), written, waiting: 0, writer: Some(writer) })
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
        self.list.iter().find(|style| style.word == self.served).unwrap_or(&self.list[0])
    }

    /// One undo step, or a part of the last one if it has the same name and the mouse was not released since.
    pub fn edit(&mut self, step: &'static str, change: impl FnOnce(&mut Style)) {
        let before = self.style().clone();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let shown = &mut self.list[self.shown];
        if self.gesture != Some(step) {
            shown.undo.push(before);
            if shown.undo.len() > UNDO_STEPS {
                shown.undo.remove(0);
            }
        }
        shown.redo.clear();
        self.gesture = Some(step);
        self.set_draft(after);
    }

    fn set_draft(&mut self, style: Style) {
        self.tiles.show_style(Some(style.clone()));
        let shown = &mut self.list[self.shown];
        shown.draft = (shown.published.as_ref() != Some(&style)).then_some(style);
        self.is_dirty = true;
        self.version += 1;
    }

    pub fn can_undo(&self) -> bool {
        !self.shown().undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.shown().redo.is_empty()
    }

    pub fn undo(&mut self) {
        let now = self.style().clone();
        let shown = &mut self.list[self.shown];
        if let Some(before) = shown.undo.pop() {
            shown.redo.push(now);
            self.gesture = None;
            self.set_draft(before);
        }
    }

    pub fn redo(&mut self) {
        let now = self.style().clone();
        let shown = &mut self.list[self.shown];
        if let Some(after) = shown.redo.pop() {
            shown.undo.push(now);
            self.gesture = None;
            self.set_draft(after);
        }
    }

    /// Back to what others receive; a style they never received leaves.
    pub fn discard(&mut self) {
        if let Some(published) = self.shown().published.clone() {
            self.edit("Discard Changes", |style| *style = published);
            return;
        }
        let removed = self.list.remove(self.shown);
        self.is_dirty = false;
        self.write(Write::Remove(removed.word));
        self.shown = self.list.iter().position(|style| style.word == self.served).unwrap_or(0);
        self.show();
    }

    /// A publication becomes the draft; None: what the program came with.
    pub fn take_back(&mut self, number: Option<i64>) -> store::Result<()> {
        let word = self.shown().word.clone();
        let style = match number {
            Some(number) => self.world.read()?.publication(number)?.map(|text| read(&text, &word)),
            None => map::built_in_styles().into_iter().find(|style| style.0 == word).map(|style| style.1),
        };
        if let Some(older) = style {
            self.edit("Publications", |style| *style = older);
        }
        Ok(())
    }

    pub fn choose(&mut self, at: usize) {
        if at != self.shown && at < self.list.len() {
            self.write_draft();
            self.shown = at;
            self.show();
        }
    }

    fn show(&mut self) {
        self.gesture = None;
        self.version += 1;
        self.tiles.show_style(Some(self.style().clone()));
        self.write(Write::Shown(self.shown().word.clone()));
    }

    /// The first of `Atlas`, `Atlas 2`, `Atlas 3`… that no style has.
    pub fn free_name(&self, name: &str) -> String {
        let is_free = |name: &String| !self.list.iter().any(|style| style.style().name == *name);
        std::iter::once(name.to_string()).chain((2..).map(|number| format!("{name} {number}"))).find(is_free).expect("numbers have no end")
    }

    /// Adds a draft and shows it.
    pub fn add(&mut self, mut style: Style) {
        style.name = self.free_name(if style.name.trim().is_empty() { tr!("Style") } else { style.name.trim() });
        let word = map::style_word(&style.name);
        let is_free = |word: &String| !self.list.iter().any(|style| style.word == *word);
        let word = std::iter::once(word.clone()).chain((2..).map(|number| format!("{word}-{number}"))).find(is_free).expect("numbers have no end");
        self.list.push(WorldStyle::new(&word, None, Some(style)));
        self.choose(self.list.len() - 1);
        self.is_dirty = true;
    }

    /// Others receive it from now on, once it is in the world file.
    pub fn publish(&mut self, is_direct: bool) {
        self.is_dirty = false;
        let shown = self.shown();
        if shown.draft.is_some() || !self.is_served() {
            self.write(Write::Publish { word: shown.word.clone(), style: shown.draft.clone(), is_direct });
        }
    }

    fn write(&mut self, write: Write) {
        if self.to_write.as_ref().is_some_and(|writer| writer.send(write).is_ok()) {
            self.waiting += 1;
        }
    }

    fn write_draft(&mut self) {
        if std::mem::take(&mut self.is_dirty) {
            let shown = self.shown();
            self.write(Write::Draft { word: shown.word.clone(), text: shown.draft.as_ref().map(Style::to_string) });
        }
    }

    /// At each frame. `is_direct`: changes are published without being asked. Gives what went wrong.
    pub fn follow(&mut self, is_mouse_held: bool, is_direct: bool) -> Option<String> {
        let mut problem = None;
        while let Ok(written) = self.written.try_recv() {
            self.waiting -= 1;
            match written {
                Ok(Some(publication)) => self.receive(publication),
                Ok(None) => {}
                Err(e) => problem = Some(e),
            }
        }
        if !is_mouse_held {
            self.gesture = None;
            if is_direct && self.is_dirty { self.publish(true) } else { self.write_draft() }
        }
        problem
    }

    fn receive(&mut self, publication: Publication) {
        self.served = publication.word;
        if let Some(style) = self.list.iter_mut().find(|style| style.word == self.served) {
            style.publications = publication.publications;
            style.published = publication.style.or(style.published.take());
            // it may have been changed again meanwhile
            if style.draft == style.published {
                style.draft = None;
            }
        }
    }

    pub fn is_settled(&self) -> bool {
        self.waiting == 0 && !self.is_dirty
    }
}

/// Waits for the world file: not for the window's thread.
impl Drop for WorldStyles {
    fn drop(&mut self) {
        self.write_draft();
        self.to_write = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn perform(world: &World, tiles: &Tiles, write: Write) -> store::Result<Option<Publication>> {
    let mut edit = world.write()?;
    match write {
        Write::Draft { word, text } => edit.set_style_draft(&word, text.as_deref())?,
        Write::Shown(word) => edit.set_shown_style(&word)?,
        Write::Remove(word) => edit.remove_style(&word)?,
        Write::Publish { word, style, is_direct } => {
            edit.publish_style(&word, style.as_ref().map(Style::to_string).as_deref(), is_direct)?;
            edit.commit()?;
            tiles.world_changed()?;
            let publications = world.read()?.styles()?.into_iter().find(|stored| stored.word == word).map(|stored| stored.publications).unwrap_or_default();
            return Ok(Some(Publication { word, style, publications }));
        }
    }
    edit.commit()?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use map::style::Colour;
    use map::{Fonts, Icons};
    use store::{Base, NewWorld};

    fn open(world: &Arc<World>) -> (WorldStyles, Arc<Tiles>) {
        let tiles = Arc::new(Tiles::new(world.clone(), None, Fonts::new(), Icons::default()).unwrap());
        (WorldStyles::open(world, &tiles, &egui::Context::default()).unwrap(), tiles)
    }

    fn settle(styles: &mut WorldStyles, is_direct: bool) {
        while !styles.is_settled() {
            assert_eq!(styles.follow(false, is_direct), None);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn paint(level: u8) -> impl FnOnce(&mut Style) {
        move |style| style.land = Colour::exact([level; 3])
    }

    #[test]
    fn drafts_last_and_only_publications_are_served() {
        let directory = tempfile::tempdir().unwrap();
        let world = Arc::new(World::create(&directory.path().join("w.landleft"), &NewWorld { name: "W", base: Base::Land, owner: "o" }).unwrap());
        let (mut styles, tiles) = open(&world);
        let served = |tiles: &Tiles, word: &str| tiles.style(word).map(|style| style.land.clone());
        assert_eq!(styles.all().iter().map(|style| style.word.as_str()).collect::<Vec<_>>(), ["atlas", "chart", "night"]);

        // a point that is dragged is one step, until the mouse is released
        (1..5).for_each(|level| styles.edit("Land", paint(level)));
        styles.follow(false, false);
        styles.edit("Land", paint(9));
        styles.undo();
        assert_eq!(styles.style().land, Colour::exact([4; 3]));
        styles.undo();
        assert!(!styles.can_undo() && styles.shown().draft.is_none() && styles.style() == &Style::atlas());
        styles.redo();
        settle(&mut styles, false);
        assert_eq!(served(&tiles, "atlas"), Some(Style::atlas().land));
        drop((styles, tiles));

        let (mut styles, tiles) = open(&world);
        assert_eq!((&styles.style().land, served(&tiles, "atlas")), (&Colour::exact([4; 3]), Some(Style::atlas().land)));
        styles.publish(false);
        settle(&mut styles, false);
        assert!(styles.shown().draft.is_none() && served(&tiles, "atlas") == Some(Colour::exact([4; 3])));
        // an older one comes back as a draft, and changing one's mind leaves nothing
        styles.take_back(None).unwrap();
        assert!(styles.style() == &Style::atlas() && styles.shown().draft.is_some());
        styles.discard();
        assert!(styles.shown().draft.is_none() && styles.can_undo());

        // a new one: nobody else knows of it until it is published
        let mut mine = styles.style().clone();
        mine.name = "Atlas".into();
        styles.add(mine);
        settle(&mut styles, false);
        assert_eq!((styles.style().name.as_str(), styles.shown().word.as_str()), ("Atlas 2", "atlas-2"));
        assert!(served(&tiles, "atlas-2").is_none() && !styles.is_served());
        styles.discard();
        settle(&mut styles, false);
        assert!(styles.all().len() == 3 && styles.is_served() && world.read().unwrap().styles().unwrap().len() == 1);

        // published without being asked
        styles.edit("Land", paint(7));
        styles.edit("Land", paint(8));
        settle(&mut styles, true);
        assert_eq!(served(&tiles, "atlas"), Some(Colour::exact([8; 3])));
        styles.choose(2);
        styles.publish(true);
        settle(&mut styles, true);
        assert_eq!((tiles.styles()[0].0.as_str(), styles.all()[0].publications.len()), ("night", 2));
    }
}
