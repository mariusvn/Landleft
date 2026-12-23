//! The styles of a world, as text: what each one is while it is being worked on (its draft), and what was given to others
//! (its publications, all kept). The program's own styles are only here once someone changed them: `map::world_styles` adds
//! the others.

use crate::edit::Edit;
use crate::query::Db;
use crate::types::{now, Millis};
use crate::Result;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
///
/// `word`: the identity of a style, also its word in the addresses of tiles. `draft` is NULL when it is the last publication.
/// Numbers of publications are never given twice: the last one tells whether something was published. `style_writer`: who changed
/// a draft since its last publication.
pub(crate) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS style(word TEXT PRIMARY KEY, draft TEXT);
CREATE TABLE IF NOT EXISTS style_publication(
    number INTEGER PRIMARY KEY AUTOINCREMENT, style TEXT NOT NULL, at INTEGER NOT NULL, is_direct INTEGER NOT NULL, text TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS style_publication_style ON style_publication(style);
CREATE TABLE IF NOT EXISTS style_writer(style TEXT NOT NULL, user INTEGER NOT NULL, PRIMARY KEY(style, user)) WITHOUT ROWID;
";

/// Changes published one after the other, without being asked, within this time are one publication.
const ONE_SITTING: Millis = 10 * 60 * 1000;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StoredStyle {
    pub word: String,
    pub draft: Option<String>,
    /// Their numbers and dates, the oldest first.
    pub publications: Vec<(i64, Millis)>,
    /// Who changed the draft, by their `User::id`.
    pub writers: Vec<i64>,
}

/// Another one each time what is served changes.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Published {
    last_number: i64,
    /// The style given to who asks for none.
    pub usual: Option<String>,
}

impl Db {
    pub fn styles(&self) -> Result<Vec<StoredStyle>> {
        let styles = self.rows("SELECT word, draft FROM style ORDER BY rowid", [], |row| Ok(StoredStyle { word: row.get(0)?, draft: row.get(1)?, publications: vec![], writers: vec![] }))?;
        let with_lists = |style: StoredStyle| {
            let publications = self.rows("SELECT number, at FROM style_publication WHERE style=? ORDER BY number", [&style.word], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let writers = self.rows("SELECT user FROM style_writer WHERE style=? ORDER BY user", [&style.word], |row| Ok(row.get(0)?))?;
            Ok(StoredStyle { publications, writers, ..style })
        };
        styles.into_iter().map(with_lists).collect()
    }

    /// The word and the text of the last publication of each style that has one.
    pub fn published_styles(&self) -> Result<Vec<(String, String)>> {
        let last = "SELECT word, (SELECT text FROM style_publication WHERE style=word ORDER BY number DESC LIMIT 1) AS text FROM style WHERE text NOT NULL ORDER BY style.rowid";
        self.rows(last, [], |row| Ok((row.get(0)?, row.get(1)?)))
    }

    /// Costs nothing to read.
    pub fn published(&self) -> Result<Published> {
        let last_number = self.first("SELECT max(number) FROM style_publication", [], |row| Ok(row.get::<_, Option<i64>>(0)?))?.flatten().unwrap_or(0);
        Ok(Published { last_number, usual: self.style_setting("served_style")? })
    }

    /// The text of a publication, by its number.
    pub fn publication(&self, number: i64) -> Result<Option<String>> {
        self.first("SELECT text FROM style_publication WHERE number=?", [number], |row| Ok(row.get(0)?))
    }

    /// The one the window showed last.
    pub fn shown_style(&self) -> Result<Option<String>> {
        self.style_setting("shown_style")
    }

    fn style_setting(&self, name: &str) -> Result<Option<String>> {
        self.first("SELECT value FROM setting WHERE name=?", [name], |row| Ok(row.get(0)?))
    }
}

impl Edit<'_> {
    /// None: there is nothing to publish any more.
    pub fn set_style_draft(&mut self, word: &str, draft: Option<&str>) -> Result<()> {
        self.0.execute("INSERT INTO style VALUES(?, ?) ON CONFLICT(word) DO UPDATE SET draft=excluded.draft", (word, draft))?;
        if draft.is_none() {
            self.forget_style_writers(word)?;
        }
        Ok(())
    }

    /// The same, by `user`. True: whether there is a draft, or who changed it, is not what it was.
    pub fn write_style_draft(&mut self, user: i64, word: &str, draft: Option<&str>) -> Result<bool> {
        let had_draft = self.first("SELECT draft NOT NULL FROM style WHERE word=?", [word], |row| Ok(row.get(0)?))?.unwrap_or(false);
        if !had_draft {
            // of an older draft, published by a program that does not know of them
            self.forget_style_writers(word)?;
        }
        self.set_style_draft(word, draft)?;
        let is_new_writer = draft.is_some() && self.0.execute("INSERT OR IGNORE INTO style_writer VALUES(?, ?)", (word, user))? > 0;
        Ok(is_new_writer || had_draft != draft.is_some())
    }

