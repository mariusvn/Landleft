//! Symbols, from SVG files.

use crate::list::Rgba;
use kurbo::{Affine, BezPath, Point, Stroke, StrokeOpts};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use store::Shape;
use usvg::tiny_skia_path::PathSegment;

static BUILT_IN: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/icons.rs"));

/// Outlines around the centre of the icon, for a side of 1.
#[derive(Debug)]
pub(crate) struct Drawing(pub Vec<(BezPath, Rgba, bool)>);

#[derive(Debug)]
struct Entry {
    svg: Vec<u8>,
    drawing: OnceLock<Option<Arc<Drawing>>>,
}

/// The icons a style can name. Copies share what was already read.
#[derive(Clone, Debug)]
pub struct Icons(BTreeMap<String, Arc<Entry>>);

impl Default for Icons {
    /// Those of openstreetmap-carto, named after their tag (`amenity/cafe`), and simple shapes (`shape/arrow`).
    fn default() -> Icons {
        Icons(BUILT_IN.iter().map(|(name, svg)| (name.to_string(), Arc::new(Entry { svg: svg.to_vec(), drawing: OnceLock::new() }))).collect())
    }
}

/// Among several tags with an icon, the first of these keys gives it; the others follow in the order of the tags.
const KEYS: [&str; 9] = ["amenity", "shop", "tourism", "historic", "leisure", "natural", "man_made", "office", "highway"];

/// Values drawn with the icon of another one.
const ALIASES: [(&str, &str); 16] = [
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
    /// Adds an icon, or replaces the one of this name. One named `key/value` is found by the tag. Fails if the picture cannot
    /// be read.
    pub fn add(&mut self, name: &str, svg: Vec<u8>) -> Result<(), String> {
        let drawing = read(&svg)?;
        self.0.insert(name.to_string(), Arc::new(Entry { svg, drawing: OnceLock::from(Some(Arc::new(drawing))) }));
        Ok(())
    }

    /// In alphabetical order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn svg(&self, name: &str) -> Option<&[u8]> {
        self.0.get(name).map(|entry| entry.svg.as_slice())
    }

    pub(crate) fn get(&self, name: &str) -> Option<Arc<Drawing>> {
        let entry = self.0.get(name)?;
        entry.drawing.get_or_init(|| read(&entry.svg).ok().map(Arc::new)).clone()
    }

    /// The icon named after a tag of the shape.
    pub(crate) fn of_shape(&self, shape: &Shape) -> Option<Arc<Drawing>> {
        let of_tag = |key: &str, value: &str| {
            let name = format!("{key}/{value}");
            self.get(&name).or_else(|| self.get(ALIASES.iter().find(|alias| alias.0 == name)?.1))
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

fn read(svg: &[u8]) -> Result<Drawing, String> {
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default(), &Default::default()).map_err(|problem| problem.to_string())?;
    let mut paths = Vec::new();
    walk(tree.root(), &mut paths);
    let (width, height) = (tree.size().width() as f64, tree.size().height() as f64);
    let to_unit = Affine::scale(1.0 / width.max(height)) * Affine::translate((-width / 2.0, -height / 2.0));
    for (path, _, _) in &mut paths {
        path.apply_affine(to_unit);
    }
    if paths.is_empty() { Err(i18n::tr!("nothing to draw in this picture").to_string()) } else { Ok(Drawing(paths)) }
}

fn walk(group: &usvg::Group, paths: &mut Vec<(BezPath, Rgba, bool)>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => walk(group, paths),
            usvg::Node::Path(path) => {
                let Some(outline) = path.data().clone().transform(path.abs_transform()) else { continue };
                let outline = bezier(&outline);
                let rgba = |paint: &usvg::Paint, opacity: usvg::Opacity| match paint {
                    usvg::Paint::Color(colour) => [colour.red, colour.green, colour.blue, opacity.to_u8()],
                    // shortcut: gradients and patterns become grey, until someone's icons need them
                    _ => [0x80, 0x80, 0x80, opacity.to_u8()],
                };
                if let Some(fill) = path.fill() {
                    paths.push((outline.clone(), rgba(fill.paint(), fill.opacity()), fill.rule() == usvg::FillRule::EvenOdd));
                }
                if let Some(stroke) = path.stroke() {
                    let transform = path.abs_transform();
                    let width = stroke.width().get() as f64 * (transform.sx * transform.sy - transform.kx * transform.ky).abs().sqrt() as f64;
                    paths.push((kurbo::stroke(&outline, &Stroke::new(width), &StrokeOpts::default(), 0.02), rgba(stroke.paint(), stroke.opacity()), false));
                }
            }
            // a map symbol holds no picture and no text
            _ => {}
        }
    }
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
    }
}
