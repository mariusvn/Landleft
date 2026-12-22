use crate::edit::Edit;
use crate::people::Role;
use crate::query::Db;
use crate::types::{now, Revision};
use crate::{dictionary, restore, saved_view, schema, styles, Error, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Read connections kept ready between two requests.
const IDLE_READERS: usize = 8;
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Those that older worlds receive when they are opened.
const LATER_TABLES: [&str; 4] = [styles::TABLES, dictionary::TABLES, saved_view::TABLES, restore::TABLES];

/// How SQLite can undo what was not committed.
pub(crate) enum Journal {
    /// New pages are written apart, then copied: readers and the writer do not wait for each other. The normal one.
    Wal,
    /// Old pages are put aside: filling an empty file costs almost nothing more than the file, but nobody reads meanwhile.
    Rollback,
}

/// What covers the world before anything is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Base {
    Ocean,
    Land,
}

impl Base {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Base::Ocean => "ocean",
            Base::Land => "land",
        }
    }
}

pub struct NewWorld<'a> {
    pub name: &'a str,
    pub base: Base,
    /// Name of its first user, who owns it. No password until one is set.
    pub owner: &'a str,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub name: String,
    pub base: Base,
    /// Whose data these are, and their licence, as their readers see them. Empty: not said, see `Db::credit`.
    pub credit: String,
    pub licence: String,
    /// Where a first visit starts: zoom, latitude, longitude. None: around what is drawn.
    pub first_view: Option<[f64; 3]>,
    /// What an editor may download at once: square degrees, and nodes. None: as on openstreetmap.org.
    pub largest_area: Option<f64>,
    pub most_nodes: Option<u32>,
}

/// An open world file. Shared between threads: any number of `Snapshot`s at once, one `Edit` at a time.
pub struct World {
    path: PathBuf,
    id: String,
    // closed first: only a connection that writes, if it is the last one, puts the journal back into the file
    readers: Mutex<Vec<Db>>,
    writer: Mutex<Db>,
}

/// A poisoned lock only means that a thread panicked: its transaction is rolled back before the next one starts.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn connect(path: &Path, flags: OpenFlags, cache_kib: u32) -> Result<Db> {
    let connection = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // another program (an import from the command line) may be writing
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.set_prepared_statement_cache_capacity(64);
    // FULL: an upload the editor was told about survives a power cut
    connection.execute_batch(&format!("PRAGMA synchronous=FULL; PRAGMA cache_size=-{cache_kib};"))?;
    Ok(Db(connection))
}

