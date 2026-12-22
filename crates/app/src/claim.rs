//! Which worlds a landleft has open, so that another one can say so. Writing from two at once is safe, SQLite sees to that: it is only
//! surprising.

use i18n::tr;
use std::fs::{File, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Held as long as the world is open here; the system lets it go if the program is killed.
pub struct Claim {
    _lock: Option<Arc<File>>,
    pub is_open_elsewhere: bool,
}

/// This program may open the same world again while it closes it.
static OURS: Mutex<Vec<(PathBuf, Weak<File>)>> = Mutex::new(Vec::new());

/// In a file of its own: the lock of a world's file is for SQLite.
fn claim_in(folder: &Path, world: &Path) -> std::io::Result<Claim> {
    let mut hasher = DefaultHasher::new();
    std::fs::canonicalize(world)?.hash(&mut hasher);
    std::fs::create_dir_all(folder)?;
    let path = folder.join(format!("{:016x}.lock", hasher.finish()));
    let mut ours = OURS.lock().unwrap_or_else(PoisonError::into_inner);
    ours.retain(|known| known.1.strong_count() > 0);
    if let Some(lock) = ours.iter().find(|known| known.0 == path).and_then(|known| known.1.upgrade()) {
        return Ok(Claim { _lock: Some(lock), is_open_elsewhere: false });
    }
    let file = File::options().create(true).truncate(false).write(true).open(&path)?;
    match file.try_lock() {
        Ok(()) => {
            let lock = Arc::new(file);
            ours.push((path, Arc::downgrade(&lock)));
            Ok(Claim { _lock: Some(lock), is_open_elsewhere: false })
        }
        Err(TryLockError::WouldBlock) => Ok(Claim { _lock: None, is_open_elsewhere: true }),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

pub fn claim(world: &Path) -> Claim {
    // tests leave the user's own folder alone
    let folder = if cfg!(test) { None } else { crate::command::cache_folder() };
    let claimed = folder.map(|folder| claim_in(&folder.join("open"), world));
    match claimed {
        Some(Ok(claim)) => claim,
        // nothing depends on it but a sentence
        other => {
            if let Some(Err(e)) = other {
                log::warn!("{}: {e}", world.display());
            }
            Claim { _lock: None, is_open_elsewhere: false }
        }
    }
}

/// For the commands that change a world.
pub fn note_if_open(world: &Path) -> Claim {
    let claim = claim(world);
    if claim.is_open_elsewhere {
        eprintln!("{}", tr!("This world is also open in another landleft, which will see the changes."));
    }
    claim
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_has_one_first_landleft() {
        let folder = tempfile::tempdir().unwrap();
        let world = folder.path().join("w.landleft");
        assert!(claim_in(folder.path(), &world).is_err(), "there is no such world");
        std::fs::write(&world, "").unwrap();
        let first = claim_in(folder.path(), &world).unwrap();
        assert!(!first.is_open_elsewhere && !claim_in(folder.path(), &world).unwrap().is_open_elsewhere, "both are ours");
        // as another program would find it
        let ours = std::mem::take(&mut *OURS.lock().unwrap());
        assert!(claim_in(folder.path(), &folder.path().join(".").join("w.landleft")).unwrap().is_open_elsewhere);
        drop((first, ours));
        assert!(!claim_in(folder.path(), &world).unwrap().is_open_elsewhere);
    }
}
