//! Names: letters chosen and placed by `cosmic-text` (joined letters, right to left, missing fonts), then drawn as shapes.

use crate::style::Size as StyleSize;
use cosmic_text::{fontdb, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as Slant, Weight, Wrap};
use kurbo::{Affine, BezPath};
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::sync::Arc;

macro_rules! font_files {
    ($($name:literal),*) => { [$(include_bytes!(concat!("../assets/fonts/", $name, ".ttf")).as_slice()),*] };
}

const NOTO: [&[u8]; 8] =
    font_files!["NotoSans-Regular", "NotoSans-Bold", "NotoSans-Italic", "NotoSans-BoldItalic", "NotoSerif-Regular", "NotoSerif-Bold", "NotoSerif-Italic", "NotoSerif-BoldItalic"];

/// The fonts names are drawn with. A font a style asks for and that is not here is replaced by the first one that was added.
#[derive(Clone, Default)]
pub struct Fonts {
    database: fontdb::Database,
    first: Option<String>,
}

impl Fonts {
    pub fn new() -> Fonts {
        Fonts::default()
    }

    /// Those landleft comes with, so that a world looks the same on every computer: Noto Sans and Noto Serif, for the
    /// Latin, Greek and Cyrillic alphabets. The system's are only used for what these lack.
    pub fn usual() -> Fonts {
        let mut fonts = Fonts::new();
        for file in NOTO {
            fonts.add(file.to_vec());
        }
        fonts.add_system();
        fonts
    }

    /// Adds a font file (TrueType, OpenType or a collection). False: it holds no font that can be read.
    pub fn add(&mut self, file: Vec<u8>) -> bool {
        let before = self.database.len();
        self.database.load_font_data(file);
        self.choose_first();
        self.database.len() > before
    }

    /// Adds those installed on this computer. The same world then has other names on another one.
    pub fn add_system(&mut self) {
        self.database.load_system_fonts();
        self.choose_first();
    }

    fn choose_first(&mut self) {
        if self.first.is_none() {
            // among a system's hundreds of fonts, one that is made for reading
            let usual = ["Noto Sans", "Segoe UI", "Helvetica Neue", "DejaVu Sans", "Liberation Sans", "Arial"];
            let families = self.families();
            self.first = usual.iter().map(|family| family.to_string()).find(|family| families.contains(family)).or_else(|| self.database.faces().next().map(|face| face.families[0].0.clone()));
        }
    }

    /// Names of the families, in alphabetical order.
    pub fn families(&self) -> Vec<String> {
        let mut families: Vec<String> = self.database.faces().filter_map(|face| Some(face.families.first()?.0.clone())).collect();
        families.sort();
        families.dedup();
        families
    }

    fn has(&self, family: &str) -> bool {
        self.database.faces().any(|face| face.families.iter().any(|name| name.0 == family))
    }
}

/// How a name is written, but for its size.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Hand {
    pub family: Arc<str>,
    pub bold: bool,
    pub italic: bool,
}

/// One letter, or several joined.
#[derive(Clone, Debug)]
pub(crate) struct Glyph {
    /// For a size of 1.
    pub outline: Arc<BezPath>,
    /// Left end on the line of writing, and width taken there.
    pub x: f64,
    pub y: f64,
    pub width: f64,
}

/// A text placed around (0, 0), its top left corner.
#[derive(Debug)]
pub(crate) struct Written {
    pub glyphs: Vec<Glyph>,
    pub size: f64,
    pub width: f64,
    pub height: f64,
}

impl Written {
    /// All the letters as one shape, moved by `at`.
    pub fn path(&self, at: Affine) -> BezPath {
        let mut path = BezPath::new();
        for glyph in &self.glyphs {
            add(&mut path, &glyph.outline, at * Affine::translate((glyph.x, glyph.y)) * Affine::scale(self.size));
        }
        path
    }
}

pub(crate) fn add(path: &mut BezPath, other: &BezPath, at: Affine) {
    path.extend(other.elements().iter().map(|&element| at * element));
}

