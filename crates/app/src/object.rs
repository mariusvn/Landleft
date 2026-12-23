//! What the Object panel says of an object, in words.

use crate::measure;
use crate::outline::Outline;
use i18n::tr;
use session::{Difference, ObjectDetails};
use store::{Kind, Object, Revision};

/// An object at a moment: None is the present.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wanted {
    pub kind: Kind,
    pub id: i64,
    pub at: Option<Revision>,
    /// The last upload of the world: after another one, everything is read again.
    pub known: Revision,
}

pub struct Details {
    pub wanted: Wanted,
    pub outline: Outline,
    /// What each of `read.versions` changed, a line each.
    pub changes: Vec<Vec<String>>,
    /// The rest, without its outline.
    pub read: ObjectDetails,
}

impl Details {
    pub fn new(wanted: Wanted, mut read: ObjectDetails) -> Details {
        let changes = read.versions.iter().map(|version| in_words(&version.changes)).collect();
        Details { wanted, outline: std::mem::take(&mut read.outline).into(), changes, read }
    }
}

/// Its name, else the tag that says best what it is, else its number.
pub fn name_of(object: &Object) -> String {
    session::said_name(&object.tags).unwrap_or_else(|| title(object.kind(), object.id))
}

/// "way 135808305".
pub fn title(kind: Kind, id: i64) -> String {
    let kind = match kind {
        Kind::Node => tr!("node"),
        Kind::Way => tr!("way"),
        Kind::Relation => tr!("relation"),
    };
    format!("{kind} {id}")
}

/// What a version changed.
fn in_words(changes: &[Difference]) -> Vec<String> {
    if changes.is_empty() {
        return vec![tr!("Nothing changed").into()];
    }
    let words = |change: &Difference| -> String {
        match change {
            Difference::Created => tr!("Created").into(),
            Difference::Imported => tr!("Imported").into(),
            Difference::Deleted => tr!("Deleted").into(),
            Difference::Restored => tr!("Restored").into(),
            Difference::Added((key, value)) => tr!("Added {tag}", tag = format!("{key}={value}")),
            Difference::Changed { key, old, new } => tr!("Changed {key} from {old} to {new}", key = key, old = old, new = new),
            Difference::Removed((key, value)) => tr!("Removed {tag}", tag = format!("{key}={value}")),
            &Difference::Moved { from, to } => tr!("Moved by {distance}", distance = measure::distance_text(measure::distance(from, to))),
            Difference::Nodes { added: 0, removed: 0 } => tr!("Nodes in another order").into(),
            Difference::Nodes { added, removed } => tr!("Nodes: {added} added, {removed} removed", added = added, removed = removed),
            Difference::Members { added: 0, removed: 0 } => tr!("Roles or order of the members").into(),
            Difference::Members { added, removed } => tr!("Members: {added} added, {removed} removed", added = added, removed = removed),
        }
    };
    changes.iter().map(words).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;

    #[test]
    fn changes_are_told_in_words() {
        let tag = |key: &str, value: &str| (key.to_string(), value.to_string());
        let moved = Difference::Moved { from: spot_of(0.0, 0.0), to: spot_of(0.0, 0.001) };
        assert_eq!(in_words(&[Difference::Removed(tag("a", "1")), moved]), ["Removed a=1", "Moved by 111.3 m"]);
        let changed = Difference::Changed { key: "building".into(), old: "yes".into(), new: "house".into() };
        assert_eq!(in_words(&[changed, Difference::Nodes { added: 0, removed: 1 }]), ["Changed building from yes to house", "Nodes: 0 added, 1 removed"]);
        assert_eq!(in_words(&[Difference::Nodes { added: 0, removed: 0 }]), ["Nodes in another order"]);
        assert_eq!(in_words(&[]), ["Nothing changed"]);
    }
}
