//! The maps a guest has on screen: the host draws them, and sends the tiles one by one on Bulk, as fast as the line takes them.
//!
//! The guest only says what shows, with the versions it has (`WantedTiles`), and the last word replaces the ones before. What changes later comes
//! by itself. Nothing waits in the line but a few tiles: what left the screen is not sent.

use crate::host::Host;
use crate::line::{Kind, Line, Packet};
use crate::lock;
use crate::wire::{wire, Rubbish};
use map::{MapLook, TileId, TileNews, Viewer};
use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::Notify;

/// That of the window, and the two sides of Compare.
pub const MAPS: u8 = 3;

/// What shows of a map, see `map::Viewer::want`.
#[derive(Clone, PartialEq, Debug)]
pub struct WantedTiles {
    /// One more than the one before, when it only says what became of it. Otherwise everything is told again: the last word replaces the
    /// others in the line, and the host may have missed the one this list follows.
    pub list: u64,
    pub look: MapLook,
    /// Pixels of the pictures for one of the map.
    pub scale: u32,
    /// The most urgent first, with the version the guest has. Empty: the map is closed.
    pub tiles: Vec<(TileId, Option<u64>)>,
}

wire!(struct MapLook { style, is_draft, at });
wire!(struct TileId { zoom, x, y });
wire!(struct TileNews { list, tile, version, png, is_current });
wire!(struct WantedTiles { list, look, scale, tiles });

/// What is told of one of the maps, `Kind::Picture`. None: some of it cannot be drawn. It is tried again, and what comes afterwards says
/// that it could.
pub(crate) type MapNews = (u8, Option<TileNews>);

/// The place of `MapNews` on Bulk.
pub(crate) type MapTile = (u8, Option<TileId>);

struct Shown {
    viewer: Viewer,
    list: u64,
    look: MapLook,
    scale: u32,
    /// They know that some of it cannot be drawn.
    is_failure_told: bool,
}

/// Those of one guest.
#[derive(Default)]
pub(crate) struct Maps {
    /// What the guest said, until a thread that may wait reads it.
    wanted: Mutex<BTreeMap<u8, WantedTiles>>,
    /// Locked as long as pictures are taken: from one thread at a time.
    shown: Mutex<BTreeMap<u8, Shown>>,
    /// There may be something to take.
    woken: Arc<Notify>,
}

impl Maps {
    /// Never waits.
    pub fn want(&self, map: u8, wanted: WantedTiles) -> Result<(), Rubbish> {
        if map >= MAPS {
            return Err(Rubbish);
        }
        lock(&self.wanted).insert(map, wanted);
        self.woken.notify_one();
        Ok(())
    }

    /// As long as there is a connection for Bulk.
    pub async fn send(self: &Arc<Maps>, host: &Arc<Host>, bulk: &Arc<Line<MapTile>>) -> Infallible {
        loop {
            bulk.place().await;
            let (maps, host, bulk) = (self.clone(), host.clone(), bulk.clone());
            let has_more = tokio::task::spawn_blocking(move || maps.fill(&host, &bulk)).await.unwrap_or(false);
            if !has_more {
                self.woken.notified().await;
            }
        }
    }

    /// Until the line has enough, or there is nothing left to take: then false. It may wait.
    fn fill(&self, host: &Host, bulk: &Line<MapTile>) -> bool {
        let mut shown = lock(&self.shown);
        loop {
            // not in the `for`: its lock would last as long
            let wanted = std::mem::take(&mut *lock(&self.wanted));
            for (map, wanted) in wanted {
                self.show(&mut shown, map, wanted, host, bulk);
            }
            if !bulk.has_place() {
                return true;
            }
            let next = shown.iter_mut().find_map(|(&map, shown)| Some((map, shown.viewer.next()?, std::mem::take(&mut shown.is_failure_told))));
            let Some((map, news, was_failure_told)) = next else { break };
            if was_failure_told {
                // it would arrive after this one if it still waits
                bulk.retain_latest(|key| *key != (map, None));
            }
            say(bulk, (map, Some(news)));
        }
        for (&map, shown) in shown.iter_mut() {
            if !shown.is_failure_told && shown.viewer.has_failed() {
                shown.is_failure_told = true;
                say(bulk, (map, None));
            }
        }
        false
    }

