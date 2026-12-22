//! After any number of uploads, the map served is the one that would be drawn from nothing: no tile was forgotten, not even
//! those that only see the edge of a road, the end of a name or half an icon of what changed next to them.

mod common;

use common::*;
use map::{Block, Compression, Fonts, Icons, Image, Painter, Style, TileLimits, Tiles, TILE};
use server::{Extras, Options, Server};
use std::fmt::Write;
use std::sync::Arc;
use store::{project, Base, NewWorld, World};

/// Always the same series.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % sides
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.roll(all.len())]
    }
}

struct Thing {
    id: i64,
    version: u32,
    tags: String,
    nodes: Vec<usize>,
}

struct Node {
    id: i64,
    version: u32,
    /// 1e-7 degree.
    place: [i32; 2],
    tags: String,
}

/// Several coasts: islands, lakes in them, and, once retagged, moved or deleted, coasts that no longer close.
const AREAS: [&str; 10] = ["natural=coastline", "natural=coastline", "building=yes", "landuse=forest", "natural=water|name=Lac des Brumes", "leisure=park|name=Parc", "landuse=spice_market|name=Marché", "building=yes|shop=bakery|name=Four", "amenity=school|name=École", "natural=wetland"];
const LINES: [&str; 12] = [
    "natural=coastline",
    "highway=motorway|ref=A 7", "highway=residential|name=Rue du Pont", "highway=primary|name=Avenue de la Mer|ref=D 5|oneway=yes", "highway=footway|bridge=yes", "railway=rail", "waterway=river|name=La Lente",
    "highway=canal_street|name=Rue-canal", "natural=tree_row", "boundary=administrative|admin_level=2", "highway=tertiary|admin_level=6|name=Route de la Limite", "natural=cliff",
];
const POINTS: [&str; 7] = ["place=town|name=Sainte-Énimie|population=5000", "place=village|name=Ys", "amenity=cafe|name=Au Phare", "natural=peak|name=Le Pic|ele=812", "natural=tree", "magic=well|name=Puits", "shop=potion"];
const ZOOMS: [u8; 6] = [5, 10, 13, 14, 16, 17];

fn tags(text: &str) -> String {
    text.split('|').map(|tag| tag.split_once('=').unwrap()).fold(String::new(), |mut all, (key, value)| {
        let _ = write!(all, "<tag k=\"{key}\" v=\"{value}\"/>");
        all
    })
}

/// Four blocks meet here, at every zoom from 13: the edges are where things go wrong.
fn corner() -> ([u32; 2], [i32; 2]) {
    let place = [4184u32 / 8, 2992 / 8].map(|block| block << (32 - 10));
    let lon = place[0] as f64 / 4_294_967_296.0 * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * place[1] as f64 / 4_294_967_296.0)).sinh().atan().to_degrees();
    (place, [(lat * 1e7) as i32, (lon * 1e7) as i32])
}

/// A block as it must be, drawn without any cache.
fn draw(world: &World, painter: &mut Painter, style: &Style, block: Block) -> Image {
    let (snapshot, view) = (world.read().unwrap(), block.view(1));
    let mut shapes = Vec::new();
    let mut add = |shape| {
        shapes.push(shape);
        Ok(())
    };
    snapshot.shapes(view.frame(style), block.zoom, None, &mut add).unwrap();
    painter.draw(style, snapshot.settings().unwrap().base, view, &shapes, 1)
}

