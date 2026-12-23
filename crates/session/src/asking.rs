//! What a guest may ask and change, each under its number: the only list of it. What is only for the host is not in it.
//!
//! A new question or change takes two lines here: its number in `list!`, its fields in `wire!`. Then its answer must travel too, see `wire`.

use crate::local::{Asked, Local};
use crate::lock;
use crate::password::NewPassword;
use crate::scram::hash_secret;
use crate::wire::{decode, encode, wire, Rubbish, Wire};
use crate::{ApplyUndo, ChangeRestorePoints, FindNear, PlanUndo, ReadChangesetObjects, ReadChangesets, ReadContent, ReadObject, ReadRestorePoints, ReadUpload};
use crate::{
    AboutWorld, AddLoreDocuments, AddLoreNote, DrawSavedView, FindLore, FindSights, KeepSavedViews, LoreId, LoreToExport, MoveLoreDocument, ReadLore, ReadLoreNote, ReadLoreTexts, ReadLoreVersion, ReadLoreVersions,
    ReadSavedViews, RemoveLore,
};
use std::sync::{Arc, Mutex};

/// A `Question` or a `Change` that can come from afar.
pub trait Travels: Wire {
    const NUMBER: u8;
}

/// Whoever asks: the window that stands for a guest in the session.
pub(crate) struct Asker {
    pub local: Local,
    /// Hash of what they logged in with.
    pub token: Arc<Mutex<Vec<u8>>>,
}

/// Gives the answer once it is there, as it travels.
pub(crate) type Answer = Box<dyn FnMut() -> Option<Vec<u8>> + Send>;
pub(crate) type Start = Box<dyn FnOnce(&Asker) -> Answer + Send>;

fn answer<T: Wire + Send + 'static>(mut asked: Asked<T>) -> Answer {
    Box::new(move || asked.finished().map(|answer| encode(&answer)))
}

macro_rules! list {
    ($read:ident, $ask:ident: $($number:literal $name:ident),* $(,)?) => {
        $(impl Travels for $name {
            const NUMBER: u8 = $number;
        })*

        fn $read(number: u8, content: &[u8]) -> Result<Start, Rubbish> {
            match number {
                $($number => {
                    let asked: $name = decode(content)?;
                    Ok(Box::new(move |asker: &Asker| answer(asker.local.$ask(asked))))
                })*
                _ => Err(Rubbish),
            }
        }
    };
}

list!(read_question, ask:
    0 ReadSavedViews, 1 FindSights, 2 DrawSavedView, 3 AboutWorld,
    10 ReadLore, 11 ReadLoreNote, 12 ReadLoreVersions, 13 ReadLoreVersion, 14 FindLore, 15 ReadLoreTexts,
    30 ReadObject, 31 FindNear, 32 ReadContent, 33 ReadChangesets, 34 ReadUpload, 35 ReadChangesetObjects, 36 PlanUndo, 37 ReadRestorePoints,
);
list!(read_change, change:
    0 KeepSavedViews,
    10 AddLoreNote, 11 RemoveLore, 12 AddLoreDocuments, 13 MoveLoreDocument,
    30 ApplyUndo, 31 ChangeRestorePoints,
);

wire!(struct AboutWorld {});
wire!(struct ReadSavedViews {});
wire!(struct FindSights {});
wire!(struct DrawSavedView { view, style, scale });
wire!(struct KeepSavedViews { views });

wire!(struct ReadLore {});
wire!(struct ReadLoreNote { note });
wire!(struct ReadLoreVersions { document });
wire!(struct ReadLoreVersion { document, at, user });
wire!(struct FindLore { text });
wire!(struct ReadLoreTexts { what });
wire!(enum LoreToExport { 0 Document(document), 1 DocumentsOf(note), 2 All });
wire!(struct AddLoreNote { kind, name, lat, lon });
wire!(struct RemoveLore { what, is_removed });
wire!(enum LoreId { 0 Note(note), 1 Document(document) });
wire!(struct AddLoreDocuments { note, documents });
wire!(struct MoveLoreDocument { document, before });

/// The two messages of a new password: a question, then a change. They need no right, see `password`.
pub(crate) const OFFER_PASSWORD: u8 = 255;
pub(crate) const CHANGE_PASSWORD: u8 = 255;

pub(crate) fn question(number: u8, content: &[u8]) -> Result<Start, Rubbish> {
    if number != OFFER_PASSWORD {
        return read_question(number, content);
    }
    decode::<()>(content)?;
    Ok(Box::new(|asker: &Asker| answer(asker.local.start_question(|host, person| host.offer_password(person)))))
}

pub(crate) fn change(number: u8, content: &[u8]) -> Result<Start, Rubbish> {
    if number != CHANGE_PASSWORD {
        return read_change(number, content);
    }
    let new: NewPassword = decode(content)?;
    Ok(Box::new(move |asker: &Asker| {
        let kept_token = asker.token.clone();
        answer(asker.local.start_question(move |host, person| {
            let token = host.change_password(person, &new)?;
            // before the answer is given: until then nobody looks whether the old one is still good
            if let Some(token) = &token {
                *lock(&kept_token) = hash_secret(token);
            }
            Ok(token)
        }))
    }))
}
