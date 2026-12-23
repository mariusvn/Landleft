//! Export of tiles as the server gives them: pictures, or vectors for programs that draw by themselves.

use super::{in_words, Choices, Estimate, Format, Kind, Order};
use crate::app::App;
use egui::Ui;
use i18n::tr;
use map::{Container, TileExport, TileLayers, TileLimits};
use std::path::Path;
use ui::dialog;

pub const KIND: Kind = Kind {
    word: "tiles",
    label: || tr!("Tiles"),
    formats: &FORMATS,
    rows,
    estimate,
    run,
};
pub const VECTOR_KIND: Kind = Kind { word: "vector", label: || tr!("Vector tiles"), rows: vector_rows, ..KIND };
const FORMATS: [Format; 3] = [
    Format { label: || tr!("Folder"), extension: None },
    Format { label: || "MBTiles", extension: Some("mbtiles") },
    Format { label: || "PMTiles", extension: Some("pmtiles") },
];
const CONTAINERS: [Container; 3] = [Container::Folder, Container::MbTiles, Container::PmTiles];

fn rows(app: &mut App, ui: &mut Ui) {
    let Some(here) = app.world.as_ref().and_then(|world| world.here.as_ref()) else { return };
    let styles = here.tiles.styles();
    let state = &mut app.tools.export;
    dialog::label(ui, tr!("Style"));
    let label = |i: usize| match styles.get(i) {
        Some((_, name)) if i == 0 => tr!("{style}, as published", style = name),
        style => style.map(|style| style.1.clone()).unwrap_or_default(),
    };
    egui::ComboBox::from_id_salt("export_style").width(220.0).selected_text(label(state.style)).show_ui(ui, |ui| {
        for i in 0..styles.len() {
            ui.selectable_value(&mut state.style, i, label(i));
        }
    });
    ui.end_row();
    zoom_row(app, ui);
    let choices = &mut app.tools.export.choices;
    dialog::label(ui, tr!("Made for"));
    let mut is_fine = choices.scale == 2;
    if dialog::segmented_switch(ui, &mut is_fine, [tr!("Ordinary screens (1x)"), tr!("Fine screens (2x)")]) {
        choices.scale = if is_fine { 2 } else { 1 };
    }
    ui.end_row();
}

fn vector_rows(app: &mut App, ui: &mut Ui) {
    let choices = &mut app.tools.export.choices;
    dialog::label(ui, tr!("Layers"));
    dialog::segmented_switch(ui, &mut choices.is_shortbread, [tr!("With all the tags"), "Shortbread"]);
    ui.end_row();
    zoom_row(app, ui);
}

/// Of the tiles that can be asked for.
fn last_zoom(choices: &Choices) -> u8 {
    if choices.kind().word == VECTOR_KIND.word { layers(choices).last_zoom() } else { store::LAST_ZOOM }
}

fn layers(choices: &Choices) -> TileLayers {
    if choices.is_shortbread { TileLayers::Shortbread } else { TileLayers::Subjects }
}

fn zoom_row(app: &mut App, ui: &mut Ui) {
    let choices = &mut app.tools.export.choices;
    // the programs enlarge the last ones
    let last = last_zoom(choices);
    (choices.first_zoom, choices.last_zoom) = (choices.first_zoom.min(last), choices.last_zoom.min(last));
    dialog::label(ui, tr!("Zooms"));
    ui.horizontal(|ui| {
        ui.add_sized([44.0, 22.0], egui::DragValue::new(&mut choices.first_zoom).range(0..=choices.last_zoom).speed(0.05));
        dialog::label(ui, tr!("to"));
        ui.add_sized([44.0, 22.0], egui::DragValue::new(&mut choices.last_zoom).range(choices.first_zoom..=last).speed(0.05));
    });
    ui.end_row();
}

fn export_of(order: &Order) -> Result<TileExport<'_>, String> {
    let choices = &order.choices;
    let last = last_zoom(choices);
    Ok(TileExport {
        world: &order.world,
        style: (choices.kind().word == KIND.word).then_some(&*order.style),
        icons: order.icons.clone(),
        layers: layers(choices),
        container: CONTAINERS[choices.format],
        frame: order.frame()?,
        first_zoom: choices.first_zoom.min(last),
        last_zoom: choices.last_zoom.min(last),
        scale: choices.scale,
        cores: TileLimits::default().cores,
        credit: order.credit.clone(),
    })
}

fn estimate(order: &Order, tell: &mut dyn FnMut(Estimate) -> bool) -> Result<(), String> {
    let export = export_of(order)?;
    let tiles = Some(export.tiles());
    if !tell(Estimate { tiles, ..Default::default() }) {
        return Ok(());
    }
    export.estimate(&mut |estimate| tell(Estimate { tiles, bytes: Some(estimate.bytes), seconds: Some(estimate.seconds) })).map_err(in_words)
}

fn run(order: &Order, path: &Path, progress: &mut dyn FnMut(f32) -> bool) -> Result<String, String> {
    let export = export_of(order)?;
    let tiles = export.tiles();
    export.write(path, &mut |done| progress((done as f64 / tiles as f64) as f32)).map_err(in_words)?;
    Ok(tr!("{count} tiles exported", count = i18n::group_digits(tiles as i64)))
}
