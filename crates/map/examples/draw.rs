//! Draws the shapes prepared by the trial (`trials/src/bin/world.rs`, `world shapes extract.osm.pbf`).
//!   draw picture shapes.db style zoom lat lon width height out.png [scale]     a view around a place
//!   draw bench shapes.db style [cores]                                         times per zoom, by blocks of 64 tiles
//! `style` is the name of a built-in one or a file.

use map::{Block, Compression, Fonts, Icons, Painter, Style, View, TILE};
use std::time::Instant;
use store::{project, units_per_pixel, Base, Frame, Geometry, Kind, Shape};

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> u64 {
        let (mut number, mut shift) = (0, 0);
        loop {
            let byte = self.0[0];
            self.0 = &self.0[1..];
            number |= ((byte & 127) as u64) << shift;
            if byte < 128 {
                return number;
            }
            shift += 7;
        }
    }

    fn signed(&mut self) -> i64 {
        let number = self.number();
        (number >> 1) as i64 ^ -((number & 1) as i64)
    }

    fn text(&mut self) -> String {
        let length = self.number() as usize;
        let (text, rest) = self.0.split_at(length);
        self.0 = rest;
        String::from_utf8_lossy(text).into_owned()
    }
}

/// The trial's own packing of a shape.
fn decode(blob: &[u8]) -> Shape {
    let geometry = [Geometry::Point, Geometry::Line, Geometry::Area][blob[0] as usize];
    let mut reader = Reader(&blob[1..]);
    let id = reader.number();
    let kind = [Kind::Way, Kind::Way, Kind::Relation, Kind::Node][(id % 4) as usize];
    let mut tags: Vec<(String, String)> = (0..reader.number()).map(|_| (reader.text(), reader.text())).collect();
    for tag in tags.iter_mut().filter(|tag| tag.0 == "coastal_sea") {
        *tag = ("natural".into(), "sea".into());
    }
    let parts = (0..reader.number()).map(|_| {
        let mut last = [0i64; 2];
        let mut part: Vec<[u32; 2]> = (0..reader.number())
            .map(|_| {
                last.iter_mut().for_each(|axis| *axis += reader.signed());
                last.map(|axis| axis as u32)
            })
            .collect();
        // the trial repeats the first place of a ring
        if geometry == Geometry::Area && part.len() > 1 && part.first() == part.last() {
            part.pop();
        }
        part
    });
    Shape { kind, id: id as i64 / 4, geometry, parts: parts.collect(), tags }
}

fn read(database: &rusqlite::Connection, frame: Frame, zoom: u8) -> Vec<Shape> {
    // the search tree holds signed numbers
    let signed = |place: u32| (place ^ 0x8000_0000) as i32;
    let mut query = database.prepare_cached("SELECT data FROM shape_box JOIN shape USING(id) WHERE x1>=? AND x0<=? AND y1>=? AND y0<=? AND z0<=? AND z1>=?").unwrap();
    let bounds = (signed(frame.min[0]), signed(frame.max[0]), signed(frame.min[1]), signed(frame.max[1]), zoom, zoom);
    query.query_map(bounds, |row| Ok(decode(row.get_ref(0)?.as_blob()?))).unwrap().map(Result::unwrap).collect()
}

fn style_named(name: &str) -> Style {
    match name {
        "atlas" => Style::atlas(),
        "chart" => Style::chart(),
        "night" => Style::night(),
        file => {
            let (style, errors) = Style::parse(&std::fs::read_to_string(file).unwrap());
            errors.iter().for_each(|error| eprintln!("{error}"));
            style
        }
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let number = |at: usize| arguments[at].parse::<f64>().unwrap();
    let database = rusqlite::Connection::open_with_flags(&arguments[1], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    database.execute_batch("PRAGMA cache_size=-65536; PRAGMA mmap_size=4000000000;").unwrap();
    let style = style_named(&arguments[2]);
    let mut fonts = Fonts::new();
    fonts.add_system();
    let mut painter = Painter::new(&fonts, &Icons::default());
    let milliseconds = |since: Instant| since.elapsed().as_secs_f64() * 1e3;
    if arguments[0] == "picture" {
        let (zoom, width, height) = (number(3) as u8, number(6) as u32, number(7) as u32);
        let centre = project((number(4) * 1e7) as i32, (number(5) * 1e7) as i32).map(|axis| (axis as f64 / units_per_pixel(zoom)) as u32);
        let scale = arguments.get(9).map_or(1, |scale| scale.parse().unwrap());
        let view = View { zoom, left: centre[0].saturating_sub(width / 2), top: centre[1].saturating_sub(height / 2), width, height, scale };
        let shapes = read(&database, view.frame(&style), zoom);
        std::fs::write(&arguments[8], painter.draw(&style, Base::Land, view, &shapes, 1).png(Compression::Balanced)).unwrap();
        return;
    }
    let cores = arguments.get(3).map_or(1, |cores| cores.parse().unwrap());
    for zoom in 5..=18u8 {
        // Montpellier, then blocks spread over the region, as in the trial
        let block_at = |lat: f64, lon: f64| {
            let place = project((lat * 1e7) as i32, (lon * 1e7) as i32).map(|axis| (axis as u64 >> (32 - zoom)) as u32);
            Block::of_tile(zoom, place[0], place[1]).0
        };
        let mut blocks = vec![block_at(43.611, 3.877)];
        blocks.extend((0..9).map(|rank| block_at(42.8 + 0.7 * (rank / 3) as f64, 2.3 + 0.8 * (rank % 3) as f64)));
        blocks.sort();
        blocks.dedup();
        let times: Vec<[f64; 5]> = blocks
            .iter()
            .map(|block| {
                let view = block.view(1);
                let started = Instant::now();
                let shapes = read(&database, view.frame(&style), zoom);
                let (read, started) = (milliseconds(started), Instant::now());
                let list = painter.list(&style, Base::Land, view, &shapes);
                let (prepared, started) = (milliseconds(started), Instant::now());
                let image = painter.draw_list(&list, cores);
                let (drawn, started) = (milliseconds(started), Instant::now());
                image.tiles_png(TILE, Compression::Fast);
                [read, prepared, drawn, milliseconds(started), shapes.len() as f64]
            })
            .collect();
        let median = |part: &dyn Fn(&[f64; 5]) -> f64| {
            let mut values: Vec<f64> = times.iter().map(part).collect();
            values.sort_by(f64::total_cmp);
            (values[values.len() / 2], values[values.len() - 1])
        };
        let total = median(&|times| times[..4].iter().sum());
        println!(
            "z{zoom:<2} {:>2} blocks | read {:>4.0} prepare {:>4.0} draw {:>4.0} png {:>3.0} | total median {:>4.0} worst {:>4.0} ms | worst prepare {:>4.0} draw {:>4.0} | {:>6.0} shapes",
            blocks.len(), median(&|times| times[0]).0, median(&|times| times[1]).0, median(&|times| times[2]).0, median(&|times| times[3]).0,
            total.0, total.1, median(&|times| times[1]).1, median(&|times| times[2]).1, median(&|times| times[4]).0
        );
    }
}
