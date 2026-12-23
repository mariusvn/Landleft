//! From an upload to the picture that shows it, and what is kept meanwhile.

use map::{Block, Fonts, Icons, MapLook, Style, TileId, TileLimits, TileNews, Tiles, Viewer};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;
use store::{Base, Data, NewWorld, Object, World};

const LONG: Duration = Duration::from_secs(60);

fn new_world(folder: &Path) -> Arc<World> {
    Arc::new(World::create(&folder.join("w.landleft"), &NewWorld { name: "W", base: Base::Land, owner: "o" }).unwrap())
}

fn tiles(world: &Arc<World>, limits: TileLimits) -> Tiles {
    Tiles::with(world.clone(), Style::atlas(), Fonts::new(), Icons::default(), limits).unwrap()
}

type NewObject<'a> = (i64, &'a [(&'a str, &'a str)], Data);

fn save(world: &World, objects: &[NewObject]) {
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    for (id, tags, data) in objects {
        let tags = tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect();
        edit.save(&Object { id: *id, version: 1, revision: 0, visible: true, tags, data: data.clone() }).unwrap();
    }
    edit.commit().unwrap();
}

/// A building of 60,000 × 60,000 units of 1e-7 degree: a tile and more at zoom 16. `id`: of its way, and of its nodes times ten.
fn build(world: &World, id: i64, lat: i32, lon: i32) {
    let corner = |rank: i64, lat, lon| (id * 10 + rank, &[][..], Data::Node { lat, lon });
    let nodes = [corner(1, lat, lon), corner(2, lat + 60_000, lon), corner(3, lat + 60_000, lon + 60_000), corner(4, lat, lon + 60_000)];
    save(world, &nodes);
    save(world, &[(id, &[("building", "yes")], Data::Way([1, 2, 3, 4, 1].map(|rank| id * 10 + rank).to_vec()))]);
}

fn wait_for(news: &Receiver<()>, is_there: impl Fn() -> bool) {
    while !is_there() {
        news.recv_timeout(LONG).unwrap();
    }
}

#[test]
fn an_upload_shows() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = Tiles::new(world.clone(), Style::atlas(), Fonts::usual(), Icons::default()).unwrap();
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    let empty = tiles.png(16, 32768, 32767, 1).unwrap();
    let (block, _) = Block::of_tile(16, 32768, 32767);
    let before = tiles.picture(block, 1).unwrap();
    assert!(before.is_current && tiles.picture(block, 2).is_none());
    // far away, and as current after the upload as before
    let elsewhere = tiles.png(16, 100, 100, 1).unwrap();

    build(&world, 1, 0, 0);
    tiles.world_changed().unwrap();
    assert!(!tiles.picture(block, 1).unwrap().is_current && tiles.picture(Block::of_tile(16, 100, 100).0, 1).unwrap().is_current);
    let drawn = tiles.usage().drawn;
    assert_eq!(tiles.png(16, 100, 100, 1).unwrap(), elsewhere);
    assert_eq!(tiles.usage().drawn, drawn);

    assert_ne!(tiles.png(16, 32768, 32767, 1).unwrap(), empty);
    let after = tiles.picture(block, 1).unwrap();
    assert!(after.is_current && after.number > before.number);
    assert!(news.try_iter().count() >= 3);
    // what the window wants comes without being waited for
    tiles.want(&[block], 2);
    wait_for(&news, || tiles.picture(block, 2).is_some());
}

