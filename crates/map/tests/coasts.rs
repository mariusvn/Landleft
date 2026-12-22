//! Large coasts come from the world in pieces (`store::is_cut`): the picture must be the one of the whole coast.

use map::{Fonts, Icons, Painter, Style, View};
use std::collections::HashMap;
use store::{is_cut, project, units_per_pixel, Base, Data, Frame, NewWorld, Object, Place, Shape, World};

const NODES: i64 = 9_000;

/// An island in the ocean, 45 km wide with 9,000 nodes, its lake of 4,500, and an islet there. The lake is larger than most
/// pieces of the island.
fn island(base: Base) -> (tempfile::TempDir, World) {
    let directory = tempfile::tempdir().unwrap();
    let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "W", base, owner: "o" }).unwrap();
    let mut edit = world.write().unwrap();
    let changeset = edit.open_changeset(1, &vec![]).unwrap();
    edit.begin_upload(changeset).unwrap();
    let mut save = |id, tags: &[(&str, &str)], data| {
        let tags = tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect();
        edit.save(&Object { id, version: 1, revision: 0, visible: true, tags, data }).unwrap();
    };
    let (mut node, mut way) = (0, 0);
    for (count, radius) in [(NODES, 2_700_000.0), (NODES / 2, 1_300_000.0), (40, 150_000.0)] {
        let first = node + 1;
        for at in 0..count {
            let turn = at as f64 / count as f64 * std::f64::consts::TAU;
            // bays of all sizes
            let radius = radius * (1.0 + 0.16 * (turn * 5.0).sin() + 0.05 * (turn * 23.0).cos() + 0.012 * (turn * 211.0).sin());
            node += 1;
            save(node, &[], Data::Node { lat: 436_000_000 + (radius * turn.sin() * 0.72) as i32, lon: 38_000_000 + (radius * turn.cos()) as i32 });
        }
        // in ways of 1,500 nodes at most
        let ring: Vec<i64> = (first..=node).chain([first]).collect();
        for start in (0..ring.len() - 1).step_by(1_499) {
            way += 1;
            save(way, &[("natural", "coastline")], Data::Way(ring[start..(start + 1_500).min(ring.len())].to_vec()));
        }
    }
    edit.commit().unwrap();
    (directory, world)
}

fn ground(world: &World, frame: Frame, zoom: u8) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let mut add = |shape: Shape| {
        // the line of a coast has a tag of its own
        if matches!(shape.tag("natural"), Some("land" | "sea")) {
            shapes.push(shape);
        }
        Ok(())
    };
    world.read().unwrap().shapes(frame, zoom, None, &mut add).unwrap();
    shapes
}

/// The rings that were cut, put together again from the edges that are coasts.
fn whole(pieces: &[Shape]) -> Vec<Shape> {
    let mut next: HashMap<Place, Place> = HashMap::new();
    for ring in pieces.iter().flat_map(|piece| &piece.parts) {
        for at in 0..ring.len() {
            let (a, b) = (ring[at], ring[(at + 1) % ring.len()]);
            if !is_cut(a, b) {
                assert!(next.insert(a, b).is_none(), "two coasts from one place");
            }
        }
    }
    let mut rings = Vec::new();
    while let Some(&start) = next.keys().min() {
        let mut ring = vec![start];
        while let Some(place) = next.remove(&ring[ring.len() - 1]).filter(|&place| place != start) {
            ring.push(place);
        }
        rings.push(ring);
    }
    rings.into_iter().map(|ring| Shape { parts: vec![ring], ..pieces[0].clone() }).collect()
}

const EVERYWHERE: Frame = Frame { min: [0; 2], max: [u32::MAX; 2] };

#[test]
fn a_coast_in_pieces_is_drawn_whole() {
    let mut fancy = Style::chart();
    // what is not in the built-in styles: a pattern and hatching over land and sea
    let (extra, errors) = Style::parse(
        "group Land
        rule land Land
          for area natural=land
          fill #f0e3c4
          hatch #000000 40%, spacing 11, width 1
          pattern shape/tree, colour #305030, size 12, spacing 26
          outline #3b2a1a 60%, width 3
        group Water
        rule sea Sea
          for area natural=sea
          fill #c3d0c0
          shore #305070 50%, lines 4, spacing 5, width 1.5
          pattern shape/wave, colour #305070, size 10, spacing 40
          outline #3b2a1a 60%, width 3",
    );
    assert!(errors.is_empty(), "{errors:?}");
    *fancy.rules_mut() = extra.rules().to_vec();
    for base in [Base::Ocean, Base::Land] {
        let (_directory, world) = island(base);
        let mut painter = Painter::new(&Fonts::new(), &Icons::default());
        for zoom in [6, 7, 9, 11, 12, 14, 15, 17] {
            let pieces = ground(&world, EVERYWHERE, zoom);
            let levels: Vec<Shape> = pieces.chunk_by(|a, b| a.tag("natural") == b.tag("natural")).flat_map(whole).collect();
            // the islet is too small to be seen from afar
            assert_eq!(levels.len(), if zoom < 7 { 2 } else { 3 }, "zoom {zoom}");
            if zoom >= 14 {
                assert!(pieces.len() > 12, "{} pieces", pieces.len());
            }
            // where most pieces meet: on a corner of theirs, near the coast of the lake
            let cut = pieces[pieces.len() / 2].parts[0].iter().copied().find(|place| place.iter().any(|axis| axis.trailing_zeros() >= 16));
            for centre in [Some(project(436_000_000, 38_000_000)), Some(project(436_000_000, 38_000_000 + 1_500_000)), cut].into_iter().flatten() {
                for scale in [1, 2] {
                    let side = 700;
                    let corner = centre.map(|axis| (axis as f64 / units_per_pixel(zoom)) as u32 - side / 2);
                    let view = View { zoom, left: corner[0], top: corner[1], width: side, height: side, scale };
                    for style in [&fancy, &Style::chart(), &Style::atlas()] {
                        // as a tile is drawn: only what touches it
                        let near = ground(&world, view.frame(style), zoom);
                        let (in_pieces, at_once) = (painter.draw(style, base, view, &near, 1), painter.draw(style, base, view, &levels, 1));
                        let worst = in_pieces.rgba.iter().zip(&at_once.rgba).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                        // a line that starts elsewhere is rounded elsewhere: a hair, on a pixel or two
                        assert!(worst <= 6, "{base:?} zoom {zoom} at {centre:?} x{scale}, {}: {worst}", style.name);
                    }
                }
            }
        }
    }
}
