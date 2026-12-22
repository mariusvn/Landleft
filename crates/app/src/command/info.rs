//! `landleft info`: what a world holds.

use super::{Command, Outcome, Words};
use crate::export::size_text;
use crate::timeline::date_text;
use i18n::tr;
use std::path::{Path, PathBuf};
use store::{Base, World};

pub const USAGE: &str = "       landleft info <world.landleft>";

pub fn parse(words: Words) -> Result<Command, String> {
    let [world] = words.exactly()?;
    Ok(Command::Info { world: PathBuf::from(world) })
}

pub fn run(path: &Path) -> Outcome {
    let world = World::open(path)?;
    let snapshot = world.read()?;
    let (settings, counts) = (snapshot.settings()?, snapshot.counts()?);
    let number = |count: u64| i18n::group_digits(count as i64);
    let last_change = snapshot.revisions()?.last().map_or_else(|| tr!("Never").to_string(), |upload| date_text(upload.1));
    for (label, value) in [
        (tr!("Name"), settings.name),
        (tr!("Starts as"), if settings.base == Base::Ocean { tr!("Ocean") } else { tr!("Land") }.to_string()),
        (tr!("Size"), size_text(std::fs::metadata(path)?.len() as f64)),
        (tr!("Objects"), tr!("{nodes} nodes, {ways} ways, {relations} relations", nodes = number(counts.nodes), ways = number(counts.ways), relations = number(counts.relations))),
        (tr!("Last change"), last_change),
        (tr!("Users"), number(snapshot.users()?.len() as u64)),
    ] {
        println!("{label:<24} {value}");
    }
    Ok(())
}
