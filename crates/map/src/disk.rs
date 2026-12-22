//! Tiles kept on the disk from one run to the next, in one SQLite file for all worlds. Losing it costs nothing but time.
//!
//! A block of tiles is only kept, or found, by a program that sees the world at the very moment the file knows it: same
//! revision, made by the same upload. Before that moment moves on, the blocks that changed meanwhile are taken out. So a
//! world restored from an older copy, or open in two programs, never shows the tiles of another history.

use crate::view::blocks_touched;
use crate::{Block, Style};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::{Db, Revision, World};

/// `used`: hours since 1970. `ends`: where each tile ends in `files`, four bytes each.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS world(number INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, revision INTEGER NOT NULL, upload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS look(number INTEGER PRIMARY KEY AUTOINCREMENT, world INTEGER NOT NULL, name TEXT NOT NULL, style TEXT NOT NULL, UNIQUE(world, name));
CREATE TABLE IF NOT EXISTS block(
    number INTEGER PRIMARY KEY, look INTEGER NOT NULL, scale INTEGER NOT NULL, zoom INTEGER NOT NULL, x INTEGER NOT NULL, y INTEGER NOT NULL,
    used INTEGER NOT NULL, size INTEGER NOT NULL, ends BLOB NOT NULL, files BLOB NOT NULL, UNIQUE(look, zoom, x, y, scale));
CREATE INDEX IF NOT EXISTS block_used ON block(used, size);
";
/// To be changed with the tables: the file is then made again.
const VERSION: i32 = 1;

/// The state of a world: a revision and the upload that made it, since a restored world gives the same numbers again.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Moment {
    pub revision: Revision,
    pub upload: String,
}

impl Moment {
    fn of(db: &Db, revision: Revision) -> store::Result<Moment> {
        // before the first upload
        let upload = if revision == 0 { String::new() } else { db.revision_info(revision).map(|info| format!("{}/{}/{}", info.at, info.changeset, info.user))? };
        Ok(Moment { revision, upload })
    }

    pub fn now(db: &Db) -> store::Result<Moment> {
        Moment::of(db, db.current_revision()?)
    }

    /// Whether the world went through it.
    fn is_past_of(&self, db: &Db) -> store::Result<bool> {
        Ok(self.revision <= db.current_revision()? && Moment::of(db, self.revision).is_ok_and(|same| same == *self))
    }
}

/// All that decides what tiles look like, but the shapes: the text of a style, and a name that is another one when the
/// fonts, the icons, the world's base or this program change.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Look {
    pub name: String,
    pub text: String,
}

/// A block at a scale, seen with a look.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub look: &'a Look,
    pub block: Block,
    pub scale: u32,
}

pub struct Disk {
    world: String,
    reader: Mutex<Connection>,
    writer: Mutex<Writer>,
    /// Blocks read since the last time it was written down.
    read: Mutex<HashSet<i64>>,
}

struct Writer {
    connection: Connection,
    limit: u64,
    size: u64,
    /// By number of look.
    styles: HashMap<i64, Style>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn this_hour() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64 / 3600)
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    // another landleft may be writing
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-4096;")?;
    Ok(connection)
}

