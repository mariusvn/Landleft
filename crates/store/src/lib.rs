//! The world file: one SQLite database holding every object of a world, now and before.
//!
//! - `World` is the open file. `World::read` gives a `Snapshot`, a consistent picture that no upload disturbs;
//!   `World::write` gives the only `Edit`, one transaction that leaves nothing behind unless it is committed.
//! - Everything that lasts is dated with a **revision**: a number that grows by one at each upload. Two uploads never
//!   share one, whatever the clock says, and "the world at a date" is "the world at revision n" (`revision_at`).
//! - Every past version is kept, for ever.
//! - What is drawn (`Shape`) is prepared by the upload itself, in the same transaction: the map is never out of step.

mod blob;
mod dictionary;
mod edit;
mod error;
mod export;
mod icon;
mod import;
mod lore;
mod osm_tags;
mod people;
pub mod protobuf;
mod query;
mod restore;
mod saved_view;
mod schema;
mod search;
mod shape;
mod sort;
mod square;
mod styles;
pub mod time;
mod types;
mod upload;
mod world;
pub mod xml;

pub use dictionary::{all_fields, models, DictionaryEntry, Field, FieldKind};
pub use edit::Edit;
pub use error::{Error, Result};
pub use export::{DataFormat, DataOptions};
pub use import::{ImportReport, Step};
pub use lore::{
    lore_field, lore_kind, ChronicleEntry, LoreDate, LoreDocument, LoreField, LoreFieldKind, LoreFound, LoreHit, LoreKind, LoreNote, LoreNoteDetails, LoreProperty, LoreThing, LoreVersion, RemovedLore,
    LORE_KINDS,
};
pub use osm_tags::{is_known, known_fields, known_tag, names_things, KnownTag, KNOWN_TAGS};
pub use people::{NewUser, Right, Rights, Role, Token, User};
pub use restore::{Left, LeftBecause, RestorePoint, Undo};
pub use saved_view::{SavedView, Sights};
pub use search::{fold, TaggedObjects};
pub use query::{counted_value, Changeset, ChangesetFilter, Counts, Db, MapData, RevisionInfo};
pub use styles::{Published, StoredStyle};
pub use shape::rules::{first_zoom, is_area};
pub use shape::{is_cut, project, units_per_pixel, Frame, Geometry, OpenCoast, OpenRing, Place, Redrawn, Shape, BANDS, LAST_ZOOM};
pub use types::*;
pub use upload::{Action, Change, Outcome, Refusal, MAX_MEMBERS, MAX_TEXT, MAX_WAY_NODES};
pub use world::{Base, NewWorld, Settings, Snapshot, World};
