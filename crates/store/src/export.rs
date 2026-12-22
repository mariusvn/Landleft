//! Taking the data out, as OpenStreetMap's programs read them: `.osm.pbf` and `.osm`, or `.osh.pbf` and `.osh` with every past
//! version.
//!
//! The file is one consistent picture of the world. Memory holds some blocks of objects, and for an area SQLite keeps the list of
//! what is in it in a temporary file.

mod pbf;

use crate::query::{current_object, old_object, Counts, Db, RevisionInfo, COLUMNS, OLD_COLUMNS};
use crate::shape::meaning::Meanings;
use crate::shape::rules;
use crate::types::*;
use crate::world::World;
use crate::{is_known, models, square, xml, Error, Result};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write as _};
use std::path::Path;

/// Objects written together at most, and how many nodes and members they may refer to: a block has a largest size.
const BLOCK: usize = 8_000;
const BLOCK_REFERENCES: usize = 1_000_000;
/// Blocks packed at once by all the cores.
const BATCH: usize = 16;
/// Objects between two calls of `progress` while an area is looked through.
const PER_STEP: usize = 10_000;

const PROGRAM: &str = concat!("landleft ", include_str!("../../../VERSION"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DataFormat {
    /// `.osm.pbf`
    Pbf,
    /// `.osm`
    Xml,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DataOptions {
    pub format: DataFormat,
    /// Its nodes, the ways that use them with all their nodes, and the relations that have any of these, as `Db::map` gives. A
    /// relation may name members that are not in the file. None: the whole world.
    pub area: Option<Area>,
    /// Invented tags become the ones they are similar to, for programs that only know OpenStreetMap's.
    pub is_translated: bool,
    /// Coastlines that close get the land on their left, as OpenStreetMap has them.
    pub is_coast_oriented: bool,
    /// Every version of these objects. Those that are deleted now are only there for the whole world.
    pub has_history: bool,
}

/// What the start of a file says.
struct Header {
    program: &'static str,
    /// `World::id`.
    world: String,
    area: Option<Area>,
    has_history: bool,
}

/// Who made each revision, and when.
type Origins = HashMap<Revision, RevisionInfo>;

impl DataFormat {
    fn start(self, header: &Header) -> Result<Vec<u8>> {
        if self == DataFormat::Pbf {
            return pbf::header(header);
        }
        // editors must not send it to OpenStreetMap; rosm knows the world it comes from
        let mut text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<osm version=\"0.6\" generator=\"{}\" upload=\"never\" world=\"{}\">\n", header.program, header.world);
        if let Some(area) = header.area {
            xml::write_bounds(&mut text, area);
        }
        Ok(text.into_bytes())
    }

    fn block(self, objects: &[Object], origins: &Origins, has_history: bool) -> Result<Vec<u8>> {
        if self == DataFormat::Pbf {
            return pbf::block(objects, origins, has_history);
        }
        let mut text = String::new();
        for object in objects {
            xml::write_object(&mut text, object, &xml::origin(&origins[&object.revision]));
        }
        Ok(text.into_bytes())
    }

    fn end(self) -> &'static [u8] {
        if self == DataFormat::Pbf { b"" } else { b"</osm>\n" }
    }
}

/// What is changed in the objects on their way out.
struct Rewriting {
    models: HashMap<Tag, Tag>,
    meanings: Meanings,
    /// Ways to turn round.
    reversed: HashSet<i64>,
}

impl Rewriting {
    fn new(db: &Db, options: &DataOptions) -> Result<Rewriting> {
        let entries = if options.is_translated { db.dictionary()? } else { Vec::new() };
        let model = |entry| models(entry, &entries).last().map(|model| (entry.tag.clone(), model.0.clone())).filter(|(own, model)| is_known(&model.0, &model.1) && !is_known(&own.0, &own.1));
        Ok(Rewriting {
            models: entries.iter().filter_map(model).collect(),
            meanings: Meanings::of(&entries),
            reversed: if options.is_coast_oriented { db.coasts_to_reverse()? } else { HashSet::new() },
        })
    }

    fn apply(&self, object: &mut Object, is_current: bool) {
        if !self.models.is_empty() && object.tags.iter().any(|tag| self.models.contains_key(tag)) {
            let was_area = self.meanings.is_area(&object.tags);
            for at in 0..object.tags.len() {
                let Some(model) = self.models.get(&object.tags[at]) else { continue };
                // it already is something else for this key: nothing may be lost
                if object.tags.iter().enumerate().all(|(other, tag)| other == at || tag.0 != model.0) {
                    object.tags[at] = model.clone();
                }
            }
            let is_closed = matches!(&object.data, Data::Way(nodes) if nodes.len() > 3 && nodes.first() == nodes.last());
            if is_closed && was_area != rules::is_area(&object.tags) {
                object.tags.push(("area".into(), if was_area { "yes" } else { "no" }.into()));
            }
        }
        if let Data::Way(nodes) = &mut object.data
            && is_current
            && self.reversed.contains(&object.id)
        {
            nodes.reverse();
        }
    }
}

impl Db {
    /// Lists what an area holds in temporary tables, which go with the snapshot.
    fn select_area(&self, area: Area, go_on: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        for kind in Kind::ALL {
            self.0.execute_batch(&format!("DROP TABLE IF EXISTS temp.export_{0}; CREATE TEMP TABLE export_{0}(id INTEGER PRIMARY KEY)", kind.name()))?;
        }
        let mut nodes = self.0.prepare("INSERT INTO temp.export_node SELECT id FROM main.node WHERE visible AND square BETWEEN ? AND ? AND lat BETWEEN ? AND ? AND lon BETWEEN ? AND ?")?;
        for (first, last) in square::runs(area) {
            nodes.execute((first, last, area.min_lat, area.max_lat, area.min_lon, area.max_lon))?;
            go_on()?;
        }
        self.0.execute("INSERT OR IGNORE INTO temp.export_way SELECT w.way FROM temp.export_node n CROSS JOIN main.way_node w ON w.node=n.id", [])?;
        go_on()?;
        let mut add = self.0.prepare("INSERT OR IGNORE INTO temp.export_node VALUES(?)")?;
        let mut ways = self.0.prepare("SELECT w.nodes FROM temp.export_way e CROSS JOIN main.way w ON w.id=e.id")?;
        let mut rows = ways.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            for node in crate::blob::to_ids(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?)? {
                add.execute([node])?;
            }
            count += 1;
            if count % PER_STEP == 0 {
                go_on()?;
            }
        }
        for kind in [Kind::Node, Kind::Way, Kind::Relation] {
            let sql = "INSERT OR IGNORE INTO temp.export_relation SELECT m.relation FROM temp.export_{} e CROSS JOIN main.relation_member m ON m.kind=? AND m.member=e.id";
            self.0.execute(&sql.replace("{}", kind.name()), [kind as i64])?;
            go_on()?;
        }
        Ok(())
    }

    /// Calls `visit` with each object of a kind, by number then version, and whether it is the current one.
    fn every_object(&self, kind: Kind, options: &DataOptions, visit: &mut dyn FnMut(Object, bool) -> Result<()>) -> Result<()> {
        let chosen = if options.area.is_some() { format!("id IN (SELECT id FROM temp.export_{})", kind.name()) } else { "1".into() };
        let mut current = self.0.prepare(&format!("SELECT {} WHERE {chosen} AND (visible OR ?) ORDER BY id", COLUMNS[kind as usize]))?;
        let mut old = self.0.prepare(&format!("SELECT {OLD_COLUMNS} WHERE kind=? AND {chosen} ORDER BY id, version"))?;
        let mut old_rows = if options.has_history { Some(old.query([kind as i64])?) } else { None };
        let next_old = |rows: &mut Option<rusqlite::Rows>| -> Result<Option<Object>> { rows.as_mut().map_or(Ok(None), |rows| rows.next()?.map(|row| old_object(kind, row)).transpose()) };
        let mut waiting = next_old(&mut old_rows)?;
        let mut rows = current.query([options.has_history])?;
        while let Some(row) = rows.next()? {
            let object = current_object(kind, row)?;
            while let Some(before) = waiting.take_if(|before| before.id <= object.id) {
                visit(before, false)?;
                waiting = next_old(&mut old_rows)?;
            }
            visit(object, true)?;
        }
        Ok(())
    }

    /// How many objects a file would hold, all versions together. At once for the whole world; an area is looked through, and
    /// the list of what it holds stays there for `every_object`.
    pub fn export_count(&self, options: &DataOptions, go_on: &mut dyn FnMut() -> Result<()>) -> Result<u64> {
        let count = |sql: &str| self.first(sql, [], |row| Ok(row.get::<_, i64>(0)?)).map(|count| count.unwrap_or(0) as u64);
        if let Some(area) = options.area {
            self.select_area(area, go_on)?;
            let mut all = 0;
            for kind in Kind::ALL {
                all += self.0.query_row(&format!("SELECT count(*) FROM temp.export_{}", kind.name()), [], |row| row.get::<_, i64>(0))? as u64;
            }
            return Ok(all);
        }
        let Counts { nodes, ways, relations } = self.counts()?;
        let old = if options.has_history { count("SELECT count(*) FROM old_version")? } else { 0 };
        Ok(nodes + ways + relations + old)
    }
}