/// Height of a line, for a size of 1.
const LINE: f64 = 1.15;
/// How far fonts without italics are slanted, as a tangent.
const SLANT: f64 = 0.2;
/// Names kept from one block to the next; a whole country has more, and a new block uses few of them.
const KEPT: usize = 20_000;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: String,
    hand: Hand,
    /// Bits of the size, the space between letters and the width.
    sizes: [u64; 3],
}

pub(crate) struct Writer {
    fonts: Fonts,
    system: FontSystem,
    outlines: HashMap<(fontdb::ID, u16, u16, bool), Arc<BezPath>>,
    written: HashMap<Key, Arc<Written>>,
}

impl Writer {
    pub fn new(fonts: &Fonts) -> Writer {
        let system = FontSystem::new_with_locale_and_db("en-US".to_string(), fonts.database.clone());
        Writer { fonts: fonts.clone(), system, outlines: HashMap::new(), written: HashMap::new() }
    }

    /// The first family that is there.
    pub fn family(&self, wanted: &[String]) -> Arc<str> {
        wanted.iter().find(|family| self.fonts.has(family)).or(self.fonts.first.as_ref()).map_or("", String::as_str).into()
    }

    /// Sizes in pixels. `wrap`: width after which the text takes another line; lines are centred.
    pub fn write(&mut self, text: &str, hand: &Hand, size: f64, spacing: f64, wrap: Option<f64>) -> Arc<Written> {
        let key = Key { text: text.to_string(), hand: hand.clone(), sizes: [size, spacing, wrap.unwrap_or(-1.0)].map(f64::to_bits) };
        if let Some(written) = self.written.get(&key) {
            return written.clone();
        }
        if self.written.len() >= KEPT {
            self.written.clear();
        }
        let written = Arc::new(self.shape(text, hand, size, spacing, wrap));
        self.written.insert(key, written.clone());
        written
    }

    fn shape(&mut self, text: &str, hand: &Hand, size: f64, spacing: f64, wrap: Option<f64>) -> Written {
        if self.system.db().is_empty() || size < 1.0 {
            return Written { glyphs: Vec::new(), size, width: 0.0, height: 0.0 };
        }
        let mut attributes = Attrs::new().family(Family::Name(&hand.family)).letter_spacing((spacing / size) as f32);
        if hand.bold {
            attributes = attributes.weight(Weight::BOLD);
        }
        if hand.italic {
            attributes = attributes.style(Slant::Italic);
        }
        let mut buffer = Buffer::new(&mut self.system, Metrics::new(size as f32, (size * LINE) as f32));
        buffer.set_wrap(Wrap::Word);
        buffer.set_size(wrap.map(|width| width as f32), None);
        buffer.set_text(text, &attributes, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        let lines: Vec<(f64, f64, Vec<_>)> = buffer.layout_runs().map(|run| (run.line_y as f64, run.line_w as f64, run.glyphs.to_vec())).collect();
        let width = lines.iter().map(|line| line.1).fold(0.0, f64::max);
        let height = lines.len() as f64 * size * LINE;
        let mut glyphs = Vec::new();
        for (y, line_width, line) in lines {
            // from the first letter rather than from the edge: right to left text starts at the right
            let start = line.iter().map(|glyph| glyph.x as f64).fold(f64::INFINITY, f64::min);
            let left = (width - line_width) / 2.0 - start;
            for glyph in line {
                glyphs.push(Glyph {
                    outline: self.outline(&glyph, hand.italic),
                    x: left + (glyph.x + glyph.x_offset * glyph.font_size) as f64,
                    y: y - (glyph.y_offset * glyph.font_size) as f64,
                    width: glyph.w as f64,
                });
            }
        }
        Written { glyphs, size, width, height }
    }

    fn outline(&mut self, glyph: &cosmic_text::LayoutGlyph, italic: bool) -> Arc<BezPath> {
        let face = self.system.db().face(glyph.font_id);
        let slanted = italic && face.is_some_and(|face| face.style == Slant::Normal);
        let index = face.map_or(0, |face| face.index);
        let key = (glyph.font_id, glyph.glyph_id, glyph.font_weight.0, slanted);
        if let Some(outline) = self.outlines.get(&key) {
            return outline.clone();
        }
        let mut pen = Pen::default();
        if let Some(font) = self.system.get_font(glyph.font_id, glyph.font_weight)
            && let Ok(font) = FontRef::from_index(font.data(), index)
            && let Some(outline) = font.outline_glyphs().get(GlyphId::new(glyph.glyph_id as u32))
        {
            let location = font.axes().location([("wght", glyph.font_weight.0 as f32)]);
            // a letter whose drawing is damaged is left out, not the map
            let _ = outline.draw(DrawSettings::unhinted(Size::new(1.0), &location), &mut pen);
        }
        if slanted {
            pen.0.apply_affine(Affine::new([1.0, 0.0, -SLANT, 1.0, 0.0, 0.0]));
        }
        let outline = Arc::new(pen.0);
        self.outlines.insert(key, outline.clone());
        outline
    }
}

/// Takes a glyph's outline, whose rows go up.
#[derive(Default)]
struct Pen(BezPath);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((x as f64, -y as f64));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((x as f64, -y as f64));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to((cx as f64, -cy as f64), (x as f64, -y as f64));
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.curve_to((ax as f64, -ay as f64), (bx as f64, -by as f64), (x as f64, -y as f64));
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}

