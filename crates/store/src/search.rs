//! Finding objects by their tags. No index: all the tags of a region are read in about a second on several threads, and a
//! program that needs a tag at each keystroke keeps what it read.

use crate::query::counted_value;
use crate::types::{Kind, Revision, Tag, Tags};
use crate::world::World;
use crate::{blob, Error, Result};
use rusqlite::types::Value;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};

/// Parts of the numbers read at once; numbers are not spread evenly.
const PARTS: i64 = 256;
/// Conditions of one query: SQLite nests them.
pub(crate) const MOST_TAGS: usize = 500;

/// See `World::find_tagged`.
pub struct TaggedObjects {
    pub(crate) tags: HashSet<Tag>,
    /// The world as it was before they were looked for: uploads after it may have changed them.
    pub(crate) revision: Revision,
    pub(crate) objects: HashSet<(Kind, i64)>,
}

/// Small letters without accents.
pub fn fold(text: &str) -> String {
    let is_accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    let plain = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(text).chars().filter(|&c| !is_accent(c)).collect::<String>();
    plain.to_lowercase().replace('œ', "oe").replace('æ', "ae").replace('’', "'")
}

impl World {
    /// Shows every visible object that has this key, with this value if one is given, on several threads and in no order,
    /// until `visit` answers false.
    pub fn tagged(&self, key: &str, value: Option<&str>, visit: &(dyn Fn(Kind, i64, Tags) -> bool + Sync)) -> Result<()> {
        // the same bytes may be found inside another text
        let is_it = |tags: &Tags| tags.iter().any(|tag| tag.0 == key && value.is_none_or(|value| tag.1 == value));
        self.scan(&[blob::from_tag(key, value)], &|| true, &|kind, id, tags| !is_it(&tags) || visit(kind, id, tags))
    }

    /// The visible objects that have one of these tags, for `Edit::use_found`: they are found while others write. Fails once `is_wanted`
    /// answers false.
    pub fn find_tagged(&self, tags: Vec<Tag>, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<TaggedObjects> {
        let mut used = Vec::new();
        let revision = {
            let db = self.read()?;
            for (key, value) in &tags {
                if counted_value(value) != value || db.tag_uses(key, value)? > 0 {
                    used.push(blob::from_tag(key, Some(value)));
                }
            }
            db.revision
        };
        let (tags, objects) = (tags.into_iter().collect::<HashSet<Tag>>(), Mutex::new(HashSet::new()));
        for used in used.chunks(MOST_TAGS) {
            self.scan(used, is_wanted, &|kind, id, found| {
                if found.iter().any(|tag| tags.contains(tag)) {
                    objects.lock().unwrap_or_else(PoisonError::into_inner).insert((kind, id));
                }
                true
            })?;
        }
        if !is_wanted() {
            return Err(Error::Cancelled);
        }
        Ok(TaggedObjects { tags, revision, objects: objects.into_inner().unwrap_or_else(PoisonError::into_inner) })
    }

    /// Shows at least those whose packed tags hold one of `holding`.
    fn scan(&self, holding: &[Vec<u8>], is_wanted: &(dyn Fn() -> bool + Sync), visit: &(dyn Fn(Kind, i64, Tags) -> bool + Sync)) -> Result<()> {
        // SQLite leaves out most of them without reading their tags one by one
        let holds_one = vec!["instr(tags, ?)>0"; holding.len()].join(" OR ");
        let is_stopped = AtomicBool::new(false);
        for kind in [Kind::Relation, Kind::Way, Kind::Node] {
            let (first, last): (i64, i64) = self
                .read()?
                .first(&format!("SELECT coalesce((SELECT min(id) FROM {0}), 0), coalesce((SELECT max(id) FROM {0}), 0)", kind.name()), [], |row| Ok((row.get(0)?, row.get(1)?)))?
                .unwrap_or_default();
            let length = (last - first) / PARTS + 1;
            let next = AtomicI64::new(first);
            let read = || -> Result<()> {
                let db = self.read()?;
                let mut statement = db.0.prepare_cached(&format!("SELECT id, tags FROM {} WHERE id BETWEEN ? AND ? AND tags IS NOT NULL AND visible AND ({holds_one})", kind.name()))?;
                while !is_stopped.load(Ordering::Relaxed) && is_wanted() {
                    let start = next.fetch_add(length, Ordering::Relaxed);
                    if start > last {
                        break;
                    }
                    let numbers = [start, start + length - 1].into_iter().map(Value::Integer);
                    let mut rows = statement.query(rusqlite::params_from_iter(numbers.chain(holding.iter().cloned().map(Value::Blob))))?;
                    while let Some(row) = rows.next()? {
                        let tags = blob::to_tags(row.get_ref(1)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
                        if !visit(kind, row.get(0)?, tags) {
                            is_stopped.store(true, Ordering::Relaxed);
                            return Ok(());
                        }
                    }
                }
                Ok(())
            };
            let threads = std::thread::available_parallelism().map_or(2, |cores| cores.get() / 2).clamp(1, 8);
            std::thread::scope(|scope| {
                let readers: Vec<_> = (0..threads).map(|_| scope.spawn(read)).collect();
                readers.into_iter().try_for_each(|reader| reader.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            })?;
        }
        Ok(())
    }
}
