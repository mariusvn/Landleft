//! Symbols, from SVG files.
//!
//! Those of the program are named after their tag. A world has its own, `my/…`: their files come from anybody, so they are read with limits
//! (`read`), once, and kept as nothing but the outlines the map draws (`simplified`). What comes from a world, its file or its host, is
//! taken only in that form (`kept`). What one draws never changes.

use crate::format::{read_rgb, write_rgb};
use crate::list::Rgba;
use crate::style::Style;
use i18n::tr;
use kurbo::{Affine, BezPath, PathEl, PathSeg, Point, Stroke, StrokeOpts};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};
use store::{Db, Shape};
use usvg::roxmltree;
use usvg::tiny_skia_path::PathSegment;

static BUILT_IN: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/icons.rs"));

/// The names of the icons of a world begin with it.
pub const OWN: &str = "my/";
/// Bytes of a file.
pub const LARGEST_SVG: usize = 256 << 10;
/// Bytes of what a world keeps of it.
const LARGEST_KEPT: usize = 2 * LARGEST_SVG;
/// Letters of a name.
const LONGEST_NAME: usize = 40;
/// Pieces of outline, all together. Those of openstreetmap-carto have a hundred.
const MOST_PIECES: usize = 5_000;
/// Elements, and the texts between them.
const MOST_NODES: u32 = 4_000;
/// Attributes of an element.
const MOST_ATTRIBUTES: usize = 5_000;
/// Elements inside each other.
const DEEPEST: usize = 100;
/// Colours of a gradient.
const MOST_STOPS: usize = 200;
/// Bytes of an attribute, but for outlines.
const LONGEST_VALUE: usize = 2_000;
/// Bytes of attributes, again for each time they are drawn again, with `AN_ELEMENT` for each element.
const MOST_READ: usize = 6_000_000;
const AN_ELEMENT: usize = 200;
/// Bytes of the properties that style sheets give to elements, once for each of them.
const MOST_STYLING: usize = 100_000_000;
/// Bytes that the abbreviations of a file (`<!ENTITY`) can make.
const LARGEST_TEXT: usize = 1 << 20;
/// How far from the picture something may be, and how wide a stroke, in sides of the picture.
const FARTHEST: f64 = 100.0;
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
/// The elements that the drawing depends on.
const ELEMENTS: [&str; 18] = [
    "svg", "g", "defs", "symbol", "use", "a", "switch", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "linearGradient", "radialGradient", "stop", "style",
];
/// Their attributes, with `id`, `class`, `style` and `href`.
const ATTRIBUTES: [&str; 27] = [
    "d", "points", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "fx", "fy", "fr", "width", "height", "viewBox", "preserveAspectRatio", "offset", "gradientUnits",
    "gradientTransform", "spreadMethod", "requiredExtensions", "requiredFeatures", "systemLanguage",
];
/// The attributes that can also be in a style sheet.
const PROPERTIES: [&str; 15] = [
    "fill", "fill-opacity", "fill-rule", "stroke", "stroke-width", "stroke-opacity", "color", "stop-color", "stop-opacity", "display", "overflow", "font-size", "transform",
    "transform-origin", "background-color",
];
/// How a file made by `write` begins.
const HEAD: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\">\n";

/// Outlines around the centre of the icon, for a side of 1.
#[derive(Debug)]
pub(crate) struct Drawing(pub Vec<(BezPath, Rgba, bool)>);

#[derive(Debug)]
struct Entry {
    svg: Arc<[u8]>,
    read: fn(&[u8]) -> Option<Drawing>,
    drawing: OnceLock<Option<Arc<Drawing>>>,
    /// See `Icons::picture`.
    word: OnceLock<String>,
}

impl Entry {
    fn new(svg: impl Into<Arc<[u8]>>, read: fn(&[u8]) -> Option<Drawing>) -> Arc<Entry> {
        Arc::new(Entry { svg: svg.into(), read, drawing: OnceLock::new(), word: OnceLock::new() })
    }

    fn drawing(&self) -> Option<Arc<Drawing>> {
        self.drawing.get_or_init(|| (self.read)(&self.svg).map(Arc::new)).clone()
    }
}

type Entries = BTreeMap<String, Arc<Entry>>;

/// Read once for the whole program.
static OF_THE_PROGRAM: LazyLock<Arc<Entries>> = LazyLock::new(|| Arc::new(BUILT_IN.iter().map(|(name, svg)| (name.to_string(), Entry::new(*svg, |svg| read(svg).ok()))).collect()));

/// The icons a style can name. Copies share what was already read, and the icons of the world: one that comes is there for all of them.
#[derive(Clone, Debug)]
pub struct Icons {
    named: Arc<Entries>,
    own: Arc<RwLock<Entries>>,
}

impl Default for Icons {
    /// Those of openstreetmap-carto, named after their tag (`amenity/cafe`), and simple shapes (`shape/arrow`).
    fn default() -> Icons {
        Icons { named: OF_THE_PROGRAM.clone(), own: Arc::default() }
    }
}

/// Among several tags with an icon, the first of these keys gives it; the others follow in the order of the tags.
pub(crate) const KEYS: [&str; 9] = ["amenity", "shop", "tourism", "historic", "leisure", "natural", "man_made", "office", "highway"];

/// Values drawn with the icon of another one.
pub(crate) const ALIASES: [(&str, &str); 16] = [
    ("shop/books", "amenity/library"),
    ("shop/wine", "shop/alcohol"),
    ("shop/pastry", "shop/confectionery"),
    ("shop/chocolate", "shop/confectionery"),
    ("shop/doityourself", "shop/diy"),
    ("shop/hardware", "shop/diy"),
    ("shop/cosmetics", "shop/perfumery"),
    ("shop/boutique", "shop/clothes"),
    ("shop/kiosk", "shop/newsagent"),
    ("shop/mall", "shop/department_store"),
    ("shop/farm", "shop/greengrocer"),
    ("amenity/food_court", "amenity/restaurant"),
    ("leisure/fitness_station", "leisure/fitness_centre"),
    ("leisure/sports_centre", "leisure/fitness_centre"),
    ("tourism/gallery", "shop/art"),
    ("tourism/information", "information/office"),
];

