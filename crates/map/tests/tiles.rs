//! From an upload to the picture that shows it.

use map::{Block, Fonts, Icons, Style, Tiles};
use std::sync::Arc;
use store::{Base, Data, NewWorld, Object, World};

#[test]
fn an_upload_shows() {
    let directory = tempfile::tempdir().unwrap();
    let world = Arc::new(World::create(&directory.path().join("w.landleft"), &NewWorld { name: "W", base: Base::Land, owner: "o" }).unwrap());
    let mut fonts = Fonts::new();
    fonts.add_system();
    let tiles = Tiles::new(world.clone(), Style::atlas(), fonts, Icons::default()).unwrap();
    let (told, news) = std::sync::mpsc::channel();
    tiles.on_picture(move || told.send(()).unwrap_or_default());
    let empty = tiles.png(16, 32768, 32767, 1).unwrap();
    let (block, _) = Block::of_tile(16, 32768, 32767);
    let before = tiles.picture(block, 1).unwrap();
    assert!(before.is_current && tiles.picture(block, 2).is_none());

    // a building on the whole tile
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    let object = |id, tags: &[(&str, &str)], data| Object { id, version: 1, revision: 0, visible: true, tags: tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect(), data };
    for (id, lat, lon) in [(1, 0, 0), (2, 60_000, 0), (3, 60_000, 60_000), (4, 0, 60_000)] {
        edit.save(&object(id, &[], Data::Node { lat, lon })).unwrap();
    }
    edit.save(&object(1, &[("building", "yes")], Data::Way(vec![1, 2, 3, 4, 1]))).unwrap();
    edit.commit().unwrap();
    tiles.world_changed().unwrap();
    assert!(!tiles.picture(block, 1).unwrap().is_current);

    assert_ne!(tiles.png(16, 32768, 32767, 1).unwrap(), empty);
    let after = tiles.picture(block, 1).unwrap();
    assert!(after.is_current && after.number > before.number);
    assert!(news.try_iter().count() >= 3);
    // what the window wants comes without being waited for
    tiles.want(&[block], 2);
    while tiles.picture(block, 2).is_none() {
        news.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
    }
}
