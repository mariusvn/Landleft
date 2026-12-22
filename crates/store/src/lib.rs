//! The world file: one SQLite database holding every object of a world, now and before.
//!
//! - `World` is the open file. `World::read` gives a `Snapshot`, a consistent picture that no upload disturbs;
//!   `World::write` gives the only `Edit`, one transaction that leaves nothing behind unless it is committed.
//! - Everything that lasts is dated with a **revision**: a number that grows by one at each upload. Two uploads never
//!   share one, whatever the clock says, and "the world at a date" is "the world at revision n" (`revision_at`).
//! - Every past version is kept, for ever.

mod blob;
mod edit;
mod error;
mod import;
mod people;
mod query;
mod schema;
mod shape;
mod square;
mod types;
mod upload;
mod world;

pub use edit::Edit;
pub use error::{Error, Result};
pub use import::{ImportReport, Step};
pub use people::{NewUser, Role, Token, User};
pub use query::{counted_value, Changeset, ChangesetFilter, Counts, Db, MapData, RevisionInfo};
pub use shape::{project, units_per_pixel, Frame, Geometry, Place, Shape, BANDS};
pub use types::*;
pub use upload::{Action, Change, Outcome, Refusal, MAX_MEMBERS, MAX_TEXT, MAX_WAY_NODES};
pub use world::{Base, NewWorld, Settings, Snapshot, World};