/// Blocks on their way to a file.
struct Writer<'a> {
    file: BufWriter<&'a std::fs::File>,
    format: DataFormat,
    has_history: bool,
    db: &'a Db,
    origins: Origins,
    blocks: Vec<Vec<Object>>,
    /// In the last block.
    references: usize,
}

impl Writer<'_> {
    /// Says whether blocks were written.
    fn push(&mut self, object: Object) -> Result<bool> {
        if let std::collections::hash_map::Entry::Vacant(new) = self.origins.entry(object.revision) {
            new.insert(self.db.revision_info(object.revision)?);
        }
        let references = match &object.data {
            Data::Node { .. } => 0,
            Data::Way(nodes) => nodes.len(),
            Data::Relation(members) => members.len(),
        };
        let is_full = self.blocks.last().is_none_or(|block| block.len() >= BLOCK || self.references + references > BLOCK_REFERENCES || block.first().is_some_and(|first| first.kind() != object.kind()));
        let is_written = is_full && self.blocks.len() >= BATCH;
        if is_written {
            self.write()?;
        }
        if is_full {
            self.blocks.push(Vec::new());
            self.references = 0;
        }
        self.references += references;
        self.blocks.last_mut().expect("just made").push(object);
        Ok(is_written)
    }

    fn write(&mut self) -> Result<()> {
        let pack = |block: &Vec<Object>| self.format.block(block, &self.origins, self.has_history);
        for packed in self.blocks.par_iter().map(pack).collect::<Result<Vec<_>>>()? {
            self.file.write_all(&packed)?;
        }
        self.blocks.clear();
        Ok(())
    }
}