    fn forget_style_writers(&mut self, word: &str) -> Result<()> {
        self.0.execute("DELETE FROM style_writer WHERE style=?", [word])?;
        Ok(())
    }

    /// Gives a style to others from now on, as the usual one; its draft is over. `is_direct`: nobody asked, each change is
    /// published. None: the text is the one that was last published.
    pub fn publish_style(&mut self, word: &str, text: Option<&str>, is_direct: bool) -> Result<()> {
        if let Some(text) = text {
            self.set_style_draft(word, None)?;
            let at = now();
            if is_direct {
                let last = "DELETE FROM style_publication WHERE number=(SELECT max(number) FROM style_publication WHERE style=?) AND is_direct AND at>?";
                self.0.execute(last, (word, at - ONE_SITTING))?;
            }
            self.0.execute("INSERT INTO style_publication(style, at, is_direct, text) VALUES(?, ?, ?, ?)", (word, at, is_direct, text))?;
        }
        self.set_style_setting("served_style", word)
    }

    pub fn set_shown_style(&mut self, word: &str) -> Result<()> {
        self.set_style_setting("shown_style", word)
    }

    /// One that was never published.
    pub fn remove_style(&mut self, word: &str) -> Result<()> {
        if self.0.execute("DELETE FROM style WHERE word=?1 AND NOT EXISTS(SELECT 1 FROM style_publication WHERE style=?1)", [word])? > 0 {
            self.forget_style_writers(word)?;
        }
        Ok(())
    }

    fn set_style_setting(&mut self, name: &str, word: &str) -> Result<()> {
        self.0.execute("INSERT INTO setting VALUES(?, ?) ON CONFLICT(name) DO UPDATE SET value=excluded.value", (name, word))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Base, NewWorld, World};

    #[test]
    fn publications_are_kept_and_drafts_are_not_published() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "W", base: Base::Land, owner: "o" }).unwrap();
        let edit = |change: &dyn Fn(&mut Edit)| {
            let mut edit = world.write().unwrap();
            change(&mut edit);
            edit.commit().unwrap();
        };
        let texts = || world.read().unwrap().published_styles().unwrap().into_iter().map(|style| style.1).collect::<Vec<_>>();
        let nothing = world.read().unwrap().published().unwrap();
        edit(&|edit| edit.set_style_draft("mine", Some("one")).unwrap());
        assert_eq!((texts(), world.read().unwrap().published().unwrap()), (vec![], nothing));
        edit(&|edit| edit.publish_style("mine", Some("one"), false).unwrap());
        edit(&|edit| edit.set_style_draft("mine", Some("two")).unwrap());
        assert_eq!(texts(), ["one"]);
        // each change of a sitting replaces the one before, and is seen; what was published on purpose stays
        for text in ["two", "three", "four"] {
            let before = world.read().unwrap().published().unwrap();
            edit(&|edit| edit.publish_style("mine", Some(text), true).unwrap());
            assert_ne!(world.read().unwrap().published().unwrap(), before);
        }
        let stored = world.read().unwrap().styles().unwrap().swap_remove(0);
        assert_eq!((texts(), stored.draft, stored.publications.len()), (vec!["four".to_string()], None, 2));
        assert_eq!(world.read().unwrap().publication(stored.publications[0].0).unwrap().as_deref(), Some("one"));
        // who worked on a draft is known until it is published
        edit(&|edit| assert!(edit.write_style_draft(1, "mine", Some("five")).unwrap() && edit.write_style_draft(7, "mine", Some("six")).unwrap()));
        edit(&|edit| assert!(!edit.write_style_draft(1, "mine", Some("seven")).unwrap()));
        assert_eq!(world.read().unwrap().styles().unwrap()[0].writers, [1, 7]);
        edit(&|edit| edit.publish_style("mine", Some("seven"), false).unwrap());
        assert!(world.read().unwrap().styles().unwrap()[0].writers.is_empty());
        // only what nobody ever got can go
        edit(&|edit| edit.set_style_draft("other", Some("x")).unwrap());
        edit(&|edit| ["mine", "other"].iter().for_each(|word| edit.remove_style(word).unwrap()));
        assert_eq!(world.read().unwrap().styles().unwrap().len(), 1);
        assert_eq!(world.read().unwrap().published().unwrap().usual.as_deref(), Some("mine"));
    }
}
