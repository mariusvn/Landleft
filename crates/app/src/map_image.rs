//! Save Map as Image: a picture of the map to show or to print, drawn by the engine at its full size.

use crate::action::Action;
use crate::app::App;
use crate::export::task::Task;
use crate::export::{frame_of, put_in_place};
use crate::tool::Tool;
use egui::{vec2, Context, DragValue, Key, Rect, Sense, TextEdit, TextureHandle, TextureOptions, Ui};
use i18n::tr;
use map::{zooms, MapPicture, TileLimits, MOST_PIXELS};
use session::{Asked, DrawMapPicture, DrawMapPreview, Session};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::SaveImage],
    run: |app, _, _| app.open_map_image(),
    unavailable: |app, _| match &app.world {
        None => Some(tr!("Open a world first")),
        Some(world) if world.content.is_empty => Some(tr!("Nothing here yet")),
        _ => None,
    },
    frame: |app, ctx| app.map_image_frame(ctx),
    on_world: |app, _| {
        let state = &mut app.tools.map_image;
        (state.is_open, state.title, state.zoom, state.preview) = (false, None, None, Preview::default());
    },
    is_busy: |app| app.tools.map_image.is_open && app.tools.map_image.preview.drawing.is_running(),
    ..Tool::NONE
};

/// Name, pixels and dots per inch of the usual sizes.
fn sizes() -> [(&'static str, [u32; 2], Option<f64>); 7] {
    [
        (tr!("A4 landscape, 300 dpi"), [3508, 2480], Some(300.0)),
        (tr!("A4 portrait, 300 dpi"), [2480, 3508], Some(300.0)),
        (tr!("A3 landscape, 300 dpi"), [4961, 3508], Some(300.0)),
        (tr!("A3 portrait, 300 dpi"), [3508, 4961], Some(300.0)),
        (tr!("Screen, 1920 × 1080"), [1920, 1080], None),
        (tr!("Large screen, 3840 × 2160"), [3840, 2160], None),
        (tr!("Other"), [0; 2], None),
    ]
}
/// The rank of "Other", whose sides are typed.
const OTHER: usize = 6;
const SMALLEST_SIDE: u32 = 100;
/// In points.
const PREVIEW: [f32; 2] = [470.0, 250.0];

pub struct State {
    is_open: bool,
    is_drawn_area: bool,
    /// In `sizes`.
    size: usize,
    other_size: [u32; 2],
    /// None: the usual one for the size.
    zoom: Option<u8>,
    has_title: bool,
    /// None until it is changed: the name of the world.
    title: Option<String>,
    has_scale_bar: bool,
    has_credit: bool,
    preview: Preview,
    task: Option<Task>,
}

impl Default for State {
    fn default() -> State {
        State { is_open: false, is_drawn_area: false, size: 0, other_size: [2000, 1500], zoom: None, has_title: true, title: None, has_scale_bar: false, has_credit: true, preview: Preview::default(), task: None }
    }
}

/// The picture of the dialog, drawn again when something changes.
#[derive(Default)]
struct Preview {
    /// What the last one was asked for with, and when.
    asked: Option<(DrawMapPreview, Instant)>,
    drawing: Asked<map::Image>,
    texture: Option<TextureHandle>,
    failure: Option<String>,
}

/// One that is out of date is given up after this long: each uses several cores until it notices.
const GIVEN_UP_AFTER: Duration = Duration::from_millis(300);

fn cores() -> usize {
    TileLimits::default().cores
}

impl Preview {
    fn follow(&mut self, ctx: &Context, session: &Session, wanted: &DrawMapPreview) {
        match self.drawing.finished() {
            Some(Ok(image)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba);
                (self.texture, self.failure) = (Some(ctx.load_texture("map_image", image, TextureOptions::LINEAR)), None);
            }
            Some(Err(e)) => self.failure = Some(e.to_string()),
            None => {}
        }
        if self.asked.as_ref().is_some_and(|asked| asked.0 == *wanted) {
            return;
        }
        if let Some(rest) = self.asked.as_ref().filter(|_| self.drawing.is_running()).and_then(|asked| GIVEN_UP_AFTER.checked_sub(asked.1.elapsed())) {
            ctx.request_repaint_after(rest);
            return;
        }
        self.drawing = session.ask(wanted.clone());
        self.asked = Some((wanted.clone(), Instant::now()));
    }
}

impl App {
    fn open_map_image(&mut self) {
        let has_drawn = self.drawn_area().is_some();
        let state = &mut self.tools.map_image;
        state.is_open = true;
        state.is_drawn_area = has_drawn && self.mode == Action::ModeArea || state.is_drawn_area && has_drawn;
    }

