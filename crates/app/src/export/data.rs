//! Export of the data itself, for OpenStreetMap's programs.

use super::{in_words, Estimate, Format, Kind, Order};
use crate::app::App;
use crate::view::{from_place, lat_lon};
use egui::Ui;
use i18n::tr;
use std::path::Path;
use store::{Area, DataFormat, DataOptions, Frame, DEGREE};

pub const KIND: Kind = Kind {
    word: "data",
    label: || tr!("OSM data"),
    formats: &[
        Format { label: || "PBF", extension: Some("osm.pbf") },
        Format { label: || "XML", extension: Some("osm") },
        Format { label: || tr!("PBF with history"), extension: Some("osh.pbf") },
        Format { label: || tr!("XML with history"), extension: Some("osh") },
    ],
    rows,
    estimate,
    run,
};

/// Measured on Languedoc-Roussillon, 34 million objects: bytes for each one, and how many are written in a second.
const PBF: (f64, f64) = (9.0, 1.0e6);
const XML: (f64, f64) = (200.0, 1.0e6);

fn rows(app: &mut App, ui: &mut Ui) {
    let choices = &mut app.tools.export.choices;
    ui.label("");
    ui.vertical(|ui| {
        ui.checkbox(&mut choices.is_translated, tr!("Replace invented tags by the ones they are similar to"));
        ui.checkbox(&mut choices.is_coast_oriented, tr!("Orient coastlines for OSM tools, with the land on the left"));
    });
    ui.end_row();
}

fn area_of(Frame { min, max }: Frame) -> Area {
    let [(north, west), (south, east)] = [min, max].map(|corner| lat_lon(corner.map(from_place)));
    let [min_lat, min_lon, max_lat, max_lon] = [south, west, north, east].map(|degrees| (degrees * DEGREE).round() as i32);
    Area { min_lat, min_lon, max_lat, max_lon }
}

fn options(order: &Order) -> DataOptions {
    let choices = &order.choices;
    DataOptions {
        format: if choices.format % 2 == 0 { DataFormat::Pbf } else { DataFormat::Xml },
        area: order.area.map(area_of),
        is_translated: choices.is_translated,
        is_coast_oriented: choices.is_coast_oriented,
        has_history: choices.format >= 2,
    }
}

fn estimate(order: &Order, tell: &mut dyn FnMut(Estimate) -> bool) -> Result<(), String> {
    let options = options(order);
    let snapshot = order.world.read().map_err(in_words)?;
    let mut is_wanted = true;
    let count = snapshot.export_count(&options, &mut || {
        is_wanted = tell(Estimate::default());
        if is_wanted { Ok(()) } else { Err(store::Error::Cancelled) }
    });
    match count {
        Err(_) if !is_wanted => Ok(()),
        count => {
            let count = count.map_err(in_words)? as f64;
            let (bytes, speed) = if options.format == DataFormat::Pbf { PBF } else { XML };
            tell(Estimate { tiles: None, bytes: Some(count * bytes), seconds: Some(count / speed) });
            Ok(())
        }
    }
}

fn run(order: &Order, path: &Path, progress: &mut dyn FnMut(f32) -> bool) -> Result<String, String> {
    let count = order.world.export(path, &options(order), progress).map_err(in_words)?;
    Ok(tr!("{count} objects exported", count = i18n::group_digits(count as i64)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{island, order};
    use super::super::{deliver, frame_of, Choices, KINDS};
    use crate::view::spot_of;

    #[test]
    fn the_file_is_the_one_asked_for() {
        let folder = tempfile::tempdir().unwrap();
        let world = island(folder.path());
        let kind = KINDS.iter().position(|kind| kind.word == "data").unwrap();
        let mut order = order(&world, Choices { kind, format: 1, is_coast_oriented: true, ..Default::default() });
        let file = folder.path().join("a.osm");
        // the south-east quarter: one corner of the island, and its whole coast
        order.area = Some(frame_of([spot_of(2.0, 2.0), spot_of(-1.0, 5.0)]));
        let area = super::area_of(order.area.unwrap());
        assert!([(area.min_lat, -1), (area.min_lon, 2), (area.max_lat, 2), (area.max_lon, 5)].iter().all(|(side, degrees)| side.abs_diff(degrees * 10_000_000) <= 2), "{area:?}");
        assert_eq!(deliver(&order, &file, &mut |_| true).unwrap(), "5 objects exported");
        assert!(std::fs::read_to_string(&file).unwrap().contains("<bounds"));
        let mut told = Vec::new();
        (super::KIND.estimate)(&order, &mut |estimate| {
            told.push(estimate);
            true
        })
        .unwrap();
        assert!(told.last().unwrap().bytes.unwrap() > 500.0);
    }
}
