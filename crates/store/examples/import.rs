//! Measures an import: `cargo run --release -p store --example import -- extract.osm.pbf [lat lon]`. The world it makes is
//! deleted at the end. With a place, also times the download of 0.005° around it.

use std::time::Instant;
use store::{Area, Base, NewWorld, World, DEGREE};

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
    let report = world.import(file.as_ref(), 1, &mut |step, _| {
        if current.replace(step) != Some(step) {
            println!("{:6.1} s  {step:?}", start.elapsed().as_secs_f64());
        }
        true
    })?;
    println!("{:6.1} s  done: {report:?}, {} MB", start.elapsed().as_secs_f64(), std::fs::metadata(&path)?.len() >> 20);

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
    }
    Ok(())
}
