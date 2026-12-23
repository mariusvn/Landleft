//! The worlds of others that this computer joined, and what lets it in again without asking.
//!
//! The tokens are in a file that only this user can read, like the world files themselves, rather than in the keychain of the system: on
//! Linux it may be locked or absent, and macOS asks again at each new version of a program signed as ours is. A token can be taken back by
//! its host, and only opens that world.

use std::io::Write;
use std::path::{Path, PathBuf};

const KEPT: usize = 50;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeptLogin {
    /// As `session::Address` writes it.
    pub address: String,
    /// `store::World::id`.
    pub world: String,
    pub token: String,
    pub name: String,
    pub host: String,
}

/// The last one first.
#[derive(Default)]
pub struct Logins {
    /// None: nothing is kept.
    file: Option<PathBuf>,
    all: Vec<KeptLogin>,
}

impl Logins {
    pub fn load() -> Logins {
        let file = eframe::storage_dir("landleft").map(|folder| folder.join("joined-worlds.txt"));
        let text = file.as_ref().and_then(|file| std::fs::read_to_string(file).ok()).unwrap_or_default();
        Logins { file, all: read(&text) }
    }

    /// `place`: an address, for the last world that was joined there, or what `place_of` gives.
    pub fn of(&self, place: &str) -> Option<&KeptLogin> {
        let (address, world) = place.split_once('#').map_or((place, None), |(address, world)| (address, Some(world)));
        self.all.iter().find(|login| login.address == address && world.is_none_or(|world| login.world == world))
    }

    /// Every world known at this address with its token, the one of `place` first: a host may open one or another.
    pub fn known(&mut self, place: &str) -> Vec<(String, String)> {
        self.read_again();
        let wanted = self.of(place);
        let address = place.split('#').next().unwrap_or_default();
        let others = self.all.iter().filter(|login| login.address == address && Some(*login) != wanted);
        wanted.into_iter().chain(others).map(|login| (login.world.clone(), login.token.clone())).collect()
    }

    /// Another landleft of this user may have written since.
    fn read_again(&mut self) {
        if let Some(text) = self.file.as_ref().and_then(|file| std::fs::read_to_string(file).ok()) {
            self.all = read(&text);
        }
    }

    /// In place of what was known of this world at this address.
    pub fn keep(&mut self, login: KeptLogin) {
        self.read_again();
        if self.all.first() == Some(&login) {
            return;
        }
        self.all.retain(|other| (&other.address, &other.world) != (&login.address, &login.world));
        self.all.insert(0, login);
        self.all.truncate(KEPT);
        if let Some(file) = &self.file
            && let Err(e) = write_private(file, &written(&self.all))
        {
            log::error!("{}: {e}", file.display());
        }
    }

    /// After a new password or a new login. `place`: as in `of`.
    pub fn replace_token(&mut self, place: &str, token: String) {
        if let Some(login) = self.of(place) {
            self.keep(KeptLogin { token, ..login.clone() });
        }
    }
}

/// A world at an address, for the list of recent worlds: `Address::parse` reads it as the address alone.
pub fn place_of(address: &str, world: &str) -> String {
    format!("{address}#{world}")
}

/// One line for each. Lines that make no sense are left out.
fn read(text: &str) -> Vec<KeptLogin> {
    let read_line = |line: &str| {
        let [address, world, token, name, host] = line.split('\t').map(str::to_string).collect::<Vec<_>>().try_into().ok()?;
        Some(KeptLogin { address, world, token, name, host })
    };
    text.lines().filter_map(read_line).collect()
}

fn written(logins: &[KeptLogin]) -> String {
    let plain = |text: &String| text.replace(char::is_control, " ");
    logins.iter().map(|login| [&login.address, &login.world, &login.token, &login.name, &login.host].map(plain).join("\t") + "\n").collect()
}

/// A file that only this user can read, on systems where the folder does not already see to it. Never seen half written.
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    let _ = std::fs::remove_file(&new);
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&new)?.write_all(text.as_bytes())?;
    std::fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_are_kept_for_this_user_only() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("landleft").join("joined.txt");
        let login = |address: &str, token: &str| KeptLogin { address: address.into(), world: "w".into(), token: token.into(), name: "Bréval\tand\nmore".into(), host: "mvan".into() };
        let mut logins = Logins { file: Some(file.clone()), all: Vec::new() };
        logins.keep(login("http://a:1", "one"));
        logins.keep(login("http://b:1", "two"));
        logins.replace_token("http://a:1", "three".into());
        logins.replace_token("http://c:1", "four".into());
        let kept = read(&(std::fs::read_to_string(&file).unwrap() + "rubbish\n\n"));
        assert_eq!(kept.iter().map(|login| (login.address.as_str(), login.token.as_str())).collect::<Vec<_>>(), [("http://a:1", "three"), ("http://b:1", "two")]);
        assert_eq!((kept[0].name.as_str(), kept[0].host.as_str()), ("Bréval and more", "mvan"));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);

        // another landleft joins another world of the same host
        let mut other = Logins { file: Some(file.clone()), all: Vec::new() };
        other.keep(KeptLogin { world: "v".into(), ..login("http://a:1", "five") });
        let pairs = |known: Vec<(String, String)>| known.into_iter().map(|(world, token)| world + " " + &token).collect::<Vec<_>>();
        assert_eq!(pairs(logins.known("http://a:1")), ["v five", "w three"]);
        assert_eq!(pairs(logins.known(&place_of("http://a:1", "w"))), ["w three", "v five"]);
        logins.replace_token("http://a:1#w", "six".into());
        assert_eq!(pairs(other.known("http://a:1#v")), ["v five", "w six"]);
    }
}
