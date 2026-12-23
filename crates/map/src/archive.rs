//! What exported tiles are written into: a folder, an MBTiles file or a PMTiles file (version 3).
//!
//! In the files, a small tile that comes again, such as plain sea, is stored once.

use crate::vector::{vector_layers, TileLayers};
use rusqlite::Connection;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use store::{Frame, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Container {
    /// `zoom/x/y.png`, or `.mvt`.
    Folder,
    MbTiles,
    PmTiles,
}

/// What the file says of itself.
#[derive(Clone, Debug)]
pub struct About {
    pub name: String,
    /// Whom the data must be credited to.
    pub credit: Option<String>,
    pub first_zoom: u8,
    pub last_zoom: u8,
    pub frame: Frame,
    /// Of vector tiles, compressed but in a folder. None: pictures.
    pub layers: Option<TileLayers>,
}

/// Files under this size are looked for among those already written: a tile of a single colour is smaller.
pub(crate) const SMALL: usize = 1000;
const MOST_REMEMBERED: usize = 10_000;

/// Readers of PMTiles get the header and the first directory with their first request, of this size.
const PMTILES_START: u64 = 16_384;
const PMTILES_HEADER: usize = 127;

pub struct Archive {
    about: About,
    writer: Writer,
    /// Small files, and where they are: a row of MBTiles, a place in PMTiles.
    known: HashMap<Vec<u8>, u64>,
}

enum Writer {
    Folder(PathBuf),
    MbTiles(Connection),
    PmTiles { file: BufWriter<File>, written: u64, contents: u64, entries: Vec<Entry> },
}

/// Of a directory of PMTiles: `run` tiles that follow each other and share their content, or a directory if it is 0.
// shortcut: one per tile until the end, 32 bytes; merge them on the way if someone exports hundreds of millions
#[derive(Clone, Copy, PartialEq, Debug)]
struct Entry {
    tile: u64,
    offset: u64,
    length: u32,
    run: u32,
}

impl Archive {
    /// `path` must not exist.
    pub fn create(container: Container, path: &Path, about: About) -> Result<Archive> {
        let writer = match container {
            Container::Folder => {
                std::fs::create_dir(path)?;
                Writer::Folder(path.into())
            }
            Container::MbTiles => {
                let db = Connection::open(path)?;
                // a file that is not finished is thrown away: nothing to protect
                db.execute_batch(
                    "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA application_id=0x4d504258; BEGIN;
                     CREATE TABLE metadata(name TEXT NOT NULL PRIMARY KEY, value TEXT NOT NULL);
                     CREATE TABLE image(id INTEGER PRIMARY KEY, tile_data BLOB NOT NULL);
                     CREATE TABLE place(zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, image INTEGER NOT NULL, PRIMARY KEY(zoom_level, tile_column, tile_row)) WITHOUT ROWID;
                     CREATE VIEW tiles AS SELECT zoom_level, tile_column, tile_row, tile_data FROM place JOIN image ON image.id=place.image;",
                )?;
                Writer::MbTiles(db)
            }
            Container::PmTiles => {
                let mut file = BufWriter::with_capacity(1 << 20, File::create_new(path)?);
                file.write_all(&[0; PMTILES_START as usize])?;
                Writer::PmTiles { file, written: 0, contents: 0, entries: Vec::new() }
            }
        };
        Ok(Archive { about, writer, known: HashMap::new() })
    }

    pub fn add(&mut self, zoom: u8, x: u32, y: u32, png: &[u8]) -> Result<()> {
        let known = if png.len() < SMALL { self.known.get(png).copied() } else { None };
        let at = match &mut self.writer {
            Writer::Folder(folder) => {
                let column = folder.join(format!("{zoom}/{x}"));
                let file = column.join(format!("{y}.{}", if self.about.layers.is_some() { "mvt" } else { "png" }));
                if std::fs::write(&file, png).is_err() {
                    std::fs::create_dir_all(&column)?;
                    std::fs::write(&file, png)?;
                }
                return Ok(());
            }
            Writer::MbTiles(db) => {
                let image = match known {
                    Some(image) => image as i64,
                    None => {
                        db.prepare_cached("INSERT INTO image(tile_data) VALUES(?)")?.execute([png])?;
                        db.last_insert_rowid()
                    }
                };
                // rows are counted from the south
                db.prepare_cached("INSERT INTO place VALUES(?, ?, ?, ?)")?.execute((zoom, x, (1u32 << zoom) - 1 - y, image))?;
                image as u64
            }
            Writer::PmTiles { file, written, contents, entries } => {
                let offset = known.unwrap_or(*written);
                if known.is_none() {
                    file.write_all(png)?;
                    *written += png.len() as u64;
                    *contents += 1;
                }
                entries.push(Entry { tile: tile_number(zoom, x, y), offset, length: png.len() as u32, run: 1 });
                offset
            }
        };
        if known.is_none() && png.len() < SMALL && self.known.len() < MOST_REMEMBERED {
            self.known.insert(png.to_vec(), at);
        }
        Ok(())
    }

    /// Only then can the file be read.
    pub fn finish(self) -> Result<()> {
        let About { name, credit, first_zoom, last_zoom, frame, layers } = self.about;
        let ((west, north), (east, south)) = (lon_lat(frame.min), lon_lat(frame.max));
        match self.writer {
            Writer::Folder(_) => {}
            Writer::MbTiles(db) => {
                let mut rows = vec![
                    ("name", name),
                    ("format", if layers.is_some() { "pbf" } else { "png" }.into()),
                    ("type", "baselayer".into()),
                    ("version", "1".into()),
                    ("minzoom", first_zoom.to_string()),
                    ("maxzoom", last_zoom.to_string()),
                    ("bounds", format!("{west:.6},{south:.6},{east:.6},{north:.6}")),
                    ("center", format!("{:.6},{:.6},{first_zoom}", (west + east) / 2.0, (south + north) / 2.0)),
                ];
                rows.extend(layers.map(|layers| ("json", serde_json::json!({ "vector_layers": vector_layers(layers) }).to_string())));
                rows.extend(credit.map(|credit| ("attribution", credit)));
                for row in rows {
                    db.execute("INSERT INTO metadata VALUES(?, ?)", row)?;
                }
                let path = db.path().map(PathBuf::from);
                db.execute_batch("COMMIT")?;
                db.close().map_err(|(_, e)| e)?;
                if let Some(path) = path {
                    File::options().write(true).open(path)?.sync_all()?;
                }
            }
            Writer::PmTiles { mut file, written, contents, mut entries } => {
                let tiles = entries.len() as u64;
                entries.sort_unstable_by_key(|entry| entry.tile);
                entries.dedup_by(|next, entry| {
                    let follows = next.tile == entry.tile + entry.run as u64 && next.offset == entry.offset;
                    entry.run += follows as u32;
                    follows
                });
                let (root, leaves) = directories(&entries);
                let json = |text: &str| serde_json::Value::from(text).to_string();
                let credit = credit.map_or(String::new(), |credit| format!(",\"attribution\":{}", json(&credit)));
                let described = layers.map_or(String::new(), |layers| format!(",\"vector_layers\":{}", vector_layers(layers)));
                let metadata = format!("{{\"name\":{},\"type\":\"baselayer\"{credit}{described}}}", json(&name));
                file.write_all(metadata.as_bytes())?;
                file.write_all(&leaves)?;

                let mut start = b"PMTiles\x03".to_vec();
                let metadata_at = PMTILES_START + written;
                let sizes = [PMTILES_HEADER as u64, root.len() as u64, metadata_at, metadata.len() as u64, metadata_at + metadata.len() as u64, leaves.len() as u64, PMTILES_START, written];
                for number in sizes.into_iter().chain([tiles, entries.len() as u64, contents]) {
                    start.extend(number.to_le_bytes());
                }
                // tiles in no particular order; directories as they are; tiles: gzip and MVT, or nothing more and PNG
                let [compression, kind] = if layers.is_some() { [2, 1] } else { [1, 2] };
                start.extend([0, 1, compression, kind, first_zoom, last_zoom]);
                let degrees = |degrees: f64| ((degrees * 1e7).round() as i32).to_le_bytes();
                [west, south, east, north].iter().for_each(|&side| start.extend(degrees(side)));
                start.push(first_zoom);
                start.extend([degrees((west + east) / 2.0), degrees((south + north) / 2.0)].concat());
                start.extend(root);
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&start)?;
                file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            }
        }
        Ok(())
    }
}