impl Icons {
    /// Those of the program and those of a world.
    pub fn of(world: &Db) -> store::Result<Icons> {
        let icons = Icons::default();
        icons.learn(world)?;
        Ok(icons)
    }

    /// Takes those of the world that are not here yet, and gives their names. Costs nothing when there is none.
    pub fn learn(&self, world: &Db) -> store::Result<Vec<String>> {
        let mut learned = Vec::new();
        for name in world.icon_names()? {
            if !self.has(&name)
                && let Some(svg) = world.icon(&name)?
            {
                self.add_own(&name, &svg);
                learned.push(name);
            }
        }
        Ok(learned)
    }

    /// One of a world, unless its name is there already. It is read when it is drawn; one that `simplified` did not make draws nothing.
    pub fn add_own(&self, name: &str, svg: &str) {
        self.own.write().unwrap_or_else(PoisonError::into_inner).entry(name.to_string()).or_insert_with(|| Entry::new(svg.as_bytes(), kept));
    }

    /// Adds an icon to those of the program, or replaces the one of this name. One named `key/value` is found by the tag. Fails if the
    /// picture cannot be read.
    pub fn add(&mut self, name: &str, svg: Vec<u8>) -> Result<(), String> {
        let drawing = OnceLock::from(Some(Arc::new(read(&svg)?)));
        Arc::make_mut(&mut self.named).insert(name.to_string(), Arc::new(Entry { svg: svg.into(), read: |svg| read(svg).ok(), drawing, word: OnceLock::new() }));
        Ok(())
    }

    /// Those of the program, in alphabetical order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.named.keys().map(String::as_str)
    }

    fn entry(&self, name: &str) -> Option<Arc<Entry>> {
        if name.starts_with(OWN) { self.own.read().unwrap_or_else(PoisonError::into_inner).get(name).cloned() } else { self.named.get(name).cloned() }
    }

    pub fn has(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    pub fn svg(&self, name: &str) -> Option<Arc<[u8]>> {
        Some(self.entry(name)?.svg.clone())
    }

    /// An SVG file to show it in the window, and a word that no other picture has, also in another world. None for one of a world that the map
    /// cannot draw: another reader could find something else in it.
    pub fn picture(&self, name: &str) -> Option<(String, Arc<[u8]>)> {
        let entry = self.entry(name)?;
        if !name.starts_with(OWN) {
            return Some((name.to_string(), entry.svg.clone()));
        }
        entry.drawing()?;
        let word = entry.word.get_or_init(|| {
            let mut hasher = DefaultHasher::new();
            entry.svg.hash(&mut hasher);
            format!("{name}-{:016x}", hasher.finish())
        });
        Some((word.clone(), entry.svg.clone()))
    }

    /// The icons of a world that a style uses, by name, with their files. One that is not here, or that cannot be drawn, is left out.
    pub fn drawings_of(&self, style: &Style) -> Vec<(String, String)> {
        let used: BTreeMap<&str, Arc<[u8]>> = style.own_icons().filter_map(|name| self.get(name).and(self.svg(name)).map(|svg| (name, svg))).collect();
        used.into_iter().map(|(name, svg)| (name.to_string(), String::from_utf8_lossy(&svg).into_owned())).collect()
    }

    pub(crate) fn get(&self, name: &str) -> Option<Arc<Drawing>> {
        self.entry(name)?.drawing()
    }

    /// The icon named after a tag of the shape. Never one of the world: what is drawn would change when it comes.
    pub(crate) fn of_shape(&self, shape: &Shape) -> Option<Arc<Drawing>> {
        let of_program = |name: &str| self.named.get(name)?.drawing();
        let of_tag = |key: &str, value: &str| {
            let name = format!("{key}/{value}");
            of_program(&name).or_else(|| of_program(ALIASES.iter().find(|alias| alias.0 == name)?.1))
        };
        if shape.tag("amenity") == Some("place_of_worship")
            && let Some(icon) = shape.tag("religion").and_then(|religion| of_tag("religion", religion))
        {
            return Some(icon);
        }
        let first = KEYS.iter().find_map(|key| of_tag(key, shape.tag(key)?));
        let own = first.or_else(|| shape.tags.iter().filter(|tag| tag.0 != "religion").find_map(|(key, value)| of_tag(key, value)));
        own.or_else(|| shape.models.iter().find_map(|(_, model)| of_tag(&model.0, &model.1)))
    }
}

/// The name an icon of a world gets after its file: one that the text of a style can hold, `my/old-mill`.
pub fn icon_name(file_name: &str) -> String {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.len().checked_sub(4).and_then(|end| name.split_at_checked(end)).filter(|(_, ending)| ending.eq_ignore_ascii_case(".svg")).map_or(name, |(name, _)| name);
    let word: String = name.to_lowercase().chars().take(LONGEST_NAME).map(|c| if c.is_alphanumeric() || c == '_' { c } else { '-' }).collect();
    let word = word.trim_matches('-');
    format!("{OWN}{}", if word.is_empty() { "icon" } else { word })
}

