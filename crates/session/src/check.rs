//! Reads an update before `yrs` does: a guest may send anything, and `yrs` trusts what it is given. Only what our own copies make
//! gets through: letters and values of the one who sends them, attached to what is already there.
//!
//! The format is the first one of `yrs` 0.26 (`EncoderV1`), the same as Yjs: to be read again when `yrs` changes.

use crate::shape::{ENTRIES, ENTRY_SIZE, TEXT};
use yrs::{ClientID, StateVector};

/// Authors are numbers of 53 bits.
pub(crate) const AUTHORS: u64 = 1 << 53;
/// Of the letters and values of one author.
const LAST_CLOCK: u64 = 1 << 30;

// what a block holds, in the first four bits of its first byte
const FORGOTTEN: u8 = 0;
const DELETED: u8 = 1;
const LETTERS: u8 = 4;
const VALUES: u8 = 8;
// then what it says of itself
const HAS_NAME: u8 = 0b0010_0000;
const HAS_RIGHT: u8 = 0b0100_0000;
const HAS_LEFT: u8 = 0b1000_0000;
/// A value that is a text.
const TEXT_VALUE: u8 = 119;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }

    fn number(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..56).step_by(7) {
            let byte = self.byte()?;
            number |= ((byte & 0x7f) as u64) << shift;
            if byte < 0x80 {
                return Some(number);
            }
        }
        None
    }

    fn text(&mut self) -> Option<&'a str> {
        let length = usize::try_from(self.number()?).ok()?;
        let (text, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        std::str::from_utf8(text).ok()
    }
}

pub(crate) struct Added {
    /// How much larger the document becomes at most, in bytes.
    pub size: usize,
    /// One of them may say that it goes among the letters of the text: see `Shape::is_text_whole`.
    pub has_values: bool,
}

/// None: not an update of `author` to such a document. `known`: what the document holds.
pub(crate) fn added(update: &[u8], author: u64, known: &StateVector, has_text: bool) -> Option<Added> {
    let mut reader = Reader(update);
    let clock_of = |author: u64| (author < AUTHORS).then(|| known.get(&ClientID::new(author)) as u64);
    let mut clock = clock_of(author)?;
    let mut added = Added { size: 0, has_values: false };
    match reader.number()? {
        0 => {}
        1 => {
            let blocks = reader.number()?;
            if reader.number()? != author || reader.number()? != clock {
                return None;
            }
            for _ in 0..blocks {
                added.has_values |= reader.0.first().is_some_and(|info| info & 0b1111 == VALUES);
                let (length, size) = block(&mut reader, author, clock, &clock_of, has_text)?;
                clock += length;
                added.size += size;
                if length == 0 || clock > LAST_CLOCK {
                    return None;
                }
            }
        }
        _ => return None,
    }
    // what it removes
    for _ in 0..reader.number()? {
        let removed_from = reader.number()?;
        let end = if removed_from == author { clock } else { clock_of(removed_from)? };
        for _ in 0..reader.number()? {
            let (first, length) = (reader.number()?, reader.number()?);
            if length == 0 || first + length > end {
                return None;
            }
        }
    }
    reader.0.is_empty().then_some(added)
}

/// Its length, and how many bytes it adds.
fn block(reader: &mut Reader, author: u64, clock: u64, clock_of: &impl Fn(u64) -> Option<u64>, has_text: bool) -> Option<(u64, usize)> {
    let info = reader.byte()?;
    if info == FORGOTTEN {
        return Some((reader.number()?, 0));
    }
    let content = info & 0b1111;
    if info & !(0b1111 | HAS_NAME | HAS_RIGHT | HAS_LEFT) != 0 {
        return None;
    }
    // the letters or values it stands between, which must be there
    for neighbour in [HAS_LEFT, HAS_RIGHT] {
        if info & neighbour != 0 {
            let (of, at) = (reader.number()?, reader.number()?);
            if at >= if of == author { clock } else { clock_of(of)? } {
                return None;
            }
        }
    }
    let mut size = 0;
    // without them it says where it goes
    if info & (HAS_LEFT | HAS_RIGHT) == 0 {
        let is_named = info & HAS_NAME != 0;
        let is_there = reader.number()? == 1 && reader.text()? == if is_named { ENTRIES } else { TEXT };
        if !is_there || content == LETTERS && is_named || content == VALUES && !is_named {
            return None;
        }
        if is_named {
            size += reader.text()?.len();
        }
    }
    match content {
        DELETED => Some((reader.number()?, size)),
        LETTERS if has_text => {
            let letters = reader.text()?;
            Some((letters.encode_utf16().count() as u64, size + letters.len()))
        }
        VALUES => {
            if reader.number()? != 1 || reader.byte()? != TEXT_VALUE {
                return None;
            }
            Some((1, size + ENTRY_SIZE + reader.text()?.len()))
        }
        _ => None,
    }
}