impl StyleSize {
    /// A size for letters: rounded, so that few different ones are kept.
    pub(crate) fn of_text(&self, zoom: u8, pixels_per_metre: f64) -> f64 {
        (self.at(zoom, pixels_per_metre) * 4.0).round() / 4.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_without_fonts_has_no_names() {
        let mut writer = Writer::new(&Fonts::new());
        let hand = Hand { family: writer.family(&["Noto Sans".into()]), bold: false, italic: false };
        assert!(writer.write("Sète", &hand, 12.0, 0.0, None).glyphs.is_empty());
        assert!(!Fonts::new().add(b"not a font".to_vec()));
    }

    #[test]
    fn names_look_the_same_whatever_the_computer_has() {
        let mut only_ours = Fonts::new();
        assert!(NOTO.iter().all(|file| only_ours.add(file.to_vec())));
        assert_eq!(only_ours.families(), ["Noto Sans", "Noto Serif"]);
        let (mut here, mut elsewhere) = (Writer::new(&Fonts::usual()), Writer::new(&only_ours));
        let mut seen = Vec::new();
        for family in ["Noto Sans", "Noto Serif", "A font of someone else"] {
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                let hand = Hand { family: here.family(&[family.into()]), bold, italic };
                let [ours, theirs] = [&mut here, &mut elsewhere].map(|writer| writer.write("Sète, Αθήνα, Київ", &hand, 20.0, 0.0, None).path(Affine::IDENTITY).to_svg());
                assert_eq!(ours, theirs, "{family} {bold} {italic}");
                seen.push(ours);
            }
        }
        // eight different faces, and Noto Sans for what is missing
        assert_eq!(seen[..4], seen[8..]);
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 8);
    }

    #[test]
    fn names_are_shaped_wrapped_and_spaced() {
        let mut fonts = Fonts::new();
        fonts.add_system();
        if fonts.families().is_empty() {
            return;
        }
        let mut writer = Writer::new(&fonts);
        let hand = Hand { family: writer.family(&["No Such Font".into()]), bold: false, italic: true };
        let line = writer.write("Balaruc les Bains", &hand, 20.0, 0.0, None);
        assert!(line.width > 80.0 && line.height == 23.0 && line.glyphs.len() <= 17);
        let spaced = writer.write("Balaruc les Bains", &hand, 20.0, 3.0, None);
        assert!((spaced.width - line.width - 3.0 * line.glyphs.len() as f64).abs() < 4.0, "{} {}", spaced.width, line.width);
        let wrapped = writer.write("Balaruc les Bains", &hand, 20.0, 0.0, Some(line.width * 0.75));
        assert!(wrapped.height > 40.0 && wrapped.width < line.width * 0.76);
        // no letter leaves its box
        let bounds = kurbo::Shape::bounding_box(&wrapped.path(Affine::IDENTITY));
        assert!(bounds.x0 > -4.0 && bounds.x1 < wrapped.width + 5.0 && bounds.y0 > -4.0 && bounds.y1 < wrapped.height + 4.0, "{bounds:?}");
    }
}
