//! `landleft users`: who may read and change a world. Passwords are typed, or come from the standard input.

use super::{new_password, Command, Outcome, Words};
use crate::claim;
use crate::timeline::date_text;
use crate::users::account_text;
use i18n::tr;
use std::path::PathBuf;
use store::{Right, Rights, Role, User, World};

pub const USAGE: &str = "       landleft users <world.landleft>
       landleft users <world.landleft> add <name> [--role <owner|editor|viewer>]
       landleft users <world.landleft> role <name> <owner|editor|viewer>
       landleft users <world.landleft> rights <name> <map,lore,styles,history|none>
       landleft users <world.landleft> <disable|enable> <name>
       landleft password <world.landleft> <name>";

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Add(String, Role),
    /// With the rights that go with it.
    Role(String, Role),
    /// Of a member.
    Rights(String, Rights),
    Disable(String, bool),
    Password(String),
}

fn role(word: &str) -> Result<Role, String> {
    Role::ALL.into_iter().find(|role| role.code() == word).ok_or(format!("{word}: owner, editor or viewer expected"))
}

fn rights(words: &str) -> Result<Rights, String> {
    if words == "none" {
        return Ok(Rights::NONE);
    }
    words.split(',').try_fold(Rights::NONE, |rights, word| {
        let right = Right::TICKS.into_iter().find(|right| right.word() == word).ok_or(format!("{word}: map, lore, styles, history or none expected"))?;
        Ok(rights.with(right, true))
    })
}

pub fn parse(mut words: Words) -> Result<Command, String> {
    let new_role = words.value("--role")?;
    let places = words.places()?;
    let (world, change): (&String, Option<Change>) = match &places[..] {
        [world] => (world, None),
        [world, change, name] if change == "add" => (world, Some(Change::Add(name.clone(), role(new_role.as_deref().unwrap_or("editor"))?))),
        [world, change, name, word] if change == "role" => (world, Some(Change::Role(name.clone(), role(word)?))),
        [world, change, name, ticks] if change == "rights" => (world, Some(Change::Rights(name.clone(), rights(ticks)?))),
        [world, change, name] if change == "disable" || change == "enable" => (world, Some(Change::Disable(name.clone(), change == "disable"))),
        _ => return Err("users: wrong arguments".into()),
    };
    if new_role.is_some() && !matches!(change, Some(Change::Add(..))) {
        return Err("users: --role is for add".into());
    }
    Ok(Command::Users { world: world.into(), change })
}

pub fn parse_password(words: Words) -> Result<Command, String> {
    let [world, name] = words.exactly()?;
    Ok(Command::Users { world: world.into(), change: Some(Change::Password(name)) })
}

pub fn run(path: PathBuf, change: Option<Change>) -> Outcome {
    let world = World::open(&path)?;
    match change {
        None => list(&world),
        Some(change) => {
            claim::note_if_open(&path);
            apply(&world, change)
        }
    }
}

fn list(world: &World) -> Outcome {
    for user in world.read()?.users()? {
        let visit = user.last_visit.map_or_else(|| tr!("Never").to_string(), date_text);
        println!("{:<24} {:<40} {visit}", user.name, account_text(&user));
    }
    Ok(())
}

fn apply(world: &World, change: Change) -> Outcome {
    let known = |name: &str| -> Result<User, Box<dyn std::error::Error>> { world.read()?.user_named(name)?.ok_or_else(|| tr!("there is no user named {name}", name = name).into()) };
    match change {
        Change::Add(name, role) => {
            if world.read()?.user_named(&name)?.is_some() {
                return Err(store::Error::UserExists(name).into());
            }
            server::add_user(world, &name, role, &new_password(&name)?)?;
            println!("{}", tr!("{name} was added: {role}", name = name, role = account_text(&known(name.trim())?)));
        }
        Change::Role(name, role) => {
            let user = known(&name)?;
            let mut edit = world.write()?;
            edit.set_role(user.id, role)?;
            edit.commit()?;
            println!("{}", tr!("{name} is now: {role}", name = user.name, role = account_text(&known(&name)?)));
        }
        Change::Rights(name, rights) => {
            let user = known(&name)?;
            let mut edit = world.write()?;
            edit.set_rights(user.id, rights)?;
            edit.commit()?;
            println!("{}", tr!("{name} is now: {role}", name = user.name, role = account_text(&known(&name)?)));
        }
        Change::Disable(name, disabled) => {
            let user = known(&name)?;
            let mut edit = world.write()?;
            edit.set_disabled(user.id, disabled)?;
            edit.commit()?;
            println!("{}", if disabled { tr!("{name} can no longer log in", name = user.name) } else { tr!("{name} can log in again", name = user.name) });
        }
        Change::Password(name) => {
            let user = known(&name)?;
            server::set_password(world, user.id, &new_password(&user.name)?)?;
            println!("{}", tr!("Password set. Programs already logged in as {name} must log in again.", name = user.name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_change_and_an_owner_stays() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("w.landleft");
        let world = World::create(&path, &store::NewWorld { name: "w", base: store::Base::Land, owner: "mvan" }).unwrap();
        server::add_user(&world, "alice", Role::Editor, "correct horse").unwrap();
        let change = |change| apply(&world, change).map_err(|e| e.to_string());
        change(Change::Role("ALICE".into(), Role::Viewer)).unwrap();
        change(Change::Disable("alice".into(), true)).unwrap();
        assert!(change(Change::Rights("mvan".into(), Rights::ALL)).is_err());
        assert!(change(Change::Disable("mvan".into(), true)).is_err() && change(Change::Role("mvan".into(), Role::Editor)).is_err());
        assert!(change(Change::Role("nobody".into(), Role::Viewer)).unwrap_err().contains("nobody"));
        let users = world.read().unwrap().users().unwrap();
        assert_eq!(users.iter().map(|user| (user.role, user.disabled)).collect::<Vec<_>>(), [(Role::Owner, false), (Role::Viewer, true)]);
        list(&world).unwrap();
    }
}
