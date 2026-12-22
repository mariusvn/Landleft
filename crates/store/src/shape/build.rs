//! The shapes of a whole world at once, after an import. Uploads would give the same ones, by asking for each node of each
//! way; here the places of the nodes come sorted by way, and the shapes are written sorted by place.

use super::meaning::Meanings;
use super::prepare::{self, Prepared};
use super::redrawn::Redrawn;
use super::rings::{self, BorderWay};
use super::{band, coast, project, rules, Frame, Place, LAST_ZOOM};
use crate::query::Db;
use crate::sort::{read_bytes, Pair, Record, Sorted, Sorter};
use crate::types::*;
use crate::{blob, schema, Error, Result};
use rayon::prelude::*;
use std::io::{self, Read, Write};
use std::iter::Peekable;
use std::path::Path;

/// Where a node of a way is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Located {
    pub way: i64,
    pub node: i64,
    pub lat: i32,
    pub lon: i32,
}

impl Record for Located {
    fn size(&self) -> usize {
        size_of::<Located>()
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        (self.way, self.node).write(out)?;
        out.write_all(&self.lat.to_le_bytes())?;
        out.write_all(&self.lon.to_le_bytes())
    }

    fn read(from: &mut impl Read) -> io::Result<Located> {
        let (way, node) = Pair::read(from)?;
        Ok(Located { way, node, lat: i32::from_le_bytes(read_bytes(from)?), lon: i32::from_le_bytes(read_bytes(from)?) })
    }
}

/// A shape on its way to its table, in the order it will have there: by band, then along the Morton curve.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    last_zoom: u8,
    morton: u64,
    /// That of the object, or `COAST`.
    kind: u8,
    object: i64,
    zoom: u8,
    frame: Frame,
    data: Vec<u8>,
}

impl Row {
    fn new(kind: u8, object: i64, shape: Prepared) -> Row {
        Row { last_zoom: band(shape.zoom).1, morton: shape.frame.morton(), kind, object, zoom: shape.zoom, frame: shape.frame, data: shape.data }
    }
}

impl Record for Row {
    fn size(&self) -> usize {
        size_of::<Row>() + self.data.len() + 16
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&[self.zoom, self.kind])?;
        out.write_all(&self.object.to_le_bytes())?;
        for side in [self.frame.min, self.frame.max].as_flattened() {
            out.write_all(&side.to_le_bytes())?;
        }
        out.write_all(&(self.data.len() as u64).to_le_bytes())?;
        out.write_all(&self.data)
    }

    fn read(from: &mut impl Read) -> io::Result<Row> {
        let [zoom, kind] = read_bytes(from)?;
        let object = i64::from_le_bytes(read_bytes(from)?);
        let mut side = || read_bytes(from).map(u32::from_le_bytes);
        let frame = Frame { min: [side()?, side()?], max: [side()?, side()?] };
        let mut data = vec![0; u64::from_le_bytes(read_bytes(from)?) as usize];
        from.read_exact(&mut data)?;
        Ok(Row::new(kind, object, Prepared { zoom, frame, data }))
    }
}

/// Nodes of the ways, or tagged nodes, prepared together by all the cores.
const BATCH: usize = 500_000;
/// Rows written, or objects read, between two calls of `progress`.
const ROWS_PER_STEP: u64 = 100_000;

/// The records of `sorted` for a way, when ways are asked for in growing order.
fn take_way<T: Record>(sorted: &mut Peekable<Sorted<T>>, way: i64, way_of: impl Fn(&T) -> i64) -> Result<Vec<T>> {
    let mut taken = Vec::new();
    while let Some(record) = sorted.next_if(|record| record.as_ref().map_or(true, |record| way_of(record) <= way)) {
        let record = record?;
        if way_of(&record) == way {
            taken.push(record);
        }
    }
    Ok(taken)
}

struct Way {
    id: i64,
    nodes: Vec<u8>,
    tags: Option<Vec<u8>>,
    located: Vec<Located>,
    is_border: bool,
    level: Option<u8>,
}

struct PreparedWay {
    id: i64,
    shapes: Vec<Row>,
    /// If it borders an area, land or sea: its nodes with their places, as `border_way` reads them.
    border: Option<Vec<u8>>,
    /// Its first and last nodes, if it is a coastline.
    coast: Option<[i64; 2]>,
}