/// The picture of each moment is kept while it is the present, then compared with what is drawn of it later.
#[test]
fn the_window_shows_the_world_as_it_was() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits { file: Some(directory.path().join("tiles.sqlite")), ..Default::default() });
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    // around (0, 0): four blocks that meet there, and one that is far
    let blocks: Vec<Block> = [(32767, 32767), (32768, 32767), (32767, 32768), (32768, 32768), (100, 100)].map(|(x, y)| Block::of_tile(16, x, y).0).into();
    let see = || {
        tiles.want(&blocks, 1);
        wait_for(&news, || blocks.iter().all(|&block| tiles.picture(block, 1).is_some_and(|picture| picture.is_current)));
        blocks.iter().map(|&block| tiles.picture(block, 1).unwrap().image.rgba.clone()).collect::<Vec<_>>()
    };
    let mut moments = vec![(0, see())];
    // the third is on the corner of the four blocks
    for (id, (lat, lon)) in [(100_000, 100_000), (100_000, -200_000), (-30_000, -30_000), (-200_000, 100_000)].into_iter().enumerate() {
        build(&world, id as i64 + 1, lat, lon);
        tiles.world_changed().unwrap();
        moments.push((world.read().unwrap().revision, see()));
    }
    assert!(moments.windows(2).all(|pair| pair[0].1 != pair[1].1));
    let far = tiles.picture(blocks[4], 1).unwrap().number;
    let present = tiles.png(16, 32771, 32765, 1).unwrap();
    for (revision, seen) in moments.iter().rev().chain(&moments) {
        tiles.show_at(Some(*revision)).unwrap();
        assert!(see() == *seen, "revision {revision}");
    }
    // nothing ever changed there: its picture serves every date; and the server only knows the present
    assert_eq!(tiles.picture(blocks[4], 1).unwrap().number, far);
    assert_eq!(tiles.png(16, 32771, 32765, 1).unwrap(), present);

    // an upload while the past is shown, also where the past was the same as the present until now
    let (revision, seen) = &moments[2];
    tiles.show_at(Some(*revision)).unwrap();
    see();
    build(&world, 9, 100_000, 180_000);
    let far_tile = tiles.png(16, 100, 100, 1).unwrap();
    tiles.world_changed().unwrap();
    assert!(see() == *seen);
    assert_ne!(tiles.png(16, 32771, 32765, 1).unwrap(), present);
    assert_eq!(tiles.png(16, 100, 100, 1).unwrap(), far_tile);
    tiles.show_style(Some(Style::night()));
    assert!(see() != *seen);
    tiles.show_style(Some(Style::atlas()));
    assert!(see() == *seen);
    tiles.show_at(None).unwrap();
    assert!(see() != moments[4].1);
}

#[test]
fn a_block_is_drawn_once_and_only_if_wanted() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits { cores: 1, ..Default::default() });
    let (told, answers) = channel();
    let ask = |x: u32| {
        let told = told.clone();
        tiles.ask_png("atlas", 14, x, 8000, 1, move |png| told.send((x, png.unwrap())).unwrap_or_default()).unwrap()
    };
    // the first keeps the only thread busy while the others come and go
    let first = ask(0);
    let same: Vec<_> = (8..16).map(ask).collect();
    let gone: Vec<_> = (16..160).map(ask).collect();
    drop(gone);
    let got: Vec<u32> = (0..9).map(|_| answers.recv_timeout(LONG).unwrap().0).collect();
    assert_eq!(got, [vec![0], (8..16).collect()].concat());
    // the one that may have started already
    assert!((2..=3).contains(&tiles.usage().drawn), "{:?}", tiles.usage());
    assert!(answers.recv_timeout(Duration::from_millis(100)).is_err());
    drop((first, same));
    assert!(tiles.ask_png("no such style", 14, 0, 0, 1, |_| ()).is_none());
}

#[test]
fn the_window_and_the_server_share() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits { cores: 1, ..Default::default() });
    let blocks: Vec<Block> = (0..40).map(|x| Block { zoom: 12, x, y: 3 }).collect();
    tiles.want(&blocks, 1);
    // forty blocks were asked for before this one
    tiles.png(12, 0, 0, 1).unwrap();
    assert!(tiles.usage().drawn < 10, "{:?}", tiles.usage());
    let shown = blocks.iter().filter(|&&block| tiles.picture(block, 1).is_some()).count();
    // the most urgent first
    assert!(blocks[..shown].iter().all(|&block| tiles.picture(block, 1).is_some()));
    // scrolled away: the rest is not drawn
    tiles.want(&[], 1);
    let drawn = tiles.usage().drawn;
    std::thread::sleep(Duration::from_millis(200));
    assert!(tiles.usage().drawn <= drawn + 1);
}

#[test]
fn memory_is_bounded_but_for_the_screen() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let one = 2048 * 2048 * 4;
    let tiles = tiles(&world, TileLimits { memory: 3 * one, ..Default::default() });
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    let screen: Vec<Block> = (0..5).map(|x| Block { zoom: 12, x, y: 3 }).collect();
    tiles.want(&screen, 1);
    let is_shown = || screen.iter().all(|&block| tiles.picture(block, 1).is_some());
    wait_for(&news, is_shown);
    for x in 0..4 {
        tiles.png(12, x * 8, 0, 1).unwrap();
    }
    assert!(is_shown() && tiles.usage().memory <= 6 * one);
    tiles.want(&[], 1);
    tiles.png(12, 80, 0, 1).unwrap();
    assert!(tiles.usage().memory <= 3 * one);
}

