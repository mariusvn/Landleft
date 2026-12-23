//! The accounts of a world: only managed by an owner, on the computer that has it.

use crate::host::{Change, Host, Question};
use crate::right::Refusal;
use store::{Edit, NewUser, Right, Rights, Role, User};

/// In the order they were added.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadAccounts;

impl Question for ReadAccounts {
    type Answer = Vec<User>;
    const RIGHT: Option<Right> = Some(Right::Ownership);
    const IS_FOR_HOST: bool = true;

    fn answer(self, host: &Host) -> Result<Vec<User>, Refusal> {
        Ok(host.read_accounts()?)
    }
}

/// Passwords are already hashed, see `server::hash_new_password`. `rights`: None for an owner.
#[derive(Clone, PartialEq, Debug)]
pub enum ChangeAccount {
    Add { name: String, rights: Option<Rights>, password: String },
    SetRights { user: i64, rights: Option<Rights> },
    SetPassword { user: i64, password: String },
    SetDisabled { user: i64, is_disabled: bool },
}

impl Change for ChangeAccount {
    /// All accounts, as they are now.
    type Done = Vec<User>;
    const RIGHT: Right = Right::Ownership;
    const IS_FOR_HOST: bool = true;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<Vec<User>, Refusal> {
        match self {
            ChangeAccount::Add { name, rights, password } => {
                let user = edit.add_user(&NewUser { name: &name, role: Role::Viewer, password: Some(&password) })?;
                set_rights(edit, user, rights)?;
            }
            ChangeAccount::SetRights { user, rights } => set_rights(edit, user, rights)?,
            ChangeAccount::SetPassword { user, password } => edit.set_password(user, Some(&password))?,
            ChangeAccount::SetDisabled { user, is_disabled } => edit.set_disabled(user, is_disabled)?,
        }
        Ok(edit.users()?)
    }

    /// A tick applies at once, also to somebody who is there.
    fn committed(host: &Host, _: &Vec<User>) {
        if let Err(e) = host.read_accounts() {
            log::error!("reading the accounts again: {e}");
        }
    }
}

fn set_rights(edit: &mut Edit, user: i64, rights: Option<Rights>) -> store::Result<()> {
    match rights {
        Some(rights) => edit.set_rights(user, rights),
        None => edit.set_role(user, Role::Owner),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeSavedViews, Identity, Local, ReadSavedViews, SavedViewChange};
    use std::sync::Arc;
    use store::{Base, NewWorld, SavedView, World};

    fn new_session() -> (tempfile::TempDir, Arc<Host>, Local) {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let host = Host::open(Arc::new(world)).unwrap();
        let owner = host.join(Identity::Here, || ());
        (directory, host, owner)
    }

    fn view(name: &str) -> SavedView {
        SavedView { name: name.into(), zoom: 12.5, lat: 43.4, lon: -3.7 }
    }

    fn keep(name: &str) -> ChangeSavedViews {
        ChangeSavedViews { suggested: vec![], change: SavedViewChange::Add(view(name)) }
    }

    #[test]
    fn a_right_is_checked_each_time() {
        let (_directory, host, owner) = new_session();
        let users = owner.change(ChangeAccount::Add { name: "alice".into(), rights: Some(Rights::NEW), password: "hash".into() }).wait().unwrap();
        let alice = users[1].id;
        let guest = host.join(Identity::Account(alice), || ());
        assert_ne!(guest.person().window, owner.person().window);
        let set = |rights| owner.change(ChangeAccount::SetRights { user: alice, rights }).wait().unwrap();

        // a new member: Map and Lore
        let refusal = Refusal::NotAllowed { right: Right::Styles, owner: "mvan".into() };
        assert_eq!((guest.check(Right::Lore), guest.check(Right::Styles)), (Ok(()), Err(refusal.clone())));
        assert_eq!(guest.change(keep("a")).wait(), Err(refusal.clone()));
        assert_eq!(guest.ask(ReadSavedViews).wait(), Ok(None), "looking needs no right, and nothing was written");
        // ticked, then unticked while they are there
        set(Some(Rights::NEW.with(Right::Styles, true)));
        assert_eq!((guest.check(Right::Styles), guest.change(keep("b")).wait()), (Ok(()), Ok(())));
        set(Some(Rights::NEW));
        assert_eq!((guest.check(Right::Styles), guest.change(keep("c")).wait()), (Err(refusal.clone()), Err(refusal)));
        assert_eq!(owner.ask(ReadSavedViews).wait(), Ok(Some(vec![view("b")])));

        // accounts stay on the computer that has the world, also for an owner
        set(None);
        assert_eq!(guest.check(Right::Ownership), Ok(()));
        assert_eq!(guest.ask(ReadAccounts).wait(), Err(Refusal::NotFromAfar));
        assert_eq!(guest.change(ChangeAccount::SetDisabled { user: 1, is_disabled: true }).wait(), Err(Refusal::NotFromAfar));
        owner.change(ChangeAccount::SetDisabled { user: alice, is_disabled: true }).wait().unwrap();
        assert_eq!((guest.ask(ReadSavedViews).wait(), guest.change(keep("d")).wait()), (Err(Refusal::NoAccount), Err(Refusal::NoAccount)));
        // the last owner stays one
        assert!(matches!(owner.change(ChangeAccount::SetRights { user: 1, rights: Some(Rights::ALL) }).wait(), Err(Refusal::Failed(_))));
        assert_eq!(owner.check(Right::Ownership), Ok(()));
    }

    #[test]
    fn what_another_program_does_to_an_account_counts() {
        let (directory, host, owner) = new_session();
        let alice = owner.change(ChangeAccount::Add { name: "alice".into(), rights: Some(Rights::NEW), password: "hash".into() }).wait().unwrap()[1].id;
        let guest = host.join(Identity::Account(alice), || ());
        assert_eq!(guest.ask(ReadSavedViews).wait(), Ok(None));
        // as `landleft users` would
        let other = World::open(&directory.path().join("w.landleft")).unwrap();
        let mut edit = other.write().unwrap();
        edit.set_disabled(alice, true).unwrap();
        edit.commit().unwrap();
        assert_eq!(guest.ask(ReadSavedViews).wait(), Err(Refusal::NoAccount));
        assert_eq!(guest.check(Right::Lore), Err(Refusal::NoAccount));
    }

    #[test]
    fn changes_keep_their_order_and_end_before_the_world_closes() {
        let (directory, host, owner) = new_session();
        for i in 0..30 {
            // nobody looks at the answers
            drop(owner.change(keep(&i.to_string())));
            drop(owner.ask(ReadSavedViews));
        }
        drop((owner, host));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1, "the file is closed");
        let world = World::open(&directory.path().join("w.landleft")).unwrap();
        assert_eq!(world.read().unwrap().saved_views().unwrap(), Some((0..30).map(|i| view(&i.to_string())).collect()));
    }
}