fn lon_lat([x, y]: store::Place) -> (f64, f64) {
    let part = |axis: u32| axis as f64 / 4_294_967_296.0;
    (part(x) * 360.0 - 180.0, (std::f64::consts::PI * (1.0 - 2.0 * part(y))).sinh().atan().to_degrees())
}

/// Zoom after zoom, along the Hilbert curve of each.
fn tile_number(zoom: u8, mut x: u32, mut y: u32) -> u64 {
    let mut number = ((1u64 << (2 * zoom as u32)) - 1) / 3;
    for level in (0..zoom).rev() {
        let half = 1u32 << level;
        let (right, down) = (x & half != 0, y & half != 0);
        number += (half as u64 * half as u64) * (3 * right as u64 ^ down as u64);
        (x, y) = (x & (half - 1), y & (half - 1));
        if !down {
            if right {
                (x, y) = (half - 1 - x, half - 1 - y);
            }
            (x, y) = (y, x);
        }
    }
    number
}

/// The first directory, which must be small, and those it leads to when it cannot hold everything.
fn directories(entries: &[Entry]) -> (Vec<u8>, Vec<u8>) {
    let most = PMTILES_START as usize - PMTILES_HEADER;
    let whole = directory(entries);
    if whole.len() <= most {
        return (whole, Vec::new());
    }
    let mut size = 4096;
    loop {
        let mut leaves = Vec::new();
        let first: Vec<Entry> = entries
            .chunks(size)
            .map(|chunk| {
                let leaf = directory(chunk);
                let entry = Entry { tile: chunk[0].tile, offset: leaves.len() as u64, length: leaf.len() as u32, run: 0 };
                leaves.extend(leaf);
                entry
            })
            .collect();
        let root = directory(&first);
        if root.len() <= most {
            return (root, leaves);
        }
        size *= 2;
    }
}

