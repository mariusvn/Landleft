use crate::host::{Change, Host, Person, Question};
use crate::live::{News, Say};
use crate::right::Refusal;
use crate::lock;
use i18n::tr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use store::Right;

/// What was asked of a session, until its answer comes. Dropped, the answer is thrown away and nobody waits for it.
pub struct Asked<T> {
    answer: Option<Receiver<Result<T, Refusal>>>,
    /// So that the host does not go on for nothing.
    forget: Option<Box<dyn FnOnce() + Send>>,
}

/// Nothing was asked.
impl<T> Default for Asked<T> {
    fn default() -> Asked<T> {
        Asked { answer: None, forget: None }
    }
}

impl<T> Drop for Asked<T> {
    fn drop(&mut self) {
        if let Some(forget) = self.forget.take().filter(|_| self.answer.is_some()) {
            forget();
        }
    }
}

impl<T> Asked<T> {
    /// `forget`: called if the answer is no longer wanted before it comes.
    pub(crate) fn from_afar(answer: Receiver<Result<T, Refusal>>, forget: impl FnOnce() + Send + 'static) -> Asked<T> {
        Asked { answer: Some(answer), forget: Some(Box::new(forget)) }
    }

    pub fn is_running(&self) -> bool {
        self.answer.is_some()
    }

    /// The answer is no longer wanted, but it still counts as running until it is there.
    pub(crate) fn give_up(&mut self) {
        if let Some(forget) = self.forget.take() {
            forget();
        }
    }

    /// The answer, once. Never waits.
    pub fn finished(&mut self) -> Option<Result<T, Refusal>> {
        let answer = match self.answer.as_ref()?.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            // a panic, which has already been written to the log
            Err(TryRecvError::Disconnected) => Err(Refusal::Failed(tr!("an unexpected error").into())),
        };
        self.answer = None;
        Some(answer)
    }
}

/// A window of the program that has the world, or a person this program speaks for. Dropped, it gives up what it asked and waits for the
/// end of it, and of its changes: the file of a world is only closed once nobody reads it.
pub struct Local {
    host: Arc<Host>,
    person: Person,
    wake: Arc<dyn Fn() + Send + Sync>,
    questions: Mutex<Vec<JoinHandle<()>>>,
    /// Nobody waits for the questions any more, whoever still holds an `Asked`.
    is_leaving: Arc<AtomicBool>,
    /// It waits for the one before.
    last_change: Mutex<Option<JoinHandle<()>>>,
}

impl Local {
    pub(crate) fn new(host: Arc<Host>, person: Person, wake: Arc<dyn Fn() + Send + Sync>) -> Local {
        Local { host, person, wake, questions: Mutex::default(), is_leaving: Arc::default(), last_change: Mutex::default() }
    }

    pub fn person(&self) -> Person {
        self.person
    }

    /// For the window, to grey out what would be refused and say why; the session checks again by itself. Never waits.
    pub fn check(&self, right: Right) -> Result<(), Refusal> {
        self.host.check(&self.person, right)
    }

    /// Never waits. Questions are answered in any order, and may not see a change that is not finished.
    pub fn ask<Q: Question>(&self, question: Q) -> Asked<Q::Answer> {
        let is_forgotten = Arc::new(AtomicBool::new(false));
        let reasons_to_stop = [is_forgotten.clone(), self.is_leaving.clone()];
        let mut asked = self.start_question(move |host, person| host.answer(person, question, &|| !reasons_to_stop.iter().any(|reason| reason.load(Ordering::Relaxed))));
        asked.forget = Some(Box::new(move || is_forgotten.store(true, Ordering::Relaxed)));
        asked
    }

    /// Never waits. For what the session answers without checking a right, see `password`.
    pub(crate) fn start_question<T: Send + 'static>(&self, work: impl FnOnce(&Host, &Person) -> Result<T, Refusal> + Send + 'static) -> Asked<T> {
        let person = self.person;
        let (thread, asked) = self.start(move |host| work(host, &person));
        let mut questions = lock(&self.questions);
        questions.retain(|thread| !thread.is_finished());
        questions.push(thread);
        asked
    }

    /// Never waits. The changes of a window are made one after the other, in the order in which it asked for them.
    pub fn change<C: Change>(&self, change: C) -> Asked<C::Done> {
        let person = self.person;
        let mut last_change = lock(&self.last_change);
        let before = last_change.take();
        let (thread, asked) = self.start(move |host| {
            if let Some(before) = before {
                let _ = before.join();
            }
            host.change(&person, change)
        });
        *last_change = Some(thread);
        asked
    }

    /// Something about a live document, see `Documents`. Never waits.
    pub fn say(&self, say: Say) {
        self.host.say(&self.person, say);
    }

    /// Those that came since the last call, for each frame. Never waits.
    pub fn news(&self) -> Vec<News> {
        self.host.news(&self.person)
    }

    fn start<T: Send + 'static>(&self, work: impl FnOnce(&Host) -> Result<T, Refusal> + Send + 'static) -> (JoinHandle<()>, Asked<T>) {
        let ((sender, answer), host, wake) = (channel(), self.host.clone(), self.wake.clone());
        let thread = std::thread::spawn(move || {
            let _ = sender.send(work(&host));
            wake();
        });
        (thread, Asked { answer: Some(answer), forget: None })
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        self.is_leaving.store(true, Ordering::Relaxed);
        let questions = std::mem::take(&mut *lock(&self.questions));
        let last_change = lock(&self.last_change).take();
        for thread in questions.into_iter().chain(last_change) {
            let _ = thread.join();
        }
        self.host.leave(&self.person);
    }
}

#[cfg(test)]
impl<T> Asked<T> {
    pub fn wait(mut self) -> Result<T, Refusal> {
        self.answer.take().expect("something was asked").recv().expect("no panic")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;
    use std::time::{Duration, Instant};
    use store::{Base, NewWorld, World};

    /// Answered once nobody wants the answer.
    struct Endless;

    impl Question for Endless {
        type Answer = bool;

        fn answer(self, _: &Host) -> Result<bool, Refusal> {
            Ok(false)
        }

        fn answer_while(self, _: &Host, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<bool, Refusal> {
            let since = Instant::now();
            while is_wanted() && since.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(!is_wanted())
        }
    }

    #[test]
    fn a_window_that_leaves_does_not_wait_for_a_long_answer() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let window = Host::open(Arc::new(world)).unwrap().join(Identity::Here, || ());
        let asked = window.ask(Endless);
        drop(window);
        assert_eq!(asked.wait(), Ok(true));
    }
}