impl Way {
    fn prepare(&self, meanings: &Meanings) -> Result<PreparedWay> {
        let tags = prepare::way_tags(blob::to_tags(self.tags.as_deref())?, self.level);
        if tags.is_empty() && !self.is_border {
            return Ok(PreparedWay { id: self.id, shapes: Vec::new(), border: None, coast: None });
        }
        let nodes = blob::to_ids(&self.nodes)?;
        let place = |node: &i64| self.located.binary_search_by_key(node, |located| located.node).ok().map(|at| project(self.located[at].lat, self.located[at].lon));
        let places: Vec<Place> = nodes.iter().filter_map(place).collect();
        if places.len() < nodes.len() {
            return Err(Error::Damaged(format!("way {} without all its nodes", self.id)));
        }
        let coast = match nodes[..] {
            [first, .., last] if rules::is_coastline(&tags) => Some([first, last]),
            _ => None,
        };
        let border = (self.is_border || coast.is_some()).then(|| nodes.iter().zip(&places).flat_map(|(node, place)| [node.to_le_bytes(), ((place[0] as u64) << 32 | place[1] as u64).to_le_bytes()]).flatten().collect());
        let shapes = prepare::of_way(&tags, &nodes, places, meanings);
        Ok(PreparedWay { id: self.id, shapes: shapes.into_iter().map(|shape| Row::new(Kind::Way as u8, self.id, shape)).collect(), border, coast })
    }
}

fn border_way(is_inner: bool, data: &[u8]) -> BorderWay {
    let number = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("8 bytes"));
    let (nodes, places) = data.chunks_exact(16).map(|both| (number(&both[..8]) as i64, number(&both[8..]))).map(|(node, place)| (node, [(place >> 32) as u32, place as u32])).unzip();
    BorderWay { is_inner, nodes, places }
}

