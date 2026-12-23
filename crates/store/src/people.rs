//! Who may use a world. Passwords and tokens arrive here already hashed.

use crate::edit::Edit;
use crate::query::Db;
use crate::types::{now, Millis};
use crate::{Error, Result};
use rusqlite::Row;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`. `Right::Map` is not there:
/// it is what tells an editor from a viewer, for the programs that only know roles.
pub(crate) const TABLES: &str = "CREATE TABLE IF NOT EXISTS user_right(user INTEGER, name TEXT, PRIMARY KEY(user, name)) WITHOUT ROWID;";

/// See `add_rights`.
pub(crate) const FIRST_RIGHTS: &str = "INSERT OR IGNORE INTO user_right SELECT id, 'lore' FROM user WHERE role='editor';";

/// To be called before `TABLES`: the editors of a world made before there were rights may write its lore. Only once, or it would
/// come back to those it was taken from.
pub(crate) fn add_rights(db: &Db) -> Result<()> {
    if db.first("SELECT 1 FROM sqlite_schema WHERE name='user_right'", [], |_| Ok(()))?.is_none() {
        db.0.execute_batch(&format!("BEGIN IMMEDIATE; {TABLES} {FIRST_RIGHTS} COMMIT"))?;
    }
    Ok(())
}

/// As the file and older programs know people. What a member may do is in `Rights`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Everything, users included.
    Owner,
    /// A member who may upload.
    Editor,
    /// A member who may not.
    Viewer,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Owner, Role::Editor, Role::Viewer];

    pub fn code(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Editor => "editor",
            Role::Viewer => "viewer",
        }
    }
}

/// What someone needs to change something. Everybody may look at everything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Right {
    /// Uploading from an editor.
    Map,
    /// Writing notes and documents.
    Lore,
    /// Styles, dictionary, saved views.
    Styles,
    /// Undoing a changeset, restore points.
    History,
    /// The world's properties, accounts, the server: for owners, it cannot be ticked.
    Ownership,
}

impl Right {
    /// Those a member may be given.
    pub const TICKS: [Right; 4] = [Right::Map, Right::Lore, Right::Styles, Right::History];

    pub fn word(self) -> &'static str {
        match self {
            Right::Map => "map",
            Right::Lore => "lore",
            Right::Styles => "styles",
            Right::History => "history",
            Right::Ownership => "ownership",
        }
    }
}

/// The ticks of a member, in the order of `Right::TICKS`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rights([bool; 4]);

impl Rights {
    pub const NONE: Rights = Rights([false; 4]);
    pub const ALL: Rights = Rights([true; 4]);
    /// Those of a new member: `Map` and `Lore`.
    pub const NEW: Rights = Rights([true, true, false, false]);

    pub fn has(self, right: Right) -> bool {
        self.0.get(right as usize).copied().unwrap_or(false)
    }

    pub fn with(mut self, right: Right, is_ticked: bool) -> Rights {
        if let Some(tick) = self.0.get_mut(right as usize) {
            *tick = is_ticked;
        }
        self
    }

    /// Of a member who has them.
    pub fn role(self) -> Role {
        if self.has(Right::Map) { Role::Editor } else { Role::Viewer }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub role: Role,
    /// An owner has them all. Who may do what is for `session::may` to say.
    pub rights: Rights,
    /// Hash; None: no password was set.
    pub password: Option<String>,
    pub disabled: bool,
    pub created: Millis,
    pub last_visit: Option<Millis>,
}

pub struct NewUser<'a> {
    pub name: &'a str,
    /// Gives the rights that go with it, see `Edit::set_role`.
    pub role: Role,
    pub password: Option<&'a str>,
}

/// What a secret given to a program opens. Only its hash is kept.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Token {
    pub user: User,
    /// Which program, or which way in ("oauth:rosm", "address"): the server's own words.
    pub purpose: String,
}

const USERS: &str = "SELECT u.id, u.name, u.role, u.password, u.disabled, u.created, u.last_visit, (SELECT group_concat(r.name) FROM user_right r WHERE r.user=u.id)";

fn user(row: &Row) -> Result<User> {
    let role = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
    let role = Role::ALL.into_iter().find(|known| known.code() == role).ok_or_else(|| Error::Damaged(format!("role {role}")))?;
    let ticked = row.get::<_, Option<String>>(7)?.unwrap_or_default();
    let may = |right: Right| match (role, right) {
        (Role::Owner, _) => true,
        (_, Right::Map) => role == Role::Editor,
        _ => ticked.split(',').any(|word| word == right.word()),
    };
    let rights = Right::TICKS.into_iter().fold(Rights::NONE, |rights, right| rights.with(right, may(right)));
    Ok(User { id: row.get(0)?, name: row.get(1)?, role, rights, password: row.get(3)?, disabled: row.get(4)?, created: row.get(5)?, last_visit: row.get(6)? })
}

impl Db {
    /// In the order they were added: the first is the one who made the world.
    pub fn users(&self) -> Result<Vec<User>> {
        self.rows(&format!("{USERS} FROM user u ORDER BY u.id"), [], user)
    }

    pub fn user(&self, id: i64) -> Result<Option<User>> {
        self.first(&format!("{USERS} FROM user u WHERE u.id=?"), [id], user)
    }

    /// Upper and lower case are the same name.
    pub fn user_named(&self, name: &str) -> Result<Option<User>> {
        self.first(&format!("{USERS} FROM user u WHERE u.name=?"), [name], user)
    }

    /// The tokens of a user, oldest first: their hash, purpose and when they were made.
    pub fn tokens_of(&self, user: i64) -> Result<Vec<(Vec<u8>, String, Millis)>> {
        self.rows("SELECT hash, purpose, created FROM token WHERE user=? ORDER BY created", [user], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
    }

    pub fn token(&self, hash: &[u8]) -> Result<Option<Token>> {
        self.first(&format!("{USERS}, t.purpose FROM token t JOIN user u ON u.id = t.user WHERE t.hash=?"), [hash], |row| Ok(Token { user: user(row)?, purpose: row.get(8)? }))
    }
}

impl Edit<'_> {
    pub fn add_user(&mut self, new: &NewUser) -> Result<i64> {
        if self.user_named(new.name)?.is_some() {
            return Err(Error::UserExists(new.name.into()));
        }
        self.0.execute("INSERT INTO user(name, role, password, created) VALUES(?, ?, ?, ?)", (new.name, new.role.code(), new.password, now()))?;
        let user = self.0.last_insert_rowid();
        self.set_role(user, new.role)?;
        Ok(user)
    }

    /// With the rights that go with it: an editor gets those of a new member, a viewer none.
    pub fn set_role(&mut self, user: i64, role: Role) -> Result<()> {
        self.write_rights(user, role, if role == Role::Editor { Rights::NEW } else { Rights::NONE })
    }

    /// Makes them a member who may do this and nothing else.
    pub fn set_rights(&mut self, user: i64, rights: Rights) -> Result<()> {
        self.write_rights(user, rights.role(), rights)
    }

    fn write_rights(&mut self, user: i64, role: Role, rights: Rights) -> Result<()> {
        self.0.execute("UPDATE user SET role=? WHERE id=?", (role.code(), user))?;
        self.0.execute("DELETE FROM user_right WHERE user=?", [user])?;
        for right in Right::TICKS.into_iter().filter(|&right| right != Right::Map && rights.has(right)) {
            self.0.execute("INSERT INTO user_right VALUES(?, ?)", (user, right.word()))?;
        }
        self.check_owner()
    }

    /// Also takes back every token: whoever knew the old password is out.
    pub fn set_password(&mut self, user: i64, hash: Option<&str>) -> Result<()> {
        self.0.execute("UPDATE user SET password=? WHERE id=?", (hash, user))?;
        self.remove_tokens_of(user)
    }

    /// A user is never deleted, so that history keeps its author.
    pub fn set_disabled(&mut self, user: i64, disabled: bool) -> Result<()> {
        self.0.execute("UPDATE user SET disabled=? WHERE id=?", (disabled, user))?;
        if disabled {
            self.check_owner()?;
            self.remove_tokens_of(user)?;
        }
        Ok(())
    }

    /// After the change: its error must keep it from being committed.
    fn check_owner(&self) -> Result<()> {
        if self.users()?.iter().any(|user| user.role == Role::Owner && !user.disabled) { Ok(()) } else { Err(Error::LastOwner) }
    }

    pub fn visited(&mut self, user: i64) -> Result<()> {
        self.0.execute("UPDATE user SET last_visit=? WHERE id=?", (now(), user))?;
        Ok(())
    }

    pub fn add_token(&mut self, hash: &[u8], user: i64, purpose: &str) -> Result<()> {
        self.0.execute("INSERT INTO token VALUES(?, ?, ?, ?)", (hash, user, purpose, now()))?;
        Ok(())
    }

    pub fn remove_token(&mut self, hash: &[u8]) -> Result<()> {
        self.0.execute("DELETE FROM token WHERE hash=?", [hash])?;
        Ok(())
    }

    fn remove_tokens_of(&mut self, user: i64) -> Result<()> {
        self.0.execute("DELETE FROM token WHERE user=?", [user])?;
        Ok(())
    }
}
