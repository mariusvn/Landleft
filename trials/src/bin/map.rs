// Draws world tiles from shapes.db with a style file, at any zoom.
//   map bench <style>                       timings per zoom over the region
//   map block <style> <z> <lat> <lon> [n]   n blocks side by side -> out/<style>-<z>.png
//   map compare <style>                     same drawing list on several libraries; image formats
use cosmic_text::{fontdb, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as FontStyle, Weight};
use rayon::prelude::*;
use rusqlite::Connection;
use skrifa::{instance::{LocationRef, Size}, outline::{DrawSettings, OutlinePen}, FontRef, GlyphId, MetadataProvider};
use std::{cell::RefCell, collections::HashMap, sync::Arc, time::Instant};
use trial::*;
use vello_cpu::{color::AlphaColor, kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Rect, Shape as _, Stroke}, peniko::Fill, Pixmap, RenderContext, Resources};

const TILES: u32 = 8;

// ---------------------------------------------------------------- style file

struct Rule { kind: Kind, tests: Vec<(String, Vec<String>)>, zooms: (u8, u8), props: HashMap<String, String> }
struct Style { background: String, font: String, rules: Vec<Rule>, by_key: HashMap<String, Vec<usize>> }

fn parse(text: &str) -> Style {
    let mut s = Style { background: "#fff".into(), font: "Segoe UI".into(), rules: vec![], by_key: HashMap::new() };
    let mut colors: Vec<(String, String)> = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")) {
        if let Some((name, value)) = line.strip_prefix('$').and_then(|l| l.split_once('=')) { colors.push((format!("${}", name.trim()), value.trim().into())); colors.sort_by_key(|c| std::cmp::Reverse(c.0.len())); continue; }
        let line = colors.iter().fold(line.to_string(), |l, (n, v)| l.replace(n.as_str(), v));
        let mut words = line.split_whitespace();
        let kind = match words.next().unwrap() {
            "background" => { s.background = words.next().unwrap().into(); continue }
            "font" => { s.font = words.collect::<Vec<_>>().join(" "); continue }
            "area" => Kind::Area, "line" => Kind::Line, _ => Kind::Point,
        };
        let tests: Vec<(String, Vec<String>)> = words.next().unwrap().split('&').map(|t| t.split_once('=').unwrap()).map(|(k, v)| (k.into(), v.split('|').map(str::to_string).collect())).collect();
        let (mut zooms, mut props) = ((0, 20), HashMap::new());
        for w in words {
            if let Some((a, b)) = w.strip_prefix('z').and_then(|w| w.split_once('-')) { zooms = (a.parse().unwrap_or(0), b.parse().unwrap_or(20)); }
            else { let (k, v) = w.split_once(':').unwrap_or((w, "")); props.insert(k.to_string(), v.to_string()); }
        }
        s.by_key.entry(tests[0].0.clone()).or_default().push(s.rules.len());
        s.rules.push(Rule { kind, tests, zooms, props });
    }
    s
}
impl Style {
    /// The last matching rule wins.
    fn rule(&self, s: &Shape, z: u8) -> Option<usize> {
        s.tags.iter().filter_map(|t| self.by_key.get(&t.0)).flatten().copied().filter(|&i| {
            let r = &self.rules[i];
            r.kind == s.kind && z >= r.zooms.0 && z <= r.zooms.1 && r.tests.iter().all(|(k, vs)| s.tag(k).is_some_and(|t| vs.iter().any(|v| if v == "*" { t != "no" } else { v == t })))
        }).max()
    }
}
impl Rule {
    /// "3", "12m" (real metres) or stops by zoom "8>0.5,14>4,17>9m", exponential in between.
    fn len(&self, key: &str, z: u8, px_per_m: f64) -> Option<f64> {
        let one = |v: &str| match v.strip_suffix('m') { Some(m) => m.parse::<f64>().unwrap() * px_per_m, None => v.parse().unwrap() };
        let v = self.props.get(key)?;
        if !v.contains('>') { return Some(one(v)); }
        let stops: Vec<(f64, f64)> = v.split(',').map(|s| s.split_once('>').unwrap()).map(|(z, v)| (z.parse().unwrap(), one(v))).collect();
        let z = z as f64;
        let i = stops.partition_point(|s| s.0 <= z);
        Some(if i == 0 { stops[0].1 } else if i == stops.len() { stops[i - 1].1 } else { let (a, b) = (stops[i - 1], stops[i]); a.1 * (b.1 / a.1).powf((z - a.0) / (b.0 - a.0)) })
    }
    fn get(&self, k: &str) -> Option<&str> { self.props.get(k).map(String::as_str) }
}
/// #rgb, #rrggbb or #rrggbbaa
fn rgba(hex: &str) -> [u8; 4] {
    let h = hex.trim_start_matches('#');
    let h = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    let v = u32::from_str_radix(&format!("{h:f<8}"), 16).unwrap();
    v.to_be_bytes()
}

// ---------------------------------------------------------------- drawing list

enum Op {
    Fill(Arc<BezPath>, [u8; 4]),
    /// path, colour, width, dash, round caps
    Line(Arc<BezPath>, [u8; 4], f64, Vec<f32>, bool),
    /// fill of a clip path with slanted lines: path, colour, spacing, width, phase
    Hatch(Arc<BezPath>, [u8; 4], f64, f64, f64),
    /// line kept inside its own shape: path, colour, width
    Inner(Arc<BezPath>, [u8; 4], f64),
    /// glyph or icon outline moved to its place: path, transform, colour, halo (colour, width)
    Mark(Arc<BezPath>, Affine, [u8; 4], Option<([u8; 4], f64)>),
}
fn hatch_lines(b: Rect, spacing: f64, phase: f64) -> BezPath {
    let (mut p, h) = (BezPath::new(), b.height());
    let mut x = ((b.x0 - h - phase - b.y0) / spacing).floor() * spacing + phase + b.y0;
    while x < b.x1 { p.move_to((x, b.y0)); p.line_to((x + h, b.y1)); x += spacing; }
    p
}