impl Disk {
    /// `limit`: bytes of tiles, all worlds together. A file that cannot be used is made again.
    pub fn open(path: &Path, limit: u64, world: &str) -> rusqlite::Result<Disk> {
        if let Some(folder) = path.parent() {
            // SQLite says it better than we would
            let _ = std::fs::create_dir_all(folder);
        }
        Disk::try_open(path, limit, world).or_else(|e| {
            log::warn!("{}: {e}; starting again", path.display());
            for end in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{end}", path.display()));
            }
            Disk::try_open(path, limit, world)
        })
    }

    fn try_open(path: &Path, limit: u64, world: &str) -> rusqlite::Result<Disk> {
        let connection = connect(path)?;
        let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != VERSION {
            // empty, or of another version of landleft
            connection.execute_batch(&format!("DROP TABLE IF EXISTS block; DROP TABLE IF EXISTS look; DROP TABLE IF EXISTS world; {TABLES} PRAGMA user_version={VERSION};"))?;
        }
        let size = connection.query_row("SELECT total(size) FROM block", [], |row| row.get::<_, f64>(0))? as u64;
        let writer = Writer { connection, limit, size, styles: HashMap::new() };
        Ok(Disk { world: world.to_string(), reader: Mutex::new(connect(path)?), writer: Mutex::new(writer), read: Mutex::default() })
    }

    /// Takes out what changed since the file was last right, and says what moment it now stands for.
    pub fn catch_up(&self, world: &World) -> store::Result<Moment> {
        let mut writer = lock(&self.writer);
        let Writer { connection, styles, size, .. } = &mut *writer;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // read once nobody else can move the file on: it is never ahead of what we see
        let db = world.read()?;
        let now = Moment::now(&db)?;
        let known = transaction
            .query_row("SELECT number, revision, upload FROM world WHERE id=?", [&self.world], |row| Ok((row.get::<_, i64>(0)?, Moment { revision: row.get(1)?, upload: row.get(2)? })))
            .optional()?;
        match known {
            None => {
                transaction.execute("INSERT INTO world(id, revision, upload) VALUES(?, ?, ?)", (&self.world, now.revision, &now.upload))?;
            }
            Some((_, before)) if before == now => return Ok(now),
            Some((number, before)) => {
                if before.is_past_of(&db)? {
                    let changes = db.redrawn_since(before.revision)?;
                    let mut looks = transaction.prepare("SELECT number, style FROM look WHERE world=?")?;
                    let looks: Vec<(i64, String)> = looks.query_map([number], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?;
                    let mut take_out = transaction.prepare("DELETE FROM block WHERE look=? AND zoom=? AND x BETWEEN ? AND ? AND y BETWEEN ? AND ? RETURNING size")?;
                    for (look, text) in looks {
                        let style = styles.entry(look).or_insert_with(|| Style::parse(&text).0);
                        for change in &changes {
                            for zoom in change.first_zoom..=change.last_zoom {
                                let (first, last) = blocks_touched(change.frame, zoom, style);
                                let freed = take_out.query_map((look, zoom, first.x, last.x, first.y, last.y), |row| row.get::<_, i64>(0))?;
                                *size = size.saturating_sub(freed.sum::<Result<i64, _>>()? as u64);
                            }
                        }
                    }
                } else {
                    log::info!("{} went back in time: its tiles are drawn again", world.path().display());
                    transaction.execute("DELETE FROM block WHERE look IN (SELECT number FROM look WHERE world=?)", [number])?;
                    *size = transaction.query_row("SELECT total(size) FROM block", [], |row| row.get::<_, f64>(0))? as u64;
                }
                transaction.execute("UPDATE world SET revision=?, upload=? WHERE number=?", (now.revision, &now.upload, number))?;
            }
        }
        transaction.commit()?;
        Ok(now)
    }

    /// The files of a block as it was at this moment, or only the one of a rank.
    pub fn find(&self, place: Place, moment: &Moment, rank: Option<usize>) -> rusqlite::Result<Option<Vec<Vec<u8>>>> {
        let reader = lock(&self.reader);
        let mut find = reader.prepare_cached(
            "SELECT b.number, b.used, b.ends FROM world w JOIN look l ON l.world=w.number JOIN block b ON b.look=l.number
            WHERE w.id=? AND w.revision=? AND w.upload=? AND l.name=? AND b.scale=? AND b.zoom=? AND b.x=? AND b.y=?",
        )?;
        let wanted = params![self.world, moment.revision, moment.upload, place.look.name, place.scale, place.block.zoom, place.block.x, place.block.y];
        let Some((number, used, ends)) = find.query_row(wanted, |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, Vec<u8>>(2)?))).optional()? else { return Ok(None) };
        let ends: Vec<usize> = ends.as_chunks::<4>().0.iter().map(|end| u32::from_le_bytes(*end) as usize).collect();
        let start = |rank: usize| if rank == 0 { 0 } else { ends[rank - 1] };
        let ranks = rank.map_or(0..ends.len(), |rank| rank..rank + 1);
        if ranks.is_empty() || ranks.end > ends.len() {
            return Ok(None);
        }
        let from = start(ranks.start);
        let mut read = reader.prepare_cached("SELECT substr(files, ?, ?) FROM block WHERE number=?")?;
        // taken out between the two: another program draws the same world
        let Some(files) = read.query_row((from as i64 + 1, (ends[ranks.end - 1] - from) as i64, number), |row| row.get::<_, Vec<u8>>(0)).optional()? else { return Ok(None) };
        if used < this_hour() {
            lock(&self.read).insert(number);
        }
        Ok(ranks.map(|rank| files.get(start(rank) - from..ends[rank] - from).map(<[u8]>::to_vec)).collect())
    }

    /// Keeps a block, unless the file has moved on, or `is_still_right` says no: it is asked when nobody can take out what is
    /// stale at the same time.
    pub fn keep(&self, place: Place, moment: &Moment, files: &[Vec<u8>], is_still_right: impl FnOnce() -> bool) -> rusqlite::Result<()> {
        let mut writer = lock(&self.writer);
        let Writer { connection, limit, size, .. } = &mut *writer;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let world: Option<i64> =
            transaction.query_row("SELECT number FROM world WHERE id=? AND revision=? AND upload=?", (&self.world, moment.revision, &moment.upload), |row| row.get(0)).optional()?;
        let Some(world) = world.filter(|_| is_still_right()) else { return Ok(()) };
        transaction.execute("INSERT OR IGNORE INTO look(world, name, style) VALUES(?, ?, ?)", (world, &place.look.name, &place.look.text))?;
        let look: i64 = transaction.query_row("SELECT number FROM look WHERE world=? AND name=?", (world, &place.look.name), |row| row.get(0))?;
        let mut end = 0u32;
        let ends: Vec<u8> = files
            .iter()
            .flat_map(|file| {
                end += file.len() as u32;
                end.to_le_bytes()
            })
            .collect();
        let hour = this_hour();
        let Block { zoom, x, y } = place.block;
        let before: Option<i64> = transaction.query_row("DELETE FROM block WHERE look=? AND scale=? AND zoom=? AND x=? AND y=? RETURNING size", (look, place.scale, zoom, x, y), |row| row.get(0)).optional()?;
        transaction.execute(
            "INSERT INTO block(look, scale, zoom, x, y, used, size, ends, files) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![look, place.scale, zoom, x, y, hour, end, ends, files.concat()],
        )?;
        for number in std::mem::take(&mut *lock(&self.read)) {
            transaction.prepare_cached("UPDATE block SET used=? WHERE number=?")?.execute((hour, number))?;
        }
        let mut total = size.saturating_sub(before.unwrap_or(0) as u64) + end as u64;
        if total > *limit {
            // counted again: another program may have added some
            total = transaction.query_row("SELECT total(size) FROM block", [], |row| row.get::<_, f64>(0))? as u64;
            let mut oldest = transaction.prepare("SELECT number, size FROM block ORDER BY used, number")?;
            let mut rows = oldest.query([])?;
            let mut leaving = Vec::new();
            // some room ahead, so that this is not done at each block
            while total > *limit / 10 * 9
                && let Some(row) = rows.next()?
            {
                leaving.push(row.get::<_, i64>(0)?);
                total = total.saturating_sub(row.get::<_, i64>(1)? as u64);
            }
            for number in leaving {
                transaction.prepare_cached("DELETE FROM block WHERE number=?")?.execute([number])?;
            }
            transaction.execute("DELETE FROM look WHERE number NOT IN (SELECT look FROM block)", [])?;
        }
        transaction.commit()?;
        *size = total;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Base, Data, NewWorld, Object};

    fn new_world(folder: &Path) -> World {
        World::create(&folder.join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "o" }).unwrap()
    }

    /// A tree, which shows from zoom 17.
    fn plant(world: &World, id: i64, lat: i32) {
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.begin_upload(changeset).unwrap();
        edit.save(&Object { id, version: 1, revision: 0, visible: true, tags: vec![("natural".into(), "tree".into())], data: Data::Node { lat, lon: 1000 } }).unwrap();
        edit.commit().unwrap();
    }

    const NORTH: Block = Block { zoom: 17, x: 8192, y: 8191 };
    const FAR: Block = Block { zoom: 17, x: 8192, y: 8000 };

    fn look() -> Look {
        Look { name: "atlas".into(), text: Style::atlas().to_string() }
    }

    fn files(size: usize) -> Vec<Vec<u8>> {
        (0..64).map(|rank| vec![rank as u8; size + rank]).collect()
    }

    #[test]
    fn only_what_changed_is_taken_out() {
        let folder = tempfile::tempdir().unwrap();
        let (world, look) = (new_world(folder.path()), look());
        let path = folder.path().join("cache/tiles.sqlite");
        let at = |block| Place { look: &look, block, scale: 1 };
        plant(&world, 1, 1000);
        let disk = Disk::open(&path, 1 << 20, world.id()).unwrap();
        let first = disk.catch_up(&world).unwrap();
        for block in [NORTH, FAR] {
            disk.keep(at(block), &first, &files(10), || true).unwrap();
        }
        disk.keep(Place { scale: 2, ..at(FAR) }, &first, &files(10), || false).unwrap();
        assert_eq!(disk.find(at(NORTH), &first, None).unwrap(), Some(files(10)));
        assert_eq!(disk.find(at(NORTH), &first, Some(5)).unwrap(), Some(vec![files(10)[5].clone()]));
        assert_eq!(disk.find(Place { scale: 2, ..at(FAR) }, &first, None).unwrap(), None);
        assert_eq!(disk.find(at(NORTH), &first, Some(64)).unwrap(), None);
        drop(disk);

        // edited while nobody looks after the tiles
        plant(&world, 2, 2000);
        let disk = Disk::open(&path, 1 << 20, world.id()).unwrap();
        assert_eq!(lock(&disk.writer).size, 2 * files(10).concat().len() as u64);
        let second = disk.catch_up(&world).unwrap();
        assert_eq!((second.revision, disk.catch_up(&world).unwrap()), (2, second.clone()));
        assert!(disk.find(at(NORTH), &second, None).unwrap().is_none() && disk.find(at(FAR), &second, None).unwrap().is_some());
        assert_eq!(lock(&disk.writer).size, files(10).concat().len() as u64);
        // someone who did not see the upload yet neither finds nor leaves anything
        assert!(disk.find(at(FAR), &first, None).unwrap().is_none());
        disk.keep(at(NORTH), &first, &files(10), || true).unwrap();
        assert!(disk.find(at(NORTH), &second, None).unwrap().is_none());
    }

    #[test]
    fn another_history_starts_from_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let world = new_world(folder.path());
        plant(&world, 1, 1000);
        let copy = folder.path().join("copy.landleft");
        rusqlite::Connection::open(world.path()).unwrap().execute("VACUUM INTO ?", [copy.to_str().unwrap()]).unwrap();
        plant(&world, 2, 2000);
        let disk = Disk::open(&folder.path().join("tiles.sqlite"), 1 << 20, world.id()).unwrap();
        let (look, now) = (look(), disk.catch_up(&world).unwrap());
        let far = Place { look: &look, block: FAR, scale: 1 };
        disk.keep(far, &now, &files(10), || true).unwrap();
        // the older copy: a lower revision
        let restored = World::open(&copy).unwrap();
        assert_eq!(restored.id(), world.id());
        let back = disk.catch_up(&restored).unwrap();
        assert!(back.revision == 1 && disk.find(far, &back, None).unwrap().is_none());
        disk.keep(far, &back, &files(10), || true).unwrap();
        // going on from there: the same number as in the first history, for another upload
        plant(&restored, 3, 90_000);
        let other = disk.catch_up(&restored).unwrap();
        assert!(other.revision == now.revision && other != now);
        assert!(disk.find(far, &other, None).unwrap().is_some() && disk.find(far, &now, None).unwrap().is_none());
        disk.catch_up(&world).unwrap();
        assert!(disk.find(far, &now, None).unwrap().is_none());
    }

    #[test]
    fn it_stays_small_and_survives_damage() {
        let folder = tempfile::tempdir().unwrap();
        let (world, look, path) = (new_world(folder.path()), look(), folder.path().join("tiles.sqlite"));
        let one = files(1000).concat().len() as u64;
        let disk = Disk::open(&path, 10 * one, world.id()).unwrap();
        let now = disk.catch_up(&world).unwrap();
        let at = |x| Place { look: &look, block: Block { zoom: 17, x, y: 0 }, scale: 1 };
        for x in 0..30 {
            disk.keep(at(x), &now, &files(1000), || true).unwrap();
            // the first one was used long ago, but is looked at again and again
            lock(&disk.writer).connection.execute("UPDATE block SET used=used-1 WHERE used>?", [this_hour() - 1]).unwrap();
            assert!(disk.find(at(0), &now, Some(0)).unwrap().is_some(), "{x}");
        }
        let kept = (0..30).filter(|&x| disk.find(at(x), &now, None).unwrap().is_some()).count();
        assert!((8..=10).contains(&kept) && lock(&disk.writer).size == kept as u64 * one, "{kept}");
        drop(disk);
        std::fs::write(&path, b"this is not a database, but it is long enough to look like a damaged one").unwrap();
        let disk = Disk::open(&path, 10 * one, world.id()).unwrap();
        assert!(disk.find(at(29), &disk.catch_up(&world).unwrap(), None).unwrap().is_none());
    }
}