impl World {
    /// Makes a new file; never touches one that exists.
    pub fn create(path: &Path, new: &NewWorld) -> Result<World> {
        std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Error::AlreadyExists(path.into()),
            _ => Error::Io(e),
        })?;
        let made = World::fill(path, new);
        if made.is_err() {
            let _ = std::fs::remove_file(path);
        }
        made?;
        World::open(path)
    }

    fn fill(path: &Path, new: &NewWorld) -> Result<()> {
        let db = Connection::open(path)?;
        db.execute_batch(&format!(
            "PRAGMA page_size=8192; PRAGMA journal_mode=WAL; BEGIN; PRAGMA application_id={}; PRAGMA user_version={}; {} {} {} {}",
            schema::APPLICATION_ID,
            schema::VERSION,
            schema::TABLES,
            schema::NODE_SQUARE_INDEX,
            schema::SHAPE_OBJECT_INDEX,
            LATER_TABLES.concat()
        ))?;
        let mut setting = db.prepare("INSERT INTO setting VALUES(?, ?)")?;
        setting.execute(("name", new.name))?;
        setting.execute(("base", new.base.code()))?;
        db.execute("INSERT INTO setting VALUES('id', lower(hex(randomblob(16))))", [])?;
        for total in ["nodes", "ways", "relations"] {
            setting.execute((total, 0))?;
        }
        drop(setting);
        db.execute("INSERT INTO user(name, role, created) VALUES(?, ?, ?)", (new.owner, Role::Owner.code(), now()))?;
        db.execute_batch("COMMIT")?;
        Ok(())
    }

    pub fn open(path: &Path) -> Result<World> {
        let db = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE, 65536).map_err(|e| if path.exists() { not_a_world(e, path) } else { e })?;
        let header = |name: &str| db.0.pragma_query_value(None, name, |row| row.get::<_, i32>(0)).map_err(|e| not_a_world(e.into(), path));
        if header("application_id")? != schema::APPLICATION_ID {
            return Err(Error::NotAWorld(path.into()));
        }
        // the first version of the file: nothing older to convert yet
        if header("user_version")? > schema::VERSION {
            return Err(Error::TooNew(path.into()));
        }
        let world = World { path: path.into(), id: db.setting("id")?, writer: Mutex::new(db), readers: Mutex::new(Vec::new()) };
        // an import that was cut short leaves the other journal
        world.set_journal(Journal::Wal)?;
        lock(&world.writer).0.execute_batch(&LATER_TABLES.concat())?;
        Ok(world)
    }

    /// Returns false, and changes nothing, while a snapshot is open.
    pub(crate) fn set_journal(&self, journal: Journal) -> Result<bool> {
        let writer = lock(&self.writer);
        // SQLite wants to be alone, idle readers included
        lock(&self.readers).clear();
        let name = match journal {
            Journal::Wal => "wal",
            Journal::Rollback => "delete",
        };
        writer.0.busy_timeout(Duration::ZERO)?;
        let set = writer.0.pragma_update_and_check(None, "journal_mode", name, |row| row.get::<_, String>(0));
        if matches!(journal, Journal::Wal) {
            // gives the room of a large journal back; if someone is still reading, SQLite does it later
            let _ = writer.0.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        }
        writer.0.busy_timeout(BUSY_TIMEOUT)?;
        match set {
            Ok(now) => Ok(now == name),
            Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Tells this world from all others, whatever its name, its file or the address where it is served. Copies share it.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Copies the world as it is now into a new file; editors may go on meanwhile. `separate`: the copy gets this name and is
    /// another world for editors, which will not mix the data of the two; otherwise it is the same one, put aside.
    pub fn duplicate(&self, to: &Path, separate: Option<&str>) -> Result<()> {
        if to.exists() {
            return Err(Error::AlreadyExists(to.into()));
        }
        // under another name until it is whole
        let mut partial = to.as_os_str().to_owned();
        partial.push(".part");
        let partial = PathBuf::from(partial);
        let copy = || -> Result<()> {
            let _ = std::fs::remove_file(&partial);
            // SQLite makes this copy outside any transaction
            connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY, 16384)?.0.execute("VACUUM INTO ?", [partial.to_string_lossy()])?;
            if let Some(name) = separate {
                let copy = Connection::open(&partial)?;
                copy.execute_batch("BEGIN")?;
                copy.execute("UPDATE setting SET value=? WHERE name='name'", [name])?;
                copy.execute("UPDATE setting SET value=lower(hex(randomblob(16))) WHERE name='id'", [])?;
                copy.execute_batch("COMMIT")?;
            }
            std::fs::File::options().write(true).open(&partial)?.sync_all()?;
            Ok(std::fs::rename(&partial, to)?)
        };
        let copied = copy();
        if copied.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        copied
    }

    /// The world as it is now, whatever is uploaded while it is being read. Keep it for one answer, not for hours: the
    /// file cannot shrink its journal while one is held.
    pub fn read(&self) -> Result<Snapshot<'_>> {
        let idle = lock(&self.readers).pop();
        let db = match idle {
            Some(db) => db,
            None => connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY, 16384)?,
        };
        db.0.execute_batch("BEGIN")?;
        // SQLite takes the picture at the first read, not at BEGIN
        let revision = db.current_revision()?;
        Ok(Snapshot { world: self, db: Some(db), revision })
    }

    /// Starts the only transaction that writes; waits for the one in progress.
    pub fn write(&self) -> Result<Edit<'_>> {
        Edit::begin(lock(&self.writer))
    }
}

fn not_a_world(e: Error, path: &Path) -> Error {
    match e {
        Error::Sqlite(rusqlite::Error::SqliteFailure(failure, _)) if failure.code == rusqlite::ErrorCode::NotADatabase => Error::NotAWorld(path.into()),
        e => e,
    }
}

/// See `World::read`. Its queries are those of `Db`.
pub struct Snapshot<'w> {
    world: &'w World,
    /// Always there until it is dropped.
    db: Option<Db>,
    /// The last upload it holds.
    pub revision: Revision,
}

impl std::ops::Deref for Snapshot<'_> {
    type Target = Db;
    fn deref(&self) -> &Db {
        self.db.as_ref().expect("held until dropped")
    }
}

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        let Some(db) = self.db.take() else { return };
        let mut readers = lock(&self.world.readers);
        if db.0.execute_batch("ROLLBACK").is_ok() && readers.len() < IDLE_READERS {
            readers.push(db);
        }
    }
}
