//! The icons a world has of its own, as SVG texts, under the names its styles give them.

use crate::edit::Edit;
use crate::query::Db;
use crate::Result;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
///
/// What a name draws never changes, so nothing that was drawn, kept or published with it does either. One that is removed is only no longer
/// offered: its name stays taken, and an older version of a style, or an undo, still finds it.
pub(crate) const TABLES: &str = "CREATE TABLE IF NOT EXISTS icon(name TEXT PRIMARY KEY, svg TEXT NOT NULL, is_removed INTEGER NOT NULL);";

impl Db {
    /// Those that are offered, by name.
    pub fn icons(&self) -> Result<Vec<String>> {
        self.rows("SELECT name FROM icon WHERE NOT is_removed ORDER BY name", [], |row| Ok(row.get(0)?))
    }

    /// Also those that were removed.
    pub fn icon_names(&self) -> Result<Vec<String>> {
        self.rows("SELECT name FROM icon", [], |row| Ok(row.get(0)?))
    }

    pub fn icon(&self, name: &str) -> Result<Option<String>> {
        self.first("SELECT svg FROM icon WHERE name=?", [name], |row| Ok(row.get(0)?))
    }

    /// The name of the one that is this very text, removed or not.
    pub fn icon_with(&self, svg: &str) -> Result<Option<String>> {
        self.first("SELECT name FROM icon WHERE svg=?", [svg], |row| Ok(row.get(0)?))
    }

    /// The texts of the drafts and of all the publications that hold these letters.
    pub fn styles_with(&self, letters: &str) -> Result<Vec<String>> {
        let texts = "SELECT draft FROM style WHERE instr(draft, ?1) UNION ALL SELECT text FROM style_publication WHERE instr(text, ?1)";
        self.rows(texts, [letters], |row| Ok(row.get(0)?))
    }
}

impl Edit<'_> {
    /// Under a name that no other ever had.
    pub fn add_icon(&mut self, name: &str, svg: &str) -> Result<()> {
        self.0.execute("INSERT INTO icon VALUES(?, ?, 0)", (name, svg))?;
        Ok(())
    }

    pub fn set_icon_removed(&mut self, name: &str, is_removed: bool) -> Result<()> {
        self.0.execute("UPDATE icon SET is_removed=? WHERE name=?", (is_removed, name))?;
        Ok(())
    }
}
