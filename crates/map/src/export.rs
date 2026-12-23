//! Tiles of a part of the world, drawn all at once to be taken elsewhere. They are those of `Tiles`, in smaller files, and
//! never go through what it keeps: a large export would push out what people are looking at.

use crate::archive::{About, Archive, Container, SMALL};
use crate::vector::{self, TileLayers};
use crate::{Block, Compression, Fonts, Icons, Painter, Style, BLOCK_TILES, TILE};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::Instant;
use store::{Base, Error, Frame, Result, Revision, World};

pub struct TileExport<'a> {
    pub world: &'a World,
    /// None: vector tiles.
    pub style: Option<&'a Style>,
    /// Those of the world, with those the style came with.
    pub icons: Icons,
    /// Of vector tiles.
    pub layers: TileLayers,
    pub container: Container,
    pub frame: Frame,
    pub first_zoom: u8,
    pub last_zoom: u8,
    /// 2: tiles of 512 pixels, whose lines and names are as large on a finer screen.
    pub scale: u32,
    pub cores: usize,
    pub credit: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TileEstimate {
    pub bytes: f64,
    pub seconds: f64,
}

/// Zooms with a smaller part of the tiles than this are not worth measuring.
const SMALL_PART: f64 = 0.01;
/// How many times each core draws a block of each zoom, to estimate.
const ROUNDS: u64 = 3;

/// Blocks of a zoom drawn to estimate.
#[derive(Default)]
struct Measure {
    blocks: u64,
    tiles: u64,
    bytes: u64,
    seconds: f64,
}

struct DrawnBlock {
    zoom: u8,
    tiles: Vec<(u32, u32, Vec<u8>)>,
    seconds: f64,
}

/// First and last column or row of the tiles of a zoom that touch the frame.
fn span(frame: &Frame, zoom: u8, axis: usize) -> RangeInclusive<u32> {
    let tile = |place: u32| (place as u64 >> (32 - zoom)) as u32;
    tile(frame.min[axis])..=tile(frame.max[axis])
}

fn block_span(tiles: RangeInclusive<u32>) -> RangeInclusive<u32> {
    tiles.start() / BLOCK_TILES..=tiles.end() / BLOCK_TILES
}

fn count(span: RangeInclusive<u32>) -> u64 {
    (span.end() - span.start()) as u64 + 1
}

