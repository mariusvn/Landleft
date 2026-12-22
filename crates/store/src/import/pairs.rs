//! Pairs of numbers put in order, however many: an import has one per node of each way, more than memory may hold.
//!
//! They are sorted by runs, written to one temporary file, then merged. Compared with a sorted list of all the ids of the
//! file: memory does not grow with the world, the objects of the file may come in any order, and the lookups are written
//! in the order of their table, which is the only fast way to fill it.

use crate::Result;
use rayon::slice::ParallelSliceMut;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

type Pair = (i64, i64);
const PAIR_BYTES: usize = 16;
/// Pairs sorted at once in memory: 128 MB.
const RUN: usize = if cfg!(test) { 1000 } else { 8 << 20 };
/// Pairs of a run read at once when merging: 64 KB.
const PAGE: usize = if cfg!(test) { 7 } else { 4096 };

#[derive(Default)]
pub struct Pairs {
    directory: PathBuf,
    /// Holds the runs one after the other; deleted by the system when it is closed, even after a crash. None: everything
    /// is still in memory.
    file: Option<File>,
    /// Where each run ends in the file, in pairs.
    ends: Vec<u64>,
    in_memory: Vec<Pair>,
}

impl Pairs {
    pub fn new(directory: &Path) -> Pairs {
        Pairs { directory: directory.into(), ..Default::default() }
    }

    pub fn len(&self) -> u64 {
        self.ends.last().unwrap_or(&0) + self.in_memory.len() as u64
    }

    pub fn push(&mut self, pair: Pair) -> Result<()> {
        self.in_memory.push(pair);
        if self.in_memory.len() < RUN {
            return Ok(());
        }
        self.in_memory.par_sort_unstable();
        let file = match &self.file {
            Some(file) => file,
            None => self.file.insert(tempfile::tempfile_in(&self.directory)?),
        };
        let mut out = BufWriter::with_capacity(1 << 20, file);
        for (first, second) in &self.in_memory {
            out.write_all(&first.to_le_bytes())?;
            out.write_all(&second.to_le_bytes())?;
        }
        out.flush()?;
        drop(out);
        self.ends.push(self.len());
        self.in_memory.clear();
        Ok(())
    }

    /// All the pairs in order, each one once.
    pub fn sorted(mut self) -> Result<Sorted> {
        self.in_memory.par_sort_unstable_by_key(|&pair| Reverse(pair));
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        let mut runs: Vec<Run> = starts.zip(&self.ends).map(|(start, &end)| Run { next: start, end, loaded: Vec::new() }).collect();
        runs.push(Run { next: 0, end: 0, loaded: self.in_memory });
        let mut sorted = Sorted { file: self.file, smallest: BinaryHeap::new(), runs, last: None };
        for run in 0..sorted.runs.len() {
            sorted.advance(run)?;
        }
        Ok(sorted)
    }
}

struct Run {
    /// What is still to load from the file, in pairs.
    next: u64,
    end: u64,
    /// Smallest last, ready to be taken.
    loaded: Vec<Pair>,
}

pub struct Sorted {
    file: Option<File>,
    runs: Vec<Run>,
    /// The next pair of each run, and which run.
    smallest: BinaryHeap<Reverse<(Pair, usize)>>,
    last: Option<Pair>,
}

impl Sorted {
    fn advance(&mut self, index: usize) -> Result<()> {
        let run = &mut self.runs[index];
        if let Some(file) = self.file.as_mut().filter(|_| run.loaded.is_empty() && run.next < run.end) {
            let count = (run.end - run.next).min(PAGE as u64);
            let mut bytes = vec![0; count as usize * PAIR_BYTES];
            file.seek(SeekFrom::Start(run.next * PAIR_BYTES as u64))?;
            file.read_exact(&mut bytes)?;
            let number = |bytes: &[u8]| i64::from_le_bytes(bytes.try_into().expect("8 bytes"));
            run.loaded.extend(bytes.chunks_exact(PAIR_BYTES).rev().map(|pair| (number(&pair[..8]), number(&pair[8..]))));
            run.next += count;
        }
        self.smallest.extend(run.loaded.pop().map(|pair| Reverse((pair, index))));
        Ok(())
    }
}

impl Iterator for Sorted {
    type Item = Result<Pair>;

    fn next(&mut self) -> Option<Result<Pair>> {
        loop {
            let Reverse((pair, run)) = self.smallest.pop()?;
            if let Err(e) = self.advance(run) {
                return Some(Err(e));
            }
            if self.last.replace(pair) != Some(pair) {
                return Some(Ok(pair));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_more_than_memory_holds() {
        for count in [0, 5, RUN, 3 * RUN + 10] {
            let mut pairs = Pairs::new(&std::env::temp_dir());
            let mut expected = std::collections::BTreeSet::new();
            for i in 0..count as i64 {
                // repeats some, in no order
                let pair = (i * 7919 % 1013 - 500, i % 3);
                pairs.push(pair).unwrap();
                expected.insert(pair);
            }
            assert_eq!(pairs.len(), count as u64);
            assert!(pairs.sorted().unwrap().map(Result::unwrap).eq(expected));
        }
    }
}
