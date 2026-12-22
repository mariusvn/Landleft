//! Filling a new world from an OpenStreetMap file.

use crate::query::Counts;
use crate::world::World;
use crate::Result;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Reading,
    Writing,
    /// Building the indexes.
    Finishing,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ImportReport {
    pub imported: Counts,
    pub changeset: i64,
    /// Nodes and members the file refers to without holding them: an extract cuts through ways and relations.
    pub missing: u64,
}

impl World {
    /// Reads a `.osm`, `.osm.gz`, `.osm.bz2` or `.osm.pbf` file into this world, which must have no object yet, as one
    /// changeset of `user`. All or nothing. `progress` gets the step and how much of it is done, from 0 to 1; when it returns
    /// false, the import stops and leaves no trace.
    pub fn import(&self, _file: &Path, _user: i64, _progress: &mut dyn FnMut(Step, f32) -> bool) -> Result<ImportReport> {
        todo!("block S2")
    }
}