impl World {
    /// Writes the data to a new file. `progress` goes from 0 to 1; when it returns false, the export stops with
    /// `Error::Cancelled`: what is written so far is for the caller to remove. Returns how many objects were written, all versions
    /// counted.
    pub fn export(&self, file: &Path, options: &DataOptions, progress: &mut dyn FnMut(f32) -> bool) -> Result<u64> {
        let mut go_on = |done: f32| if progress(done) { Ok(()) } else { Err(Error::Cancelled) };
        let snapshot = self.read()?;
        let total = snapshot.export_count(options, &mut || go_on(0.0))?.max(1);
        let rewriting = Rewriting::new(&snapshot, options)?;
        let header = Header { program: PROGRAM.trim_ascii(), world: self.id().into(), area: options.area, has_history: options.has_history };
        let file = std::fs::File::create(file)?;
        let mut writer = Writer { file: BufWriter::new(&file), format: options.format, has_history: options.has_history, db: &snapshot, origins: HashMap::new(), blocks: Vec::new(), references: 0 };
        writer.file.write_all(&options.format.start(&header)?)?;
        let mut count = 0;
        for kind in Kind::ALL {
            snapshot.every_object(kind, options, &mut |mut object, is_current| {
                rewriting.apply(&mut object, is_current);
                count += 1;
                if writer.push(object)? { go_on((count as f32 / total as f32).min(1.0)) } else { Ok(()) }
            })?;
        }
        writer.write()?;
        writer.file.write_all(options.format.end())?;
        writer.file.flush()?;
        drop(writer);
        file.sync_all()?;
        go_on(1.0)?;
        Ok(count)
    }
}
