//! Which worlds a landleft has open. A world has one session: two programs would each have their own, and miss what is done in the other.

use i18n::tr;
use std::fs::{File, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Held as long as the world is open here; the system lets it go if the program is killed. None: this computer cannot tell.
pub struct Claim {
    _lock: Option<Arc<File>>,
}

/// This program may open the same world again while it closes it.
static OURS: Mutex<Vec<(PathBuf, Weak<File>)>> = Mutex::new(Vec::new());

/// In a file of its own: the lock of a world's file is for SQLite. None: another landleft has it open.
fn claim_in(folder: &Path, world: &Path) -> std::io::Result<Option<Claim>> {
    let mut hasher = DefaultHasher::new();
    std::fs::canonicalize(world)?.hash(&mut hasher);
    std::fs::create_dir_all(folder)?;
    let path = folder.join(format!("{:016x}.lock", hasher.finish()));
    let mut ours = OURS.lock().unwrap_or_else(PoisonError::into_inner);
    ours.retain(|known| known.1.strong_count() > 0);
    if let Some(lock) = ours.iter().find(|known| known.0 == path).and_then(|known| known.1.upgrade()) {
        return Ok(Some(Claim { _lock: Some(lock) }));
    }
    let file = File::options().create(true).truncate(false).write(true).open(&path)?;
    match file.try_lock() {
        Ok(()) => {
            let lock = Arc::new(file);
            ours.push((path, Arc::downgrade(&lock)));
            Ok(Some(Claim { _lock: Some(lock) }))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn try_claim(world: &Path) -> Option<Claim> {
    // tests leave the user's own folder alone
    let folder = if cfg!(test) { None } else { crate::command::cache_folder() };
    let claimed = folder.map(|folder| claim_in(&folder.join("open"), world));
    claimed.unwrap_or(Ok(Some(Claim { _lock: None }))).unwrap_or_else(|e| {
        // better than a world nobody can open
        log::warn!("{}: {e}", world.display());
        Some(Claim { _lock: None })
    })
}

/// To be held by whoever opens a world for long, or fills it. The file must exist.
pub fn claim(world: &Path) -> Result<Claim, String> {
    // where a window will join the session of the other one, once it can
    try_claim(world).ok_or_else(|| tr!("This world is already open in another landleft on this computer").into())
}

/// For the commands that only change accounts. They have no session, and a server without a window has no other way to get them.
pub fn note_if_open(world: &Path) {
    if try_claim(world).is_none() {
        eprintln!("{}", tr!("This world is also open in another landleft, which will see the changes."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_has_one_landleft() {
        let folder = tempfile::tempdir().unwrap();
        let world = folder.path().join("w.landleft");
        assert!(claim_in(folder.path(), &world).is_err(), "there is no such world");
        std::fs::write(&world, "").unwrap();
        let first = claim_in(folder.path(), &world).unwrap();
        assert!(first.is_some() && claim_in(folder.path(), &world).unwrap().is_some(), "both are ours");
        // as another program would find it
        let ours = std::mem::take(&mut *OURS.lock().unwrap());
        assert!(claim_in(folder.path(), &folder.path().join(".").join("w.landleft")).unwrap().is_none());
        drop((first, ours));
        assert!(claim_in(folder.path(), &world).unwrap().is_some());
    }
}
