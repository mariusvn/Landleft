//! What a world says of itself: its name, its credit, its first view, what editors may download at once.

use crate::host::{Change, Host, Question};
use crate::live::{News, Shared};
use crate::right::Refusal;
use store::{Edit, Right, Settings, User};

#[derive(Clone, PartialEq, Debug)]
pub struct Properties {
    pub settings: Settings,
    /// What is written on the map, see `store::Db::credit`.
    pub credit: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReadProperties;

impl Question for ReadProperties {
    type Answer = Properties;

    fn answer(self, host: &Host) -> Result<Properties, Refusal> {
        let db = host.world.read()?;
        Ok(Properties { settings: db.settings()?, credit: db.credit()? })
    }
}

/// Writes those that differ: what somebody else changed in the others meanwhile stays. The base never changes.
#[derive(Clone, PartialEq, Debug)]
pub struct SetProperties {
    /// As they were shown before anything was typed.
    pub before: Settings,
    pub after: Settings,
}

fn changed<T: PartialEq>(before: &T, after: T, now: T) -> T {
    if after == *before { now } else { after }
}

impl Change for SetProperties {
    type Done = Properties;
    const RIGHT: Right = Right::Ownership;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<Properties, Refusal> {
        let (SetProperties { before, after }, now) = (self, edit.settings()?);
        edit.set_settings(&Settings {
            name: changed(&before.name, after.name, now.name),
            base: now.base,
            credit: changed(&before.credit, after.credit, now.credit),
            licence: changed(&before.licence, after.licence, now.licence),
            first_view: changed(&before.first_view, after.first_view, now.first_view),
            largest_area: changed(&before.largest_area, after.largest_area, now.largest_area),
            most_nodes: changed(&before.most_nodes, after.most_nodes, now.most_nodes),
        })?;
        Ok(Properties { settings: edit.settings()?, credit: edit.credit()? })
    }

    fn committed(host: &Host, _: &Properties) {
        host.tell(News::ReadAgain(Shared::Properties));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;
    use std::sync::Arc;
    use store::{Base, NewWorld, World};

    #[test]
    fn two_owners_change_different_things() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let host = Host::open(Arc::new(world)).unwrap();
        let [one, other] = [(); 2].map(|()| host.join(Identity::Here, || ()));
        // both dialogs are open
        let before = one.ask(ReadProperties).wait().unwrap().settings;
        let credited = Settings { credit: "Zoé".into(), most_nodes: Some(1000), ..before.clone() };
        other.change(SetProperties { before: before.clone(), after: credited.clone() }).wait().unwrap();
        let named = Settings { name: "Salvenac".into(), ..before.clone() };
        let after = one.change(SetProperties { before, after: named }).wait().unwrap().settings;
        assert_eq!(after, Settings { name: "Salvenac".into(), ..credited });
    }
}
