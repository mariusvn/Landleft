//! Which worlds a landleft has open. A world has one session: two programs would each have their own, and miss what is done in the other.

use i18n::tr;
use crate::logins::write_private;
use std::fs::{File, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use session::scram::{hash_secret, new_secret};
use session::{may, WINDOW_PURPOSE};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use store::{Right, World};

/// Held as long as the world is open here; the system lets it go if the program is killed. None: this computer cannot tell.
pub struct Claim {
    _lock: Option<Arc<File>>,
}

/// This program may open the same world again while it closes it.
static OURS: Mutex<Vec<(PathBuf, Weak<File>)>> = Mutex::new(Vec::new());

/// What the landleft of this user say of a world, whichever name its file is given. The file must exist.
fn file_about(folder: &Path, world: &Path, extension: &str) -> std::io::Result<PathBuf> {
    let mut hasher = DefaultHasher::new();
    std::fs::canonicalize(world)?.hash(&mut hasher);
    Ok(folder.join(format!("{:016x}.{extension}", hasher.finish())))
}

/// None: tests leave the user's own folder alone, and some computers have none.
fn folder() -> Option<PathBuf> {
    if cfg!(test) { None } else { crate::command::cache_folder().map(|folder| folder.join("open")) }
}

/// In a file of its own: the lock of a world's file is for SQLite. None: another landleft has it open.
fn claim_in(folder: &Path, world: &Path) -> std::io::Result<Option<Claim>> {
    let path = file_about(folder, world, "lock")?;
    std::fs::create_dir_all(folder)?;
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
    let claimed = folder().map(|folder| claim_in(&folder, world));
    claimed.unwrap_or(Ok(Some(Claim { _lock: None }))).unwrap_or_else(|e| {
        // better than a world nobody can open
        log::warn!("{}: {e}", world.display());
        Some(Claim { _lock: None })
    })
}

/// To be held by whoever opens a world for long, or fills it. The file must exist.
pub fn claim(world: &Path) -> Result<Claim, String> {
    try_claim(world).ok_or_else(|| tr!("This world is already open in another landleft on this computer").into())
}

pub fn is_open_elsewhere(world: &Path) -> bool {
    world.exists() && try_claim(world).is_none()
}

/// How the other landleft of the same user join the world that this one serves.
pub struct Invitation {
    pub address: String,
    /// `World::id`.
    pub world: String,
    /// Of its first owner, who is in front of this computer.
    pub token: String,
}

pub fn invitation(world: &Path) -> Option<Invitation> {
    read_invitation(&file_about(&folder()?, world, "join").ok()?)
}

fn read_invitation(file: &Path) -> Option<Invitation> {
    let text = std::fs::read_to_string(file).ok()?;
    let [address, world, token] = text.lines().map(str::to_string).collect::<Vec<_>>().try_into().ok()?;
    Some(Invitation { address, world, token })
}

/// To be called each time its server starts; it may wait. The invitation stays when the server stops: it leads nowhere then, and its token
/// serves again.
pub fn invite(world: &World, address: &str) {
    let Some(folder) = folder() else { return };
    let invited = file_about(&folder, world.path(), "join").map_err(store::Error::from).and_then(|file| invite_in(&file, world, address));
    if let Err(e) = invited {
        log::warn!("{}: other windows cannot join it: {e}", world.path().display());
    }
}

fn invite_in(file: &Path, world: &World, address: &str) -> store::Result<()> {
    let known = read_invitation(file).filter(|known| known.world == world.id()).map(|known| known.token);
    let is_good = |token: &String| world.read().and_then(|db| db.token(&hash_secret(token))).is_ok_and(|token| token.is_some_and(|token| may(&token.user, Right::Ownership)));
    let token = match known.filter(is_good) {
        Some(token) => token,
        None => {
            let token = new_secret();
            let mut edit = world.write()?;
            let Some(owner) = edit.users()?.into_iter().find(|user| may(user, Right::Ownership)) else { return Ok(()) };
            edit.add_token(&hash_secret(&token), owner.id, WINDOW_PURPOSE)?;
            edit.commit()?;
            token
        }
    };
    Ok(write_private(file, &format!("{address}\n{}\n{token}\n", world.id()))?)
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

    #[test]
    fn an_invitation_serves_again() {
        let folder = tempfile::tempdir().unwrap();
        let world = World::create(&folder.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "o" }).unwrap();
        let file = folder.path().join("w.join");
        let invite = |address: &str| {
            invite_in(&file, &world, address).unwrap();
            read_invitation(&file).unwrap()
        };
        let first = invite("http://127.0.0.1:1");
        let second = invite("http://127.0.0.1:2");
        assert_eq!((first.token.as_str(), second.address.as_str(), second.world.as_str()), (second.token.as_str(), "http://127.0.0.1:2", world.id()));
        assert_eq!(world.read().unwrap().token(&hash_secret(&first.token)).unwrap().unwrap().user.name, "o");
        // a new password logs everybody out
        let mut edit = world.write().unwrap();
        edit.set_password(1, Some("hash")).unwrap();
        edit.commit().unwrap();
        assert_ne!(invite("http://127.0.0.1:2").token, first.token);
    }
}
