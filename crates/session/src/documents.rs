//! The live documents a window has open, whoever holds them: it is given the news, and gives back what to say.

use crate::content::LiveNote;
use crate::copy::{LiveCopy, ReadCopy, Unsent};
use crate::live::{DocumentKey, News, Opened, Say};
use crate::right::Refusal;
use crate::shape::missing;
use i18n::tr;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Documents that are not shown any more, but have steps to undo.
const MOST_KEPT: usize = 64;

/// Bytes of a document that are read in a millisecond or two. A longer one is read on another thread: 200 KB take 10 to 20 ms, longer than a
/// frame.
const QUICKLY_READ: usize = 16 << 10;

/// A long document being read.
struct Reading {
    opened: Opened,
    read: Receiver<Option<Read>>,
    /// What came about it meanwhile.
    late: Vec<News>,
}

enum Read {
    Whole(ReadCopy),
    /// What the copy there is lacks: after a cut, the rest of the document is not gone through again.
    Missing(Vec<u8>),
}

#[derive(Default)]
struct Slot {
    copy: Option<LiveCopy>,
    reading: Option<Reading>,
    /// Asked for, and not there yet.
    is_opening: bool,
    failure: Option<Refusal>,
    /// Since the last `outgoing`.
    is_shown: bool,
    /// Those that `Documents::done` and `undone` know of.
    steps: (usize, usize),
}

/// One for a window. A document that is not asked for with `open` during a frame is closed, unless there is something in it to undo or to send.
#[derive(Default)]
pub struct Documents {
    slots: BTreeMap<DocumentKey, Slot>,
    outgoing: Vec<Say>,
    /// Of the lore: one for each step that can be undone, the last one last; then for those that can be redone.
    done: Vec<DocumentKey>,
    undone: Vec<DocumentKey>,
    unsent: Vec<Unsent>,
}

/// Adds or removes the last ones of `key` until there are as many as `count`.
fn align(steps: &mut Vec<DocumentKey>, key: &DocumentKey, count: usize) {
    let known = steps.iter().filter(|step| *step == key).count();
    steps.extend((known..count).map(|_| key.clone()));
    for _ in count..known {
        if let Some(at) = steps.iter().rposition(|step| step == key) {
            steps.remove(at);
        }
    }
}

impl Documents {
    /// To be called at each frame while the document is shown. None until it is there, a frame or two later, or if it cannot be: see
    /// `failure`.
    pub fn open(&mut self, document: &DocumentKey) -> Option<&mut LiveCopy> {
        self.finish_reading(document);
        let slot = self.slots.entry(document.clone()).or_default();
        slot.is_shown = true;
        if slot.copy.is_none() && !slot.is_opening && slot.failure.is_none() {
            slot.is_opening = true;
            self.outgoing.push(Say::Open { document: document.clone(), again: None });
        }
        slot.copy.as_mut()
    }

    /// The notes this window has open as they are now, in the file or not. It does not keep them open.
    pub fn notes(&self) -> impl Iterator<Item = (i64, LiveNote)> {
        self.slots.iter().filter_map(|(document, slot)| match document {
            DocumentKey::Note(id) => Some((*id, slot.copy.as_ref()?.note())),
            _ => None,
        })
    }

    /// One that is there already, whether it is shown or not.
    pub fn copy(&mut self, document: &DocumentKey) -> Option<&mut LiveCopy> {
        self.slots.get_mut(document)?.copy.as_mut()
    }

    /// Leaves it at once, with what could be undone in it: it is no longer in the world.
    pub fn forget(&mut self, document: &DocumentKey) {
        if self.slots.remove(document).is_some_and(|slot| slot.copy.is_some() || slot.is_opening) {
            self.outgoing.push(Say::Close { document: document.clone() });
        }
        self.done.retain(|step| step != document);
        self.undone.retain(|step| step != document);
    }