fn play(uploads: usize, compare_every: usize, seed: u64) {
    let directory = tempfile::tempdir().unwrap();
    let world = Arc::new(World::create(&directory.path().join("w.landleft"), &NewWorld { name: "W", base: if seed % 2 == 0 { Base::Land } else { Base::Ocean }, owner: "o" }).unwrap());
    let mut fonts = Fonts::new();
    fonts.add_system();
    let style = Style::chart();
    let mut painter = Painter::new(&fonts, &Icons::default());
    // little memory: most tiles come and go through the disk
    let limits = TileLimits { memory: 5 * 2048 * 2048 * 4, file: Some(directory.path().join("tiles.sqlite")), ..Default::default() };
    let tiles = Arc::new(Tiles::with(world.clone(), style.clone(), fonts, Icons::default(), limits).unwrap());
    let server = Server::start_with(world.clone(), Options { port: 0, ..Default::default() }, Extras { tiles: Some(tiles.clone()), ..Default::default() }).unwrap();
    let test = Test::around(server, world.clone(), directory);
    let login = basic("o", "");
    let mut dice = Dice(seed);
    let (place, [lat, lon]) = corner();
    let (mut nodes, mut things): (Vec<Node>, Vec<Thing>) = (Vec::new(), Vec::new());
    let mut changeset = 0;
    // of one of the four blocks around the corner, or of the one or two that hold it from further away
    let tile = |dice: &mut Dice| {
        let zoom = dice.pick(&ZOOMS);
        let [x, y] = place.map(|axis| axis >> (32 - zoom));
        (zoom, (x + dice.roll(16) as u32).saturating_sub(8), (y + dice.roll(16) as u32).saturating_sub(8))
    };
    let get = |test: &Test, (zoom, x, y): (u8, u32, u32)| {
        let reply = test.send("GET", &format!("/{zoom}/{x}/{y}.png"), &[], "");
        assert_eq!(reply.status, 200);
        reply.body
    };
    for number in 0..uploads {
        if number % 500 == 0 {
            changeset = test.send("PUT", "/api/0.6/changeset/create", &[("Authorization", &login)], "<osm><changeset/></osm>").text().parse::<i64>().unwrap();
        }
        // most within a few hundred pixels of zoom 16, some much further
        let near = |dice: &mut Dice| {
            let reach = dice.pick(&[20_000, 60_000, 200_000, 900_000]);
            [lat, lon].map(|axis| axis + dice.roll(2 * reach as usize) as i32 - reach)
        };
        let node_text = |id: i64, version: u32, place: [i32; 2], tags: &str| {
            format!("<node id=\"{id}\" version=\"{version}\" changeset=\"{changeset}\" lat=\"{:.7}\" lon=\"{:.7}\">{tags}</node>", place[0] as f64 / 1e7, place[1] as f64 / 1e7)
        };
        let way_text = |thing: &Thing, nodes: &[Node]| {
            let refs: String = thing.nodes.iter().map(|&at| format!("<nd ref=\"{}\"/>", nodes[at].id)).collect();
            format!("<way id=\"{}\" version=\"{}\" changeset=\"{changeset}\">{refs}{}</way>", thing.id, thing.version, thing.tags)
        };
        let upload = |change: String| {
            let reply = test.send("POST", &format!("/api/0.6/changeset/{changeset}/upload"), &[("Authorization", &login)], format!("<osmChange version=\"0.6\">{change}</osmChange>"));
            assert_eq!(reply.status, 200, "{}\n{change}", reply.text());
            // new_id="…" of what was created, in order
            reply.text().split("new_id=\"").skip(1).map(|rest| rest.split('"').next().unwrap().parse::<i64>().unwrap()).collect::<Vec<_>>()
        };
        // beside the edge of two blocks, one of which only sees what overflows
        if number % 20 == 0 {
            let axis = dice.roll(2);
            let mut start = [lat, lon].map(|axis| axis + dice.roll(80_000) as i32 - 40_000);
            start[axis] = [lat, lon][axis] + [500, -2_500][dice.roll(2)] + dice.roll(1_500) as i32;
            let end = start.map(|axis| axis + 1_000);
            let here = project(start[0], start[1]);
            let zoom = dice.pick(&[16, 17]);
            let (tile, edge) = (here.map(|axis| axis >> (32 - zoom)), place.map(|axis| axis >> (32 - zoom)));
            let sides = if axis == 0 { [(zoom, tile[0], edge[1] - 1), (zoom, tile[0], edge[1])] } else { [(zoom, edge[0] - 1, tile[1]), (zoom, edge[0], tile[1])] };
            sides.iter().for_each(|&side| drop(get(&test, side)));
            let tags = tags(dice.pick(&LINES));
            let ids = upload(format!("<create>{}{}<way id=\"-1\" changeset=\"{changeset}\"><nd ref=\"-1\"/><nd ref=\"-2\"/>{tags}</way></create>", node_text(-1, 0, start, ""), node_text(-2, 0, end, "")));
            for (zoom, x, y) in sides {
                let (block, rank) = Block::of_tile(zoom, x, y);
                let right = draw(&world, &mut painter, &style, block).tile_png(TILE, rank, Compression::Fast);
                assert!(get(&test, (zoom, x, y)) == right, "seed {seed}: upload {number}, beside {zoom}/{x}/{y}: {tags}");
            }
            let first = nodes.len();
            nodes.extend([start, end].iter().zip(&ids).map(|(&place, &id)| Node { id, version: 1, place, tags: String::new() }));
            things.push(Thing { id: ids[2], version: 1, tags, nodes: vec![first, first + 1] });
            continue;
        }
        match dice.roll(if things.len() > 60 { 10 } else { 5 }) {
            // a point
            0 | 9 => {
                let (place, tags) = (near(&mut dice), tags(dice.pick(&POINTS)));
                let id = upload(format!("<create>{}</create>", node_text(-1, 0, place, &tags)))[0];
                nodes.push(Node { id, version: 1, place, tags });
            }
            // a line, an area
            kind @ 1..=4 => {
                let is_area = kind > 2;
                let start = near(&mut dice);
                let size = dice.pick(&[3_000, 12_000, 60_000, 300_000]);
                let around = if is_area { vec![[0, 0], [1, 0], [1, 1], [0, 1]] } else { (0..2 + dice.roll(5) as i32).map(|step| [step % 2, step]).collect() };
                let places: Vec<[i32; 2]> = around.iter().map(|side: &[i32; 2]| [start[0] + side[0] * size + dice.roll(900) as i32, start[1] + side[1] * size + dice.roll(900) as i32]).collect();
                let mut text: String = places.iter().zip(1..).map(|(&place, rank)| node_text(-rank, 0, place, "")).collect();
                let tags = tags(if is_area { dice.pick(&AREAS) } else { dice.pick(&LINES) });
                let mut refs: Vec<usize> = (0..places.len()).collect();
                refs.extend(is_area.then_some(0));
                let _ = write!(text, "<way id=\"-1\" changeset=\"{changeset}\">{}{tags}</way>", refs.iter().map(|at| format!("<nd ref=\"-{}\"/>", at + 1)).collect::<String>());
                let ids = upload(format!("<create>{text}</create>"));
                let first = nodes.len();
                nodes.extend(places.iter().zip(&ids).map(|(&place, &id)| Node { id, version: 1, place, tags: String::new() }));
                things.push(Thing { id: ids[places.len()], version: 1, tags, nodes: refs.into_iter().map(|at| first + at).collect() });
            }
            // other tags
            5 => {
                let at = dice.roll(things.len());
                let is_area = things[at].nodes.len() > 4 && things[at].nodes[0] == *things[at].nodes.last().unwrap();
                things[at].tags = tags(if is_area { dice.pick(&AREAS) } else { dice.pick(&LINES) });
                upload(format!("<modify>{}</modify>", way_text(&things[at], &nodes)));
                things[at].version += 1;
            }
            // gone, its nodes staying
            6 => {
                let thing = things.swap_remove(dice.roll(things.len()));
                upload(format!("<delete>{}</delete>", way_text(&thing, &nodes)));
            }
            // a node moved, a little or away
            _ => {
                let node = dice.roll(nodes.len());
                let node = &mut nodes[node];
                node.place = if dice.roll(3) == 0 { near(&mut dice) } else { node.place.map(|axis| axis + dice.roll(8_000) as i32 - 4_000) };
                upload(format!("<modify>{}</modify>", node_text(node.id, node.version, node.place, &node.tags)));
                node.version += 1;
            }
        }
        // someone looks around meanwhile, and everything kept is of another age
        if number % 4 == 1 {
            get(&test, tile(&mut dice));
        }
        if number + 1 == uploads || (number + 1) % compare_every == 0 {
            for zoom in ZOOMS {
                let [x, y] = place.map(|axis| axis >> (32 - zoom));
                let mut blocks: Vec<Block> = [(0, 0), (0, 1), (1, 0), (1, 1)].iter().map(|(dx, dy)| Block::of_tile(zoom, x.saturating_sub(dx * 8), y.saturating_sub(dy * 8)).0).collect();
                blocks.sort();
                blocks.dedup();
                for block in blocks {
                    for (rank, right) in (0..).zip(draw(&world, &mut painter, &style, block).tiles_png(TILE, Compression::Fast)) {
                        let (x, y) = (block.x * 8 + rank % 8, block.y * 8 + rank / 8);
                        assert!(get(&test, (zoom, x, y)) == right, "seed {seed}: after {} uploads, {zoom}/{x}/{y} is not the one that would be drawn", number + 1);
                    }
                }
            }
        }
    }
    let drawn = tiles.usage().drawn;
    println!("{uploads} uploads, {drawn} blocks drawn");
    test.close();
}

#[test]
fn a_thousand_uploads_leave_no_stale_tile() {
    play(1000, 1000, 0x1234_5678_9abc_def1);
}

#[test]
#[ignore = "a quarter of an hour: twenty other worlds"]
fn many_worlds_leave_no_stale_tile() {
    for seed in 1..=20u64 {
        play(1000, 200, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    }
}
