//! The map of the window drawn by the graphics card, for those who ask for it. The processor draws what the card cannot, and
//! all that leaves the window.

use crate::app::App;
use crate::tool::Tool;
use i18n::tr;
use map::style::Caps;
use map::{DrawingList, Engine, Image, Op};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use ui::dialog;
use vello::kurbo::{Affine, Cap, Join, Stroke};
use vello::peniko::{Color, Fill};
use vello::{wgpu, AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

/// Longer lists overflow the buffers of `vello`, which then draws nothing and says nothing: 113,000 passed, 153,000 did not.
const MOST_OPERATIONS: usize = 100_000;

pub const TOOL: Tool = Tool {
    on_world: |app, _| app.choose_engine(),
    preferences: |app, ui| {
        dialog::label(ui, tr!("Map drawing"));
        if dialog::segmented_switch(ui, &mut app.tools.card.is_wanted, [tr!("Processor"), tr!("Graphics card")]) {
            app.choose_engine();
        }
        ui.end_row();
    },
    restore: |app, storage| app.tools.card.is_wanted = storage.get_string("map_drawing").as_deref() == Some("card"),
    save: |app, storage| storage.set_string("map_drawing", if app.tools.card.is_wanted { "card" } else { "processor" }.into()),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    is_wanted: bool,
}

impl State {
    /// None: the processor.
    pub fn engine(&self) -> Option<Arc<Engine>> {
        self.is_wanted.then(|| Arc::new(draw) as Arc<Engine>)
    }
}

impl App {
    fn choose_engine(&mut self) {
        if let Some(here) = self.world.as_ref().and_then(|world| world.here.as_ref()) {
            here.tiles.draw_window_with(self.tools.card.engine());
        }
    }
}

struct Card {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// Something went wrong: it is not used any more.
    is_broken: Arc<AtomicBool>,
}

/// Opened by the first drawing that needs it, on the thread that draws. None: there is none, or it does not work.
fn draw(list: &DrawingList) -> Option<Image> {
    static CARD: OnceLock<Option<Mutex<Card>>> = OnceLock::new();
    let card = CARD.get_or_init(|| {
        let card = catch_unwind(Card::open).unwrap_or_else(|_| Err("unexpected error".into()));
        card.map(Mutex::new).inspect_err(|e| log::warn!("no graphics card to draw the map, the processor does it: {e}")).ok()
    });
    // poisoned: it panicked once, and is left alone
    let mut card = card.as_ref()?.lock().ok()?;
    if list.ops.len() > MOST_OPERATIONS || card.is_broken.load(Ordering::Relaxed) {
        return None;
    }
    let drawn = catch_unwind(AssertUnwindSafe(|| card.draw(list))).unwrap_or_else(|_| Err("unexpected error".into()));
    drawn
        .inspect_err(|e| {
            log::warn!("the graphics card did not draw the map, the processor does it from now on: {e}");
            card.is_broken.store(true, Ordering::Relaxed);
        })
        .ok()
        .flatten()
}

fn scene_of(list: &DrawingList) -> Scene {
    let (mut scene, here) = (Scene::new(), Affine::IDENTITY);
    let colour = |[r, g, b, a]: [u8; 4]| Color::from_rgba8(r, g, b, a);
    for op in &list.ops {
        match op {
            Op::Fill { path, colour: paint, even_odd } => scene.fill(if *even_odd { Fill::EvenOdd } else { Fill::NonZero }, here, colour(*paint), None, &**path),
            Op::Line { path, colour: paint, stroke } => {
                let caps = match stroke.caps {
                    Caps::Round => Cap::Round,
                    Caps::Flat => Cap::Butt,
                    Caps::Square => Cap::Square,
                };
                let mut line = Stroke::new(stroke.width).with_caps(caps).with_join(Join::Round);
                if !stroke.dash.is_empty() {
                    line = line.with_dashes(stroke.phase, stroke.dash.iter().copied());
                }
                scene.stroke(&line, here, colour(*paint), None, &**path);
            }
            Op::Clip(path) => scene.push_clip_layer(Fill::EvenOdd, here, &**path),
            Op::Unclip => scene.pop_layer(),
        }
    }
    scene
}

impl Card {
    /// Its own access to the card: what goes wrong here leaves the window alone.
    fn open() -> Result<Card, String> {
        let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&options)).map_err(|e| e.to_string())?;
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            // tens of times slower than our own drawing
            return Err("only a software one".into());
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).map_err(|e| e.to_string())?;
        let is_broken = Arc::new(AtomicBool::new(false));
        device.on_uncaptured_error(Arc::new({
            let is_broken = is_broken.clone();
            move |e| {
                log::warn!("graphics card: {e}");
                is_broken.store(true, Ordering::Relaxed);
            }
        }));
        let options = RendererOptions { use_cpu: false, antialiasing_support: AaSupport::area_only(), num_init_threads: None, pipeline_cache: None };
        let renderer = Renderer::new(&device, options).map_err(|e| e.to_string())?;
        Ok(Card { device, queue, renderer, is_broken })
    }

    /// None: too much for the card.
    fn draw(&mut self, list: &DrawingList) -> Result<Option<Image>, String> {
        let (width, height) = (list.width, list.height);
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        // new, so all transparent: a picture that was not drawn is seen
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let [r, g, b] = list.background;
        let settings = RenderParams { base_color: Color::from_rgb8(r, g, b), width, height, antialiasing_method: AaConfig::Area };
        self.renderer.render_to_texture(&self.device, &self.queue, &scene_of(list), &texture.create_view(&Default::default()), &settings).map_err(|e| e.to_string())?;
        // rows of the copy start on a multiple of 256 bytes
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: row as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut commands = self.device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        commands.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout }, size);
        self.queue.submit([commands.finish()]);
        let (tell, told) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| drop(tell.send(result)));
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        told.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let copied = buffer.slice(..).get_mapped_range();
        let rgba: Vec<u8> = copied.chunks_exact(row as usize).flat_map(|line| &line[..width as usize * 4]).copied().collect();
        if self.is_broken.load(Ordering::Relaxed) {
            return Err("see above".into());
        }
        // opaque wherever something was drawn, the background at least
        Ok(rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255).then_some(Image { width, height, rgba }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use map::{Fonts, Icons, Painter, Style};
    use store::{Geometry, Kind, Shape};

    #[test]
    fn the_card_draws_what_the_processor_draws() {
        let view = map::View { zoom: 16, left: 8_569_000, top: 6_125_800, width: 300, height: 256, scale: 2 };
        let shape = |id, geometry, tag: (&str, &str), places: &[(u32, u32)]| {
            let place = |&(x, y): &(u32, u32)| [(view.left + x) * 256, (view.top + y) * 256];
            Shape { kind: Kind::Way, id, geometry, tags: vec![(tag.0.into(), tag.1.into())], models: vec![], parts: vec![places.iter().map(place).collect()] }
        };
        let shapes = [
            shape(1, Geometry::Area, ("natural", "water"), &[(20, 20), (140, 30), (120, 160), (20, 20)]),
            shape(2, Geometry::Area, ("landuse", "spice_market"), &[(150, 100), (290, 100), (290, 240), (150, 240), (150, 100)]),
            shape(3, Geometry::Line, ("highway", "secondary"), &[(0, 200), (150, 128), (300, 10)]),
            shape(4, Geometry::Line, ("railway", "rail"), &[(10, 0), (200, 256)]),
        ];
        let mut painter = Painter::new(&Fonts::new(), &Icons::default());
        let list = painter.list(&Style::atlas(), store::Base::Land, view, &shapes);
        let right = painter.draw_list(&list, 1);
        let Some(drawn) = draw(&list) else {
            eprintln!("no graphics card here: nothing was compared");
            return;
        };
        assert_eq!((drawn.width, drawn.height), (600, 512));
        let far = drawn.rgba.iter().zip(&right.rgba).filter(|(one, other)| one.abs_diff(**other) > 24).count();
        assert!(far * 200 < right.rgba.len(), "{far} values of {} differ", right.rgba.len());
        // too long for the card: the processor draws it
        let long = DrawingList { ops: list.ops.iter().cycle().take(MOST_OPERATIONS + 1).cloned().collect(), ..list };
        assert!(draw(&long).is_none());
    }
}
