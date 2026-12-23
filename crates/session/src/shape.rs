//! The part of a live document that a window and its host have in common: a `yrs` document made of one text and of names with their
//! values. Each kind of document uses what it needs of them.

use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Any, ClientID, Doc, GetString, Map, MapRef, OffsetKind, Options, Out, ReadTxn, StateVector, Text, TextRef, Transact, Update};

pub(crate) const TEXT: &str = "text";
pub(crate) const ENTRIES: &str = "entries";
/// What an entry takes beside its name and its value, about.
pub(crate) const ENTRY_SIZE: usize = 100;

/// What a document holds, without who wrote it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Content {
    pub text: String,
    pub entries: BTreeMap<String, String>,
}

impl Content {
    pub fn size(&self) -> usize {
        self.text.len() + self.entries.iter().map(|(name, value)| name.len() + value.len() + ENTRY_SIZE).sum::<usize>()
    }
}

pub(crate) struct Shape {
    pub doc: Doc,
    pub text: TextRef,
    pub entries: MapRef,
}

impl Shape {
    pub fn new(author: u64) -> Shape {
        // places in a text are counted as its letters are numbered: `StickyIndex` mixes the two
        let doc = Doc::with_options(Options { offset_kind: OffsetKind::Utf16, ..Options::with_client_id(ClientID::new(author)) });
        let (text, entries) = (doc.get_or_insert_text(TEXT), doc.get_or_insert_map(ENTRIES));
        Shape { doc, text, entries }
    }

    /// A document that nobody has changed yet.
    pub fn fill(&self, content: &Content) {
        let mut transaction = self.doc.transact_mut();
        if !content.text.is_empty() {
            self.text.insert(&mut transaction, 0, &content.text);
        }
        for (name, value) in &content.entries {
            self.entries.insert(&mut transaction, name.as_str(), value.as_str());
        }
    }

    /// How many letters and values of each author it holds.
    pub fn known(&self) -> StateVector {
        self.doc.transact().state_vector()
    }

    /// False: it cannot be read. If it panics, this document must no longer be used.
    pub fn apply(&self, update: &[u8]) -> bool {
        let Ok(update) = Update::decode_v1(update) else { return false };
        // dropped by a panic, a transaction would commit, and a second panic ends the program
        let mut transaction = ManuallyDrop::new(self.doc.transact_mut());
        let is_applied = transaction.apply_update(update).is_ok();
        transaction.commit();
        drop(ManuallyDrop::into_inner(transaction));
        is_applied
    }

    pub fn content(&self) -> Content {
        let transaction = self.doc.transact();
        let entries = self.entries.iter(&transaction).filter_map(|(name, value)| Some((name.to_string(), value_text(&value)?))).collect();
        Content { text: self.text.get_string(&transaction), entries }
    }

    /// Whether its text is made of letters alone. Anything else would count as one, and what is typed next would land beside its place.
    pub fn is_text_whole(&self) -> bool {
        let transaction = self.doc.transact();
        self.text.len(&transaction) as usize == self.text.get_string(&transaction).encode_utf16().count()
    }

    /// All of it, as one update.
    pub fn state(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&StateVector::default())
    }
}

/// What a state holds beyond what is `known`, as an update. `known`: see `encoded`. None: it cannot be read.
pub(crate) fn missing(state: &[u8], known: &[u8]) -> Option<Vec<u8>> {
    yrs::diff_updates_v1(state, known).ok()
}

/// `Shape::known`, for another thread.
pub(crate) fn encoded(known: &StateVector) -> Vec<u8> {
    known.encode_v1()
}

/// None: our copies make no such value.
pub(crate) fn value_text(value: &Out) -> Option<String> {
    if let Out::Any(Any::String(text)) = value { Some(text.to_string()) } else { None }
}
