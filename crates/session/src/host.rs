use crate::keeper::Keeper;
use crate::live::{Applying, DocumentKey, LongWork, Myself, News, Present, Say, Shared};
use crate::local::Local;
use crate::password::Passwords;
use crate::problems::Checked;
use crate::right::{may, Refusal};
use crate::search::Names;
use crate::windows::Windows;
use crate::lock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use store::{Base, Edit, Right, Role, TaggedObjects, User, World};

/// Asked by a window.
pub trait Question: Send + 'static {
    type Answer: Send + 'static;
    /// None: whoever may look at the world.
    const RIGHT: Option<Right> = None;
    /// Refused to whoever is not on the computer that has the world.
    const IS_FOR_HOST: bool = false;

    /// May take its time: never on the thread of a window. Only the session calls it, once the right was checked.
    fn answer(self, host: &Host) -> Result<Self::Answer, Refusal>;

    /// The same, for one that takes long and can stop by itself: when `is_wanted` answers false, nobody waits for the answer any more.
    fn answer_while(self, host: &Host, _is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Self::Answer, Refusal>
    where
        Self: Sized,
    {
        self.answer(host)
    }
}

/// Made by a window.
pub trait Change: Send + 'static {
    type Done: Send + 'static;
    const RIGHT: Right;
    /// Refused to whoever is not on the computer that has the world.
    const IS_FOR_HOST: bool = false;

    /// What takes time and needs nothing of the world: done once the right was checked, before uploads have to wait. `make` gets what it gives.
    fn prepare(self, _is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Self, Refusal>
    where
        Self: Sized,
    {
        Ok(self)
    }

    /// Only the session calls it, once the right was checked. An error leaves the world as it was.
    fn make(self, edit: &mut Edit, by: &User) -> Result<Self::Done, Refusal>;

    /// What it is, if it can keep uploads waiting for long: all windows are told, and it can be stopped. `Edit` then fails by itself.
    fn long_work(&self) -> Option<LongWork> {
        None
    }

    /// For one that takes long: the objects to change, found before uploads have to wait.
    fn find(&self, _world: &World, _is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Option<TaggedObjects>, Refusal> {
        Ok(None)
    }

    /// `make`, for one that takes long: `tell` says how far it is.
    fn make_telling(self, edit: &mut Edit, by: &User, _tell: &dyn Fn(LongWork)) -> Result<Self::Done, Refusal>
    where
        Self: Sized,
    {
        self.make(edit, by)
    }

    /// Once it is in the file: to tell the other windows, see `Host::tell`.
    fn committed(_host: &Host, _done: &Self::Done) {}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Identity {
    /// Whoever is in front of the computer that has the world. They have its file: they speak as its first owner.
    Here,
    /// Someone who logged in, by their `store::User::id`.
    Account(i64),
}

/// Who speaks to a session.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Person {
    pub identity: Identity,
    /// Tells this window from all others of the session, also from another one of the same person.
    pub window: u64,
}

impl Person {
    pub(crate) fn account<'a>(&self, accounts: &'a [User]) -> Option<&'a User> {
        accounts.iter().find(|user| {
            !user.disabled
                && match self.identity {
                    Identity::Here => user.role == Role::Owner,
                    Identity::Account(id) => user.id == id,
                }
        })
    }

    /// None: no such account. One that is disabled may do nothing.
    fn myself(&self, accounts: &[User]) -> Option<Myself> {
        let is_mine = |user: &&User| self.identity == Identity::Account(user.id);
        let user = self.account(accounts).or_else(|| accounts.iter().find(is_mine))?;
        Some(Myself { name: user.name.clone(), role: user.role, rights: user.rights, is_disabled: user.disabled, owner: owner_of(accounts) })
    }

    fn check(&self, accounts: &[User], right: Option<Right>, is_for_host: bool) -> Result<User, Refusal> {
        if is_for_host && self.identity != Identity::Here {
            return Err(Refusal::NotFromAfar);
        }
        let user = self.account(accounts).ok_or(Refusal::NoAccount)?;
        match right.filter(|&right| !may(user, right)) {
            None => Ok(user.clone()),
            Some(right) => Err(Refusal::NotAllowed { right, owner: owner_of(accounts) }),
        }
    }
}

fn owner_of(accounts: &[User]) -> String {
    accounts.iter().find(|user| may(user, Right::Ownership)).map(|user| user.name.clone()).unwrap_or_default()
}

/// Between two looks at what another program did to the accounts.
const LOOK_PERIOD: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(2) };

/// The accounts as they were last read: a window asks at each frame what it may do, and cannot wait for the file.
pub(crate) struct Accounts {
    /// In the order they were added.
    users: Mutex<Vec<User>>,
    /// Held while they are read again: the last ones read are then the last ones kept.
    reading: Mutex<()>,
    looked_at: Mutex<Instant>,
    windows: Arc<Windows>,
}