fn directory(entries: &[Entry]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut number = |mut value: u64| {
        while value >= 128 {
            bytes.push(value as u8 | 128);
            value >>= 7;
        }
        bytes.push(value as u8);
    };
    number(entries.len() as u64);
    let mut last = 0;
    for entry in entries {
        number(entry.tile - last);
        last = entry.tile;
    }
    entries.iter().for_each(|entry| number(entry.run as u64));
    entries.iter().for_each(|entry| number(entry.length as u64));
    let mut end = None;
    for entry in entries {
        // 0: right after the one before
        number(if end == Some(entry.offset) { 0 } else { entry.offset + 1 });
        end = Some(entry.offset + entry.length as u64);
    }
    bytes
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a reader of PMTiles finds for a tile, from the specification.
    pub fn read_pmtiles(file: &[u8], zoom: u8, x: u32, y: u32) -> Option<Vec<u8>> {
        let long = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap()) as usize;
        assert_eq!(&file[..8], b"PMTiles\x03");
        let wanted = tile_number(zoom, x, y);
        let (mut at, mut length) = (long(8), long(16));
        assert!(at + length <= PMTILES_START as usize);
        loop {
            let mut bytes = file[at..at + length].iter();
            let mut number = || {
                let mut value = 0;
                for shift in (0..).step_by(7) {
                    let byte = *bytes.next().unwrap();
                    value |= ((byte & 127) as u64) << shift;
                    if byte < 128 {
                        break;
                    }
                }
                value
            };
            let count = number() as usize;
            let mut tile = 0;
            let tiles: Vec<u64> = (0..count).map(|_| { tile += number(); tile }).collect();
            let runs: Vec<u64> = (0..count).map(|_| number()).collect();
            let lengths: Vec<u64> = (0..count).map(|_| number()).collect();
            let mut offsets: Vec<u64> = Vec::new();
            for i in 0..count {
                let offset = number();
                offsets.push(if offset == 0 { offsets[i - 1] + lengths[i - 1] } else { offset - 1 });
            }
            let i = tiles.partition_point(|&tile| tile <= wanted).checked_sub(1)?;
            if runs[i] > 0 {
                let start = long(56) + offsets[i] as usize;
                return (wanted < tiles[i] + runs[i]).then(|| file[start..start + lengths[i] as usize].to_vec());
            }
            (at, length) = (long(40) + offsets[i] as usize, lengths[i] as usize);
        }
    }

    #[test]
    fn tiles_are_numbered_along_the_curve() {
        // examples of the specification
        for (number, (zoom, x, y)) in [(0, (0, 0, 0)), (1, (1, 0, 0)), (2, (1, 0, 1)), (3, (1, 1, 1)), (4, (1, 1, 0)), (5, (2, 0, 0)), (19_078_479, (12, 3423, 1763))] {
            assert_eq!(tile_number(zoom, x, y), number, "{zoom}/{x}/{y}");
        }
        let mut numbers: Vec<u64> = (0..32).flat_map(|x| (0..32).map(move |y| tile_number(5, x, y))).collect();
        numbers.sort_unstable();
        assert!(numbers.into_iter().eq(341..341 + 1024));
    }

    #[test]
    fn many_tiles_are_found_through_several_directories() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.pmtiles");
        let about = About { name: "A \"b\"".into(), credit: None, first_zoom: 7, last_zoom: 7, frame: Frame { min: [0; 2], max: [u32::MAX; 2] }, layers: None };
        let mut archive = Archive::create(Container::PmTiles, &path, about).unwrap();
        let content = |x: u32, y: u32| if x < 64 { b"sea".to_vec() } else { format!("{x} {y}").repeat(1 + (x * y) as usize % 5).into_bytes() };
        for (x, y) in (0..128).flat_map(|x| (0..128).map(move |y| (x, y))) {
            archive.add(7, x, y, &content(x, y)).unwrap();
        }
        archive.finish().unwrap();
        let file = std::fs::read(path).unwrap();
        assert!((0..128).all(|x| (0..128).all(|y| read_pmtiles(&file, 7, x, y) == Some(content(x, y)))));
        assert_eq!(read_pmtiles(&file, 6, 0, 0), None);
        let long = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap());
        assert!(long(48) > 0, "one directory is not enough");
        assert_eq!((long(72), long(88)), (128 * 128, 64 * 128 + 1));
        let metadata = &file[long(24) as usize..][..long(32) as usize];
        assert_eq!(serde_json::from_slice::<serde_json::Value>(metadata).unwrap()["name"], "A \"b\"");
    }
}
