//! What an editor sends: a list of changes, all of them applied or none.

use crate::edit::Edit;
use crate::types::*;
use crate::Error;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Create,
    Modify,
    /// `if_unused`: an object still used by others is left alone instead of refusing the whole upload.
    Delete { if_unused: bool },
}

/// One change of an osmChange document.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Change {
    pub action: Action,
    /// Negative: a placeholder, for an object created earlier in the same upload (or by this change).
    pub id: i64,
    /// The version the editor changed; ignored when creating.
    pub version: u32,
    pub tags: Tags,
    /// Its nodes and members may be placeholders. When deleting, only its kind counts.
    pub data: Data,
}

/// What became of a change, in the order of the upload.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Outcome {
    pub kind: Kind,
    /// As the editor wrote it.
    pub old_id: i64,
    /// Its number and version now; None once deleted.
    pub now: Option<(i64, u32)>,
}

/// Why an upload is refused. The server gives each one the exact words editors expect.
#[derive(Debug)]
pub enum Refusal {
    VersionMismatch { kind: Kind, id: i64, sent: u32, current: u32 },
    NotFound { kind: Kind, id: i64 },
    AlreadyDeleted { kind: Kind, id: i64 },
    /// Deleting what visible ways or relations still use.
    UsedByWays { node: i64, ways: Vec<i64> },
    UsedByRelations { kind: Kind, id: i64, relations: Vec<i64> },
    /// Nodes of a way that do not exist or are deleted.
    MissingNodes { way: i64, nodes: Vec<i64> },
    MissingMembers { relation: i64, kind: Kind, ids: Vec<i64> },
    /// A placeholder no earlier change created.
    UnknownPlaceholder { kind: Kind, id: i64 },
    /// Two objects created with the same placeholder.
    RepeatedPlaceholder { kind: Kind, id: i64 },
    WayWithoutNodes { way: i64 },
    TooManyNodes { way: i64, found: usize },
    TooManyMembers { relation: i64, found: usize },
    OutsideWorld { node: i64 },
    RepeatedKey { kind: Kind, id: i64, key: String },
    /// A key, value or role over `MAX_TEXT` characters.
    TextTooLong { kind: Kind, id: i64 },
    Store(Error),
}

pub const MAX_WAY_NODES: usize = 2_000;
pub const MAX_MEMBERS: usize = 32_000;
/// Characters, not bytes.
pub const MAX_TEXT: usize = 255;

impl<E: Into<Error>> From<E> for Refusal {
    fn from(e: E) -> Refusal {
        Refusal::Store(e.into())
    }
}

impl Edit<'_> {
    /// Applies an upload to an open changeset. On a refusal, drop the edit: it holds the changes made so far.
    /// That the changeset is open and belongs to the user is for the caller to check, in this same edit.
    pub fn upload(&mut self, _changeset: i64, _changes: &[Change]) -> Result<Vec<Outcome>, Refusal> {
        todo!("block S3")
    }
}