/// The same calls for the processor (`RenderContext`) and the graphics card (`Scene`).
macro_rules! replay { ($c:ident, $ops:expr, $size:expr) => {{
    let (ops, size) = ($ops, $size);
    let color = |c: [u8; 4]| AlphaColor::<vello_cpu::color::Srgb>::from_rgba8(c[0], c[1], c[2], c[3]);
    for op in ops {
        match op {
            Op::Fill(p, col) => { $c.set_fill_rule(Fill::EvenOdd); $c.set_paint(color(*col)); $c.fill_path(p); }
            Op::Line(p, col, w, dash, round) => {
                let mut s = Stroke::new(*w).with_caps(if *round { Cap::Round } else { Cap::Butt }).with_join(Join::Round);
                if !dash.is_empty() { s = s.with_dashes(0.0, dash.iter().map(|&d| d as f64).collect::<Vec<_>>()); }
                $c.set_paint(color(*col)); $c.set_stroke(s); $c.stroke_path(p);
            }
            Op::Hatch(p, col, spacing, w, phase) => {
                $c.set_fill_rule(Fill::EvenOdd);
                $c.push_clip_path(p);
                $c.set_paint(color(*col)); $c.set_stroke(Stroke::new(*w));
                $c.stroke_path(&hatch_lines(p.bounding_box().intersect(Rect::new(0.0, 0.0, size as f64, size as f64)), *spacing, *phase));
                $c.pop_clip();
            }
            Op::Inner(p, col, w) => { $c.set_fill_rule(Fill::EvenOdd); $c.push_clip_path(p); $c.set_paint(color(*col)); $c.set_stroke(Stroke::new(*w).with_join(Join::Round)); $c.stroke_path(p); $c.pop_clip(); }
            Op::Mark(p, at, col, halo) => {
                $c.set_transform(*at); $c.set_fill_rule(Fill::NonZero);
                match halo {
                    Some((h, w)) => { $c.set_paint(color(*h)); $c.set_stroke(Stroke::new(*w).with_join(Join::Round)); $c.stroke_path(p); }
                    None => { $c.set_paint(color(*col)); $c.fill_path(p); }
                }
                $c.reset_transform();
            }
        }
    }
}} }
fn vello(ops: &[Op], size: u16) -> Pixmap { vello_on(ops, size, 0) }
/// `threads`: helpers besides the calling thread.
fn vello_on(ops: &[Op], size: u16, threads: u16) -> Pixmap {
    let (mut c, mut res) = (RenderContext::new_with(size, size, vello_cpu::RenderSettings { num_threads: threads, ..Default::default() }), Resources::new());
    replay!(c, ops, size);
    c.flush();
    let mut out = Pixmap::new(size, size);
    c.render(&mut out, &mut res);
    out
}

/// Everything on the card, shapes included.
fn full_gpu(scenes: &[(u8, Vec<Op>)], size: u16) {
    use vello::peniko::Color;
    let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).unwrap();
    println!("-- all on the card (vello), {}", adapter.get_info().name);
    let side = size as u32;
    let extent = wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor { label: None, size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] });
    let view = texture.create_view(&Default::default());
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: side as u64 * side as u64 * 4, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut renderer = vello::Renderer::new(&device, vello::RendererOptions { use_cpu: false, antialiasing_support: vello::AaSupport::area_only(), num_init_threads: None, pipeline_cache: None }).unwrap();
    let color = |c: [u8; 4]| Color::from_rgba8(c[0], c[1], c[2], c[3]);
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    for (z, ops) in scenes {
        let mut image = vec![];
        let r: Vec<[f64; 3]> = (0..6).map(|_| {
            let t = Instant::now();
            let (mut c, id) = (vello::Scene::new(), Affine::IDENTITY);
            for op in ops { match op {
                Op::Fill(p, col) => c.fill(Fill::EvenOdd, id, color(*col), None, &**p),
                Op::Line(p, col, w, dash, round) => {
                    let mut s = Stroke::new(*w).with_caps(if *round { Cap::Round } else { Cap::Butt }).with_join(Join::Round);
                    if !dash.is_empty() { s = s.with_dashes(0.0, dash.iter().map(|&d| d as f64).collect::<Vec<_>>()); }
                    c.stroke(&s, id, color(*col), None, &**p)
                }
                Op::Hatch(p, col, spacing, w, phase) => { c.push_clip_layer(Fill::EvenOdd, id, &**p); c.stroke(&Stroke::new(*w), id, color(*col), None, &hatch_lines(p.bounding_box().intersect(Rect::new(0.0, 0.0, size as f64, size as f64)), *spacing, *phase)); c.pop_layer(); }
                Op::Inner(p, col, w) => { c.push_clip_layer(Fill::EvenOdd, id, &**p); c.stroke(&Stroke::new(*w).with_join(Join::Round), id, color(*col), None, &**p); c.pop_layer(); }
                Op::Mark(p, at, col, halo) => match halo { Some((h, w)) => c.stroke(&Stroke::new(*w).with_join(Join::Round), *at, color(*h), None, &**p), None => c.fill(Fill::NonZero, *at, color(*col), None, &**p) },
            } }
            let scene = ms(t);
            let t = Instant::now();
            renderer.render_to_texture(&device, &queue, &c, &view, &vello::RenderParams { base_color: Color::WHITE, width: side, height: side, antialiasing_method: vello::AaConfig::Area }).unwrap();
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let drawn = ms(t);
            let t = Instant::now();
            let mut e = device.create_command_encoder(&Default::default());
            e.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: None } }, extent);
            queue.submit([e.finish()]);
            buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            image = buffer.slice(..).get_mapped_range().unwrap().to_vec();
            buffer.unmap();
            [scene, drawn, ms(t)]
        }).collect();
        let m = |i: usize| median(r.iter().map(|r| r[i]).collect()).0;
        let cpu = vello(ops, size);
        let far = cpu.data_as_u8_slice().iter().zip(&image).filter(|(a, b)| a.abs_diff(**b) > 24).count();
        println!("z{z}: list {:.0} + draw {:.0} + bring back {:.0} = {:.0} ms | differs from the processor's image on {:.2} % of values", m(0), m(1), m(2), m(0) + m(1) + m(2), far as f64 * 100.0 / image.len() as f64);
        std::fs::write(format!("out/full-gpu-{z}.png"), png_of(&image, side, side, png::Compression::Fast)).unwrap();
    }
}