#[test]
fn tiles_survive_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let limits = || TileLimits { file: Some(directory.path().join("cache/tiles.sqlite")), ..Default::default() };
    let at = |x: u32| Block::of_tile(16, x, 32767).0;
    let open = || {
        let tiles = tiles(&world, limits());
        let (told, news) = channel();
        tiles.on_picture(move || told.send(()).unwrap_or_default());
        (tiles, news)
    };
    build(&world, 1, 0, 0);
    build(&world, 2, 0, 1_000_000);
    let (first, _news) = open();
    let (near, far) = (first.png(16, 32768, 32767, 1).unwrap(), first.png(16, 32950, 32767, 1).unwrap());
    let picture = first.picture(at(32768), 1).unwrap().image;
    // dropping it waits until what was drawn is kept
    drop(first);

    let (second, news) = open();
    assert_eq!((second.png(16, 32768, 32767, 1).unwrap(), second.png(16, 32950, 32767, 1).unwrap()), (near.clone(), far.clone()));
    // for the window, the picture is put together again
    second.want(&[at(32768)], 1);
    wait_for(&news, || second.picture(at(32768), 1).is_some());
    let again = second.picture(at(32768), 1).unwrap();
    assert!(again.is_current && *again.image == *picture);
    assert_eq!(second.usage().drawn, 0);
    // stale on the disk too
    build(&world, 3, 10_000, 70_000);
    second.world_changed().unwrap();
    assert_ne!(second.png(16, 32769, 32766, 1).unwrap(), near);
    drop(second);

    // it stops two pixels before the block above, where its shadow and its edge could show
    build(&world, 4, -60_500, 10_000);
    let (third, _news) = open();
    assert_eq!(third.png(16, 32950, 32767, 1).unwrap(), far);
    assert_eq!(third.usage().drawn, 0, "nothing changed there");
    third.png(16, 32768, 32768, 1).unwrap();
    third.png(16, 32768, 32767, 1).unwrap();
    assert_eq!(third.usage().drawn, 2);
}

#[test]
fn another_program_is_noticed() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits::default());
    let (block, _) = Block::of_tile(16, 32768, 32767);
    tiles.png(16, 32768, 32767, 1).unwrap();
    let (told, changes) = channel();
    tiles.on_change(move |change| told.send(change.clone()).is_ok());
    build(&World::open(world.path()).unwrap(), 1, 0, 0);
    while tiles.picture(block, 1).unwrap().is_current {
        std::thread::sleep(Duration::from_millis(20));
    }
    let change = changes.recv_timeout(LONG).unwrap();
    assert!(change.revision == 2 && change.areas.is_some_and(|areas| !areas.is_empty()));
}

#[test]
fn a_failure_is_told_and_tried_again() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits::default());
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    // the shapes cannot be read any more
    let file = rusqlite::Connection::open(world.path()).unwrap();
    file.execute_batch("ALTER TABLE shape RENAME TO lost").unwrap();
    let block = Block { zoom: 14, x: 5, y: 5 };
    tiles.want(&[block], 1);
    wait_for(&news, || tiles.failure().is_some());
    assert!(tiles.png(14, 40, 40, 1).is_err() && tiles.picture(block, 1).is_none());
    // not again and again
    while news.recv_timeout(Duration::from_millis(300)).is_ok() {}
    // it is back, and drawn without being asked for
    file.execute_batch("ALTER TABLE lost RENAME TO shape").unwrap();
    wait_for(&news, || tiles.picture(block, 1).is_some());
    assert!(tiles.failure().is_none());
    // what is wanted once stays so
    let (near, _) = Block::of_tile(16, 1820, 14_100);
    tiles.want(&[near], 1);
    wait_for(&news, || tiles.picture(near, 1).is_some());
    let first = tiles.picture(near, 1).unwrap().number;
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    edit.commit().unwrap();
    tiles.world_changed().unwrap();
    assert!(tiles.picture(near, 1).unwrap().is_current, "nothing changed there");
    save(&world, &[(900, &[("place", "town"), ("name", "Ys")], inside(near))]);
    tiles.world_changed().unwrap();
    wait_for(&news, || tiles.picture(near, 1).is_some_and(|picture| picture.is_current && picture.number > first));
}

