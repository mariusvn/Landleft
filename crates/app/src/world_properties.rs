//! World Properties: what a world says of itself, and what it lets editors download.

use crate::app::App;
use crate::open_world::chosen_view;
use crate::reading::Reading;
use crate::view::lat_lon;
use egui::{Context, Key, TextEdit, Ui};
use i18n::tr;
use server::Limits;
use store::Settings;
use ui::dialog::{self, ButtonKind, DialogHeader};

/// Square degrees and nodes, beyond which a mistake is more likely than a wish.
const LARGEST_AREA: f64 = 100.0;
const MOST_NODES: usize = 5_000_000;
const FIELD_WIDTH: f32 = 340.0;

pub struct PropertiesDialog {
    settings: Settings,
    limits: Limits,
    /// Gives the credit shown with the map afterwards.
    saving: Reading<Result<String, String>>,
    error: Option<String>,
}

impl PropertiesDialog {
    /// The settings as they were typed. A limit left at its usual value is not chosen: it will follow openstreetmap.org's.
    fn typed(&self) -> Settings {
        let usual = Limits::default();
        let trimmed = |text: &str| text.trim().to_string();
        Settings {
            name: trimmed(&self.settings.name),
            credit: trimmed(&self.settings.credit),
            licence: trimmed(&self.settings.licence),
            largest_area: (self.limits.area != usual.area).then_some(self.limits.area),
            most_nodes: (self.limits.nodes != usual.nodes).then_some(self.limits.nodes as u32),
            ..self.settings
        }
    }

    fn rows(&mut self, ui: &mut Ui, current_view: Option<[f64; 3]>) {
        let text = |ui: &mut Ui, label: &str, value: &mut String, hint: &str| {
            dialog::label(ui, label);
            ui.add(TextEdit::singleline(value).hint_text(hint).desired_width(FIELD_WIDTH));
            ui.end_row();
        };
        text(ui, tr!("Name"), &mut self.settings.name, "");
        text(ui, tr!("Credit"), &mut self.settings.credit, tr!("© the authors of this world"));
        text(ui, tr!("Licence"), &mut self.settings.licence, "CC BY-SA 4.0");
        dialog::label(ui, tr!("First view"));
        ui.horizontal(|ui| {
            ui.label(match self.settings.first_view {
                Some([zoom, lat, lon]) => tr!("zoom {zoom}, at {lat}, {lon}", zoom = i18n::format_decimal(zoom, 1), lat = i18n::format_decimal(lat, 3), lon = i18n::format_decimal(lon, 3)),
                None => tr!("The whole world").into(),
            });
            if dialog::button(ui, tr!("Use the Current View"), ButtonKind::Plain, current_view.is_some()).clicked() {
                self.settings.first_view = current_view;
            }
            if self.settings.first_view.is_some() && dialog::button(ui, tr!("Clear"), ButtonKind::Plain, true).clicked() {
                self.settings.first_view = None;
            }
        });
        ui.end_row();
        dialog::label(ui, tr!("Download limits"));
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.limits.area).range(0.01..=LARGEST_AREA).speed(0.01).max_decimals(2));
            ui.label(tr!("square degrees,"));
            ui.add(egui::DragValue::new(&mut self.limits.nodes).range(1000..=MOST_NODES).speed(500.0));
            ui.label(tr!("nodes"));
        });
        ui.end_row();
    }
}

impl App {
    pub fn open_properties(&mut self) {
        let Some(world) = &self.world else { return };
        match world.world.read().and_then(|snapshot| snapshot.settings()) {
            Ok(settings) => self.tools.world_panels.properties = Some(PropertiesDialog { limits: Limits::of(&settings), settings, saving: Reading::default(), error: None }),
            Err(e) => self.status = Some((e.to_string(), true)),
        }
    }
}

pub fn show(app: &mut App, ctx: &Context) {
    let Some(mut properties) = app.tools.world_panels.properties.take() else { return };
    match properties.saving.finished() {
        Some(Ok(credit)) => {
            let Some(world) = &mut app.world else { return };
            let settings = properties.typed();
            (world.first_view, world.content.credit) = (chosen_view(&settings), credit);
            world.name = settings.name;
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("landleft — {}", world.name)));
            return;
        }
        Some(Err(e)) => properties.error = Some(e),
        None => {}
    }
    let current_view = app.world.as_ref().and_then(|world| world.view).map(|view| {
        let (lat, lon) = lat_lon(view.center);
        // as precise as an address of the map: about a metre
        [view.zoom, lat, lon].map(|number| (number * 1e5).round() / 1e5)
    });
    let is_saving = properties.saving.is_running();
    let (answer, x_clicked) = dialog::modal(ctx, "properties", 510.0, DialogHeader::new(tr!("World Properties")), |ui| {
        dialog::body(ui, |ui| {
            egui::Grid::new("properties").num_columns(2).min_col_width(110.0).spacing([16.0, 10.0]).show(ui, |ui| properties.rows(ui, current_view));
            ui.add_space(4.0);
            dialog::hint(ui, tr!("The credit and the licence are written on the map. The limits apply when the server starts."));
            if let Some(error) = &properties.error {
                dialog::error_line(ui, error);
            }
        });
        dialog::footer(ui, |ui| {
            let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, !is_saving).clicked().then_some(false);
            let can_save = !is_saving && !properties.settings.name.trim().is_empty();
            cancelled.or(dialog::button(ui, tr!("Save"), ButtonKind::Primary, can_save).clicked().then_some(true))
        })
    });
    if !is_saving && (answer == Some(false) || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape))) {
        return;
    }
    if let (Some(true), Some(world)) = (answer, &app.world) {
        let (world, settings) = (world.world.clone(), properties.typed());
        properties.saving = Reading::start(ctx, move || {
            let save = || -> store::Result<String> {
                let mut edit = world.write()?;
                edit.set_settings(&settings)?;
                edit.commit()?;
                world.read()?.credit()
            };
            save().map_err(|e| e.to_string())
        });
    }
    app.tools.world_panels.properties = Some(properties);
}