/// What a world keeps of a file: the outlines and the colours the map draws, and nothing else that could be in it, such as where it was on
/// somebody's disk. What it made stays as it is. Fails with what is wrong, in simple words. May take a second or two: never on the thread of a
/// window, nor while others wait for the world.
pub fn simplified(svg: &[u8]) -> Result<String, String> {
    if kept(svg).is_some() {
        return Ok(String::from_utf8_lossy(svg).into_owned());
    }
    if svg.len() > LARGEST_SVG {
        return Err(tr!("this file is too large for an icon: {size} KB at most", size = LARGEST_SVG >> 10));
    }
    let made = write(&read(svg)?);
    if made.len() > LARGEST_KEPT { Err(too_detailed()) } else { Ok(made) }
}

/// In a square of 100, with three decimals: a hundredth of a pixel on the largest icons. `kept` reads it.
fn write(drawing: &Drawing) -> String {
    let mut svg = String::from(HEAD);
    let point = |p: &Point| [p.x, p.y].map(|axis| (((axis + 0.5) * 100_000.0).round() / 1000.0).to_string()).join(" ");
    for (outline, [r, g, b, opacity], is_even_odd) in &drawing.0 {
        svg += &format!("  <path fill=\"{}\"", write_rgb([*r, *g, *b]));
        if *opacity < 255 {
            svg += &format!(" fill-opacity=\"{}\"", (*opacity as f64 / 2.55).round() / 100.0);
        }
        if *is_even_odd {
            svg += " fill-rule=\"evenodd\"";
        }
        let piece = |element: &PathEl| match element {
            PathEl::MoveTo(p) => format!("M{}", point(p)),
            PathEl::LineTo(p) => format!("L{}", point(p)),
            PathEl::QuadTo(a, p) => format!("Q{} {}", point(a), point(p)),
            PathEl::CurveTo(a, b, p) => format!("C{} {} {}", point(a), point(b), point(p)),
            PathEl::ClosePath => "Z".to_string(),
        };
        svg += &format!(" d=\"{}\"/>\n", outline.elements().iter().map(piece).collect::<String>());
    }
    svg + "</svg>"
}

/// What `write` made, and nothing else: a reader of SVG files can be made to work for hours, this one takes the time to go through the text.
fn kept(svg: &[u8]) -> Option<Drawing> {
    if svg.len() > LARGEST_KEPT {
        return None;
    }
    let text = std::str::from_utf8(svg).ok()?.strip_prefix(HEAD)?.strip_suffix("</svg>")?;
    let (mut paths, mut left) = (Vec::new(), MOST_PIECES);
    for line in text.lines() {
        let (colour, line) = line.strip_prefix("  <path fill=\"")?.split_once('"')?;
        let [r, g, b] = read_rgb(colour)?;
        let (opacity, line) = match line.strip_prefix(" fill-opacity=\"") {
            Some(rest) => rest.split_once('"')?,
            None => ("1", line),
        };
        let opacity = (opacity.parse::<f64>().ok()? * 255.0).round() as u8;
        let after_rule = line.strip_prefix(" fill-rule=\"evenodd\"");
        let outline = outline_of(after_rule.unwrap_or(line).strip_prefix(" d=\"")?.strip_suffix("\"/>")?, &mut left)?;
        if !outline.elements().is_empty() {
            paths.push((outline, [r, g, b, opacity], after_rule.is_some()));
        }
    }
    (!paths.is_empty()).then_some(Drawing(paths))
}

/// `left`: the pieces that may still come.
fn outline_of(text: &str, left: &mut usize) -> Option<BezPath> {
    let axis = |number: &str| number.parse::<f64>().ok().map(|number| number / 100.0 - 0.5).filter(|axis| axis.abs() <= 2.0 * FARTHEST);
    let (mut outline, mut rest, mut is_open) = (BezPath::new(), text, false);
    while let Some(letter) = rest.chars().next() {
        *left = left.checked_sub(1)?;
        let numbers = &rest[letter.len_utf8()..];
        let end = numbers.find(|c: char| c.is_ascii_uppercase()).unwrap_or(numbers.len());
        let axes = if end == 0 { Vec::new() } else { numbers[..end].split(' ').map(axis).collect::<Option<Vec<f64>>>()? };
        let points: Vec<Point> = axes.chunks_exact(2).map(|axes| Point::new(axes[0], axes[1])).collect();
        if points.len() * 2 != axes.len() {
            return None;
        }
        match (letter, points.as_slice()) {
            ('M', &[p]) => outline.move_to(p),
            ('L', &[p]) if is_open => outline.line_to(p),
            ('Q', &[a, p]) if is_open => outline.quad_to(a, p),
            ('C', &[a, b, p]) if is_open => outline.curve_to(a, b, p),
            ('Z', &[]) if is_open => outline.close_path(),
            _ => return None,
        }
        (is_open, rest) = (letter != 'Z', &numbers[end..]);
    }
    Some(outline)
}

fn not_a_picture() -> String {
    tr!("this is not an SVG picture, or it is damaged").to_string()
}

fn too_detailed() -> String {
    tr!("this picture is too detailed for an icon: simplify it first").to_string()
}

fn too_far() -> String {
    tr!("a part of this picture is far outside of its page: remove it first").to_string()
}

/// Abbreviations that hold a long text, or each other, could take all the memory there is. Those of Illustrator are a few addresses.
fn check_entities(text: &str) -> Result<(), String> {
    if text.matches("<!ENTITY").count() > 1_000 {
        return Err(too_detailed());
    }
    let value = |(at, _): (usize, &str)| {
        let rest = &text[at..];
        let start = rest.find(['"', '\''])?;
        rest[start + 1..].split(&rest[start..=start]).next()
    };
    let (mut longest, mut most_nested) = (0_usize, 1_usize);
    for value in text.match_indices("<!ENTITY").filter_map(value) {
        longest = longest.max(value.len());
        if value.contains('&') {
            // what roxmltree allows inside one
            most_nested = 256;
        }
    }
    if text.matches('&').count() * longest * most_nested > LARGEST_TEXT { Err(too_detailed()) } else { Ok(()) }
}

