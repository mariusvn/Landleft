//! Records put in order, however many: an import has one per node of each way, more than memory may hold.
//!
//! They are sorted by runs, written to one temporary file, then merged. Compared with a sorted list of all the ids of the
//! file: memory does not grow with the world, the objects of the file may come in any order, and the tables are written
//! in their own order, which is the only fast way to fill them.

use crate::Result;
use rayon::slice::ParallelSliceMut;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub trait Record: Ord + Send + Sized {
    /// Bytes in memory, about.
    fn size(&self) -> usize;
    fn write(&self, out: &mut impl Write) -> io::Result<()>;
    fn read(from: &mut impl Read) -> io::Result<Self>;
}

/// What refers to what.
pub type Pair = (i64, i64);

impl Record for Pair {
    fn size(&self) -> usize {
        size_of::<Pair>()
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.0.to_le_bytes())?;
        out.write_all(&self.1.to_le_bytes())
    }

    fn read(from: &mut impl Read) -> io::Result<Pair> {
        Ok((i64::from_le_bytes(read_bytes(from)?), i64::from_le_bytes(read_bytes(from)?)))
    }
}

pub fn read_bytes<const N: usize>(from: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Bytes sorted at once in memory.
const RUN: usize = if cfg!(test) { 16_000 } else { 64 << 20 };
/// Bytes of a run read at once when merging.
const PAGE: usize = if cfg!(test) { 100 } else { 64 << 10 };

pub struct Sorter<T> {
    directory: PathBuf,
    /// Holds the runs one after the other; deleted by the system when it is closed, even after a crash. None: everything
    /// is still in memory.
    file: Option<File>,
    /// Where each run ends in the file.
    ends: Vec<u64>,
    in_memory: Vec<T>,
    bytes_in_memory: usize,
    count: u64,
}

/// Not to be filled: what `take` leaves.
impl<T: Record> Default for Sorter<T> {
    fn default() -> Sorter<T> {
        Sorter::new(Path::new(""))
    }
}

impl<T: Record> Sorter<T> {
    pub fn new(directory: &Path) -> Sorter<T> {
        Sorter { directory: directory.into(), file: None, ends: Vec::new(), in_memory: Vec::new(), bytes_in_memory: 0, count: 0 }
    }

    pub fn len(&self) -> u64 {
        self.count
    }

    pub fn push(&mut self, record: T) -> Result<()> {
        self.bytes_in_memory += record.size();
        self.count += 1;
        self.in_memory.push(record);
        if self.bytes_in_memory < RUN {
            return Ok(());
        }
        self.in_memory.par_sort_unstable();
        let file = match &self.file {
            Some(file) => file,
            None => self.file.insert(tempfile::tempfile_in(&self.directory)?),
        };
        let mut out = BufWriter::with_capacity(1 << 20, file);
        for record in self.in_memory.drain(..) {
            record.write(&mut out)?;
        }
        self.ends.push(out.stream_position()?);
        out.flush()?;
        self.bytes_in_memory = 0;
        Ok(())
    }

    /// All the records in order.
    pub fn sorted(mut self) -> Result<Sorted<T>> {
        self.in_memory.par_sort_unstable_by(|a, b| b.cmp(a));
        let mut runs = Vec::new();
        if let Some(file) = &self.file {
            for (start, &end) in std::iter::once(0).chain(self.ends.iter().copied()).zip(&self.ends) {
                runs.push(BufReader::with_capacity(PAGE, Section { file: file.try_clone()?, next: start, end }));
            }
        }
        let mut sorted = Sorted { runs, in_memory: self.in_memory, smallest: BinaryHeap::new() };
        for run in 0..=sorted.runs.len() {
            sorted.advance(run)?;
        }
        Ok(sorted)
    }
}

/// A run in the file. All share one cursor, hence the `seek` before each read.
struct Section {
    file: File,
    next: u64,
    end: u64,
}

impl Read for Section {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = (self.end - self.next).min(buffer.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(self.next))?;
        let read = self.file.read(&mut buffer[..length])?;
        self.next += read as u64;
        Ok(read)
    }
}

pub struct Sorted<T> {
    runs: Vec<BufReader<Section>>,
    /// The run that never went to the file, smallest last.
    in_memory: Vec<T>,
    /// The next record of each run, and which run.
    smallest: BinaryHeap<Reverse<(T, usize)>>,
}

impl<T: Record> Sorted<T> {
    fn advance(&mut self, index: usize) -> Result<()> {
        let next = match self.runs.get_mut(index) {
            Some(run) if run.buffer().is_empty() && run.get_ref().next == run.get_ref().end => None,
            Some(run) => Some(T::read(run)?),
            None => self.in_memory.pop(),
        };
        self.smallest.extend(next.map(|record| Reverse((record, index))));
        Ok(())
    }
}

impl<T: Record> Iterator for Sorted<T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        let Reverse((record, run)) = self.smallest.pop()?;
        Some(self.advance(run).map(|_| record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_more_than_memory_holds() {
        for count in [0, 5, 1000, 3010] {
            let mut pairs = Sorter::new(&std::env::temp_dir());
            let mut expected = Vec::new();
            for i in 0..count {
                // repeats some, in no order
                let pair = (i * 7919 % 1013 - 500, i % 3);
                pairs.push(pair).unwrap();
                expected.push(pair);
            }
            expected.sort();
            assert_eq!(pairs.len(), count as u64);
            assert!(pairs.sorted().unwrap().map(Result::unwrap).eq(expected));
        }
    }
}