    /// Why it cannot be opened.
    pub fn failure(&self, document: &DocumentKey) -> Option<&Refusal> {
        self.slots.get(document)?.failure.as_ref()
    }

    /// Takes those that are about open documents, and gives back the others. Also `News::Refused` and `News::StartAgain`, to be told.
    pub fn came(&mut self, news: News) -> Option<News> {
        match news {
            News::Opened { document, opened } => {
                // no longer wanted
                let slot = self.slots.get_mut(&document)?;
                (slot.is_opening, slot.reading) = (false, None);
                match opened {
                    Ok(opened) if opened.state.len() > QUICKLY_READ => {
                        let known = slot.copy.as_ref().and_then(|copy| copy.known_of(&opened));
                        let ((sender, read), to_read) = (channel(), opened.clone());
                        std::thread::spawn(move || {
                            let read = match known {
                                Some(known) => missing(&to_read.state, &known).map(Read::Missing),
                                None => ReadCopy::new(&to_read).map(Read::Whole),
                            };
                            let _ = sender.send(read);
                        });
                        (slot.is_opening, slot.reading) = (true, Some(Reading { opened, read, late: Vec::new() }));
                    }
                    Ok(opened) if slot.copy.as_mut().is_some_and(|copy| copy.go_on(&opened, &opened.state)) => {}
                    Ok(opened) => {
                        let read = ReadCopy::new(&opened);
                        self.begin(&document, &opened, read);
                    }
                    Err(because) => {
                        let copy = slot.copy.take();
                        // a style takes what was made of it with it, and that it left is told where styles are listed
                        if because != Refusal::Gone || !matches!(document, DocumentKey::Draft(_)) {
                            self.unsent.extend(copy.iter().flat_map(LiveCopy::unsent));
                        }
                        slot.failure = Some(because);
                    }
                }
                self.count_steps();
                None
            }
            News::Changed { ref document, number, .. } | News::Cursor { ref document, number, .. } if self.reading(document, number).is_some() => {
                if let Some(reading) = self.reading(document, number) {
                    reading.late.push(news.clone());
                }
                None
            }
            News::Changed { document, number, update } => {
                if let Some(copy) = self.copy_of(&document, number)
                    && !copy.came(&update)
                {
                    self.open_again(&document);
                }
                None
            }
            News::Safe { document, number, author, changes } => {
                // it can be about who this window was before one of its changes was refused
                if let Some(copy) = self.copy_of(&document, number).filter(|copy| copy.author() == author) {
                    copy.are_safe(changes);
                }
                None
            }
            News::Cursor { document, number, cursor } => {
                if let Some(copy) = self.copy_of(&document, number) {
                    copy.move_cursor(cursor);
                }
                None
            }
            News::Refused { ref document, number, taken, .. } => {
                if let Some(copy) = self.copy_of(document, number) {
                    copy.refuse(taken);
                    self.open_again(document);
                }
                Some(news)
            }
            News::StartAgain => {
                self.start_again();
                Some(news)
            }
            _ => Some(news),
        }
    }

    /// The new copy of a document, in place of the one before.
    fn begin(&mut self, document: &DocumentKey, opened: &Opened, read: Option<ReadCopy>) {
        let Some(slot) = self.slots.get_mut(document) else { return };
        let copy = read.and_then(|read| LiveCopy::new(document.clone(), opened, read));
        slot.failure = copy.is_none().then(|| Refusal::Failed(tr!("an unexpected error").into()));
        self.unsent.extend(std::mem::replace(&mut slot.copy, copy).iter().flat_map(LiveCopy::unsent));
    }

    /// Whether a long document is being read: the window must draw itself again soon, nobody else will wake it.
    pub fn is_reading(&self) -> bool {
        self.slots.values().any(|slot| slot.reading.is_some())
    }

    fn reading(&mut self, document: &DocumentKey, number: u64) -> Option<&mut Reading> {
        self.slots.get_mut(document)?.reading.as_mut().filter(|reading| reading.opened.number == number)
    }

