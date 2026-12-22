//! Measures an import: `cargo run --release -p store --example import -- extract.osm.pbf [lat lon]`. The world it makes is
//! deleted at the end. With a place, also times the download of 0.005° around it and what drawing a block of tiles reads.

use std::time::Instant;
use store::{project, units_per_pixel, Area, Base, Frame, NewWorld, World, BANDS, DEGREE};

fn main() -> store::Result<()> {
    let arguments: Vec<String> = std::env::args().collect();
    let Some(file) = arguments.get(1) else {
        eprintln!("usage: import <file.osm|.osm.gz|.osm.bz2|.osm.pbf> [lat lon]");
        std::process::exit(2);
    };
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("measure.landleft");
    let world = World::create(&path, &NewWorld { name: "Measure", base: Base::Ocean, owner: "me" })?;

    let start = Instant::now();
    let mut current = None;
    let report = world.import(file.as_ref(), 1, &mut |step, done| {
        let now = (step, (done * 10.0) as u32);
        if current.replace(now) != Some(now) {
            println!("{:6.1} s  {step:?} {:.0} %", start.elapsed().as_secs_f64(), done * 100.0);
        }
        true
    })?;
    println!("{:6.1} s  done: {report:?}, {} MB", start.elapsed().as_secs_f64(), std::fs::metadata(&path)?.len() >> 20);

    let file = rusqlite::Connection::open(&path)?;
    for (from, to) in BANDS {
        let of_band = "SELECT count(*), coalesce(sum(length(data)), 0) FROM shape WHERE zoom BETWEEN ? AND ?";
        let (count, bytes) = file.query_row(of_band, [from, to], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        println!("zooms {from} to {to}: {count} shapes, {} MB", bytes >> 20);
    }

    let rings: i64 = file.query_row("SELECT count(*) FROM coast_ring", [], |row| row.get(0))?;
    println!("{rings} closed coasts, {} open", world.read()?.open_coasts()?.len());

    if let [_, _, lat, lon] = &arguments[..] {
        let degrees = |text: &String| text.parse::<f64>().expect("a number of degrees");
        let bound = |degrees: f64| (degrees * DEGREE).round() as i32;
        let (lat, lon) = (degrees(lat), degrees(lon));
        let area = Area { min_lat: bound(lat - 0.005), min_lon: bound(lon - 0.005), max_lat: bound(lat + 0.005), max_lon: bound(lon + 0.005) };
        for _ in 0..5 {
            let start = Instant::now();
            let map = world.read()?.map(area, 1_000_000)?;
            println!("map: {:.1} ms, {} nodes, {} ways, {} relations", start.elapsed().as_secs_f64() * 1000.0, map.nodes.len(), map.ways.len(), map.relations.len());
        }
        let centre = project(bound(lat), bound(lon));
        for zoom in [6, 9, 12, 14, 16] {
            // the block of 8 × 8 tiles that holds the place
            let side = (units_per_pixel(zoom) * 2048.0) as u32;
            let min = centre.map(|value| value / side * side);
            let frame = Frame { min, max: min.map(|value| value + (side - 1)) };
            for turn in ["first", "again"] {
                let start = Instant::now();
                let (mut shapes, mut places) = (0, 0);
                world.read()?.shapes(frame, zoom, None, &mut |shape| {
                    shapes += 1;
                    places += shape.parts.iter().map(Vec::len).sum::<usize>();
                    Ok(())
                })?;
                println!("zoom {zoom}, {turn}: {:.1} ms, {shapes} shapes, {places} places", start.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    Ok(())
}