    /// What the dialog asks for now. None: the place is not known.
    fn wanted_picture(&self) -> Option<DrawMapPicture> {
        let (world, state) = (self.world.as_ref()?, &self.tools.map_image);
        let corners = if state.is_drawn_area {
            self.drawn_area()?
        } else {
            let view = world.view?;
            [view.to_spot(view.rect.min), view.to_spot(view.rect.max)].map(|corner| corner.map(|axis| axis.clamp(0.0, 1.0)))
        };
        let (_, mut size, resolution) = sizes()[state.size];
        if state.size == OTHER {
            size = state.other_size;
        }
        let area = frame_of(corners);
        let (first, usual, last) = zooms(area, size, resolution);
        Some(DrawMapPicture {
            style: self.style()?.clone(),
            at: world.past,
            area,
            size,
            resolution,
            zoom: state.zoom.unwrap_or(usual).clamp(first, last),
            title: state.has_title.then(|| state.title.clone().unwrap_or_else(|| world.name.clone())),
            credit: Some(world.content.credit.clone()).filter(|credit| state.has_credit && !credit.is_empty()),
            has_scale_bar: state.has_scale_bar,
        })
    }

    fn map_image_frame(&mut self, ctx: &Context) {
        if let Some(task) = &mut self.tools.map_image.task {
            if let Some(result) = task.finished(ctx) {
                let was_cancelled = task.is_cancelled();
                self.tools.map_image.task = None;
                self.status = Some(match result {
                    Ok(message) => (message, false),
                    Err(message) => (message, !was_cancelled),
                });
            } else {
                self.status = Some((task.describe(), false));
            }
        }
        if !self.tools.map_image.is_open {
            // a picture that nobody sees is not drawn
            self.tools.map_image.preview.drawing = Asked::default();
            self.tools.map_image.preview.asked = None;
            return;
        }
        let wanted = self.wanted_picture();
        if let (Some(wanted), Some(world), None) = (&wanted, &self.world, &self.tools.map_image.task) {
            let room = PREVIEW.map(|side| (side * ctx.pixels_per_point()).round() as u32);
            self.tools.map_image.preview.follow(ctx, &world.session, &DrawMapPreview { picture: wanted.clone(), room });
        }
        let header = DialogHeader::new(tr!("Save Map as Image")).icon(icon!("imagery"), dialog::ICON_BLUE);
        let (close, x_clicked) = dialog::modal(ctx, "map_image", 500.0, header, |ui| {
            dialog::body(ui, |ui| self.map_image_choices(ui, wanted.as_ref()));
            dialog::footer(ui, |ui| self.map_image_buttons(ui, wanted.as_ref()))
        });
        if close || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.map_image.is_open = false;
        }
    }

    fn map_image_choices(&mut self, ui: &mut Ui, wanted: Option<&DrawMapPicture>) {
        let has_drawn = self.drawn_area().is_some();
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.map_image;
        let (room, _) = ui.allocate_exact_size(vec2(ui.available_width(), PREVIEW[1]), Sense::hover());
        ui.painter().rect_filled(room, 0.0, theme::FIELD);
        if let Some(texture) = &state.preview.texture {
            let size = texture.size_vec2() / ui.ctx().pixels_per_point();
            egui::Image::new((texture.id(), size)).paint_at(ui, Rect::from_center_size(room.center(), size));
        }
        ui.add_space(6.0);
        egui::Grid::new("map_image").num_columns(2).min_col_width(88.0).spacing([12.0, 10.0]).show(ui, |ui| {
            dialog::label(ui, tr!("Area"));
            ui.horizontal(|ui| {
                dialog::segmented_switch(ui, &mut state.is_drawn_area, [tr!("Visible"), tr!("Drawn")]);
                if state.is_drawn_area && dialog::button(ui, if has_drawn { tr!("Draw Another") } else { tr!("Draw It") }, ButtonKind::Plain, true).clicked() {
                    self.mode = Action::ModeArea;
                    state.is_open = false;
                }
            });
            ui.end_row();
            dialog::label(ui, tr!("Size"));
            ui.horizontal(|ui| {
                let sizes = sizes();
                egui::ComboBox::from_id_salt("map_image_size").width(180.0).selected_text(sizes[state.size].0).show_ui(ui, |ui| {
                    for (i, size) in sizes.iter().enumerate() {
                        if ui.selectable_value(&mut state.size, i, size.0).clicked() {
                            state.zoom = None;
                        }
                    }
                });
                if state.size == OTHER {
                    let [width, height] = &mut state.other_size;
                    ui.add(DragValue::new(width).range(SMALLEST_SIDE..=MOST_PIXELS));
                    dialog::hint(ui, "×");
                    ui.add(DragValue::new(height).range(SMALLEST_SIDE..=MOST_PIXELS));
                    dialog::hint(ui, "px");
                } else {
                    let [width, height] = sizes[state.size].1;
                    dialog::hint(ui, format!("{width} × {height} px"));
                }
            });
            ui.end_row();
            dialog::label(ui, tr!("Detail"));
            ui.horizontal(|ui| {
                dialog::label(ui, tr!("zoom"));
                if let Some(wanted) = wanted {
                    let (first, _, last) = zooms(wanted.area, wanted.size, wanted.resolution);
                    let mut zoom = wanted.zoom;
                    if ui.add_sized([44.0, 22.0], DragValue::new(&mut zoom).range(first..=last).speed(0.05)).changed() {
                        state.zoom = Some(zoom);
                    }
                    dialog::hint(ui, tr!("{first} to {last}: more detail, smaller names", first = first, last = last));
                }
            });
            ui.end_row();
            ui.checkbox(&mut state.has_title, tr!("Title"));
            let mut title = state.title.clone().unwrap_or_else(|| world.name.clone());
            if ui.add_enabled(state.has_title, TextEdit::singleline(&mut title).char_limit(120).desired_width(f32::INFINITY)).changed() {
                state.title = Some(title);
            }
            ui.end_row();
            ui.checkbox(&mut state.has_scale_bar, tr!("Scale bar"));
            if !world.content.credit.is_empty() {
                ui.checkbox(&mut state.has_credit, tr!("Credit"));
            }
            ui.end_row();
        });
        if let Some(failure) = &state.preview.failure {
            dialog::error_line(ui, failure);
        }
    }

    /// True: to be closed.
    fn map_image_buttons(&mut self, ui: &mut Ui, wanted: Option<&DrawMapPicture>) -> bool {
        if let Some(task) = &self.tools.map_image.task {
            let close_clicked = dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked();
            if dialog::button(ui, tr!("Cancel the Export"), ButtonKind::Danger, !task.is_cancelled()).clicked() {
                task.cancel();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| dialog::hint(ui, task.describe()));
            return close_clicked;
        }
        let close = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
        if dialog::button(ui, tr!("Save…"), ButtonKind::Primary, wanted.is_some()).clicked()
            && let (Some(picture), Some(world)) = (wanted, &self.world)
            && let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name(format!("{}.png", file_name(&world.name))).save_file()
        {
            self.tools.map_image.task = Some(match &world.here {
                Some(here) => start(picture.clone().of(here.world.clone()), path, ui.ctx()),
                None => start_from_afar(world.session.ask(picture.clone()), path, ui.ctx()),
            });
        }
        close
    }
}