struct Gpu { device: wgpu::Device, queue: wgpu::Queue, renderer: vello_gpu::Renderer, resources: vello_gpu::Resources, texture: wgpu::Texture, depth: wgpu::TextureView, buffer: wgpu::Buffer, size: u16 }
impl Gpu {
    fn new(size: u16, software: bool) -> Option<Gpu> {
        let adapter = pollster::block_on(wgpu::Instance::default().request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: software, ..Default::default() })).ok()?;
        let info = adapter.get_info();
        println!("-- {} ({:?}, {:?})", info.name, info.device_type, info.backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;
        let side = wgpu::Extent3d { width: size as u32, height: size as u32, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor { label: None, size: side, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
        let (renderer, resources) = vello_gpu::Renderer::new(&device, &queue, &vello_gpu::RenderTargetConfig { format: texture.format(), width: size, height: size });
        let depth = renderer.create_depth_texture_view(&vello_gpu::RenderSize { width: size, height: size });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size as u64 * size as u64 * 4, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        Some(Gpu { device, queue, renderer, resources, texture, depth, buffer, size })
    }
    /// Times in ms: preparation on the processor, drawing on the card, image brought back.
    fn draw(&mut self, ops: &[Op]) -> ([f64; 3], Vec<u8>) {
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let mut c = vello_gpu::Scene::new(self.size, self.size);
        replay!(c, ops, self.size);
        let scene = ms(t);
        let t = Instant::now();
        let view = self.texture.create_view(&Default::default());
        let mut e = self.device.create_command_encoder(&Default::default());
        self.renderer.render(&c, &mut self.resources, &mut e, vello_gpu::RenderTarget { view: &view, depth_view: Some(&self.depth) }, &vello_gpu::TextureBindings::new(), vello_gpu::RenderOptions::default()).unwrap();
        self.queue.submit([e.finish()]);
        self.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let drawn = ms(t);
        let t = Instant::now();
        let mut e = self.device.create_command_encoder(&Default::default());
        let side = self.size as u32;
        e.copy_texture_to_buffer(self.texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &self.buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: None } }, wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 });
        self.queue.submit([e.finish()]);
        self.buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        self.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let image = self.buffer.slice(..).get_mapped_range().unwrap().to_vec();
        self.buffer.unmap();
        ([scene, drawn, ms(t)], image)
    }
}

fn skia(ops: &[Op], size: u16) -> tiny_skia::Pixmap {
    use tiny_skia as ts;
    let path = |p: &BezPath| {
        let mut b = ts::PathBuilder::new();
        for e in p.elements() { match *e {
            PathEl::MoveTo(p) => b.move_to(p.x as f32, p.y as f32), PathEl::LineTo(p) => b.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(a, p) => b.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            PathEl::CurveTo(a, c, p) => b.cubic_to(a.x as f32, a.y as f32, c.x as f32, c.y as f32, p.x as f32, p.y as f32), PathEl::ClosePath => b.close(),
        } }
        b.finish()
    };
    let paint = |c: [u8; 4]| { let mut p = ts::Paint::default(); p.set_color_rgba8(c[0], c[1], c[2], c[3]); p };
    let mut out = ts::Pixmap::new(size as u32, size as u32).unwrap();
    for op in ops {
        match op {
            Op::Fill(p, c) => if let Some(p) = path(p) { out.fill_path(&p, &paint(*c), ts::FillRule::EvenOdd, ts::Transform::identity(), None) },
            Op::Line(p, c, w, dash, round) => if let Some(p) = path(p) {
                let s = ts::Stroke { width: *w as f32, line_cap: if *round { ts::LineCap::Round } else { ts::LineCap::Butt }, line_join: ts::LineJoin::Round, dash: ts::StrokeDash::new(dash.clone(), 0.0), ..Default::default() };
                out.stroke_path(&p, &paint(*c), &s, ts::Transform::identity(), None)
            },
            Op::Hatch(p, c, spacing, w, phase) => {
                let lines = path(&hatch_lines(p.bounding_box().intersect(Rect::new(0.0, 0.0, size as f64, size as f64)), *spacing, *phase));
                if let (Some(p), Some(lines)) = (path(p), lines) {
                    let mut m = ts::Mask::new(size as u32, size as u32).unwrap();
                    m.fill_path(&p, ts::FillRule::EvenOdd, true, ts::Transform::identity());
                    out.stroke_path(&lines, &paint(*c), &ts::Stroke { width: *w as f32, ..Default::default() }, ts::Transform::identity(), Some(&m));
                }
            }
            Op::Inner(p, c, w) => if let Some(p) = path(p) {
                let mut m = ts::Mask::new(size as u32, size as u32).unwrap();
                m.fill_path(&p, ts::FillRule::EvenOdd, true, ts::Transform::identity());
                out.stroke_path(&p, &paint(*c), &ts::Stroke { width: *w as f32, line_join: ts::LineJoin::Round, ..Default::default() }, ts::Transform::identity(), Some(&m));
            },
            Op::Mark(p, at, c, halo) => if let Some(p) = path(p) {
                let m = at.as_coeffs().map(|v| v as f32);
                let t = ts::Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]);
                match halo { Some((h, w)) => out.stroke_path(&p, &paint(*h), &ts::Stroke { width: *w as f32, line_join: ts::LineJoin::Round, ..Default::default() }, t, None), None => out.fill_path(&p, &paint(*c), ts::FillRule::Winding, t, None) }
            },
        }
    }
    out
}

// ---------------------------------------------------------------- text and icons

#[derive(Default)]
struct Pen(BezPath);
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) { self.0.move_to((x as f64, -y as f64)) }
    fn line_to(&mut self, x: f32, y: f32) { self.0.line_to((x as f64, -y as f64)) }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.0.quad_to((a as f64, -b as f64), (x as f64, -y as f64)) }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.0.curve_to((a as f64, -b as f64), (c as f64, -d as f64), (x as f64, -y as f64)) }
    fn close(&mut self) { self.0.close_path() }
}
struct TextGlyph { path: Arc<BezPath>, x: f64, y: f64, w: f64 }
struct Laid { glyphs: Vec<TextGlyph>, w: f64, h: f64 }
struct Text { fonts: FontSystem, outlines: HashMap<(fontdb::ID, u16, u32), Arc<BezPath>>, laid: HashMap<(String, String), Arc<Laid>>, icons: HashMap<String, Option<Arc<BezPath>>> }
const ICONS: &str = "../../rosm/crates/app/assets/carto";