    fn finish_reading(&mut self, document: &DocumentKey) {
        let Some(slot) = self.slots.get_mut(document) else { return };
        let read = match slot.reading.as_ref().map(|reading| reading.read.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(read)) => read,
            // a panic, which has already been written to the log
            Some(Err(TryRecvError::Disconnected)) => None,
        };
        let Some(Reading { opened, late, .. }) = slot.reading.take() else { return };
        slot.is_opening = false;
        match read {
            Some(Read::Missing(missing)) if slot.copy.as_mut().is_some_and(|copy| copy.go_on(&opened, &missing)) => {}
            // it could not go on after all
            Some(Read::Missing(_)) => self.begin(document, &opened, ReadCopy::new(&opened)),
            Some(Read::Whole(read)) => self.begin(document, &opened, Some(read)),
            None => self.begin(document, &opened, None),
        }
        self.count_steps();
        for news in late {
            self.came(news);
        }
    }

    fn copy_of(&mut self, document: &DocumentKey, number: u64) -> Option<&mut LiveCopy> {
        self.slots.get_mut(document)?.copy.as_mut().filter(|copy| copy.number() == number)
    }

    fn open_again(&mut self, document: &DocumentKey) {
        let Some(slot) = self.slots.get_mut(document) else { return };
        (slot.is_opening, slot.reading) = (true, None);
        self.outgoing.push(Say::Open { document: document.clone(), again: slot.copy.as_ref().and_then(LiveCopy::again) });
    }

    /// After a cut: whoever answers now does not know what this window has open. What it typed meanwhile is sent, or given by `take_unsent`
    /// if the document was made again.
    pub fn start_again(&mut self) {
        let open: Vec<DocumentKey> = self.slots.iter().filter(|(_, slot)| slot.copy.is_some() || slot.is_opening).map(|(document, _)| document.clone()).collect();
        open.iter().for_each(|document| self.open_again(document));
    }

    /// What to say to the host, once at the end of each frame, and before the world closes.
    pub fn outgoing(&mut self) -> Vec<Say> {
        // also those that are no longer shown
        let read: Vec<DocumentKey> = self.slots.iter().filter(|(_, slot)| slot.reading.is_some()).map(|(document, _)| document.clone()).collect();
        read.iter().for_each(|document| self.finish_reading(document));
        self.count_steps();
        if self.slots.values().filter(|slot| !slot.is_shown).count() > MOST_KEPT {
            // the one with the oldest step; one at each frame is enough
            let oldest = self.done.iter().find(|document| self.slots.get(*document).is_some_and(|slot| !slot.is_shown));
            if let Some(document) = oldest
                && let Some(slot) = self.slots.get_mut(document)
                && let Some(copy) = &mut slot.copy
            {
                copy.forget_steps();
            }
            self.count_steps();
        }
        for (document, slot) in &mut self.slots {
            // while it opens again, what is typed waits: the host may lack what came just before, and would refuse it. See `LiveCopy::go_on`
            if !slot.is_opening
                && let Some(copy) = &mut slot.copy
            {
                self.outgoing.append(&mut copy.outgoing());
                if !slot.is_shown && copy.waiting() == 0 && copy.steps() == (0, 0) {
                    slot.copy = None;
                    self.outgoing.push(Say::Close { document: document.clone() });
                }
            }
        }
        self.slots.retain(|_, slot| slot.is_shown || slot.is_opening || slot.copy.is_some());
        self.slots.values_mut().for_each(|slot| slot.is_shown = false);
        std::mem::take(&mut self.outgoing)
    }

    /// Changes that are not in the world file yet, as far as this window knows.
    pub fn unsafe_changes(&self) -> usize {
        self.slots.values().filter_map(|slot| slot.copy.as_ref()).map(LiveCopy::waiting).sum()
    }

    /// What was typed in them.
    pub fn unsafe_words(&self) -> Vec<Unsent> {
        self.slots.values().filter_map(|slot| slot.copy.as_ref()).flat_map(LiveCopy::unsent).collect()
    }

    /// What was typed here and could not be kept, since the last call.
    pub fn take_unsent(&mut self) -> Vec<Unsent> {
        std::mem::take(&mut self.unsent)
    }

    // ---------------- undo ----------------

    /// Puts the steps of each document in the order in which they were made.
    fn count_steps(&mut self) {
        let is_counted = |slot: &Slot| slot.copy.as_ref().map_or((0, 0), LiveCopy::steps) == slot.steps && slot.copy.as_ref().is_none_or(|copy| copy.changed_at().is_none());
        let mut changed: Vec<(&DocumentKey, &mut Slot)> = self.slots.iter_mut().filter(|(_, slot)| !is_counted(slot)).collect();
        changed.sort_by_key(|(_, slot)| slot.copy.as_ref().and_then(LiveCopy::changed_at));
        for (document, slot) in changed {
            // a document where something new was done keeps none to redo; the others keep theirs, but in another order
            let is_changed = slot.copy.as_mut().is_some_and(LiveCopy::take_is_changed);
            if !document.is_lore() {
                slot.steps = slot.copy.as_ref().map_or((0, 0), LiveCopy::steps);
                continue;
            }
            if is_changed {
                self.undone.clear();
            }
            let steps = slot.copy.as_ref().map_or((0, 0), LiveCopy::steps);
            if steps != slot.steps {
                slot.steps = steps;
                align(&mut self.done, document, steps.0);
                if steps.1 < self.undone.iter().filter(|step| *step == document).count() {
                    align(&mut self.undone, document, steps.1);
                }
            }
        }
    }

    /// Takes back the last thing done in this window, in `within` or in any document of the lore; never what others did. Gives where it
    /// was.
    pub fn undo(&mut self, within: Option<&DocumentKey>) -> Option<DocumentKey> {
        let document = self.step_back(within, false)?;
        if document.is_lore() {
            self.undone.push(document.clone());
        }
        Some(document)
    }

    pub fn redo(&mut self, within: Option<&DocumentKey>) -> Option<DocumentKey> {
        self.step_back(within, true)
    }

    fn step_back(&mut self, within: Option<&DocumentKey>, is_redo: bool) -> Option<DocumentKey> {
        self.count_steps();
        loop {
            let last = if is_redo { self.undone.last() } else { self.done.last() };
            let document = within.or(last)?.clone();
            let is_done = self.slots.get_mut(&document)?.copy.as_mut()?.step_back(is_redo);
            let left = if is_redo { &mut self.undone } else { &mut self.done };
            let before = left.len();
            if is_redo && let Some(at) = left.iter().rposition(|step| *step == document) {
                left.remove(at);
            }
            let is_shorter = left.len() < before;
            self.count_steps();
            if is_done {
                return Some(document);
            }
            // others had already changed all that this step was about: the one before, then
            let is_shorter = is_shorter || !is_redo && self.done.len() < before;
            if within.is_some() || !is_shorter {
                return None;
            }
        }
    }

    /// How many steps `undo` could take.
    pub fn undo_steps(&self, within: Option<&DocumentKey>) -> usize {
        self.steps(within, |copy| copy.steps().0)
    }

    /// How many steps `redo` could take.
    pub fn redo_steps(&self, within: Option<&DocumentKey>) -> usize {
        match within {
            Some(_) => self.steps(within, |copy| copy.steps().1),
            None => self.undone.len(),
        }
    }

    fn steps(&self, within: Option<&DocumentKey>, count: impl Fn(&LiveCopy) -> usize) -> usize {
        self.slots.iter().filter(|(document, _)| within.map_or(document.is_lore(), |within| within == *document)).filter_map(|(_, slot)| slot.copy.as_ref()).map(count).sum()
    }
}
