//! Who is there, and the news that wait for each window.

use crate::host::Person;
use crate::live::{News, Place};
use crate::lock;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A window that takes no news for so long starts again from the present.
const MOST_KEPT: usize = 10_000;
/// Bytes.
const LARGEST_KEPT: usize = 64 << 20;

type Wake = Arc<dyn Fn() + Send + Sync>;

struct Window {
    person: Person,
    /// See `Present::is_away`.
    is_away: bool,
    wake: Wake,
    kept: Vec<News>,
    size: usize,
    /// Those of which only the last one counts.
    latest: BTreeMap<Place, News>,
}

/// By `Person::window`.
#[derive(Default)]
pub(crate) struct Windows(Mutex<BTreeMap<u64, Window>>);

impl Windows {
    pub fn add(&self, person: Person, wake: Wake) {
        lock(&self.0).insert(person.window, Window { person, is_away: false, wake, kept: Vec::new(), size: 0, latest: BTreeMap::new() });
    }

    pub fn remove(&self, window: u64) {
        lock(&self.0).remove(&window);
    }

    pub fn people(&self) -> Vec<Person> {
        lock(&self.0).values().map(|window| window.person).collect()
    }

    /// With `Present::is_away`.
    pub fn present(&self) -> Vec<(Person, bool)> {
        lock(&self.0).values().map(|window| (window.person, window.is_away)).collect()
    }

    /// Whether this is new.
    pub fn set_away(&self, window: u64, is_away: bool) -> bool {
        lock(&self.0).get_mut(&window).is_some_and(|window| std::mem::replace(&mut window.is_away, is_away) != is_away)
    }

    /// Never waits, whatever the window does.
    pub fn tell(&self, to: u64, news: News) {
        let wake = {
            let mut windows = lock(&self.0);
            let Some(window) = windows.get_mut(&to) else { return };
            // otherwise it was already woken up
            let wake = (window.kept.is_empty() && window.latest.is_empty()).then(|| window.wake.clone());
            match news.place() {
                Some(place) => drop(window.latest.insert(place, news)),
                None => {
                    window.size += news.size();
                    window.kept.push(news);
                    if window.kept.len() > MOST_KEPT || window.size > LARGEST_KEPT {
                        (window.kept, window.size) = (vec![News::StartAgain], 0);
                    }
                }
            }
            wake
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    pub fn tell_all(&self, news: News) {
        self.people().into_iter().for_each(|person| self.tell(person.window, news.clone()));
    }

    /// Those that must all arrive come first, in their order.
    pub fn take(&self, window: u64) -> Vec<News> {
        let mut windows = lock(&self.0);
        let Some(window) = windows.get_mut(&window) else { return Vec::new() };
        window.size = 0;
        let mut news = std::mem::take(&mut window.kept);
        news.extend(std::mem::take(&mut window.latest).into_values());
        news
    }
}