impl Text {
    fn new() -> Text {
        let mut db = fontdb::Database::new();
        for f in ["segoeui", "seguisb", "segoeuii", "georgia", "georgiab", "georgiai", "pala", "palab", "palai"] { let _ = db.load_font_file(format!("C:/Windows/Fonts/{f}.ttf")); }
        for f in ["msyh.ttc", "Nirmala.ttc"] { let _ = db.load_font_file(format!("C:/Windows/Fonts/{f}")); }
        Text { fonts: FontSystem::new_with_locale_and_db("en".into(), db), outlines: HashMap::new(), laid: HashMap::new(), icons: HashMap::new() }
    }
    /// Shaped text (ligatures, right-to-left, fallback fonts), wrapped at `wrap` px.
    fn lay(&mut self, text: &str, family: &str, size: f64, look: &str, spacing: f64, wrap: Option<f64>) -> Arc<Laid> {
        let key = (text.to_string(), format!("{family}{size:.1}{look}{spacing}{wrap:?}"));
        if let Some(l) = self.laid.get(&key) { return l.clone(); }
        let mut attrs = Attrs::new().family(Family::Name(family));
        if look.contains("bold") { attrs = attrs.weight(if family.starts_with("Segoe") { Weight::SEMIBOLD } else { Weight::BOLD }); }
        if look.contains("italic") { attrs = attrs.style(FontStyle::Italic); }
        let mut b = Buffer::new(&mut self.fonts, Metrics::new(size as f32, size as f32 * 1.15));
        b.set_size(wrap.map(|w| w as f32), None);
        b.set_text(text, &attrs, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts, false);
        let lines: Vec<(f32, f32, Vec<_>)> = b.layout_runs().map(|r| (r.line_y, r.line_w, r.glyphs.to_vec())).collect();
        let extra = |n: usize| spacing * n as f64;
        let w = lines.iter().map(|l| l.1 as f64 + extra(l.2.len())).fold(0.0, f64::max);
        let mut glyphs = vec![];
        for (y, lw, gs) in &lines {
            let left = (w - *lw as f64 - extra(gs.len())) / 2.0;
            for (i, g) in gs.iter().enumerate() {
                let fonts = &mut self.fonts;
                let path = self.outlines.entry((g.font_id, g.glyph_id, size.to_bits() as u32 ^ (size * 16.0) as u32)).or_insert_with(|| {
                    let mut pen = Pen::default();
                    if let Some(f) = fonts.get_font(g.font_id, g.font_weight) {
                        let index = fonts.db().face(g.font_id).map_or(0, |f| f.index);
                        if let Some(o) = FontRef::from_index(f.data(), index).ok().and_then(|f| f.outline_glyphs().get(GlyphId::new(g.glyph_id as u32))) { let _ = o.draw(DrawSettings::unhinted(Size::new(size as f32), LocationRef::default()), &mut pen); }
                    }
                    Arc::new(pen.0)
                }).clone();
                glyphs.push(TextGlyph { path, x: left + g.x as f64 + (g.x_offset * g.font_size) as f64 + extra(i), y: *y as f64 - (g.y_offset * g.font_size) as f64, w: g.w as f64 });
            }
        }
        let l = Arc::new(Laid { glyphs, w, h: lines.len() as f64 * size * 1.15 });
        self.laid.insert(key, l.clone());
        l
    }
    fn icon(&mut self, s: &Shape) -> Option<Arc<BezPath>> {
        for k in ["amenity", "shop", "tourism", "historic", "leisure", "natural", "office"] {
            let Some(v) = s.tag(k) else { continue };
            let name = format!("{k}/{v}");
            let found = self.icons.entry(name.clone()).or_insert_with(|| {
                let svg = std::fs::read(format!("{ICONS}/{name}.svg")).ok()?;
                let tree = usvg::Tree::from_data(&svg, &Default::default(), &Default::default()).ok()?;
                let mut out = BezPath::new();
                fn walk(g: &usvg::Group, out: &mut BezPath) {
                    for n in g.children() { match n {
                        usvg::Node::Group(g) => walk(g, out),
                        usvg::Node::Path(p) => if let Some(d) = p.data().clone().transform(p.abs_transform()) {
                            use usvg::tiny_skia_path::PathSegment as S;
                            let t = |p: usvg::tiny_skia_path::Point| Point::new(p.x as f64, p.y as f64);
                            for s in d.segments() { match s { S::MoveTo(p) => out.move_to(t(p)), S::LineTo(p) => out.line_to(t(p)), S::QuadTo(a, p) => out.quad_to(t(a), t(p)), S::CubicTo(a, b, p) => out.curve_to(t(a), t(b), t(p)), S::Close => out.close_path() } }
                        },
                        _ => {}
                    } }
                }
                walk(tree.root(), &mut out);
                let size = tree.size();
                Some(Arc::new(Affine::translate((-size.width() as f64 / 2.0, -size.height() as f64 / 2.0)) * out))
            });
            if found.is_some() { return found.clone(); }
        }
        None
    }
}

// ---------------------------------------------------------------- one block of tiles

fn fetch(db: &Connection, z: u8, area: [f64; 4]) -> Vec<Shape> {
    let mut q = db.prepare_cached("SELECT data FROM shape_box JOIN shape USING(id) WHERE x1>=? AND x0<=? AND y1>=? AND y0<=? AND z0<=? AND z1>=?").unwrap();
    let c = |v: f64| signed(v.clamp(0.0, 4294967295.0) as u32);
    let mut rows = q.query((c(area[0]), c(area[2]), c(area[1]), c(area[3]), z, z)).unwrap();
    let mut out = vec![];
    while let Some(r) = rows.next().unwrap() { out.push(decode(r.get_ref(0).unwrap().as_blob().unwrap())); }
    out
}
/// Cuts a polygon to a box, so that a country seen from a street does not send its million corners to the canvas.
fn cut(ring: Vec<Point>, b: Rect) -> Vec<Point> {
    if ring.iter().all(|p| b.contains(*p)) { return ring; }
    let mut ring = ring;
    for side in 0..4 {
        let inside = |p: &Point| match side { 0 => p.x >= b.x0, 1 => p.x <= b.x1, 2 => p.y >= b.y0, _ => p.y <= b.y1 };
        let cross = |a: Point, c: Point| { let t = match side { 0 => (b.x0 - a.x) / (c.x - a.x), 1 => (b.x1 - a.x) / (c.x - a.x), 2 => (b.y0 - a.y) / (c.y - a.y), _ => (b.y1 - a.y) / (c.y - a.y) }; a + (c - a) * t };
        let mut out = Vec::with_capacity(ring.len());
        for i in 0..ring.len() {
            let (a, c) = (ring[(i + ring.len() - 1) % ring.len()], ring[i]);
            if inside(&a) != inside(&c) { out.push(cross(a, c)); }
            if inside(&c) { out.push(c); }
        }
        ring = out;
    }
    ring
}
fn length(l: &[Point]) -> f64 { l.windows(2).map(|s| s[0].distance(s[1])).sum() }
fn along(line: &[Point], mut at: f64) -> Option<(Point, f64)> {
    for s in line.windows(2) { let (v, l) = (s[1] - s[0], s[0].distance(s[1])); if at <= l && l > 0.0 { return Some((s[0] + v * (at / l), v.atan2())); } at -= l; }
    None
}
/// Pieces of one street joined by their ends.
fn weld(mut pieces: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    let mut out = vec![];
    while let Some(mut l) = pieces.pop() {
        loop {
            let (a, b) = (l[0], l[l.len() - 1]);
            let Some(i) = pieces.iter().position(|p| [p[0], p[p.len() - 1]].iter().any(|e| *e == a || *e == b)) else { break };
            let mut p = pieces.swap_remove(i);
            if p[0] == b { l.extend_from_slice(&p[1..]) } else if p[p.len() - 1] == b { p.reverse(); l.extend_from_slice(&p[1..]) }
            else { if p[0] == a { p.reverse() } p.extend_from_slice(&l[1..]); l = p }
        }
        out.push(l);
    }
    out
}

