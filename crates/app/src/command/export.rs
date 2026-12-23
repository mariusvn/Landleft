//! `landleft export`: the kinds of the Export dialog.

use super::{is_watched, read_style, show_progress, Command, Outcome, Words};
use crate::export::{deliver, frame_of, size_text, time_text, Choices, Order, Place, KINDS};
use crate::view::spot_of;
use i18n::tr;
use map::{Fonts, TileLimits, Tiles};
use std::path::PathBuf;
use std::sync::Arc;
use store::{World};

pub const USAGE: &str = "       landleft export <world.landleft> <folder|file.mbtiles|file.pmtiles|file.osm.pbf|file.osm|...> [--what <kind>] [--zoom 0-14] [--fine]
                       [--area west,south,east,north] [--style <atlas|chart|night|file.style>] [--estimate]
                       vector tiles: --what vector, or --shortbread for its layers
                       data with every past version: file.osh.pbf|file.osh; data for OpenStreetMap's programs: [--osm-tags] [--orient-coasts]";

#[derive(Clone, PartialEq, Debug)]
pub struct Export {
    pub world: PathBuf,
    pub path: PathBuf,
    pub choices: Choices,
    /// West, south, east, north, in degrees.
    pub area: Option<[f64; 4]>,
    pub style: Option<String>,
    /// Only tells how large it would be.
    pub is_estimate: bool,
}

fn zooms(text: &str) -> Option<(u8, u8)> {
    let (first, last) = text.split_once('-').unwrap_or((text, text));
    Some((first.parse().ok()?, last.parse().ok()?)).filter(|(first, last)| first <= last && *last <= store::LAST_ZOOM)
}

fn area(text: &str) -> Option<[f64; 4]> {
    let sides: Vec<f64> = text.split(',').map(str::parse).collect::<Result<_, _>>().ok()?;
    let area @ [west, south, east, north] = sides.try_into().ok()?;
    (-180.0 <= west && west < east && east <= 180.0 && -90.0 <= south && south < north && north <= 90.0).then_some(area)
}

pub fn parse(mut words: Words) -> Result<Command, String> {
    let is_shortbread = words.flag("--shortbread");
    let what = words.value("--what")?.or(is_shortbread.then(|| "vector".to_string()));
    let zooms = words.value("--zoom")?.map(|text| zooms(&text).ok_or(format!("--zoom 0-14, up to {}", store::LAST_ZOOM))).transpose()?;
    let area = words.value("--area")?.map(|text| area(&text).ok_or("--area west,south,east,north, in degrees")).transpose()?;
    let (style, is_fine, is_estimate) = (words.value("--style")?, words.flag("--fine"), words.flag("--estimate"));
    let (is_translated, is_coast_oriented) = (words.flag("--osm-tags"), words.flag("--orient-coasts"));
    let [world, path] = words.exactly()?;
    let known = || KINDS.iter().map(|kind| kind.word).collect::<Vec<_>>().join("|");
    if what.as_ref().is_some_and(|what| !KINDS.iter().any(|kind| kind.word == *what)) {
        return Err(format!("--what {}", known()));
    }
    let name = path.to_lowercase();
    let formats = KINDS.iter().enumerate().filter(|(_, kind)| what.as_ref().is_none_or(|what| kind.word == *what)).flat_map(|(at, kind)| kind.formats.iter().enumerate().map(move |(format, known)| (at, format, known)));
    let fitting = formats.filter(|(_, _, format)| format.extension.map_or(!name.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default().contains('.'), |extension| name.ends_with(&format!(".{extension}"))));
    let (kind, format, _) = fitting.into_iter().next().ok_or(format!("{path}: no export has this ending"))?;
    let usual = Choices::default();
    let (first_zoom, last_zoom) = zooms.unwrap_or((usual.first_zoom, usual.last_zoom));
    let choices = Choices { kind, format, place: Place::World, first_zoom, last_zoom, scale: if is_fine { 2 } else { 1 }, is_translated, is_coast_oriented, is_shortbread };
    Ok(Command::Export(Export { world: world.into(), path: path.into(), choices, area, style, is_estimate }))
}

pub fn run(export: Export) -> Outcome {
    let world = Arc::new(World::open(&export.world)?);
    let (style, icons) = read_style(export.style.as_deref())?;
    let tiles = Tiles::with(world.clone(), style, Fonts::usual(), icons, TileLimits::default())?;
    let style = tiles.style(&tiles.styles().swap_remove(0).0).ok_or("no style")?;
    let credit = Some(world.read()?.credit()?).filter(|credit| !credit.is_empty());
    let area = export.area.map(|[west, south, east, north]| frame_of([spot_of(north, west), spot_of(south, east)]));
    let order = Order { world, style, icons: tiles.icons().clone(), choices: export.choices, area, credit };
    if export.is_estimate {
        let mut known = Default::default();
        (order.choices.kind().estimate)(&order, &mut |estimate| {
            known = estimate;
            true
        })?;
        if let Some(tiles) = known.tiles {
            println!("{}", tr!("{count} tiles", count = i18n::group_digits(tiles as i64)));
        }
        if let (Some(bytes), Some(seconds)) = (known.bytes, known.seconds) {
            println!("{}", tr!("about {size}, in about {time}", size = size_text(bytes), time = time_text(seconds)));
        }
        return Ok(());
    }
    let mut show = show_progress();
    let message = deliver(&order, &export.path, &mut |done| {
        show(tr!("Exporting"), done);
        true
    });
    if is_watched() {
        println!();
    }
    println!("{}", message?);
    Ok(())
}