/// A node in the middle of a block.
fn inside(block: Block) -> Data {
    let part = |rank: u32| (rank as f64 + 0.5) / (1u32 << (block.zoom - 3)) as f64;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * part(block.y))).sinh().atan().to_degrees();
    Data::Node { lat: (lat * 1e7) as i32, lon: ((part(block.x) - 0.5) * 3.6e9) as i32 }
}

#[test]
fn styles_are_served_side_by_side() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    build(&world, 1, 0, 0);
    let tiles = tiles(&world, TileLimits::default());
    let words = |tiles: &Tiles| tiles.styles().into_iter().map(|style| style.0).collect::<Vec<_>>();
    assert_eq!(words(&tiles), ["atlas", "chart", "night"]);
    let png = |style: &str| {
        let (tell, told) = channel();
        let _asked = tiles.ask_png(style, 16, 32768, 32767, 1, move |png| tell.send(png.unwrap()).unwrap_or_default()).unwrap();
        told.recv_timeout(LONG).unwrap()
    };
    let (atlas, night) = (png("atlas"), png("night"));
    assert!(atlas != night && atlas == tiles.png(16, 32768, 32767, 1).unwrap());
    let drawn = tiles.usage().drawn;

    // a world with a style of its own: the others stay as they are
    let mut own = Style::chart();
    own.name = "Île d'Ys".into();
    let mine = Tiles::new(world.clone(), own, Fonts::new(), Icons::default()).unwrap();
    assert_eq!(words(&mine), ["île-d-ys", "atlas", "chart", "night"]);
    assert_ne!(mine.png(16, 32768, 32767, 1).unwrap(), atlas);
    // its own version of a built-in style takes its place
    let mut version = Style::atlas();
    version.rules_mut().retain(|rule| rule.id != "building");
    let mine = Tiles::new(world.clone(), version, Fonts::new(), Icons::default()).unwrap();
    assert_eq!(words(&mine), ["atlas", "chart", "night"]);
    assert_ne!(mine.png(16, 32768, 32767, 1).unwrap(), atlas);
    assert_eq!(tiles.usage().drawn, drawn);
}

#[test]
fn a_draft_is_only_in_the_window() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    build(&world, 1, 0, 0);
    let limits = TileLimits { file: Some(directory.path().join("tiles.sqlite")), ..Default::default() };
    let open = || Tiles::with(world.clone(), None, Fonts::new(), Icons::default(), limits.clone()).unwrap();
    let tiles = open();
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    let (block, _) = Block::of_tile(16, 32768, 32767);
    let see = |tiles: &Tiles| {
        tiles.want(&[block], 1);
        wait_for(&news, || tiles.picture(block, 1).is_some_and(|picture| picture.is_current));
        tiles.picture(block, 1).unwrap().image
    };
    let served = |tiles: &Tiles| tiles.png(16, 32768, 32767, 1).unwrap();
    let first = served(&tiles);
    let first_seen = see(&tiles);
    assert_eq!(tiles.usage().drawn, 1, "the window shows what is served");

    let mut draft = Style::atlas();
    draft.rules_mut().iter_mut().find(|rule| rule.id == "building").unwrap().hidden = true;
    let text = draft.to_string();
    let edit = |change: &dyn Fn(&mut store::Edit)| {
        let mut edit = world.write().unwrap();
        change(&mut edit);
        edit.commit().unwrap();
        tiles.world_changed().unwrap();
    };
    edit(&|edit| edit.set_style_draft("atlas", Some(&text)).unwrap());
    tiles.show_style(Some(draft.clone()));
    let draft_seen = see(&tiles);
    assert!(draft_seen != first_seen && served(&tiles) == first);
    // drawn again for the server, while the window shows the draft; and by a program that starts now, from the disk
    build(&world, 2, 100_000, 100_000);
    tiles.world_changed().unwrap();
    see(&tiles);
    let second = served(&tiles);
    assert!(second == served(&open()) && tiles.styles().len() == 3);

    let (told, changes) = channel();
    tiles.on_change(move |change| told.send(change.areas.clone()).is_ok());
    edit(&|edit| edit.publish_style("atlas", Some(&text), false).unwrap());
    assert_eq!(changes.try_recv(), Ok(None), "pages are told that everything changed");
    let published = served(&tiles);
    assert_ne!(published, second);
    let drawn = tiles.usage().drawn;
    see(&tiles);
    assert_eq!(tiles.usage().drawn, drawn, "the draft is what is served now");
    assert_eq!(served(&open()), published);
    // a new style is only known once it is published, and is then the usual one
    edit(&|edit| edit.set_style_draft("mine", Some(&Style::night().to_string())).unwrap());
    assert!(served(&tiles) == published && tiles.style("mine").is_none());
    edit(&|edit| edit.publish_style("mine", Some(&Style::night().to_string()), false).unwrap());
    assert!(served(&tiles) != published && tiles.styles()[0].0 == "mine" && tiles.style("atlas").is_some());
}