    fn show(&self, shown: &mut BTreeMap<u8, Shown>, map: u8, wanted: WantedTiles, host: &Host, bulk: &Line<MapTile>) {
        let WantedTiles { list, look, scale, tiles } = wanted;
        let is_same = shown.get(&map).is_some_and(|before| before.look == look && before.scale == scale && before.list + 1 == list);
        // one that stays on screen in the same look is not taken again: it must not be lost
        let kept: HashSet<TileId> = if is_same { tiles.iter().map(|tile| tile.0).collect() } else { HashSet::new() };
        bulk.retain_latest(|(of, tile)| *of != map || tile.is_some_and(|tile| kept.contains(&tile)));
        if tiles.is_empty() {
            shown.remove(&map);
            return;
        }
        let Some(drawn) = host.tiles.get().and_then(Weak::upgrade) else { return };
        let shown = shown.entry(map).or_insert_with(|| {
            let woken = self.woken.clone();
            Shown { viewer: drawn.viewer(move || woken.notify_one()), list, look: look.clone(), scale, is_failure_told: false }
        });
        (shown.list, shown.look, shown.scale, shown.is_failure_told) = (list, look, scale, false);
        // an empty list before it: then none of them stays
        let forgotten = if is_same { Ok(true) } else { shown.viewer.want(list, &shown.look, scale, &[]) };
        if let Err(e) = forgotten.and_then(|_| shown.viewer.want(list, &shown.look, scale, &tiles)) {
            log::error!("the map of a guest: {e}");
        }
    }
}

fn say(bulk: &Line<MapTile>, news: MapNews) {
    let key = (news.0, news.1.as_ref().map(|news| news.tile));
    match Packet::new(Kind::Picture, &news) {
        Some(packet) => bulk.say_latest(key, packet),
        None => log::error!("too long to be sent: {key:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_tests::Test;
    use std::time::{Duration, Instant};

    #[test]
    fn what_left_the_screen_is_not_sent() {
        let (_test, host) = Test::new();
        let tiles = Arc::new(map::Tiles::new(host.world.clone(), None, map::Fonts::new(), map::Icons::default()).unwrap());
        host.follow(&tiles);
        // nothing leaves: there is no connection
        let (maps, bulk) = (Maps::default(), Line::<MapTile>::bulk());
        let show = |map: u8, list: u64, columns: std::ops::Range<u32>| {
            let look = MapLook { style: "atlas".into(), is_draft: false, at: None };
            let tiles = columns.flat_map(|x| (0..8).map(move |y| (TileId { zoom: 4, x, y }, None))).collect();
            assert!(maps.want(map, WantedTiles { list, look, scale: 1, tiles }).is_ok());
        };
        let fill = || {
            let since = Instant::now();
            while !maps.fill(&host, &bulk) {
                assert!(since.elapsed() < Duration::from_secs(20), "it never comes");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let columns = |map: u8| {
            let waiting = Mutex::new(Vec::new());
            bulk.retain_latest(|&(of, tile)| {
                lock(&waiting).extend(tile.filter(|_| of == map).map(|tile| tile.x));
                true
            });
            waiting.into_inner().unwrap()
        };
        show(0, 1, 0..4);
        fill();
        let first = columns(0);
        assert!(!first.is_empty() && first.iter().all(|x| *x < 4), "{first:?}");
        // the map moves before any of them could leave
        show(0, 2, 8..12);
        fill();
        let second = columns(0);
        assert!(second.len() == first.len() && second.iter().all(|x| (8..12).contains(x)), "{second:?}");
        // it is closed, and another one opened
        show(0, 3, 0..0);
        show(1, 1, 0..4);
        fill();
        assert!(columns(0).is_empty() && !columns(1).is_empty());
    }
}