thread_local!(static LOCAL: RefCell<Option<(Connection, Text)>> = const { RefCell::new(None) });
fn with_local<T>(f: impl FnOnce(&Connection, &mut Text) -> T) -> T {
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        let (db, text) = l.get_or_insert_with(|| {
            let db = Connection::open_with_flags("shapes.db", rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            db.execute_batch("PRAGMA cache_size=-65536; PRAGMA mmap_size=4000000000;").unwrap();
            (db, Text::new())
        });
        f(db, text)
    })
}

struct Timing { fetch: f64, build: f64, shapes: usize }

/// The drawing list of block (bx, by): 8x8 tiles at zoom z.
fn build(db: &Connection, text: &mut Text, style: &Style, z: u8, bx: u32, by: u32) -> (Vec<Op>, Timing) {
    let size = (TILES * 256) as f64;
    let u = units_per_px(z);
    let origin = [bx as f64 * size * u, by as f64 * size * u];
    let pad = 24.0;
    let t = Instant::now();
    let shapes = fetch(db, z, [origin[0] - pad * u, origin[1] - pad * u, origin[0] + (size + pad) * u, origin[1] + (size + pad) * u]);
    let fetched = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * (origin[1] + size * u / 2.0) / 4294967296.0)).sinh().atan();
    let px_per_m = 1.0 / (u * 40075016.686 / 4294967296.0 * lat.cos());
    let near = Rect::new(-pad, -pad, size + pad, size + pad);
    let px = |p: &Pt| Point::new((p[0] as f64 - origin[0]) / u, (p[1] as f64 - origin[1]) / u);
    let path = |lines: &[Vec<Point>], close: bool| { let mut b = BezPath::new(); for l in lines { for (i, p) in l.iter().enumerate() { if i == 0 { b.move_to(*p) } else { b.line_to(*p) } } if close && !l.is_empty() { b.close_path() } } Arc::new(b) };

    struct Item<'a> { shape: &'a Shape, rule: usize, lines: Vec<Vec<Point>>, path: Arc<BezPath>, layer: i32 }
    let mut items: Vec<Item> = shapes.iter().filter_map(|s| {
        let rule = style.rule(s, z)?;
        let lines: Vec<Vec<Point>> = s.rings.iter().map(|r| { let r: Vec<Point> = r.iter().map(px).collect(); if s.kind == Kind::Area { cut(r, near) } else { r } }).filter(|r| !r.is_empty()).collect();
        let bridge = s.tag("bridge").is_some_and(|v| v != "no") as i32 - s.tag("tunnel").is_some_and(|v| v != "no") as i32;
        let layer = if s.kind == Kind::Line { s.tag("layer").and_then(|l| l.parse().ok()).unwrap_or(bridge).clamp(-3, 3) } else { 0 };
        Some(Item { shape: s, rule, path: if s.kind == Kind::Point { Default::default() } else { path(&lines, s.kind == Kind::Area) }, lines, layer })
    }).collect();
    // same list whatever the block: neighbours draw the same thing on their common edge
    let extent = |i: &Item| { let b = bounds(&i.shape.rings); (b[2] - b[0]) as u64 * (b[3] - b[1]) as u64 };
    items.sort_by_cached_key(|i| (i.rule, std::cmp::Reverse(if i.shape.kind == Kind::Area { extent(i) } else { 0 }), i.shape.id));

    let mut ops = vec![Op::Fill(path(&[vec![Point::new(0.0, 0.0), Point::new(size, 0.0), Point::new(size, size), Point::new(0.0, size)]], true), rgba(&style.background))];
    let dash = |r: &Rule, k: &str| r.get(k).map_or(vec![], |d| d.split(',').map(|v| v.parse().unwrap()).collect::<Vec<f32>>());
    for i in items.iter().filter(|i| i.shape.kind == Kind::Area) {
        let r = &style.rules[i.rule];
        if let (Some(c), Some(d)) = (r.get("shadow"), r.len("shadow_offset", z, px_per_m)) { ops.push(Op::Mark(i.path.clone(), Affine::translate((d, d)), rgba(c), None)); }
        if let Some(c) = r.get("fill") { ops.push(Op::Fill(i.path.clone(), rgba(c))); }
        // depth lines along a shore, inside the water, as on old maps
        if let Some(gap) = r.len("ripples", z, px_per_m) {
            let (c, f) = (rgba(r.get("ripple_color").unwrap()), rgba(r.get("fill").unwrap()));
            for k in (1..=4u32).rev() { let w = gap * (k * (k + 3)) as f64 / 2.0; ops.push(Op::Inner(i.path.clone(), [c[0], c[1], c[2], (c[3] as u32 * (5 - k) / 4) as u8], w + 1.8)); ops.push(Op::Inner(i.path.clone(), f, w)); }
        }
        if let Some(c) = r.get("hatch") { ops.push(Op::Hatch(i.path.clone(), rgba(c), 9.0, 1.4, -(((bx + by) as f64 * size) % 9.0))); }
        if let Some(c) = r.get("outline") { ops.push(Op::Line(i.path.clone(), rgba(c), r.len("outline_width", z, px_per_m).unwrap_or(0.7), dash(r, "outline_dash"), true)); }
    }
    for layer in -3..=3 { for casing in [true, false] { for i in items.iter().filter(|i| i.shape.kind == Kind::Line && i.layer == layer) {
        let r = &style.rules[i.rule];
        let w = r.len("width", z, px_per_m).unwrap_or(1.0);
        let fade = |c: &str| { let mut c = rgba(c); if layer < 0 { c[3] = (c[3] as u32 * 2 / 5) as u8; } if w < 0.6 { c[3] = (c[3] as f64 * w / 0.6) as u8; } c };
        if casing { if let Some(c) = r.get("casing") { let k = r.len("casing_width", z, px_per_m).unwrap_or(0.8); if w > 1.2 { ops.push(Op::Line(i.path.clone(), fade(c), w + 2.0 * k, if layer < 0 { vec![4.0, 3.0] } else { vec![] }, layer == 0)); } } }
        else if let Some(c) = r.get("line") {
            let d = dash(r, "dash");
            ops.push(Op::Line(i.path.clone(), fade(c), w.max(0.6), d.clone(), d.is_empty()));
            if let Some(c) = r.get("ticks") { ops.push(Op::Line(i.path.clone(), fade(c), w * 3.2, vec![1.0, 7.0], false)); }
            if let Some(c) = r.get("centre") { ops.push(Op::Line(i.path.clone(), fade(c), (w * 0.4).max(0.6), dash(r, "centre_dash"), false)); }
        }
    } } }

    // names: a label belongs to one block and stays inside it
    let page = Rect::new(2.0, 2.0, size - 2.0, size - 2.0);
    let mut taken: HashMap<(i32, i32), Vec<Rect>> = HashMap::new();
    let mut claim = |boxes: &[Rect]| {
        let cells = |b: &Rect| { let c = |v: f64| (v / 64.0).floor() as i32; let (x, y) = (c(b.x0)..=c(b.x1), c(b.y0)..=c(b.y1)); x.flat_map(move |x| y.clone().map(move |y| (x, y))).collect::<Vec<_>>() };
        if boxes.iter().any(|b| b.x0 < page.x0 || b.y0 < page.y0 || b.x1 > page.x1 || b.y1 > page.y1 || cells(b).iter().any(|c| taken.get(c).is_some_and(|t| t.iter().any(|t| t.overlaps(*b))))) { return false; }
        for b in boxes { for c in cells(b) { taken.entry(c).or_default().push(*b); } }
        true
    };
    let (mut halos, mut inks) = (vec![], vec![]);
    let mut mark = |p: &Arc<BezPath>, at: Affine, color: &str, halo: Option<&str>, w: f64| { if let Some(h) = halo { halos.push(Op::Mark(p.clone(), at, [0; 4], Some((rgba(h), w)))); } inks.push(Op::Mark(p.clone(), at, rgba(color), None)); };
    let mut streets: HashMap<(usize, &str), Vec<Vec<Point>>> = HashMap::new();
    let mut spots: Vec<(f64, &Item)> = vec![];
    for i in &items {
        let r = &style.rules[i.rule];
        if r.get("label").is_none() && r.get("icon").is_none() { continue; }
        if i.shape.kind == Kind::Line { if let Some(n) = i.shape.tag(r.get("text").unwrap_or("name")) { streets.entry((i.rule, n)).or_default().extend(i.lines.iter().filter(|l| l.len() > 1).cloned()); } }
        else {
            let people = i.shape.tag("population").and_then(|p| p.replace(' ', "").parse::<f64>().ok()).unwrap_or(0.0);
            spots.push((i.rule as f64 * 1e9 + if i.shape.kind == Kind::Area { i.path.area().abs().min(9e8) } else { people }, i));
        }
    }
    spots.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.shape.id.cmp(&b.1.shape.id)));
    for (_, i) in spots {
        let (r, s) = (&style.rules[i.rule], i.shape);
        let em = r.len("label_size", z, px_per_m).unwrap_or(11.0);
        let at = if s.kind == Kind::Point { i.lines[0][0] } else { let b = i.path.bounding_box(); if b.width() < em * 4.0 { continue; } b.center() };
        if at.x < 0.0 || at.y < 0.0 || at.x >= size || at.y >= size { continue; }
        let mut top = at.y;
        let mut icon = None;
        if let Some(c) = r.get("icon") {
            icon = text.icon(s).map(|p| (p, c));
            if icon.is_none() && s.tag("name").is_none() { continue; }
            if icon.is_some() { if !claim(&[Rect::from_center_size(at, (17.0, 17.0))]) { continue; } top += 9.0; }
        }
        if let Some((p, c)) = icon { mark(&p, Affine::translate(at.to_vec2()), c, r.get("halo"), 2.0); }
        let Some(name) = s.tag("name").filter(|_| r.get("label").is_some()) else { continue };
        let name = if r.get("caps").is_some() { name.to_uppercase() } else { name.to_string() };
        let l = text.lay(&name, r.get("font").map_or(style.font.clone(), |f| f.replace('_', " ")).as_str(), em, r.get("look").unwrap_or(""), r.len("spacing", z, px_per_m).unwrap_or(0.0), Some(r.len("wrap", z, px_per_m).unwrap_or(em * 9.0)));
        if s.kind == Kind::Area && l.w > i.path.bounding_box().width() * 1.1 { continue; }
        let dot = r.len("dot", z, px_per_m);
        if dot.is_some() { top += 5.0; } else if top == at.y { top -= l.h / 2.0; }
        // nudged rather than cut when its place is on the edge of the block
        let x = (at.x - l.w / 2.0).clamp(page.x0 + 2.0, (page.x1 - l.w - 2.0).max(page.x0 + 2.0));
        let y = top.clamp(page.y0 + 2.0, (page.y1 - l.h - 2.0).max(page.y0 + 2.0));
        if !claim(&[Rect::new(x - 1.0, y, x + l.w + 1.0, y + l.h)]) { continue; }
        if let Some(d) = dot { mark(&Arc::new(vello_cpu::kurbo::Circle::new((0.0, 0.0), d).to_path(0.1)), Affine::translate(at.to_vec2()), r.get("label").unwrap(), r.get("halo"), 2.0); }
        for g in &l.glyphs { mark(&g.path, Affine::translate((x + g.x, y + g.y)), r.get("label").unwrap(), r.get("halo"), r.len("halo_width", z, px_per_m).unwrap_or(2.6)); }
    }
    let mut streets: Vec<_> = streets.into_iter().collect();
    streets.sort_by(|a, b| b.0.cmp(&a.0));
    for ((rule, name), pieces) in streets {
        let r = &style.rules[rule];
        let em = r.len("label_size", z, px_per_m).unwrap_or(11.0);
        let l = text.lay(name, r.get("font").map_or(style.font.clone(), |f| f.replace('_', " ")).as_str(), em, r.get("look").unwrap_or(""), 0.0, None);
        for mut line in weld(pieces) {
            let total = length(&line);
            if total < l.w + 6.0 { continue; }
            let n = (total / 520.0).floor().max(1.0);
            for k in 0..n as usize {
                let mid = total * (k as f64 + 0.5) / n;
                let (Some(a), Some(b)) = (along(&line, mid - l.w / 2.0), along(&line, mid + l.w / 2.0)) else { continue };
                let flipped = a.0.x > b.0.x;
                if flipped { line.reverse(); }
                let start = if flipped { total - mid } else { mid } - l.w / 2.0;
                let placed: Option<Vec<(Point, f64)>> = l.glyphs.iter().map(|g| along(&line, start + g.x + g.w / 2.0)).collect();
                if flipped { line.reverse(); }
                let Some(placed) = placed else { continue };
                if placed.windows(2).any(|w| { let d = (w[1].1 - w[0].1).abs(); d.min(std::f64::consts::TAU - d) > 0.45 }) { continue; }
                let boxes: Vec<Rect> = placed.iter().map(|p| Rect::from_center_size(p.0, (em * 0.9, em * 0.9))).collect();
                if !claim(&boxes) { continue; }
                for (g, (p, a)) in l.glyphs.iter().zip(&placed) { mark(&g.path, Affine::translate(p.to_vec2()) * Affine::rotate(*a) * Affine::translate((-g.w / 2.0, em * 0.34)), r.get("label").unwrap(), r.get("halo"), 2.6); }
            }
        }
    }
    ops.extend(halos);
    ops.extend(inks);
    (ops, Timing { fetch: fetched, build: t.elapsed().as_secs_f64() * 1e3, shapes: shapes.len() })
}