#[test]
fn another_engine_only_draws_for_the_window() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let tiles = tiles(&world, TileLimits { file: Some(directory.path().join("tiles.sqlite")), ..Default::default() });
    let (told, news) = channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    let (block, _) = Block::of_tile(16, 32768, 32767);
    let see = || {
        tiles.want(&[block], 1);
        wait_for(&news, || tiles.picture(block, 1).is_some_and(|picture| picture.is_current));
        tiles.picture(block, 1).unwrap().image
    };
    let usual = see();
    let served = tiles.png(16, 32768, 32767, 1).unwrap();
    let red = |list: &map::DrawingList| Some(map::Image { width: list.width, height: list.height, rgba: [255, 0, 0, 255].repeat((list.width * list.height) as usize) });
    tiles.draw_window_with(Some(Arc::new(red)));
    assert_eq!(see().pixel(9, 9), [255, 0, 0]);
    assert!(tiles.png(16, 32768, 32767, 1).unwrap() == served);
    // changed while the engine is there: the server never gets its pictures
    build(&world, 1, 0, 0);
    tiles.world_changed().unwrap();
    assert_eq!(see().pixel(9, 9), [255, 0, 0]);
    let drawn = tiles.png(16, 32768, 32767, 1).unwrap();
    // one that gives up
    tiles.draw_window_with(Some(Arc::new(|_: &map::DrawingList| None)));
    let seen = see();
    tiles.draw_window_with(None);
    assert!(see() == seen && seen != usual && tiles.png(16, 32768, 32767, 1).unwrap() == drawn);
}

/// A map on another computer.
struct FarMap {
    viewer: Viewer,
    news: Receiver<()>,
    lists: u64,
}

impl FarMap {
    fn new(tiles: &Tiles) -> FarMap {
        let (told, news) = channel();
        FarMap { viewer: tiles.viewer(move || told.send(()).unwrap_or_default()), news, lists: 0 }
    }

    fn want(&mut self, look: &MapLook, tiles: &[(TileId, Option<u64>)]) -> bool {
        self.lists += 1;
        self.viewer.want(self.lists, look, 1, tiles).unwrap()
    }

    /// The next tile whose picture is no longer about to change.
    fn next(&self) -> TileNews {
        loop {
            match self.viewer.next() {
                Some(news) if news.is_current => return news,
                Some(_) => {}
                None => self.news.recv_timeout(LONG).unwrap(),
            }
        }
    }

    fn is_quiet(&self) -> bool {
        std::thread::sleep(Duration::from_millis(300));
        self.viewer.next().is_none()
    }
}

fn tile(x: u32) -> TileId {
    TileId { zoom: 16, x, y: 32767 }
}

fn look(style: &str, is_draft: bool, at: Option<store::Revision>) -> MapLook {
    MapLook { style: style.into(), is_draft, at }
}

#[test]
fn a_far_away_map_is_given_what_changes() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    build(&world, 1, 0, 0);
    let tiles = tiles(&world, TileLimits::default());
    let png = |id: TileId| tiles.png(id.zoom, id.x, id.y, 1).unwrap().to_vec();
    let mut map = FarMap::new(&tiles);
    let (near, beside, far) = (tile(32768), tile(32769), tile(100));
    let screen = [(near, None), (beside, None), (far, None), (TileId { zoom: 3, x: 8, y: 0 }, None)];
    assert!(!map.want(&look("none", false, None), &screen) && map.want(&look("atlas", false, None), &screen));
    let mut first = [map.next(), map.next(), map.next()];
    first.sort_by_key(|news| [near, beside, far].iter().position(|id| *id == news.tile));
    for (news, id) in first.iter().zip([near, beside, far]) {
        assert!(news.tile == id && news.list == 2 && news.png == Some(png(id)));
    }
    // the map moves: nothing is said again of what stays, and what comes is not sent to those who have it
    let known = first[1].version;
    map.want(&look("atlas", false, None), &[(near, None)]);
    assert!(map.is_quiet());
    map.want(&look("atlas", false, None), &[(near, None), (beside, Some(known))]);
    let again = map.next();
    assert_eq!((again.tile, again.version, again.png), (beside, known, None));

    // a building on one of the two: the other one is drawn again too, but it is the same
    build(&world, 2, 0, 70_000);
    tiles.world_changed().unwrap();
    let changed = map.next();
    assert!(changed.tile == beside && changed.version != known && changed.png == Some(png(beside)) && map.is_quiet());
    // as it was before
    let before = map.want(&look("atlas", false, Some(2)), &[(beside, Some(changed.version))]).then(|| map.next()).unwrap();
    assert_eq!((before.tile, before.version, before.png.is_some()), (beside, known, true));
    map.want(&look("atlas", false, None), &[(beside, Some(known))]);
    assert_eq!(map.next().version, changed.version);

    // nobody looks any more
    map.want(&look("atlas", false, None), &[]);
    let drawn = tiles.usage().drawn;
    build(&world, 3, 0, 80_000);
    tiles.world_changed().unwrap();
    assert!(map.is_quiet() && tiles.usage().drawn == drawn);
}

