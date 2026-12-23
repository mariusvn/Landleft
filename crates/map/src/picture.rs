//! One large picture of a part of the world, to show or to print. It is laid out once, so that names are whole everywhere, then
//! drawn in bands: memory holds the list of what to draw and one band of pixels.

use crate::cpu::{self, Canvas};
use crate::list::{DrawingList, Op, Stroke};
use crate::style::Caps;
use crate::text::Hand;
use crate::{pixels_per_metre, Fonts, Icons, Image, Painter, Style, View, TILE};
use kurbo::{Affine, BezPath, Rect, Shape as _};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use store::{Error, Frame, Result, Revision, World};

/// Rows of pixels drawn at once.
const BAND: u32 = 512;
/// Shapes read between two calls of `progress`.
const SHAPES_PER_STEP: usize = 10_000;
/// Pixels of the picture for one of the map, at least and at most: below, names cannot be read; above, there is little to see.
const SCALES: (f64, f64) = (0.75, 12.0);
/// The part of the work that comes before the first band.
const LAYING_OUT: f32 = 0.3;

#[derive(Clone)]
pub struct MapPicture {
    pub world: Arc<World>,
    pub style: Arc<Style>,
    /// None: as the world is now.
    pub at: Option<Revision>,
    /// What must show; more does, for the proportions of the picture.
    pub area: Frame,
    /// In pixels, up to `MOST_PIXELS` on a side.
    pub size: [u32; 2],
    /// Dots per inch, written in the file for whoever prints it.
    pub resolution: Option<f64>,
    /// How much is drawn, and how large names are on it: see `zooms`.
    pub zoom: u8,
    pub title: Option<String>,
    pub credit: Option<String>,
    pub has_scale_bar: bool,
}

pub const MOST_PIXELS: u32 = 20_000;

/// 1, 2 or 5 times a power of ten: the longest that is not over `longest`.
pub fn round_length(longest: f64) -> f64 {
    let power_of_ten = 10f64.powf(longest.log10().floor());
    [5.0, 2.0].into_iter().map(|multiple| multiple * power_of_ten).find(|&length| length <= longest).unwrap_or(power_of_ten)
}

pub fn length_text(metres: f64) -> String {
    if metres >= 1000.0 { format!("{} km", i18n::group_digits((metres / 1000.0) as i64)) } else { format!("{} m", i18n::format_decimal(metres, usize::from(metres < 1.0))) }
}

/// The part of the world that shows: left, top and width, from 0 to 1.
fn placed(area: Frame, [width, height]: [u32; 2]) -> [f64; 3] {
    let side = |axis: usize| ((area.max[axis] - area.min[axis]) as f64 / 4_294_967_296.0).max(1e-7);
    let ratio = height as f64 / width as f64;
    // a world that is too small for the picture is cut rather than surrounded with nothing
    let shown = side(0).max(side(1) / ratio).min(1.0).min(1.0 / ratio);
    let start = |axis: usize, shown: f64| {
        let middle = (area.min[axis] as f64 + area.max[axis] as f64) / 2.0 / 4_294_967_296.0;
        (middle - shown / 2.0).clamp(0.0, (1.0 - shown).max(0.0))
    };
    [start(0, shown), start(1, shown * ratio), shown]
}

/// The first and the last detail zoom of a picture, and the usual one: names as large as on a screen, for its resolution.
pub fn zooms(area: Frame, size: [u32; 2], resolution: Option<f64>) -> (u8, u8, u8) {
    let zoom_at = |scale: f64| (size[0] as f64 / (placed(area, size)[2] * TILE as f64 * scale)).log2();
    let last = zoom_at(SCALES.0).floor().clamp(0.0, store::LAST_ZOOM as f64) as u8;
    let first = (zoom_at(SCALES.1).ceil().clamp(0.0, last as f64)) as u8;
    let usual = zoom_at((resolution.unwrap_or(96.0) / 96.0).max(1.0)).round().clamp(first as f64, last as f64) as u8;
    (first, usual, last)
}

