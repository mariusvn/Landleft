//! What a window may ask of an open world, what it may change, and the only place that checks rights.
//!
//! - `Host` is the session of a world: one for each world that is open, whoever looks at it.
//! - `Local` is one window that speaks to it from the same program. Asking never waits: `Local::ask` and `Local::change` give an
//!   `Asked`, to be looked at at each frame.
//! - `Remote` is the window of a guest: the same, over a line that may break (`line`). On the host's side, `Guests` gives each of them a
//!   `Local`.
//! - A `Question` and a `Change` are plain data that own what they hold, and so are their answers: they must be able to travel.
//!   Each says itself which right it needs and how the host answers it, in the file of what it is about.
//! - What several people write at once does not go through changes: see `live` for how it travels, `Documents` for the window's side.
//! - Everyone changes their own password: it needs no right, and has its own way in, see `password`.
//! - A change can only write through the `Edit` it is given, once the right was checked in that same transaction.

mod about;
mod accounts;
mod asking;
#[cfg(test)]
mod bad_line;
mod check;
mod content;
mod copy;
mod dictionary;
mod documents;
mod failures;
pub mod geometry;
mod guests;
mod history;
mod host;
mod icons;
mod keeper;
pub mod line;
mod live;
#[cfg(test)]
mod live_tests;
mod local;
mod login;
mod objects;
mod outline;
mod password;
mod problems;
mod properties;
mod reaching;
mod remote;
mod lore;
mod map_picture;
mod maps;
mod right;
mod saved_views;
pub mod scram;
mod search;
mod session;
mod shape;
mod style_tools;
mod styles;
mod tickets;
mod windows;
pub mod wire;

pub use about::{About, AboutWorld};
pub use accounts::{ChangeAccount, ReadAccounts};
pub use asking::Travels;
pub use content::{read_entry, LiveEntry, LiveNote, LiveText, LoreValue};
pub use copy::{LiveCopy, Move, Unsent};
pub use dictionary::{read_tag, tag_text, ApplyDictionary, CorrectTag, DictionaryReport, ReadDictionary};
pub use documents::Documents;
pub use failures::{Failures, Source, WrongPassword};
pub use guests::{protocol, Guests, LineKind, Seat, LINE, RECEIVED, SITTING, WORLD};
pub use history::{
    read_content, ApplyUndo, ChangeRestorePoints, Deed, LeftObjects, PlanUndo, ReadChangesetObjects, ReadChangesets, ReadContent, ReadRestorePoints, ReadUpload, UndoPlan, UndoTarget, UploadDone,
    WorldContent, MOST_CHANGESETS,
};
pub use host::{Change, Host, Identity, Person, Question};
pub use icons::{AddIcon, ReadIcons, RemoveIcon};
pub use live::{Again, Applying, Cursor, DocumentKey, LongWork, Myself, News, Opened, Place, Present, Say, Shared, Spot};
pub use local::{Asked, Local};
pub use login::{Login, LoginFailure};
pub use map_picture::{DrawMapPicture, DrawMapPreview};
pub use maps::{WantedTiles, MAPS};
pub use objects::{level_of, said_name, shapes_near, Difference, Extent, FindNear, NearShape, ObjectDetails, ObjectVersion, Parent, ReadObject, VersionMade, FARTHEST};
pub use outline::{Outline, MOST_PLACES_FROM_AFAR};
pub use password::{new_password, NewPassword, PasswordOffer, WINDOW_PURPOSE};
pub use problems::{CutArea, LooseCoast, Problems, ReadProblems, MOST_PROBLEMS};
pub use properties::{Properties, ReadProperties, SetProperties};
pub use reaching::{Address, Refused};
pub use remote::{Connection, Over, Remote};
pub use lore::{
    AddLoreDocuments, AddLoreNote, FindLore, Lore, LoreId, LoreText, LoreToExport, MoveLoreDocument, ReadLore, ReadLoreNote, ReadLoreTexts, ReadLoreVersion, ReadLoreVersions, RemoveLore,
    MOST_LORE_HITS,
};
pub use right::{may, right_name, Refusal};
pub use saved_views::{ChangeSavedViews, DrawSavedView, FindSights, ReadSavedViews, SavedViewChange, SAVED_VIEW_PICTURE};
pub use search::{FindObjects, FoundObject, Wanted, MOST_HITS};
pub use session::Session;
pub use style_tools::{selectors, FindRuleOutline, FindRulesUsed, FindUnder, ReadFontFamilies, SeenPart, Under};
pub use styles::{free_name, styles_of, AddStyle, PublishStyle, ReadPublication, ReadStyles, RemoveStyle, SharedStyle, ShowStyle, Styles};
pub use tickets::Tickets;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// What is behind these locks is replaced whole: a thread that panicked left nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
