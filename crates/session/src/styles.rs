//! The styles of a world: what others receive, and what is being made of them. A draft is only changed live, see
//! `DocumentKey::Draft`; the rest goes through the changes of this file.

use crate::host::{Change, Host, Question};
use crate::icons;
use crate::live::{DocumentKey, News, Shared};
use crate::right::Refusal;
use map::Style;
use std::collections::BTreeMap;
use store::{Db, Edit, Millis, Right, User};

#[derive(Clone, PartialEq, Debug)]
pub struct SharedStyle {
    /// Its identity, also its word in the addresses of tiles.
    pub word: String,
    /// What others receive. None: never published.
    pub published: Option<Style>,
    /// None: it is what was published. As it is in the world file, a moment after what is live.
    pub draft: Option<Style>,
    /// Numbers and dates, the oldest first.
    pub publications: Vec<(i64, Millis)>,
    /// The names of those who changed the draft since the last publication.
    pub writers: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Styles {
    pub all: Vec<SharedStyle>,
    /// The word of the style given to who asks for none.
    pub served: String,
    /// The one that the window of the host showed last.
    pub shown: Option<String>,
    /// The names of the icons that the world has of its own, but for those that were removed.
    pub icons: Vec<String>,
}

fn read(text: &str, word: &str) -> Style {
    let (style, errors) = Style::parse(text);
    errors.iter().for_each(|error| log::warn!("style {word}: {error}"));
    style
}

/// Those of the program, then those of the world.
pub fn styles_of(db: &Db) -> store::Result<Styles> {
    let new = |word: &str, published: Option<Style>| SharedStyle { word: word.into(), published, draft: None, publications: vec![], writers: vec![] };
    let mut all: Vec<SharedStyle> = map::built_in_styles().map(|(word, style)| new(word, Some(style))).into();
    let users = db.users()?;
    let mut published: BTreeMap<String, String> = db.published_styles()?.into_iter().collect();
    for stored in db.styles()? {
        let at = all.iter().position(|style| style.word == stored.word).unwrap_or_else(|| {
            all.push(new(&stored.word, None));
            all.len() - 1
        });
        let style = &mut all[at];
        if let Some(text) = published.remove(&stored.word) {
            style.published = Some(read(&text, &stored.word));
        }
        style.draft = stored.draft.map(|text| read(&text, &stored.word));
        style.publications = stored.publications;
        style.writers = users.iter().filter(|user| stored.writers.contains(&user.id)).map(|user| user.name.clone()).collect();
    }
    all.retain(|style| style.published.is_some() || style.draft.is_some());
    let usual = db.published()?.usual.filter(|usual| all.iter().any(|style| style.word == *usual && style.published.is_some()));
    Ok(Styles { served: usual.unwrap_or_else(|| all[0].word.clone()), shown: db.shown_style()?, icons: db.icons()?, all })
}

/// What a draft is made from: the one of the world file, else what was published.
pub(crate) fn read_draft(db: &Db, word: &str) -> store::Result<Option<Style>> {
    let style = styles_of(db)?.all.into_iter().find(|style| style.word == word);
    Ok(style.and_then(|style| style.draft.or(style.published)))
}

/// Writes what `user` made of a draft. True: there is now something to publish, or nothing any more, or by somebody else.
pub(crate) fn write_draft(edit: &mut Edit, word: &str, user: i64, entries: &BTreeMap<String, String>) -> store::Result<bool> {
    let published = edit.published_styles()?.into_iter().find(|style| style.0 == word).map(|style| read(&style.1, word));
    let published = published.or_else(|| map::built_in_styles().into_iter().find(|style| style.0 == word).map(|style| style.1));
    // one that was removed does not come back
    if published.is_none() && !edit.styles()?.iter().any(|style| style.word == word) {
        return Ok(false);
    }
    let style = Style::from_entries(entries);
    let draft = (published.as_ref() != Some(&style)).then(|| style.to_string());
    edit.write_style_draft(user, word, draft.as_deref())
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReadStyles;

impl Question for ReadStyles {
    type Answer = Styles;

    fn answer(self, host: &Host) -> Result<Styles, Refusal> {
        Ok(styles_of(&*host.world.read()?)?)
    }
}

/// One of `SharedStyle::publications`, by its number.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadPublication {
    pub number: i64,
}

impl Question for ReadPublication {
    type Answer = Option<Style>;