/// Lists to draw one over the other, each with what brings it to its size in the picture.
type Layers = [(DrawingList, Affine); 2];

impl MapPicture {
    /// Zooms out of bounds are brought back.
    fn lay_out(&self, painter: &mut Painter, go_on: &mut dyn FnMut() -> bool) -> Result<Layers> {
        let (first, _, last) = zooms(self.area, self.size, self.resolution);
        let zoom = self.zoom.clamp(first, last);
        let [left, top, shown] = placed(self.area, self.size);
        let world = TILE as f64 * (1u64 << zoom) as f64;
        // pixels of the picture for one of the map; the list is made a little larger, never smaller
        let scale = self.size[0] as f64 / (shown * world);
        let drawn = scale.ceil().max(1.0);
        let (left, top) = (left * world, top * world);
        let far = |start: f64, side: u32| (start + side as f64 / scale).ceil().min(world) as u32;
        let view = View { zoom, left: left as u32, top: top as u32, width: far(left, self.size[0]) - left as u32, height: far(top, self.size[1]) - top as u32, scale: drawn as u32 };
        let snapshot = self.world.read()?;
        let base = snapshot.settings()?.base;
        let mut shapes = Vec::new();
        snapshot.shapes(view.frame(&self.style), zoom, self.at, &mut |shape| {
            shapes.push(shape);
            if shapes.len() % SHAPES_PER_STEP == 0 && !go_on() { Err(Error::Cancelled) } else { Ok(()) }
        })?;
        drop(snapshot);
        let map = painter.list(&self.style, base, view, &shapes);
        let to_picture = Affine::translate(((view.left as f64 - left) * scale, (view.top as f64 - top) * scale)) * Affine::scale(scale / drawn);
        let middle = ((top + self.size[1] as f64 / scale / 2.0) / world * 4_294_967_296.0) as u32;
        Ok([(map, to_picture), (self.notes(painter, pixels_per_metre(zoom, middle) * scale), Affine::IDENTITY)])
    }

    /// The title, the scale bar and the credit, in boxes of the colour of the land.
    fn notes(&self, painter: &mut Painter, pixels_per_metre: f64) -> DrawingList {
        let [width, height] = self.size.map(f64::from);
        // as large on a poster as on a card
        let unit = width.min(height) / 800.0;
        let paper = self.style.rgba(&self.style.land);
        let is_dark = paper[..3].iter().map(|&part| part as u32).sum::<u32>() < 3 * 128;
        let ink = if is_dark { [0xee, 0xee, 0xee, 255] } else { [0x22, 0x22, 0x22, 255] };
        let hand = Hand { family: painter.writer.family(&self.style.fonts), bold: false, italic: false };
        let mut ops = Vec::new();
        let fill = |path: BezPath, colour| Op::Fill { path: Arc::new(path), colour, even_odd: false };
        let boxed = |area: Rect| fill(area.to_path(0.1), [paper[0], paper[1], paper[2], 225]);
        let margin = 18.0 * unit;
        let mut bottom = height - margin;
        if let Some(title) = self.title.as_deref().map(str::trim).filter(|title| !title.is_empty()) {
            let text = painter.writer.write(title, &hand, 36.0 * unit, 0.0, Some(width * 0.6));
            let area = Rect::new(margin, bottom - text.height - 16.0 * unit, margin + text.width + 28.0 * unit, bottom);
            ops.extend([boxed(area), fill(text.path(Affine::translate((area.x0 + 14.0 * unit, area.y0 + 8.0 * unit))), ink)]);
            bottom = area.y0 - 10.0 * unit;
        }
        if self.has_scale_bar {
            let metres = round_length(width / 6.0 / pixels_per_metre);
            let length = metres * pixels_per_metre;
            let text = painter.writer.write(&length_text(metres), &hand, 15.0 * unit, 0.0, None);
            let area = Rect::new(margin, bottom - text.height - 18.0 * unit, margin + length.max(text.width) + 16.0 * unit, bottom);
            let (left, line) = (area.x0 + 8.0 * unit, area.y1 - 7.0 * unit);
            let mut bar = BezPath::new();
            bar.move_to((left, line - 5.0 * unit));
            [(left, line), (left + length, line), (left + length, line - 5.0 * unit)].into_iter().for_each(|corner| bar.line_to(corner));
            let stroke = Stroke { caps: Caps::Flat, ..Stroke::solid(1.4 * unit) };
            ops.extend([boxed(area), fill(text.path(Affine::translate((left, area.y0 + 4.0 * unit))), ink), Op::Line { path: Arc::new(bar), colour: ink, stroke }]);
        }
        if let Some(credit) = &self.credit {
            let text = painter.writer.write(credit, &hand, 15.0 * unit, 0.0, Some(width * 0.45));
            let area = Rect::new(width - text.width - 12.0 * unit, height - text.height - 6.0 * unit, width, height);
            ops.extend([boxed(area), fill(text.path(Affine::translate((area.x0 + 6.0 * unit, area.y0 + 3.0 * unit))), ink)]);
        }
        DrawingList { width: self.size[0], height: self.size[1], background: [paper[0], paper[1], paper[2]], ops }
    }

