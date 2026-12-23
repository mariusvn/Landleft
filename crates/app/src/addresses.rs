//! The personal addresses made on this computer, so that they can be shown again: a world only keeps the hash of their keys.
//! They are in the settings of this computer's user, never in the world, which may be given to others.

/// World (`World::id`), user and key; the last one made first.
#[derive(Default)]
pub struct Keys(Vec<(String, i64, String)>);

impl Keys {
    const KEPT: usize = 200;

    pub fn of(&self, world: &str, user: i64) -> Option<&str> {
        self.0.iter().find(|kept| kept.0 == world && kept.1 == user).map(|kept| kept.2.as_str())
    }

    pub fn forget(&mut self, world: &str, user: i64) {
        self.0.retain(|kept| kept.0 != world || kept.1 != user);
    }

    /// In place of the one there was.
    pub fn keep(&mut self, world: &str, user: i64, key: String) {
        self.forget(world, user);
        self.0.insert(0, (world.into(), user, key));
        self.0.truncate(Keys::KEPT);
    }

    pub fn to_setting(&self) -> String {
        self.0.iter().map(|(world, user, key)| format!("{world} {user} {key}")).collect::<Vec<_>>().join("\n")
    }

    /// Lines that make no sense are left out.
    pub fn from_setting(setting: &str) -> Keys {
        let read = |line: &str| match line.split(' ').collect::<Vec<_>>()[..] {
            [world, user, key] if !key.is_empty() => Some((world.to_string(), user.parse().ok()?, key.to_string())),
            _ => None,
        };
        Keys(setting.lines().filter_map(read).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_user_of_each_world_has_one_address() {
        let mut keys = Keys::default();
        for (world, user, key) in [("a", 1, "x"), ("a", 2, "y"), ("b", 1, "z"), ("a", 1, "new")] {
            keys.keep(world, user, key.into());
        }
        let mut read = Keys::from_setting(&(keys.to_setting() + "\nc 1\nc one k\nc 1 \n"));
        assert_eq!((read.0.len(), read.of("a", 1), read.of("a", 2), read.of("b", 1), read.of("b", 2)), (3, Some("new"), Some("y"), Some("z"), None));
        read.forget("a", 1);
        assert_eq!((read.of("a", 1), read.of("b", 1)), (None, Some("z")));
    }
}