impl TileExport<'_> {
    pub fn tiles(&self) -> u64 {
        (self.first_zoom..=self.last_zoom).map(|zoom| self.tiles_of(zoom)).sum()
    }

    fn tiles_of(&self, zoom: u8) -> u64 {
        count(span(&self.frame, zoom, 0)) * count(span(&self.frame, zoom, 1))
    }

    fn blocks_of(&self, zoom: u8) -> [RangeInclusive<u32>; 2] {
        [0, 1].map(|axis| block_span(span(&self.frame, zoom, axis)))
    }

    /// Draws a few blocks, and tells a better estimate after each few, until told to stop with false.
    pub fn estimate(&self, tell: &mut dyn FnMut(TileEstimate) -> bool) -> Result<()> {
        let all = self.tiles() as f64;
        let zooms: Vec<u8> = (self.first_zoom..=self.last_zoom).rev().filter(|&zoom| self.tiles_of(zoom) as f64 >= all * SMALL_PART).collect();
        let mut measures: BTreeMap<u8, Measure> = BTreeMap::new();
        for round in 0..ROUNDS {
            for &zoom in &zooms {
                let [columns, rows] = self.blocks_of(zoom);
                let (width, number) = (count(columns.clone()), count(columns.clone()) * count(rows.clone()));
                let each = self.cores.max(1) as u64;
                // spread over the area without following its rows
                let place = |i: u64| if number <= each * ROUNDS { i } else { (((i as f64 + 0.5) * 0.618_033_988_75).fract() * number as f64) as u64 };
                let picked = (round * each..(round + 1) * each).filter(|&i| i < number).map(place);
                let blocks: Vec<Block> = picked.map(|at| Block { zoom, x: columns.start() + (at % width) as u32, y: rows.start() + (at / width) as u32 }).collect();
                if blocks.is_empty() {
                    continue;
                }
                let measure = measures.entry(zoom).or_default();
                self.draw(blocks.into_iter(), &mut |block| {
                    let stored = |tile: &&(u32, u32, Vec<u8>)| self.container == Container::Folder || tile.2.len() >= SMALL;
                    measure.blocks += 1;
                    measure.tiles += block.tiles.len() as u64;
                    measure.bytes += block.tiles.iter().filter(stored).map(|tile| tile.2.len() as u64).sum::<u64>();
                    measure.seconds += block.seconds;
                    Ok(())
                })?;
                if !tell(self.estimate_from(&measures)) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn estimate_from(&self, measures: &BTreeMap<u8, Measure>) -> TileEstimate {
        let mut estimate = TileEstimate { bytes: 0.0, seconds: 0.0 };
        for zoom in self.first_zoom..=self.last_zoom {
            // a zoom that was not measured looks like the next one that was
            let Some((_, measure)) = measures.range(zoom..).next().or_else(|| measures.iter().next_back()) else { continue };
            let blocks: u64 = self.blocks_of(zoom).into_iter().map(count).product();
            estimate.bytes += measure.bytes as f64 / measure.tiles as f64 * self.tiles_of(zoom) as f64;
            estimate.seconds += measure.seconds / measure.blocks as f64 * blocks as f64 / self.cores.max(1) as f64;
        }
        estimate
    }

    /// Makes `path`, which must not exist; it is not whole unless this succeeds. `progress` gets the number of tiles written, and
    /// stops everything with false.
    pub fn write(&self, path: &Path, progress: &mut dyn FnMut(u64) -> bool) -> Result<()> {
        let name = self.world.read()?.settings()?.name;
        let about = About { name, credit: self.credit.clone(), first_zoom: self.first_zoom, last_zoom: self.last_zoom, frame: self.frame, layers: self.style.is_none().then_some(self.layers) };
        let mut archive = Archive::create(self.container, path, about)?;
        let mut done = 0;
        let blocks = (self.first_zoom..=self.last_zoom).flat_map(|zoom| {
            let [columns, rows] = self.blocks_of(zoom);
            rows.flat_map(move |y| columns.clone().map(move |x| Block { zoom, x, y }))
        });
        self.draw(blocks, &mut |block| {
            for (x, y, png) in &block.tiles {
                // a vector tile with nothing in it is not there
                if !png.is_empty() {
                    archive.add(block.zoom, *x, *y, png)?;
                }
            }
            done += block.tiles.len() as u64;
            if progress(done) { Ok(()) } else { Err(Error::Cancelled) }
        })?;
        archive.finish()
    }

    /// Draws blocks on all cores, all as the world is now, and hands them over as they come.
    fn draw(&self, blocks: impl Iterator<Item = Block> + Send, take: &mut dyn FnMut(DrawnBlock) -> Result<()>) -> Result<()> {
        let (revision, base) = {
            let snapshot = self.world.read()?;
            (snapshot.revision, snapshot.settings()?.base)
        };
        let (fonts, icons, blocks) = (Fonts::usual(), &self.icons, Mutex::new(blocks));
        let next = || blocks.lock().unwrap_or_else(PoisonError::into_inner).next();
        std::thread::scope(|scope| {
            let (give, given) = mpsc::sync_channel(self.cores.max(1));
            for _ in 0..self.cores.max(1) {
                let (give, next, fonts) = (give.clone(), &next, &fonts);
                scope.spawn(move || {
                    let mut painter = Painter::new(fonts, icons);
                    while let Some(block) = next() {
                        // nobody listens any more: it was stopped
                        if give.send(self.draw_block(&mut painter, block, revision, base)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(give);
            given.into_iter().try_for_each(|block| take(block?))
        })
    }

    fn draw_block(&self, painter: &mut Painter, block: Block, revision: Revision, base: Base) -> Result<DrawnBlock> {
        let start = Instant::now();
        let side = block.tiles();
        let (left, top) = (block.x * side, block.y * side);
        let shapes = {
            // the date makes the picture the same however long the export lasts; holding one snapshot would let the journal grow
            let snapshot = self.world.read()?;
            if snapshot.settings()?.base != base {
                return Err(Error::Changed);
            }
            let frame = self.style.map_or_else(|| vector::frame(block.zoom, left, top, side), |style| block.view(self.scale).frame(style));
            let zoom = if self.style.is_some() { block.zoom } else { self.layers.zoom_to_read(block.zoom) };
            vector::read(&snapshot, frame, zoom, Some(revision))?
        };
        let image = self.style.map(|style| painter.draw(style, base, block.view(self.scale), &shapes, 1));
        let file = |x: u32, y: u32, rank: u32| match &image {
            Some(image) => Ok(image.tile_png(TILE * self.scale, rank as usize, Compression::Balanced)),
            None => {
                let tile = vector::tile(self.layers, base, &shapes, block.zoom, x, y);
                if self.container == Container::Folder || tile.is_empty() { Ok(tile) } else { vector::packed(&tile) }
            }
        };
        let [columns, rows] = [0, 1].map(|axis| span(&self.frame, block.zoom, axis));
        let tiles = (0..side * side)
            .map(|rank| (left + rank % side, top + rank / side, rank))
            .filter(|(x, y, _)| columns.contains(x) && rows.contains(y))
            .map(|(x, y, rank)| Ok((x, y, file(x, y, rank)?)))
            .collect::<Result<_>>()?;
        Ok(DrawnBlock { zoom: block.zoom, tiles, seconds: start.elapsed().as_secs_f64() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::read_pmtiles;
    use crate::Tiles;
    use std::sync::Arc;
    use store::NewWorld;

    fn pixels(png: &[u8]) -> (u32, Vec<u8>) {
        let image = crate::Image::from_tiles_png(&[png]).unwrap();
        (image.width, image.rgba)
    }

    #[test]
    fn the_same_tiles_in_each_container() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let world = Arc::new(World::create(&at("w.landleft"), &NewWorld { name: "W", base: Base::Ocean, owner: "o" }).unwrap());
        let nodes: String = [(1, 0.0, 0.0), (2, 0.0, 4.0), (3, 4.0, 4.0), (4, 4.0, 0.0)].iter().map(|(id, lat, lon)| format!("<node id='{id}' version='1' lat='{lat}' lon='{lon}'/>")).collect();
        let island = "<way id='1' version='1'><nd ref='1'/><nd ref='2'/><nd ref='3'/><nd ref='4'/><nd ref='1'/><tag k='natural' v='coastline'/></way>";
        std::fs::write(at("i.osm"), format!("<osm version='0.6'>{nodes}{island}</osm>")).unwrap();
        world.import(&at("i.osm"), 1, &mut |_, _| true).unwrap();
        let style = Style::atlas();
        // from 10° W to 10° E, across the edge of four blocks at zoom 6
        let frame = Frame { min: store::project(100_000_000, -100_000_000), max: store::project(-100_000_000, 100_000_000) };
        let export = |container, scale| TileExport { world: &world, style: Some(&style), icons: Icons::default(), layers: TileLayers::Subjects, container, frame, first_zoom: 0, last_zoom: 6, scale, cores: 2, credit: Some("© O".into()) };
        assert_eq!(export(Container::Folder, 1).tiles(), 1 + 4 + 4 + 4 + 4 + 4 + 16);

        let mut told = 0;
        export(Container::Folder, 1).write(&at("tiles"), &mut |done| { told = done; true }).unwrap();
        export(Container::MbTiles, 1).write(&at("a.mbtiles"), &mut |_| true).unwrap();
        export(Container::PmTiles, 1).write(&at("a.pmtiles"), &mut |_| true).unwrap();
        assert_eq!(told, 37);
        let tiles = Tiles::new(world.clone(), style.clone(), Fonts::usual(), Icons::default()).unwrap();
        let database = rusqlite::Connection::open(at("a.mbtiles")).unwrap();
        let pmtiles = std::fs::read(at("a.pmtiles")).unwrap();
        for (zoom, x, y) in [(0, 0, 0), (3, 3, 4), (6, 30, 30), (6, 32, 31), (6, 33, 33)] {
            let expected = pixels(&tiles.png(zoom, x, y, 1).unwrap());
            let file = std::fs::read(at(&format!("tiles/{zoom}/{x}/{y}.png"))).unwrap();
            assert!(pixels(&file) == expected, "{zoom}/{x}/{y}");
            let row: Vec<u8> = database.query_row("SELECT tile_data FROM tiles WHERE zoom_level=? AND tile_column=? AND tile_row=?", (zoom, x, (1 << zoom) - 1 - y), |row| row.get(0)).unwrap();
            assert!(row == file && read_pmtiles(&pmtiles, zoom, x, y) == Some(file));
        }
        assert!(!at("tiles/6/29").exists());
        let one = |sql: &str| database.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert!(one("SELECT count(*) FROM tiles") == 37 && one("SELECT count(*) FROM image") < 30, "the sea is stored once");
        let credit: String = database.query_row("SELECT value FROM metadata WHERE name='attribution'", [], |row| row.get(0)).unwrap();
        assert_eq!(credit, "© O");

        export(Container::PmTiles, 2).write(&at("b.pmtiles"), &mut |_| true).unwrap();
        assert_eq!(pixels(&read_pmtiles(&std::fs::read(at("b.pmtiles")).unwrap(), 6, 32, 31).unwrap()).0, 512);
        assert!(matches!(export(Container::PmTiles, 1).write(&at("c.pmtiles"), &mut |_| false), Err(Error::Cancelled)));
        // the same places as vector tiles, where the sea around has nothing
        let vectors = |container| TileExport { style: None, ..export(container, 1) };
        vectors(Container::Folder).write(&at("vectors"), &mut |_| true).unwrap();
        vectors(Container::MbTiles).write(&at("v.mbtiles"), &mut |_| true).unwrap();
        vectors(Container::PmTiles).write(&at("v.pmtiles"), &mut |_| true).unwrap();
        let file = std::fs::read(at("vectors/6/32/31.mvt")).unwrap();
        assert_eq!(file, vector::vector_tile(&world.read().unwrap(), TileLayers::Subjects, 6, 32, 31).unwrap());
        assert!(crate::vector::tests::read_tile(&file).iter().any(|feature| feature.0 == "land") && !at("vectors/6/30").exists());
        let unpacked = |packed: &[u8]| {
            let mut tile = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(packed), &mut tile).unwrap();
            tile
        };
        let pmtiles = std::fs::read(at("v.pmtiles")).unwrap();
        assert!(unpacked(&read_pmtiles(&pmtiles, 6, 32, 31).unwrap()) == file && pmtiles[98..100] == [2, 1]);
        let vectors = rusqlite::Connection::open(at("v.mbtiles")).unwrap();
        let row: Vec<u8> = vectors.query_row("SELECT tile_data FROM tiles WHERE zoom_level=6 AND tile_column=32 AND tile_row=32", [], |row| row.get(0)).unwrap();
        assert_eq!(unpacked(&row), file);
        // everything is drawn to estimate so few
        let mut estimates = Vec::new();
        export(Container::Folder, 1).estimate(&mut |estimate| { estimates.push(estimate); true }).unwrap();
        let written: u64 = (0..=6).flat_map(|zoom| std::fs::read_dir(at(&format!("tiles/{zoom}"))).unwrap()).flat_map(|column| std::fs::read_dir(column.unwrap().path()).unwrap()).map(|file| file.unwrap().metadata().unwrap().len()).sum();
        let last = estimates.last().unwrap();
        assert!((last.bytes / written as f64 - 1.0).abs() < 0.35 && last.seconds > 0.0, "{} for {written}", last.bytes);
    }
}
