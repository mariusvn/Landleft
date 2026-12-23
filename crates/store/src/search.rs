//! Finding objects by their tags. No index: all the tags of a region are read in about a second on several threads, and a
//! program that needs a tag at each keystroke keeps what it read.

use crate::types::{Kind, Tags};
use crate::world::World;
use crate::{blob, Result};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// Parts of the numbers read at once; numbers are not spread evenly.
const PARTS: i64 = 256;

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
        // SQLite leaves out most of them without reading their tags one by one
        let holding = blob::from_tag(key, value);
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
                let mut statement = db.0.prepare_cached(&format!("SELECT id, tags FROM {} WHERE id BETWEEN ? AND ? AND tags IS NOT NULL AND visible AND instr(tags, ?)>0", kind.name()))?;
                while !is_stopped.load(Ordering::Relaxed) {
                    let start = next.fetch_add(length, Ordering::Relaxed);
                    if start > last {
                        break;
                    }
                    let mut rows = statement.query((start, start + length - 1, &holding))?;
                    while let Some(row) = rows.next()? {
                        let tags = blob::to_tags(row.get_ref(1)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
                        // the same bytes may be found inside another text
                        if tags.iter().any(|tag| tag.0 == key && value.is_none_or(|value| tag.1 == value)) && !visit(kind, row.get(0)?, tags) {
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