fn block_of(z: u8, lat: f64, lon: f64) -> (u32, u32) {
    let p = project((lat * 1e7) as i32, (lon * 1e7) as i32);
    let s = (TILES * 256) as f64 * units_per_px(z);
    ((p[0] as f64 / s) as u32, (p[1] as f64 / s) as u32)
}
fn png_of(rgba: &[u8], w: u32, h: u32, level: png::Compression) -> Vec<u8> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgb); e.set_depth(png::BitDepth::Eight); e.set_compression(level);
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    e.write_header().unwrap().write_image_data(&rgb).unwrap();
    out
}
fn tiles(image: &[u8], side: usize) -> Vec<Vec<u8>> {
    (0..TILES as usize * TILES as usize).map(|t| { let (tx, ty) = (t % TILES as usize, t / TILES as usize); (0..256).flat_map(|y| { let i = ((ty * 256 + y) * side + tx * 256) * 4; &image[i..i + 1024] }).copied().collect() }).collect()
}
fn style_of(name: &str) -> Style { parse(&std::fs::read_to_string(format!("{name}.style")).unwrap()) }
fn median(mut v: Vec<f64>) -> (f64, f64) { v.sort_by(f64::total_cmp); (v[v.len() / 2], v[v.len() * 95 / 100]) }

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let style = style_of(&args[2]);
    let size = (TILES * 256) as u16;
    match args[1].as_str() {
        "block" => {
            let z: u8 = args[3].parse().unwrap();
            let (bx, by) = block_of(z, args[4].parse().unwrap(), args[5].parse().unwrap());
            let n: u32 = args.get(6).map_or(1, |n| n.parse().unwrap());
            let images: Vec<Vec<u8>> = (0..n).map(|k| with_local(|db, t| { let (ops, tm) = build(db, t, &style, z, bx + k, by); let s = Instant::now(); let p = vello(&ops, size); println!("z{z} block {k}: {} shapes, read {:.0} ms, prepare {:.0} ms, draw {:.0} ms", tm.shapes, tm.fetch, tm.build, s.elapsed().as_secs_f64() * 1e3); p.data_as_u8_slice().to_vec() })).collect();
            let side = size as usize * 4;
            let wide: Vec<u8> = (0..size as usize).flat_map(|y| images.iter().flat_map(move |i| i[y * side..(y + 1) * side].iter().copied())).collect();
            std::fs::create_dir_all("out").unwrap();
            std::fs::write(format!("out/{}-{z}.png", args[2]), png_of(&wide, size as u32 * n, size as u32, png::Compression::Balanced)).unwrap();
        }
        "gpu" => {
            let scenes: Vec<(u8, Vec<Op>)> = [8u8, 12, 14, 16, 17].iter().map(|&z| { let (x, y) = block_of(z, 43.611, 3.877); (z, with_local(|db, t| build(db, t, &style, z, x, y).0)) }).collect();
            std::fs::create_dir_all("out").unwrap();
            println!("-- processor, one core");
            for (z, ops) in &scenes { println!("z{z}: {:.0} ms", median((0..5).map(|_| { let t = Instant::now(); vello(ops, size); t.elapsed().as_secs_f64() * 1e3 }).collect()).0); }
            for threads in [0u16, 3, 7, 15] {
                print!("-- processor, {} cores:", threads + 1);
                for (z, ops) in &scenes { print!("  z{z} {:.0} ms", median((0..5).map(|_| { let t = Instant::now(); vello_on(ops, size, threads); t.elapsed().as_secs_f64() * 1e3 }).collect()).0); }
                println!();
            }
            full_gpu(&scenes, size);
            for software in [false] {
                let Some(mut gpu) = Gpu::new(size, software) else { println!("no adapter"); continue };
                gpu.draw(&scenes[0].1);
                for (z, ops) in &scenes {
                    let mut image = vec![];
                    let r: Vec<[f64; 3]> = (0..5).map(|_| { let (t, i) = gpu.draw(ops); image = i; t }).collect();
                    let m = |i: usize| median(r.iter().map(|r| r[i]).collect()).0;
                    let cpu = vello(ops, size);
                    let far = cpu.data_as_u8_slice().iter().zip(&image).filter(|(a, b)| a.abs_diff(**b) > 24).count();
                    println!("z{z}: prepare on processor {:.0} + draw {:.0} + bring back {:.0} = {:.0} ms | differs from the processor's image on {:.2} % of values", m(0), m(1), m(2), m(0) + m(1) + m(2), far as f64 * 100.0 / image.len() as f64);
                    if !software { std::fs::write(format!("out/gpu-{z}.png"), png_of(&image, size as u32, size as u32, png::Compression::Fast)).unwrap(); }
                }
            }
        }
        "text" => {
            let mut t = Text::new();
            let mut ops = vec![Op::Fill(Arc::new(Rect::new(0.0, 0.0, 760.0, 400.0).to_path(0.1)), rgba(&style.background))];
            for (row, words) in ["Rue-canal de Bréval", "شارع القناة الكبيرة", "רחוב התעלה", "運河通り 大運河", "नहर मार्ग क्षेत्र", "Ægirsgata Þórð Łódź"].iter().enumerate() {
                let l = t.lay(words, &style.font, 26.0, "", 0.0, None);
                for g in &l.glyphs { ops.push(Op::Mark(g.path.clone(), Affine::translate((20.0 + g.x, 20.0 + row as f64 * 60.0 + g.y)), rgba("#222"), None)); }
                // the same along a curve
                let curve: Vec<Point> = (0..60).map(|i| Point::new(400.0 + i as f64 * 6.0, 45.0 + row as f64 * 60.0 - 14.0 * (i as f64 / 12.0).sin())).collect();
                ops.push(Op::Line(Arc::new({ let mut b = BezPath::new(); for (i, p) in curve.iter().enumerate() { if i == 0 { b.move_to(*p) } else { b.line_to(*p) } } b }), rgba("#cfe0ea"), 30.0, vec![], true));
                for g in &l.glyphs { if let Some((p, a)) = along(&curve, 15.0 + g.x + g.w / 2.0) { ops.push(Op::Mark(g.path.clone(), Affine::translate(p.to_vec2()) * Affine::rotate(a) * Affine::translate((-g.w / 2.0, 9.0)), rgba("#222"), None)); } }
            }
            let p = vello(&ops, 768);
            std::fs::write("out/text.png", png_of(p.data_as_u8_slice(), 768, 768, png::Compression::Balanced)).unwrap();
        }
        "bench" => for z in 5..=18u8 {
            // blocks spread over the region, the densest city included
            let mut spots: Vec<(u32, u32)> = vec![block_of(z, 43.611, 3.877)];
            for a in 0..3 { for b in 0..3 { spots.push(block_of(z, 42.8 + 0.7 * a as f64, 2.3 + 0.8 * b as f64)); } }
            spots.sort(); spots.dedup();
            let run = |&(x, y): &(u32, u32)| with_local(|db, t| {
                let (ops, tm) = build(db, t, &style, z, x, y);
                let s = Instant::now(); let p = vello(&ops, size); let draw = s.elapsed().as_secs_f64() * 1e3;
                let s = Instant::now(); let bytes: usize = tiles(p.data_as_u8_slice(), size as usize).iter().map(|t| png_of(t, 256, 256, png::Compression::Fast).len()).sum();
                [tm.fetch, tm.build, draw, s.elapsed().as_secs_f64() * 1e3, tm.shapes as f64, bytes as f64 / 1024.0]
            });
            let r: Vec<[f64; 6]> = spots.iter().map(run).collect();
            let m = |i: usize| median(r.iter().map(|r| r[i]).collect()).0;
            let total = median(r.iter().map(|r| r[..4].iter().sum()).collect());
            let worst = r.iter().map(|r| r[..4].iter().sum::<f64>()).fold(0.0, f64::max);
            println!("z{z:<2} {:>2} blocks | read {:>5.0} prepare {:>5.0} draw {:>4.0} png {:>4.0} | total median {:>5.0} worst {:>5.0} ms | {:>6.0} shapes, {:>5.0} KB", spots.len(), m(0), m(1), m(2), m(3), total.0, worst, m(4), m(5));
        },
        _ => {
            println!("same drawing list, block of 64 tiles, one core, median of 7");
            for z in [8u8, 12, 14, 16] {
                let (bx, by) = block_of(z, 43.611, 3.877);
                let ops = with_local(|db, t| build(db, t, &style, z, bx, by).0);
                let time = |f: &dyn Fn()| median((0..7).map(|_| { let t = Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 }).collect()).0;
                println!("z{z}: {} operations | vello_cpu {:.0} ms | tiny-skia {:.0} ms", ops.len(), time(&|| { vello(&ops, size); }), time(&|| { skia(&ops, size); }));
                let image = vello(&ops, size);
                if z == 14 { std::fs::create_dir_all("out").unwrap(); skia(&ops, size).save_png("out/tiny-skia.png").unwrap(); }
                let parts = tiles(image.data_as_u8_slice(), size as usize);
                let formats: [(&str, &(dyn Fn(&Vec<u8>) -> usize + Sync)); 4] = [("png fast", &|t| png_of(t, 256, 256, png::Compression::Fast).len()), ("png balanced", &|t| png_of(t, 256, 256, png::Compression::Balanced).len()), ("png high", &|t| png_of(t, 256, 256, png::Compression::High).len()),
                    ("webp lossless", &|t| { let mut o = vec![]; image_webp::WebPEncoder::new(&mut o).encode(t, 256, 256, image_webp::ColorType::Rgba8).unwrap(); o.len() })];
                for (name, f) in formats { let t = Instant::now(); let n: usize = parts.iter().map(f).sum(); println!("     {name}: {:.0} ms, {} KB for 64 tiles", t.elapsed().as_secs_f64() * 1e3, n / 1024); }
            }
            let list: Vec<(u32, u32)> = { let c = block_of(16, 43.611, 3.877); (0..64).map(|i| (c.0 + i % 8 - 4, c.1 + i / 8 - 4)).collect() };
            let once = |(x, y): &(u32, u32)| with_local(|db, t| { let ops = build(db, t, &style, 16, *x, *y).0; let p = vello(&ops, size); tiles(p.data_as_u8_slice(), size as usize).iter().map(|t| png_of(t, 256, 256, png::Compression::Fast).len()).sum::<usize>() });
            list.par_iter().for_each(|b| { once(b); });
            let t = Instant::now(); list.par_iter().for_each(|b| { once(b); });
            println!("whole chain on all cores, Montpellier z16: {:.0} tiles/s", 64.0 * 64.0 / t.elapsed().as_secs_f64());
        }
    }
}