impl Accounts {
    pub fn check(&self, person: &Person, right: Option<Right>, is_for_host: bool) -> Result<(), Refusal> {
        person.check(&lock(&self.users), right, is_for_host).map(drop)
    }

    /// None: it is disabled.
    pub fn of(&self, person: &Person) -> Option<User> {
        person.account(&lock(&self.users)).cloned()
    }

    /// Takes what another program changed, such as `landleft users`. To be called often, but not by a window: it may read the file.
    pub fn follow(&self, world: &World) {
        {
            let mut looked_at = lock(&self.looked_at);
            if looked_at.elapsed() < LOOK_PERIOD {
                return;
            }
            *looked_at = Instant::now();
        }
        if world.has_changed_elsewhere()
            && let Err(e) = self.read(world)
        {
            log::error!("reading the accounts again: {e}");
        }
    }

    /// Also tells whom it concerns what changed.
    pub fn read(&self, world: &World) -> store::Result<Vec<User>> {
        let _alone = lock(&self.reading);
        let users = world.read()?.users()?;
        let before = std::mem::replace(&mut *lock(&self.users), users.clone());
        // visits do not count
        let seen = |users: &[User]| users.iter().map(|user| User { last_visit: None, ..user.clone() }).collect::<Vec<_>>();
        let (before, now) = (seen(&before), seen(&users));
        if before != now {
            for person in self.windows.people() {
                // the first owner of the file may be somebody else now
                if person.account(&before) != person.account(&now) {
                    self.tell_account(&person);
                }
            }
            self.windows.tell_all(News::ReadAgain(Shared::Accounts));
            self.tell_people();
        }
        Ok(users)
    }

    fn tell_account(&self, person: &Person) {
        let myself = person.myself(&lock(&self.users));
        if let Some(myself) = myself {
            self.windows.tell(person.window, News::Account(myself));
        }
    }

    fn tell_people(&self) {
        let people = {
            let users = lock(&self.users);
            let present = |(person, is_away): (Person, bool)| {
                let user = person.account(&users)?;
                Some(Present { window: person.window, user: user.id, name: user.name.clone(), is_host: person.identity == Identity::Here, is_away })
            };
            self.windows.present().into_iter().filter_map(present).collect()
        };
        self.windows.tell_all(News::People(people));
    }
}

/// Tells all windows of a change that takes long, then that it is over, whatever happened.
struct Telling<'h> {
    host: &'h Host,
    window: u64,
    by: &'h str,
}

impl Telling<'_> {
    fn tell(&self, what: LongWork) {
        for person in self.host.windows.people() {
            let window = (person.window != self.window).then_some(self.window);
            self.host.windows.tell(person.window, News::Applying(Some(Applying { by: self.by.into(), window, what })));
        }
    }
}

impl Drop for Telling<'_> {
    fn drop(&mut self) {
        self.host.tell(News::Applying(None));
    }
}

/// A change that takes long, from the moment its objects are looked for.
struct LongChange {
    person: Person,
    what: LongWork,
    is_cancelled: AtomicBool,
}

/// The session of an open world.
pub struct Host {
    pub(crate) world: Arc<World>,
    pub(crate) base: Base,
    /// Those of the window and of the server, see `Host::follow`.
    pub(crate) tiles: OnceLock<Weak<map::Tiles>>,
    accounts: Arc<Accounts>,
    windows: Arc<Windows>,
    next_window: AtomicU64,
    long_changes: Mutex<Vec<Arc<LongChange>>>,
    pub(crate) keeper: Keeper,
    pub(crate) passwords: Passwords,
    /// Of the objects, read at the first search.
    pub(crate) names: Mutex<Names>,
    /// None: never checked.
    pub(crate) problems: Mutex<Option<Checked>>,
}

impl Host {
    pub fn open(world: Arc<World>) -> store::Result<Arc<Host>> {
        let snapshot = world.read()?;
        let (users, base) = (Mutex::new(snapshot.users()?), snapshot.settings()?.base);
        drop(snapshot);
        let windows = Arc::new(Windows::default());
        let accounts = Arc::new(Accounts { users, reading: Mutex::default(), looked_at: Mutex::new(Instant::now()), windows: windows.clone() });
        let keeper = Keeper::new(world.clone(), accounts.clone(), windows.clone());
        Ok(Arc::new(Host {
            world,
            base,
            tiles: OnceLock::new(),
            accounts,
            windows,
            next_window: AtomicU64::new(1),
            long_changes: Mutex::default(),
            keeper,
            passwords: Passwords::new(),
            names: Mutex::default(),
            problems: Mutex::default(),
        }))
    }

    /// `wake`: called from another thread each time an answer or news are there. It must not wait.
    pub fn join(self: &Arc<Host>, identity: Identity, wake: impl Fn() + Send + Sync + 'static) -> Local {
        let person = Person { identity, window: self.next_window.fetch_add(1, Ordering::Relaxed) };
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        self.windows.add(person, wake.clone());
        self.accounts.tell_account(&person);
        self.accounts.tell_people();
        Local::new(self.clone(), person, wake)
    }