fn drawn_again() -> String {
    tr!("this picture draws some of its parts several times (clones, patterns, markers): turn them into paths first").to_string()
}

fn style_sheet_too_complicated() -> String {
    tr!("the style sheet of this picture is too complicated: turn it into attributes first").to_string()
}

fn is_of_name(c: char) -> bool {
    c.is_alphanumeric() || "-_.:".contains(c)
}

/// An id, or what names one (`#a`, `'#a'`): always written this way, so that what is counted is what usvg finds.
fn name_of(text: &str) -> String {
    let name = text.trim_matches(|c: char| c.is_whitespace() || "'\"".contains(c));
    name.strip_prefix('#').unwrap_or(name).trim().chars().map(|c| if is_of_name(c) { c } else { '_' }).collect()
}

/// A colour, or the name of a gradient.
fn paint_of(value: &str) -> String {
    match value.trim().strip_prefix("url(").and_then(|rest| rest.split_once(')')) {
        Some((name, otherwise)) => format!("url(#{}){otherwise}", name_of(name)),
        None => value.to_string(),
    }
}

fn without_comments(css: &str) -> String {
    let mut parts = css.split("/*");
    let first = parts.next().unwrap_or_default();
    std::iter::once(first).chain(parts.map(|part| part.split_once("*/").map_or("", |(_, rest)| rest))).collect()
}

/// Of `fill:red;filter:url(#a)`, what is in `PROPERTIES`. Nothing in it can hide what follows it.
fn properties_of(css: &str) -> String {
    let is_plain = |value: &str| {
        let is_closed = value.split('(').enumerate().all(|(at, part)| part.matches(')').count() == usize::from(at > 0));
        is_closed && value.len() <= LONGEST_VALUE && value.chars().all(|c| is_of_name(c) || c.is_whitespace() || "#,%()+!/".contains(c))
    };
    let property = |declaration: &str| {
        let (name, value) = declaration.split_once(':')?;
        let (name, value) = (name.trim(), paint_of(value.trim()));
        (PROPERTIES.contains(&name) && is_plain(&value)).then(|| format!("{name}:{value};"))
    };
    without_comments(css).split(';').filter_map(property).collect()
}

/// A picture with only what the map draws, for usvg: clip paths, masks, filters, texts and images do not matter here, and each of them can
/// keep usvg busy for years, or make it leave out what they are for.
#[derive(Default)]
struct Plain {
    svg: String,
    names: HashSet<String>,
    selectors: usize,
    /// Bytes that style sheets give to an element that all their rules are for.
    given: usize,
    longest_class: usize,
}

impl Plain {
    fn add(&mut self, node: roxmltree::Node, depth: usize) -> Result<(), String> {
        let name = node.tag_name().name();
        let is_svg = matches!(node.tag_name().namespace(), None | Some(SVG_NAMESPACE));
        let kept_as = match name {
            // something else may draw again a part of it
            "clipPath" | "mask" => "defs",
            _ => name,
        };
        if !is_svg || !ELEMENTS.contains(&kept_as) {
            return Ok(());
        }
        // each element painted with a gradient gets its own copy of the stops
        if depth > DEEPEST || name.ends_with("Gradient") && node.children().filter(|child| child.is_element()).count() > MOST_STOPS {
            return Err(too_detailed());
        }
        if name == "style" {
            return self.add_style_sheet(node);
        }
        self.svg += &format!("<{kept_as}");
        if depth == 0 {
            self.svg += &format!(" xmlns=\"{SVG_NAMESPACE}\"");
        }
        if kept_as == name {
            self.add_attributes(node)?;
        }
        self.svg.push('>');
        for child in node.children() {
            self.add(child, depth + 1)?;
        }
        self.svg += &format!("</{kept_as}>");
        Ok(())
    }