/// Without what file systems refuse.
fn file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { ' ' } else { c }).collect::<String>().trim().into()
}

fn save(picture: &MapPicture, path: &Path, progress: &mut dyn FnMut(f32) -> bool) -> Result<String, String> {
    put_in_place(path, |partial| picture.write(partial, cores(), progress).map_err(crate::export::in_words))?;
    Ok(tr!("Image saved").into())
}

fn start(picture: MapPicture, path: PathBuf, ctx: &Context) -> Task {
    Task::start(path.clone(), ctx, move |progress| save(&picture, &path, progress))
}

/// The host draws it, and does not say how far it is.
fn start_from_afar(mut asked: Asked<Vec<u8>>, path: PathBuf, ctx: &Context) -> Task {
    Task::start(path.clone(), ctx, move |progress| {
        let file = loop {
            match asked.finished() {
                Some(answer) => break answer.map_err(|e| e.to_string())?,
                None if progress(0.0) => std::thread::sleep(Duration::from_millis(50)),
                None => return Err(crate::export::in_words(store::Error::Cancelled)),
            }
        };
        put_in_place(&path, |partial| std::fs::write(partial, &file).map_err(|e| format!("{}: {e}", partial.display())))?;
        Ok(tr!("Image saved").into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;
    use std::sync::Arc;

    #[test]
    fn a_picture_is_saved_whole_or_not_at_all() {
        let folder = tempfile::tempdir().unwrap();
        let world = crate::export::tests::island(folder.path());
        let area = frame_of([spot_of(4.5, -0.5), spot_of(-0.5, 4.5)]);
        let picture = MapPicture { world, style: Arc::new(map::Style::atlas()), at: None, area, size: [300, 200], resolution: None, zoom: 5, title: Some("Bréval".into()), credit: Some("© O".into()), has_scale_bar: true };
        let path = folder.path().join("a.png");
        std::fs::write(&path, "the last one").unwrap();
        assert_eq!(save(&picture, &path, &mut |_| false).unwrap_err(), "Export cancelled");
        assert_eq!(std::fs::read(&path).unwrap(), b"the last one");
        save(&picture, &path, &mut |_| true).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().filter(|file| file.as_ref().unwrap().file_name().to_string_lossy().contains("partial")).count(), 0);
        assert_eq!(file_name("a/b: \"c\""), "a b   c");
    }
}