    pub(crate) fn leave(&self, person: &Person) {
        self.keeper.left(person.window);
        self.windows.remove(person.window);
        self.accounts.tell_people();
    }

    /// Their line was cut, or has come back.
    pub(crate) fn set_away(&self, person: &Person, is_away: bool) {
        if self.windows.set_away(person.window, is_away) {
            self.accounts.tell_people();
        }
    }

    pub(crate) fn say(&self, person: &Person, say: Say) {
        if let Say::CancelWork { window, what } = say
            && (window.is_none() || person.identity == Identity::Here)
        {
            let window = window.unwrap_or(person.window);
            self.cancel(Some(what), |whose| whose.window == window);
        }
        self.keeper.say(*person, say);
    }

    /// Stops the long changes of these people. `what`: None for whatever they are.
    pub(crate) fn cancel(&self, what: Option<LongWork>, is_theirs: impl Fn(&Person) -> bool) {
        for long in lock(&self.long_changes).iter() {
            if is_theirs(&long.person) && what.is_none_or(|what| what.is_same_kind(long.what)) {
                long.is_cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn news(&self, person: &Person) -> Vec<News> {
        self.windows.take(person.window)
    }

    /// To be called every few seconds while somebody is there from afar: an account that `landleft users` disables must not wait for them to
    /// ask something. Costs a few microseconds.
    pub(crate) fn follow_accounts(&self) {
        self.accounts.follow(&self.world);
    }

    /// Tells all windows, that of whoever made the change included. Never waits.
    pub(crate) fn tell(&self, news: News) {
        self.windows.tell_all(news);
    }

    /// It is no longer in the world: it closes in every window. Never waits.
    pub(crate) fn forget(&self, document: DocumentKey) {
        self.keeper.forget(document);
    }

    pub(crate) fn check(&self, person: &Person, right: Right) -> Result<(), Refusal> {
        self.accounts.check(person, Some(right), false)
    }

    /// `is_wanted`: false once nobody waits for the answer any more.
    pub(crate) fn answer<Q: Question>(&self, person: &Person, question: Q, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Q::Answer, Refusal> {
        self.follow_accounts();
        self.accounts.check(person, Q::RIGHT, Q::IS_FOR_HOST)?;
        question.answer_while(self, is_wanted)
    }

    /// `is_there`: false once the window leaves, which stops what takes long.
    pub(crate) fn change<C: Change>(&self, person: &Person, change: C, is_there: &(dyn Fn() -> bool + Sync)) -> Result<C::Done, Refusal> {
        // first without the file: whoever may not would make uploads wait
        self.follow_accounts();
        self.accounts.check(person, Some(C::RIGHT), C::IS_FOR_HOST)?;
        let change = change.prepare(is_there)?;
        let Some(work) = change.long_work() else { return self.make(person, change, None) };
        let long = Arc::new(LongChange { person: *person, what: work, is_cancelled: AtomicBool::new(false) });
        lock(&self.long_changes).push(long.clone());
        let is_wanted = || is_there() && !long.is_cancelled.load(Ordering::Relaxed);
        let made = self.make(person, change, Some((work, &is_wanted)));
        lock(&self.long_changes).retain(|other| !Arc::ptr_eq(other, &long));
        // whatever failed because of it
        if made.is_err() && !is_wanted() { Err(Refusal::Cancelled) } else { made }
    }

    /// `long`: for one that takes long, what it is, and whether it must go on.
    fn make<C: Change>(&self, person: &Person, change: C, long: Option<(LongWork, &(dyn Fn() -> bool + Sync))>) -> Result<C::Done, Refusal> {
        let found = match long {
            Some((_, is_wanted)) => change.find(&self.world, is_wanted)?,
            None => None,
        };
        let mut edit = self.world.write()?;
        // as they are now: the wait for the file can be long, and nothing can change them before the end
        let by = person.check(&edit.users()?, Some(C::RIGHT), C::IS_FOR_HOST)?;
        let mut telling = None;
        if let Some((work, is_wanted)) = long {
            edit.give_up_unless(is_wanted);
            let begun = Telling { host: self, window: person.window, by: &by.name };
            begun.tell(work);
            telling = Some(begun);
        }
        if let Some(found) = found {
            edit.use_found(found);
        }
        let done = match &telling {
            Some(telling) => change.make_telling(&mut edit, &by, &|work| telling.tell(work))?,
            None => change.make(&mut edit, &by)?,
        };
        edit.check_wanted()?;
        edit.commit()?;
        drop(telling);
        C::committed(self, &done);
        Ok(done)
    }

    pub(crate) fn read_accounts(&self) -> store::Result<Vec<User>> {
        self.accounts.read(&self.world)
    }
}