    fn add_attributes(&mut self, node: roxmltree::Node) -> Result<(), String> {
        let is_link = ["use", "linearGradient", "radialGradient"].contains(&node.tag_name().name());
        let has_plain_href = node.attributes().any(|attribute| attribute.name() == "href" && attribute.namespace().is_none());
        for attribute in node.attributes() {
            let (name, value) = (attribute.name(), attribute.value());
            let value = match (name, attribute.namespace()) {
                ("href", None) if is_link => format!("#{}", name_of(value)),
                ("href", Some(XLINK_NAMESPACE)) if is_link && !has_plain_href => format!("#{}", name_of(value)),
                (_, Some(_)) => continue,
                ("id", None) => {
                    let id = name_of(value);
                    // the first one keeps the name
                    if id.is_empty() || !self.names.insert(id.clone()) {
                        continue;
                    }
                    id
                }
                ("class", None) => {
                    self.longest_class = self.longest_class.max(value.len());
                    value.to_string()
                }
                ("style", None) => properties_of(value),
                ("fill" | "stroke", None) => paint_of(value),
                _ if ATTRIBUTES.contains(&name) || PROPERTIES.contains(&name) => value.to_string(),
                _ => continue,
            };
            // what a group says is read again for all it holds
            if value.len() > LONGEST_VALUE && !["d", "points"].contains(&name) {
                return Err(too_detailed());
            }
            self.svg += &format!(" {name}=\"{}\"", value.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;"));
        }
        Ok(())
    }

    /// Each rule is tried on each element. A selector that looks at what is around the element (`g g g path`) can take centuries: only the
    /// simple ones that drawing programs write are taken (`.st0,.st1{…}`).
    fn add_style_sheet(&mut self, node: roxmltree::Node) -> Result<(), String> {
        let is_other = |attribute: roxmltree::Attribute| attribute.name() == "type" && !["", "text/css"].contains(&attribute.value().to_ascii_lowercase().as_str());
        if node.attributes().any(is_other) {
            return Ok(());
        }
        let is_simple = |selector: &str| selector.trim().chars().all(|c| is_of_name(c) || "#*".contains(c));
        let css: String = node.children().filter(|child| child.is_text()).filter_map(|child| child.text()).collect();
        let css = without_comments(&css);
        let mut rest = css.as_str();
        self.svg += "<style>";
        while let Some((names, after)) = rest.split_once('{') {
            let (properties, after) = after.split_once('}').filter(|(properties, _)| !properties.contains('{')).ok_or_else(style_sheet_too_complicated)?;
            rest = after;
            let properties = properties_of(properties);
            if properties.is_empty() {
                continue;
            }
            if !names.split(',').all(is_simple) {
                return Err(style_sheet_too_complicated());
            }
            let count = names.split(',').count();
            // each part is compared with every element: `.a.a.a` is three
            self.selectors += names.split(|c: char| ".#:*,".contains(c)).count();
            self.given += count * properties.len();
            self.svg += &format!("{names}{{{properties}}}");
        }
        self.svg += "</style>";
        if rest.trim().is_empty() { Ok(()) } else { Err(style_sheet_too_complicated()) }
    }
}

/// A pattern or the end of a line that something names would be missing from the drawing.
fn check_named(document: &roxmltree::Document) -> Result<(), String> {
    let missing = document.descendants().filter(|node| ["marker", "pattern"].contains(&node.tag_name().name()));
    let missing: HashSet<String> = missing.flat_map(|node| node.attributes()).filter(|attribute| attribute.name() == "id").map(|attribute| name_of(attribute.value())).collect();
    let is_named = |text: &str| text.split("url(").skip(1).filter_map(|rest| rest.split(')').next()).any(|name| missing.contains(&name_of(name)));
    let mut texts = document.descendants().filter(|node| node.is_text()).filter_map(|node| node.text());
    let mut values = document.descendants().flat_map(|node| node.attributes()).map(|attribute| attribute.value());
    if !missing.is_empty() && (texts.any(is_named) || values.any(is_named)) { Err(drawn_again()) } else { Ok(()) }
}

/// Takes off `left` what usvg will read, with what is drawn again somewhere else. None: too much, or it holds itself.
fn spend(node: roxmltree::Node, named: &HashMap<&str, roxmltree::Node>, depth: usize, left: &mut usize) -> Option<()> {
    *left = left.checked_sub(AN_ELEMENT + node.attributes().map(|attribute| attribute.value().len()).sum::<usize>())?;
    if depth > DEEPEST {
        return None;
    }
    if let Some(again) = node.attribute("href").and_then(|name| named.get(name.trim_start_matches('#'))) {
        spend(*again, named, depth + 1, left)?;
    }
    node.children().filter(|child| child.is_element()).try_for_each(|child| spend(child, named, depth + 1, left))
}

/// Whatever the file says, nothing outside of it is read, and this ends soon.
fn read(svg: &[u8]) -> Result<Drawing, String> {
    let text = std::str::from_utf8(svg).map_err(|_| not_a_picture())?;
    check_entities(text)?;
    // each attribute is compared with all those before it
    if text.split('<').any(|tag| tag.matches('=').count() > MOST_ATTRIBUTES) {
        return Err(too_detailed());
    }
    let options = roxmltree::ParsingOptions { allow_dtd: true, nodes_limit: MOST_NODES, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(text, options).map_err(|problem| if matches!(problem, roxmltree::Error::NodesLimitReached) { too_detailed() } else { not_a_picture() })?;
    if document.root_element().tag_name().name() != "svg" {
        return Err(not_a_picture());
    }
    check_named(&document)?;
    let mut plain = Plain::default();
    plain.add(document.root_element(), 0)?;
    let document = roxmltree::Document::parse(&plain.svg).map_err(|_| not_a_picture())?;
    let named: HashMap<&str, roxmltree::Node> = document.descendants().filter_map(|node| Some((node.attribute("id")?, node))).collect();
    let mut left = MOST_READ;
    if spend(document.root_element(), &named, 0, &mut left).is_none() {
        return Err(if document.descendants().any(|node| node.tag_name().name() == "use") { drawn_again() } else { too_detailed() });
    }
    let elements = (MOST_READ - left) / AN_ELEMENT;
    if (plain.given + plain.selectors * plain.longest_class) * elements.max(100) > MOST_STYLING {
        return Err(style_sheet_too_complicated());
    }
    let options = usvg::Options { max_depth: DEEPEST as u32, ..Default::default() };
    let tree = usvg::Tree::from_xmltree(&document, &options, &usvg::Resolvers::default()).map_err(|_| not_a_picture())?;
    let (width, height) = (tree.size().width() as f64, tree.size().height() as f64);
    let side = width.max(height);
    let (mut paths, mut left) = (Vec::new(), MOST_PIECES);
    walk(tree.root(), side, &mut paths, &mut left)?;
    let to_unit = Affine::scale(1.0 / side) * Affine::translate((-width / 2.0, -height / 2.0));
    for (path, _, _) in &mut paths {
        path.apply_affine(to_unit);
    }
    if paths.is_empty() { Err(tr!("nothing to draw in this picture").to_string()) } else { Ok(Drawing(paths)) }
}

/// Red, green, blue, opacity.
fn colour_of(paint: &usvg::Paint, opacity: usvg::Opacity) -> Rgba {
    let mean = |stops: &[usvg::Stop]| {
        let part = |part: fn(&usvg::Stop) -> f32| (stops.iter().map(part).sum::<f32>() / stops.len().max(1) as f32).round() as u8;
        [part(|stop| stop.color().red.into()), part(|stop| stop.color().green.into()), part(|stop| stop.color().blue.into()), part(|stop| stop.opacity().get() * 255.0)]
    };
    // shortcut: a gradient becomes one colour in between, a pattern grey, until someone's icons need them
    let [r, g, b, a] = match paint {
        usvg::Paint::Color(colour) => [colour.red, colour.green, colour.blue, 255],
        usvg::Paint::LinearGradient(gradient) => mean(gradient.stops()),
        usvg::Paint::RadialGradient(gradient) => mean(gradient.stops()),
        usvg::Paint::Pattern(_) => [0x80, 0x80, 0x80, 255],
    };
    [r, g, b, (a as f32 * opacity.get()).round() as u8]
}

/// `side`: of the picture. `left`: the pieces that may still come.
fn walk(group: &usvg::Group, side: f64, paths: &mut Vec<(BezPath, Rgba, bool)>, left: &mut usize) -> Result<(), String> {
    let count = |outline: &BezPath, left: &mut usize| -> Result<(), String> {
        *left = left.checked_sub(outline.elements().len()).ok_or_else(too_detailed)?;
        Ok(())
    };
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => walk(group, side, paths, left)?,
            usvg::Node::Path(path) => {
                let Some(outline) = path.data().clone().transform(path.abs_transform()) else { continue };
                let outline = bezier(&outline);
                count(&outline, left)?;
                let bounds = outline.control_box();
                if [bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().any(|axis| axis.abs() > FARTHEST * side) {
                    return Err(too_far());
                }
                if let Some(fill) = path.fill() {
                    paths.push((outline.clone(), colour_of(fill.paint(), fill.opacity()), fill.rule() == usvg::FillRule::EvenOdd));
                }
                if let Some(stroke) = path.stroke() {
                    let transform = path.abs_transform();
                    let width = stroke.width().get() as f64 * (transform.sx * transform.sy - transform.kx * transform.ky).abs().sqrt() as f64;
                    if !width.is_finite() || width > FARTHEST * side {
                        return Err(too_far());
                    }
                    // how far the outline may be from the edge: as fine for a picture of 1 pixel as for one of 1000, or of a million
                    let finest = (side / 500.0).min(0.02).max(side / 50_000.0);
                    let (style, options) = (Stroke::new(width), StrokeOpts::default());
                    // one curve can become thousands of pieces: each is tried alone, before all of them are in memory together. Alone it has
                    // two ends, which come on top of what it has in the whole
                    let mut spare = 10 * MOST_PIECES;
                    for curve in outline.segments().filter(|segment| !matches!(segment, PathSeg::Line(_))) {
                        let edge = kurbo::stroke(kurbo::Shape::path_elements(&curve, finest), &style, &options, finest);
                        spare = spare.checked_sub(edge.elements().len()).ok_or_else(too_detailed)?;
                    }
                    let edge = kurbo::stroke(&outline, &style, &options, finest);
                    count(&edge, left)?;
                    if !edge.elements().is_empty() {
                        paths.push((edge, colour_of(stroke.paint(), stroke.opacity()), false));
                    }
                }
            }
            // a map symbol holds no picture and no text
            _ => {}
        }
    }
    Ok(())
}

fn bezier(path: &usvg::tiny_skia_path::Path) -> BezPath {
    let point = |p: usvg::tiny_skia_path::Point| Point::new(p.x as f64, p.y as f64);
    let mut made = BezPath::new();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => made.move_to(point(p)),
            PathSegment::LineTo(p) => made.line_to(point(p)),
            PathSegment::QuadTo(a, p) => made.quad_to(point(a), point(p)),
            PathSegment::CubicTo(a, b, p) => made.curve_to(point(a), point(b), point(p)),
            PathSegment::Close => made.close_path(),
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape as _;
    use store::{Geometry, Kind};

    #[test]
    fn every_built_in_icon_can_be_drawn() {
        let icons = Icons::default();
        assert!(icons.names().count() > 200);
        for name in icons.names() {
            let drawing = icons.get(name).unwrap_or_else(|| panic!("{name} cannot be read"));
            let bounds = drawing.0.iter().map(|path| path.0.bounding_box()).reduce(|a, b| a.union(b)).unwrap();
            assert!(bounds.width().max(bounds.height()) > 0.3 && bounds.abs().x1 < 0.8 && bounds.y1 < 0.8, "{name}: {bounds:?}");
        }
        for (alias, name) in ALIASES {
            assert!(icons.get(name).is_some() || icons.get(alias).is_some(), "{alias} -> {name}");
        }
    }

    #[test]
    fn a_shape_finds_its_icon_by_its_tags() {
        let mut icons = Icons::default();
        let shape = |tags: &[(&str, &str)]| Shape { kind: Kind::Node, id: 1, geometry: Geometry::Point, tags: tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect(), models: vec![], parts: vec![vec![[0, 0]]] };
        let same = |icons: &Icons, tags: &[(&str, &str)], name: &str| Arc::ptr_eq(&icons.of_shape(&shape(tags)).unwrap(), &icons.get(name).unwrap());
        assert!(same(&icons, &[("name", "x"), ("shop", "bakery")], "shop/bakery"));
        assert!(same(&icons, &[("religion", "muslim"), ("amenity", "place_of_worship")], "religion/muslim"));
        assert!(icons.of_shape(&shape(&[("amenity", "school"), ("religion", "christian")])).is_none());
        // a world's own
        icons.add("spell/fire", b"<svg xmlns='http://www.w3.org/2000/svg' width='8' height='4'><path fill='#ff0000' d='M0 0h8v4z'/></svg>".to_vec()).unwrap();
        assert!(same(&icons, &[("spell", "fire")], "spell/fire"));
        let drawing = icons.get("spell/fire").unwrap();
        assert_eq!((drawing.0[0].1, drawing.0[0].0.bounding_box()), ([255, 0, 0, 255], kurbo::Rect::new(-0.5, -0.25, 0.5, 0.25)));
        assert!(icons.add("bad", b"nothing".to_vec()).is_err());
        // but what is drawn does not change with those that somebody adds by hand
        let castle = "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='4'><path d='M0 0h8v4z'/></svg>";
        icons.add_own("my/castle", &simplified(castle.as_bytes()).unwrap());
        // one that a hostile host sends as it is
        icons.add_own("my/raw", castle);
        assert!(icons.get("my/raw").is_none() && icons.picture("my/raw").is_none());
        assert!(icons.clone().get("my/castle").is_some() && icons.of_shape(&shape(&[("my", "castle")])).is_none());
    }

    #[test]
    fn what_a_world_keeps_of_a_file_draws_the_same() {
        let svg = |inside: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' viewBox='0 0 20 10'>{inside}</svg>");
        let kept = simplified(svg("<!-- C:/Users/me --><g transform='scale(2)'><path fill='#ff8000' fill-opacity='.5' fill-rule='evenodd' d='M0 0H5V5Zm1 1h1v1z'/></g><path stroke='#00f' stroke-width='2' d='M5 5h9'/>").as_bytes()).unwrap();
        assert!(kept.contains("fill=\"#ff8000\" fill-opacity=\"0.5\" fill-rule=\"evenodd\"") && !kept.contains("Users"), "{kept}");
        let [before, after] = [svg("<path fill='#ff8000' d='M0 0H10V10Z'/>"), simplified(svg("<path fill='#ff8000' d='M0 0H10V10Z'/>").as_bytes()).unwrap()].map(|svg| read(svg.as_bytes()).unwrap());
        assert_eq!(after.0[0].1, before.0[0].1);
        let [before, after] = [before, after].map(|drawing| drawing.0[0].0.bounding_box());
        assert!((before.x0 - after.x0).abs() + (before.y0 - after.y0).abs() + (before.x1 - after.x1).abs() + (before.y1 - after.y1).abs() < 1e-4, "{before:?} {after:?}");
        // the reader of these files finds what the one of all files finds
        let [mine, usual] = [super::kept(kept.as_bytes()).unwrap(), read(kept.as_bytes()).unwrap()];
        assert_eq!(mine.0.len(), usual.0.len());
        for (mine, usual) in mine.0.iter().zip(&usual.0) {
            assert_eq!((mine.1, mine.2, mine.0.elements().len()), (usual.1, usual.2, usual.0.elements().len()));
            let [mine, usual] = [mine, usual].map(|path| path.0.bounding_box());
            assert!((mine.x0 - usual.x0).abs() + (mine.y0 - usual.y0).abs() + (mine.x1 - usual.x1).abs() + (mine.y1 - usual.y1).abs() < 1e-4, "{mine:?} {usual:?}");
        }
        assert_eq!(simplified(kept.as_bytes()), Ok(kept.clone()));
        for other in [kept.replace("viewBox", "id='a' viewBox"), kept.replace("  <path", "  <!-- --><path"), kept.replacen('M', "L", 1), kept.replacen('M', "M1e9 ", 1)] {
            assert!(super::kept(other.as_bytes()).is_none(), "{other}");
        }
        // one colour in between
        let gradient = "<linearGradient id='g'><stop stop-color='#000'/><stop offset='1' stop-color='#fff'/></linearGradient><path fill='url(#g)' d='M0 0h9v9z'/>";
        assert!(simplified(svg(gradient).as_bytes()).unwrap().contains("#808080"));
        assert_eq!(["Old Mill.SVG", "C:\\a\\Château d'eau.svg", "my/castle", ".svg", "é"].map(icon_name), ["my/old-mill", "my/château-d-eau", "my/castle", "my/icon", "my/é"]);
    }

    #[test]
    fn a_file_that_would_do_harm_is_refused() {
        let svg = |inside: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' viewBox='0 0 9 9'>{inside}</svg>");
        // each level draws the one before ten times
        let level = |level: usize| format!("<g id='l{level}'>{}</g>", format!("<use xlink:href='#l{}'/>", level - 1).repeat(10));
        let bomb = svg(&format!("<path id='l0' d='M0 0h9v9z'/>{}", (1..9).map(level).collect::<String>()));
        let letters = format!("<!DOCTYPE svg [<!ENTITY a \"{}\">{}]>{}", "x".repeat(99), (1..9).map(|i| format!("<!ENTITY a{i} \"{}\">", "&a;".repeat(99))).collect::<String>(), svg("<text>&a8;</text>"));
        let folder = tempfile::tempdir().unwrap();
        let outside = folder.path().join("outside.svg");
        std::fs::write(&outside, svg("<path d='M0 0h9v9z'/>")).unwrap();
        let refused = [
            String::new(),
            "nothing".into(),
            svg(""),
            svg("<text>Inn</text>"),
            svg("<path d='M0 0h9v9z'"),
            svg(&format!("<image width='9' height='9' xlink:href='{}'/>", outside.display())),
            bomb.replace("'#l", "' #l"),
            bomb,
            letters,
            svg("<marker id='m'><path d='M0 0h9v9z'/></marker><path marker-mid='url(#m)' d='M0 0h9v9z'/>"),
            svg(&"<path d='M0 0h9v9z'/>".repeat(5_000)),
            svg(&format!("<path d='M0 0{}'/>", "h1v1".repeat(9_000))),
            format!("{}{}", svg("<path d='M0 0h9v9z'/>"), " ".repeat(LARGEST_SVG)),
        ];
        for svg in refused {
            assert!(simplified(svg.as_bytes()).is_err(), "{}", svg.chars().take(200).collect::<String>());
        }
        // as Illustrator writes them
        let styled = simplified(svg("<style type='text/css'>\n\t.st0{fill:#FF8000;}\n\t.st0,.st1{stroke:none;}\n</style><path class='st0' d='M0 0h9v9z'/>").as_bytes()).unwrap();
        assert!(styled.contains("#ff8000"), "{styled}");
        // what is not drawn does not keep the rest from being drawn, nor does what nothing uses
        let inkscape = "<defs><marker id='m'><path d='M0 0h9v9z'/></marker></defs><path style='marker-end:none;/* a */fill:#00ff00;filter:url(#gone);clip-path:url(#gone)' d='M0 0h9v9z'/>";
        assert!(simplified(svg(inkscape).as_bytes()).unwrap().contains("#00ff00"));
        let sheet = "<style>@font-face{font-family:'A'} svg text{font:9px A} .a{fill:url('#g h')}</style><linearGradient id='g h'><stop stop-color='#00f'/><stop offset='1' stop-color='#00f'/></linearGradient><path class='a' d='M0 0h9v9z'/>";
        assert!(simplified(svg(sheet).as_bytes()).unwrap().contains("#0000ff"));
        assert!(simplified(svg("<mask id='n'><path id='b' d='M0 0h9v9z'/></mask><use href='#b'/>").as_bytes()).is_ok());
        // a few copies, and what is cut by a shape that others share, are ordinary
        assert!(simplified(svg("<clipPath id='c'><path d='M0 0h9v9z'/></clipPath><path id='a' clip-path='url(#c)' d='M0 0h9v9z'/><use xlink:href='#a' x='2'/>").as_bytes()).is_ok());
    }

    #[test]
    fn no_file_takes_long() {
        let page = |page: &str, inside: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' {page}>{inside}</svg>");
        let svg = |inside: &str| page("viewBox='0 0 9 9'", inside);
        let path = "<path d='M0 0h9v9z'/>";
        let curves = format!("<path stroke='#000' d='M0 0{}'/>", "c1 2 3 1 4 3".repeat(4_900));
        // each level is cut by the one before, ten times
        let nested = |tag: &str, attribute: &str, units: &str, name: &dyn Fn(usize) -> String, first: &str| {
            let level = |level: usize| format!("<{tag} id='{}' {units}>{}</{tag}>", name(level), format!("<path {attribute}=\"url('#{}')\" d='M0 0h9v9z'/>", name(level - 1)).repeat(10));
            let levels: String = (1..=12).map(level).collect();
            svg(&format!("<{tag} id='{}' {units}>{first}</{tag}>{levels}<path {attribute}=\"url('#{}')\" d='M0 0h9v9z'/>", name(0), name(12)))
        };
        let hidden = "<path visibility='hidden' d='M0 0h9v9z'/>";
        let by_box = "clipPathUnits='objectBoundingBox'";
        let hostile = [
            // usvg reads the second one, and another reader the first one
            nested("clipPath", "clip-path", &format!("xmlns:x='x' x:clipPathUnits='userSpaceOnUse' {by_box}"), &|level| format!("n{level}"), path),
            nested("clipPath", "clip-path", by_box, &|level| format!("n\t{level}"), path),
            nested("mask", "mask", "", &|level| format!("n{level}"), path),
            // made again for each one that uses it
            nested("clipPath", "clip-path", "", &|level| format!("n{level}"), hidden),
            svg(&format!("<clipPath id='c'>{}</clipPath>{}", hidden.repeat(1_900), "<path clip-path='url(#c)' fill='#123456' stroke='none' d='M0 0h9v9h-9z'/>".repeat(1_900))),
            format!("<svg xmlns='http://www.w3.org/2000/svg' {}>{path}</svg>", (0..28_000).map(|at| format!("a{at:x}='' ")).collect::<String>()),
            // a long outline, drawn again and again
            svg(&format!("<path id='a' d='M0 0{}'/>{}", "h1".repeat(75_000), "<use href='#a'/>".repeat(3_900))),
            // a long chain, for each path
            svg(&format!("{}{}", (0..1_900).map(|at| format!("<linearGradient id='g{at}' href='#g{}'/>", at + 1)).collect::<String>(), "<path fill='url(#g0)' d='M0 0h9v9z'/>".repeat(1_900))),
            // each part that fits is tried on all that is around it
            svg(&format!("<style>z{}{{fill:red}}</style>{}{path}{}", " g".repeat(10), "<g>".repeat(95), "</g>".repeat(95))),
            svg(&format!("<style>{}{{fill:red}}</style><g id='a'>{}</g>{}", ".a".repeat(50_000), format!("<path class='{}a' d='M0 0h9v9z'/>", "b ".repeat(900)).repeat(60), "<use href='#a'/>".repeat(30))),
            // each one looks for its text to the end of the file
            svg(&format!("{path}<!--{}-->", "<!ENTITY".repeat(30_000))),
            // edges finer than what a number can say
            svg(&format!("<g transform='scale(1e15)'>{curves}</g>")),
            page("width='9e15' height='9e15' viewBox='0 0 9 9'", &curves),
            // each name gets a copy of all the properties
            svg(&format!("<style>{}a{{{}}}</style>{path}", "a,".repeat(7_000), "fill:red;".repeat(4_000))),
            // each path reads the list again
            svg(&format!("<g stroke='#000' stroke-dasharray='{}'>{}</g>", "1 ".repeat(50_000), path.repeat(3_000))),
            format!("<!DOCTYPE svg [<!ENTITY a \"{}\">]>{}", "x".repeat(100_000), svg(&format!("<text>{}</text>", "&a;".repeat(40_000)))),
        ];
        let (told, done) = std::sync::mpsc::channel();
        let count = hostile.len();
        // on its own thread: one that never ends must not keep the tests from ending
        std::thread::spawn(move || hostile.iter().for_each(|svg| told.send(simplified(svg.as_bytes()).is_ok()).unwrap()));
        for at in 0..count {
            assert!(done.recv_timeout(std::time::Duration::from_secs(20)).is_ok(), "file {at}");
        }
    }
}