/// Fills the tables of shapes and coasts, empty and without `SHAPE_OBJECT_INDEX`, which it makes. `located`: every node of every
/// visible way. `progress` goes from 0 to 1.
pub fn build(db: &Db, revision: Revision, located: Sorter<Located>, directory: &Path, progress: &mut dyn FnMut(f32) -> Result<()>) -> Result<()> {
    let meanings = db.meanings()?;
    let mut rows = Sorter::new(directory);
    // (way, level or `NO_LEVEL`) for the borders of areas
    const NO_LEVEL: i64 = i64::MAX;
    let mut borders: Sorter<Pair> = Sorter::new(directory);
    let mut relations = db.0.prepare("SELECT id, tags, members FROM relation WHERE visible")?;
    let mut found = relations.query([])?;
    while let Some(row) = found.next()? {
        let tags = blob::to_tags(row.get_ref(1)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
        if rules::is_assembled(&tags) {
            let level = rules::border_level(&tags).map_or(NO_LEVEL, i64::from);
            for (way, _) in rings::border_ways(&blob::to_members(row.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?)?) {
                borders.push((way, level))?;
            }
        }
    }
    drop(found);

    // in SQLite's own temporary file; undone like the rest if the import stops
    db.0.execute_batch("CREATE TEMP TABLE border_way(id INTEGER PRIMARY KEY, data BLOB NOT NULL)")?;
    let node_count = located.len().max(1) as f32;
    let (mut located, mut borders) = (located.sorted()?.peekable(), borders.sorted()?.peekable());
    {
        let mut add_border = db.0.prepare("INSERT INTO border_way VALUES(?, ?)")?;
        let mut add_coast = db.0.prepare("INSERT INTO coast_way VALUES(?, ?, ?, NULL)")?;
        let mut ways = db.0.prepare("SELECT id, nodes, tags FROM way WHERE visible ORDER BY id")?;
        let mut found = ways.query([])?;
        let (mut batch, mut nodes, mut done) = (Vec::new(), 0, 0);
        loop {
            let row = found.next()?;
            let is_last = row.is_none();
            if let Some(row) = row {
                let id = row.get(0)?;
                let levels = take_way(&mut borders, id, |border| border.0)?;
                let way = Way {
                    id,
                    nodes: row.get(1)?,
                    tags: row.get(2)?,
                    located: take_way(&mut located, id, |located| located.way)?,
                    is_border: !levels.is_empty(),
                    level: levels.first().filter(|border| border.1 != NO_LEVEL).map(|border| border.1 as u8),
                };
                nodes += way.located.len();
                batch.push(way);
            }
            if nodes >= BATCH || is_last {
                for prepared in batch.par_iter().map(|way| way.prepare(&meanings)).collect::<Result<Vec<_>>>()? {
                    let PreparedWay { id, shapes, border, coast } = prepared;
                    shapes.into_iter().try_for_each(|shape| rows.push(shape))?;
                    if let Some(border) = border {
                        add_border.execute((id, border))?;
                    }
                    if let Some([first, last]) = coast {
                        add_coast.execute((id, first, last))?;
                    }
                }
                done += std::mem::take(&mut nodes);
                batch.clear();
                progress(0.4 * done as f32 / node_count)?;
            }
            if is_last {
                break;
            }
        }
    }
    // gives back the room of its file
    drop(located);

    let mut one_border = db.0.prepare("SELECT data FROM border_way WHERE id=?")?;
    let mut found = relations.query([])?;
    let (mut batch, mut size) = (Vec::new(), 0);
    loop {
        let row = found.next()?;
        let is_last = row.is_none();
        if let Some(row) = row {
            let tags = blob::to_tags(row.get_ref(1)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
            if rules::first_zoom(&tags, super::Geometry::Area).is_some() && rules::is_assembled(&tags) {
                let mut ways = Vec::new();
                for (way, is_inner) in rings::border_ways(&blob::to_members(row.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?)?) {
                    let mut data = one_border.query([way])?;
                    if let Some(data) = data.next()? {
                        ways.push(border_way(is_inner, data.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?));
                    }
                }
                size += ways.iter().map(|way| way.nodes.len()).sum::<usize>();
                batch.push((row.get::<_, i64>(0)?, tags, ways));
            }
        }
        if size >= BATCH || is_last {
            let prepare = |(id, tags, ways): &(i64, Tags, Vec<BorderWay>)| {
                let all = rings::assemble(ways);
                prepare::of_relation(tags, all.rings, all.is_whole, &meanings).into_iter().map(|shape| Row::new(Kind::Relation as u8, *id, shape)).collect::<Vec<_>>()
            };
            batch.par_iter().map(prepare).collect::<Vec<_>>().into_iter().flatten().try_for_each(|shape| rows.push(shape))?;
            batch.clear();
            size = 0;
            progress(0.5)?;
        }
        if is_last {
            break;
        }
    }
    drop(found);

    let coasts = db.rows("SELECT way, first, last FROM coast_way", [], |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?])))?;
    let mut set_ring = db.0.prepare("UPDATE coast_way SET ring=? WHERE way=?")?;
    let mut rings = coast::rings_of(&coasts.into_iter().collect()).into_iter().peekable();
    let (mut batch, mut size) = (Vec::new(), 0);
    while let Some(ring) = rings.next() {
        let mut ways = Vec::with_capacity(ring.len());
        for &(way, backwards) in &ring {
            set_ring.execute((ring[0].0, way))?;
            let places = one_border.query_row([way], |data| Ok(border_way(false, data.get_ref(0)?.as_blob()?).places))?;
            size += places.len();
            ways.push((places, backwards));
        }
        batch.push((ring[0].0, ways));
        if size >= BATCH || rings.peek().is_none() {
            for (way, coast) in batch.par_iter().map(|(way, ways)| (*way, prepare::of_coast(ways))).collect::<Vec<_>>() {
                let Some(prepare::Coast { rows: pieces, area, point }) = coast else { continue };
                db.save_ring(way, 0, area, point)?;
                pieces.into_iter().try_for_each(|piece| rows.push(Row::new(coast::COAST as u8, way, piece)))?;
            }
            batch.clear();
            size = 0;
            progress(0.5)?;
        }
    }
    drop((set_ring, one_border));
    db.0.execute_batch("DROP TABLE border_way")?;

    let mut nodes = db.0.prepare("SELECT id, lat, lon, tags FROM node WHERE visible AND tags IS NOT NULL")?;
    let mut found = nodes.query([])?;
    while let Some(row) = found.next()? {
        let (id, tags) = (row.get(0)?, blob::to_tags(Some(row.get_ref(3)?.as_blob().map_err(rusqlite::Error::from)?))?);
        prepare::of_node(&tags, project(row.get(1)?, row.get(2)?), &meanings).into_iter().try_for_each(|shape| rows.push(Row::new(Kind::Node as u8, id, shape)))?;
    }
    drop(found);
    progress(0.6)?;

    let count = rows.len();
    let mut everywhere: Option<Redrawn> = None;
    for (done, row) in rows.sorted()?.enumerate() {
        let Row { kind, object, zoom, frame, data, .. } = row?;
        everywhere = Some(Redrawn { frame: everywhere.map_or(frame, |all| all.frame.union(frame)), first_zoom: everywhere.map_or(zoom, |all| all.first_zoom.min(zoom)), last_zoom: LAST_ZOOM });
        db.add_shape(revision, kind as i64, object, &Prepared { zoom, frame, data })?;
        if (done as u64).is_multiple_of(ROWS_PER_STEP) {
            progress(0.6 + 0.35 * done as f32 / count as f32)?;
        }
    }
    db.0.execute_batch(schema::SHAPE_OBJECT_INDEX)?;
    // needs the shapes of the others around
    db.settle_depths(revision)?;
    db.save_redrawn(revision, everywhere.into_iter().collect())
}