    fn answer(self, host: &Host) -> Result<Option<Style>, Refusal> {
        Ok(host.world.read()?.publication(self.number)?.map(|text| read(&text, "of a publication")))
    }
}

/// A new one, as a draft, under a name and a word that no other has. Gives its word.
#[derive(Clone, PartialEq, Debug)]
pub struct AddStyle {
    pub style: Style,
    /// The icons it brings from another world, by the names it gives them.
    pub drawings: Vec<(String, String)>,
}

impl Change for AddStyle {
    type Done = String;
    const RIGHT: Right = Right::Styles;

    fn prepare(self, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<AddStyle, Refusal> {
        let drawings = icons::prepare_all(&self.style, self.drawings, is_wanted)?;
        Ok(AddStyle { style: self.style, drawings })
    }

    fn make(self, edit: &mut Edit, by: &User) -> Result<String, Refusal> {
        let all = styles_of(edit)?.all;
        let mut style = self.style;
        icons::put_all(edit, &mut style, &self.drawings)?;
        style.name = free_name(&style.name, |name| !all.iter().any(|other| other.draft.as_ref().or(other.published.as_ref()).is_some_and(|other| other.name == name)));
        let word = map::style_word(&style.name);
        let is_free = |word: &String| !all.iter().any(|other| other.word == *word);
        let word = std::iter::once(word.clone()).chain((2..).map(|number| format!("{word}-{number}"))).find(is_free).expect("numbers have no end");
        edit.write_style_draft(by.id, &word, Some(&style.to_string()))?;
        Ok(word)
    }

    fn committed(host: &Host, _: &String) {
        // it may have brought icons
        host.map_changed();
        host.tell(News::ReadAgain(Shared::Styles));
    }
}

/// The first of `Atlas`, `Atlas 2`, `Atlas 3`… that is free.
pub fn free_name(name: &str, is_free: impl Fn(&str) -> bool) -> String {
    std::iter::once(name.to_string()).chain((2..).map(|number| format!("{name} {number}"))).find(|name| is_free(name)).expect("numbers have no end")
}

/// Others receive it from now on, also those who ask for no style.
#[derive(Clone, PartialEq, Debug)]
pub struct PublishStyle {
    pub word: String,
    /// As whoever publishes it sees it. None: what was last published.
    pub style: Option<Style>,
    /// Nobody asked: each change is published.
    pub is_direct: bool,
}

impl Change for PublishStyle {
    type Done = ();
    const RIGHT: Right = Right::Styles;

    fn make(self, edit: &mut Edit, by: &User) -> Result<(), Refusal> {
        let text = self.style.as_ref().map(Style::to_string);
        let stored = edit.styles()?.into_iter().find(|style| style.word == self.word);
        // one that was removed does not come back
        if stored.is_none() && !map::built_in_styles().iter().any(|style| style.0 == self.word) {
            return Err(Refusal::Gone);
        }
        // what somebody else changed too waits until somebody is asked
        if self.is_direct && text.is_some() && stored.as_ref().is_some_and(|stored| stored.writers.iter().any(|&writer| writer != by.id)) {
            return Ok(());
        }
        edit.publish_style(&self.word, text.as_deref(), self.is_direct)?;
        // what this window had not seen yet stays a draft
        if let Some(stored) = stored.filter(|stored| text.is_some() && stored.draft.is_some() && stored.draft != text) {
            edit.set_style_draft(&self.word, stored.draft.as_deref())?;
            for writer in stored.writers {
                edit.write_style_draft(writer, &self.word, stored.draft.as_deref())?;
            }
        }
        Ok(())
    }

    fn committed(host: &Host, _: &()) {
        host.map_changed();
        host.tell(News::ReadAgain(Shared::Styles));
    }
}

/// One that was never published leaves with its draft.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoveStyle {
    pub word: String,
}

impl Change for RemoveStyle {
    /// None: it was published, and stays.
    type Done = Option<String>;
    const RIGHT: Right = Right::Styles;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<Option<String>, Refusal> {
        edit.remove_style(&self.word)?;
        Ok((!edit.styles()?.iter().any(|style| style.word == self.word)).then_some(self.word))
    }

    fn committed(host: &Host, word: &Option<String>) {
        if let Some(word) = word {
            // another one may take this word
            host.forget(DocumentKey::Draft(word.clone()));
        }
        host.tell(News::ReadAgain(Shared::Styles));
    }
}

/// The one that the window of the host will show when the world opens. A guest has their own, and this is not asked from afar.
#[derive(Clone, PartialEq, Debug)]
pub struct ShowStyle {
    pub word: String,
}

impl Change for ShowStyle {
    type Done = ();
    const RIGHT: Right = Right::Styles;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        Ok(edit.set_shown_style(&self.word)?)
    }
}
