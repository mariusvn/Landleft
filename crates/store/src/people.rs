//! Who may use a world. Passwords and tokens arrive here already hashed.

use crate::edit::Edit;
use crate::query::Db;
use crate::types::{now, Millis};
use crate::{Error, Result};
use rusqlite::Row;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Everything, users included.
    Owner,
    /// Reads and uploads.
    Editor,
    /// Reads.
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

    pub fn may_upload(self) -> bool {
        self != Role::Viewer
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub role: Role,
    /// Hash; None: no password was set.
    pub password: Option<String>,
    pub disabled: bool,
    pub created: Millis,
    pub last_visit: Option<Millis>,
}

pub struct NewUser<'a> {
    pub name: &'a str,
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

const USERS: &str = "SELECT u.id, u.name, u.role, u.password, u.disabled, u.created, u.last_visit";

fn user(row: &Row) -> Result<User> {
    let role = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
    let role = Role::ALL.into_iter().find(|known| known.code() == role).ok_or_else(|| Error::Damaged(format!("role {role}")))?;
    Ok(User { id: row.get(0)?, name: row.get(1)?, role, password: row.get(3)?, disabled: row.get(4)?, created: row.get(5)?, last_visit: row.get(6)? })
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
        self.first(&format!("{USERS}, t.purpose FROM token t JOIN user u ON u.id = t.user WHERE t.hash=?"), [hash], |row| Ok(Token { user: user(row)?, purpose: row.get(7)? }))
    }
}

impl Edit<'_> {
    pub fn add_user(&mut self, new: &NewUser) -> Result<i64> {
        if self.user_named(new.name)?.is_some() {
            return Err(Error::UserExists(new.name.into()));
        }
        self.0.execute("INSERT INTO user(name, role, password, created) VALUES(?, ?, ?, ?)", (new.name, new.role.code(), new.password, now()))?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn set_role(&mut self, user: i64, role: Role) -> Result<()> {
        self.0.execute("UPDATE user SET role=? WHERE id=?", (role.code(), user))?;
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