    /// Makes a PNG file. `progress` goes from 0 to 1; when it returns false, this stops with `Error::Cancelled` and leaves a file that
    /// is not whole.
    pub fn write(&self, path: &Path, cores: usize, progress: &mut dyn FnMut(f32) -> bool) -> Result<()> {
        let mut painter = Painter::new(&Fonts::usual(), &Icons::of(&*self.world.read()?)?);
        let layers = self.lay_out(&mut painter, &mut || progress(0.0))?;
        let [width, height] = self.size;
        let failed = |e: png::EncodingError| match e {
            png::EncodingError::IoError(e) => Error::Io(e),
            e => Error::Io(std::io::Error::other(e)),
        };
        let mut encoder = png::Encoder::new(BufWriter::new(std::fs::File::create(path)?), width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_pixel_dims(self.resolution.map(|dots| {
            let per_metre = (dots / 0.0254).round() as u32;
            png::PixelDimensions { xppu: per_metre, yppu: per_metre, unit: png::Unit::Meter }
        }));
        let mut writer = encoder.write_header().map_err(failed)?;
        let mut rows = writer.stream_writer().map_err(failed)?;
        let mut canvas: Option<Canvas> = None;
        for top in (0..height).step_by(BAND as usize) {
            if !progress(LAYING_OUT + (1.0 - LAYING_OUT) * top as f32 / height as f32) {
                return Err(Error::Cancelled);
            }
            let up = Affine::translate((0.0, -(top as f64)));
            let band = cpu::draw_layers(&[(&layers[0].0, up * layers[0].1), (&layers[1].0, up * layers[1].1)], [width, BAND.min(height - top)], cores, &mut canvas);
            let rgb: Vec<u8> = band.rgba.as_chunks::<4>().0.iter().flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
            rows.write_all(&rgb)?;
        }
        rows.finish().map_err(failed)?;
        writer.finish().map_err(failed)?;
        std::fs::File::options().write(true).open(path)?.sync_all()?;
        if progress(1.0) { Ok(()) } else { Err(Error::Cancelled) }
    }

    /// The same, small enough for a box of this size.
    pub fn preview(&self, room: [u32; 2], cores: usize, go_on: &mut dyn FnMut() -> bool) -> Result<Image> {
        let layers = self.lay_out(&mut Painter::new(&Fonts::usual(), &Icons::of(&*self.world.read()?)?), go_on)?;
        let ratio = (room[0] as f64 / self.size[0] as f64).min(room[1] as f64 / self.size[1] as f64).min(1.0);
        let small = Affine::scale(ratio);
        let size = self.size.map(|side| ((side as f64 * ratio).round() as u32).max(1));
        Ok(cpu::draw_layers(&[(&layers[0].0, small * layers[0].1), (&layers[1].0, small * layers[1].1)], size, cores, &mut None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{project, Base, NewWorld};

    #[test]
    fn the_area_shows_whatever_the_proportions() {
        let area = Frame { min: [1 << 30, 1 << 30], max: [(1 << 30) + (1 << 28), (1 << 30) + (1 << 27)] };
        // a tall picture shows more north and south, a wide one more east and west
        assert_eq!(placed(area, [1000, 2000]), [0.25, 0.25 + 1.0 / 64.0 - 1.0 / 16.0, 1.0 / 16.0]);
        assert_eq!(placed(area, [4000, 1000])[2], 1.0 / 8.0);
        let [_, top, shown] = placed(Frame { min: [0; 2], max: [u32::MAX; 2] }, [2000, 1000]);
        assert!((top - 0.25).abs() < 1e-6 && (shown - 1.0).abs() < 1e-6);
        // 1024 pixels for a sixteenth of the world: a tile of zoom 6 for each 256, and twice as large in print
        let square = Frame { min: [1 << 30; 2], max: [(1 << 30) + (1 << 28); 2] };
        assert_eq!((zooms(square, [1024, 1024], None).1, zooms(square, [1024, 1024], Some(192.0)).1), (6, 5));
        assert_eq!([0.9, 7.0, 34.0, 1000.0].map(round_length), [0.5, 5.0, 20.0, 1000.0]);
    }

    #[test]
    fn a_picture_in_bands_is_the_picture() {
        let folder = tempfile::tempdir().unwrap();
        let world = Arc::new(World::create(&folder.path().join("w.landleft"), &NewWorld { name: "W", base: Base::Ocean, owner: "o" }).unwrap());
        let nodes: String = [(1, 0.0, 0.0), (2, 0.0, 4.0), (3, 4.0, 4.0), (4, 4.0, 0.0)].iter().map(|(id, lat, lon)| format!("<node id='{id}' version='1' lat='{lat}' lon='{lon}'/>")).collect();
        let island = "<way id='1' version='1'><nd ref='1'/><nd ref='2'/><nd ref='3'/><nd ref='4'/><nd ref='1'/><tag k='natural' v='coastline'/></way>";
        let file = folder.path().join("i.osm");
        std::fs::write(&file, format!("<osm version='0.6'>{nodes}{island}</osm>")).unwrap();
        world.import(&file, 1, &mut |_, _| true).unwrap();
        let area = Frame { min: project(50_000_000, -10_000_000), max: project(-10_000_000, 50_000_000) };
        // three bands
        let picture = MapPicture { world, style: Arc::new(Style::atlas()), at: None, area, size: [700, 1100], resolution: Some(300.0), zoom: 6, title: None, credit: None, has_scale_bar: true };
        let path = folder.path().join("p.png");
        let mut last = 0.0;
        picture.write(&path, 2, &mut |done| {
            assert!(done >= last);
            last = done;
            true
        })
        .unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap())).read_info().unwrap();
        assert_eq!(reader.info().pixel_dims.unwrap().xppu, 11811);
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgb).unwrap();
        assert_eq!((last, rgb.len()), (1.0, 700 * 1100 * 3));
        let whole = picture.preview([700, 1100], 1, &mut || true).unwrap();
        let far = whole.rgba.as_chunks::<4>().0.iter().zip(rgb.as_chunks::<3>().0).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 3)).count();
        assert_eq!(far, 0);
        // land in the middle, sea in a corner, and a scale bar in another
        let pixel = |x: usize, y: usize| &rgb[(y * 700 + x) * 3..][..3];
        let [land, sea] = [Base::Land, Base::Ocean].map(|base| picture.style.rgba(picture.style.background(base)));
        assert_eq!((pixel(350, 550), pixel(690, 10)), (&land[..3], &sea[..3]));
        assert!((1074..1082).any(|y| pixel(60, y)[0] < 0x60), "a scale bar");
        assert!(matches!(picture.write(&path, 1, &mut |_| false), Err(Error::Cancelled)));
    }
}