#[test]
fn a_slow_line_does_not_fill_the_memory() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    let one = 2048 * 2048 * 4;
    let tiles = tiles(&world, TileLimits { memory: one, ..Default::default() });
    let mut map = FarMap::new(&tiles);
    // each in its own block
    let screen: Vec<_> = (0..20).map(|x| (tile(x * 8), None)).collect();
    map.want(&look("atlas", false, None), &screen);
    std::thread::sleep(Duration::from_millis(500));
    // a few, and those that were being drawn
    assert!(tiles.usage().memory <= (4 + TileLimits::default().cores as u64) * one, "{:?}", tiles.usage());
    let given: Vec<TileNews> = (0..20).map(|_| map.next()).collect();
    assert!(screen.iter().all(|(id, _)| given.iter().any(|news| news.tile == *id)));
    // what was given is not drawn again because it left the memory
    let drawn = tiles.usage().drawn;
    assert!(map.is_quiet() && tiles.usage().drawn == drawn);
}

#[test]
fn a_draft_is_drawn_for_those_who_look() {
    let directory = tempfile::tempdir().unwrap();
    let world = new_world(directory.path());
    build(&world, 1, 0, 0);
    let mut edit = world.write().unwrap();
    edit.set_style_draft("atlas", Some(&Style::night().to_string())).unwrap();
    edit.commit().unwrap();
    let tiles = Tiles::new(world.clone(), None, Fonts::new(), Icons::default()).unwrap();
    // the building ends there: some of the ground shows
    let beside = tile(32769);
    let published = |style: &str| {
        let (tell, told) = channel();
        let _asked = tiles.ask_png(style, beside.zoom, beside.x, beside.y, 1, move |png| tell.send(png.unwrap()).unwrap_or_default()).unwrap();
        told.recv_timeout(LONG).unwrap().to_vec()
    };
    assert!(!tiles.wants_draft("atlas"), "alone, there is none");
    let mut map = FarMap::new(&tiles);
    let draft = look("atlas", true, None);
    assert!(!map.want(&look("none", true, None), &[(beside, None)]));
    assert!(map.want(&draft, &[(beside, None)]));
    assert_eq!(map.next().png, Some(published("night")));

    // a slider: some steps are skipped, never the last one
    let mut style = Style::night();
    for level in 0..60 {
        // not `Style::land`: the rule for the ground covers it
        style.palette.iter_mut().find(|swatch| swatch.name == "land").unwrap().rgb = [level * 4; 3];
        tiles.show_draft("atlas", Some(style.entries()));
        std::thread::sleep(Duration::from_millis(3));
    }
    let last = Tiles::new(world.clone(), style.clone(), Fonts::new(), Icons::default()).unwrap().png(beside.zoom, beside.x, beside.y, 1).unwrap().to_vec();
    while map.next().png.as_ref() != Some(&last) {}
    assert!(map.is_quiet());
    // back to what is published: its own pictures serve
    published("atlas");
    let drawn = tiles.usage().drawn;
    tiles.show_draft("atlas", Some(Style::atlas().entries()));
    assert_eq!(map.next().png, Some(published("atlas")));
    assert_eq!(tiles.usage().drawn, drawn);
    // its style left the world
    tiles.show_draft("atlas", None);
    assert!(map.is_quiet() && !tiles.wants_draft("atlas"));
}
