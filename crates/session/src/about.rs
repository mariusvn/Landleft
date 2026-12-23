//! What a window must know of the world of a host before it can show it.

use crate::host::{Host, Question};
use crate::right::{may, Refusal};
use store::{Base, Right};

#[derive(Clone, PartialEq, Debug)]
pub struct About {
    /// `World::id`.
    pub id: String,
    pub name: String,
    pub base: Base,
    /// `store::Settings::first_view`.
    pub first_view: Option<[f64; 3]>,
    /// Name of its first owner: whoever is in front of the computer that has it. Empty: there is none.
    pub host: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AboutWorld;

impl Question for AboutWorld {
    type Answer = About;

    fn answer(self, host: &Host) -> Result<About, Refusal> {
        let db = host.world.read()?;
        let (settings, users) = (db.settings()?, db.users()?);
        let owner = users.iter().find(|user| may(user, Right::Ownership)).map(|user| user.name.clone()).unwrap_or_default();
        Ok(About { id: host.world.id().to_string(), name: settings.name, base: settings.base, first_view: settings.first_view, host: owner })
    }
}
