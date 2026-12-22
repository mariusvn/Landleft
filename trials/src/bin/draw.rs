// Draws map tiles straight from OSM data with a small rule file: any tag, real or invented.
use osm::{latlon_to_mercator, multipolygon_rings, DataSet, Primitive};
use rayon::prelude::*;
use skrifa::{instance::{LocationRef, Size}, FontRef, MetadataProvider};
use std::{collections::HashMap, sync::Arc, time::Instant};
use vello_cpu::{color::AlphaColor, kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Stroke}, peniko::{Blob, Fill, FontData}, Glyph, Pixmap, RenderContext, Resources};

struct Rule { tests: Vec<(String, String)>, area: bool, props: HashMap<String, String> }
struct Style { background: String, rules: Vec<Rule> }

fn parse(text: &str) -> Style {
    let mut style = Style { background: "#fff".into(), rules: vec![] };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")) {
        let mut words = line.split_whitespace();
        let kind = words.next().unwrap();
        if kind == "background" { style.background = words.next().unwrap().into(); continue; }
        let tests = words.next().unwrap().split('&').map(|t| t.split_once('=').unwrap()).map(|(k, v)| (k.into(), v.into())).collect();
        let props = words.map(|w| w.split_once(':').map_or((w.into(), String::new()), |(k, v)| (k.into(), v.into()))).collect();
        style.rules.push(Rule { tests, area: kind == "area", props });
    }
    style
}
fn color(hex: &str) -> AlphaColor<vello_cpu::color::Srgb> {
    let h = hex.trim_start_matches('#');
    let h = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    let v = u32::from_str_radix(&h, 16).unwrap();
    AlphaColor::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
impl Rule {
    fn matches(&self, d: &DataSet, p: Primitive) -> bool {
        self.tests.iter().all(|(k, v)| d.tag(p, k).is_some_and(|t| if v == "*" { t != "no" } else { v.split('|').any(|v| v == t) }))
    }
    /// A length in pixels: "14m" is real metres on the ground, "3" is pixels.
    fn len(&self, key: &str, px_per_m: f64) -> Option<f64> {
        let v = self.props.get(key)?;
        Some(match v.strip_suffix('m') { Some(m) => m.parse::<f64>().unwrap() * px_per_m, None => v.parse().unwrap() })
    }
}

struct Feature { rule: usize, rings: Vec<Vec<Point>>, name: Option<String> }

fn point_along(line: &[Point], mut at: f64) -> Option<(Point, f64)> {
    for s in line.windows(2) {
        let (v, l) = (s[1] - s[0], s[0].distance(s[1]));
        if at <= l && l > 0.0 { return Some((s[0] + v * (at / l), v.atan2())); }
        at -= l;
    }
    None
}
fn path_of(rings: &[Vec<Point>], close: bool) -> BezPath {
    let mut path = BezPath::new();
    for r in rings {
        for (i, &p) in r.iter().enumerate() { if i == 0 { path.move_to(p) } else { path.line_to(p) } }
        if close { path.close_path() }
    }
    path
}

/// One square block of tiles, `size` px, drawn as a whole so that labels never break between its tiles.
fn draw(d: &DataSet, style: &Style, font: &(FontData, FontRef), z: u32, origin: [f64; 2], size: u16) -> Pixmap {
    let m_per_px = 2.0 * std::f64::consts::PI * osm::EARTH_RADIUS_METRES / (256.0 * (1u64 << z) as f64);
    let px_per_m = osm::mercator_scale_factor(origin) / m_per_px;
    let margin = 60.0 * m_per_px;
    let side = size as f64 * m_per_px;
    let to_px = |i: u32| { let p = d.nodes[i as usize].pos; Point::new((p[0] - origin[0]) / m_per_px, (origin[1] - p[1]) / m_per_px) };
    let area = [origin[0] - margin, origin[1] - side - margin, origin[0] + side + margin, origin[1] + margin];
    let mut features = vec![];
    let ways = d.query(area).filter(|p| matches!(p, Primitive::Way(_)));
    let relations = (0..d.relations.len() as u32).map(Primitive::Relation).filter(|&p| d.tag(p, "type") == Some("multipolygon") && d.prim_bbox(p).is_some_and(|b| b[0] < area[2] && b[2] > area[0] && b[1] < area[3] && b[3] > area[1]));
    for p in ways.chain(relations) {
        let (rings, closed): (Vec<Vec<Point>>, bool) = match p {
            Primitive::Way(w) => { let w = &d.ways[w as usize]; (vec![w.nodes.iter().map(|&n| to_px(n)).collect()], w.is_closed()) }
            Primitive::Relation(r) => (multipolygon_rings(d, r).into_iter().map(|(r, _)| r.into_iter().map(to_px).collect()).collect(), true),
            _ => continue,
        };
        if let Some(rule) = style.rules.iter().rposition(|r| (!r.area || closed) && r.matches(d, p)) {
            features.push(Feature { rule, rings, name: d.tag(p, "name").map(str::to_string) });
        }
    }
    features.sort_by_key(|f| f.rule);

    let (mut c, mut res) = (RenderContext::new(size, size), Resources::new());
    c.set_fill_rule(Fill::EvenOdd);
    c.set_paint(color(&style.background));
    c.fill_rect(&Rect::new(0.0, 0.0, size as f64, size as f64));
    let stroke = |c: &mut RenderContext, path: &BezPath, col: &str, w: f64, dash: Option<&String>| {
        let mut s = Stroke::new(w).with_caps(if dash.is_some() { Cap::Butt } else { Cap::Round }).with_join(Join::Round);
        if let Some(d) = dash { s = s.with_dashes(0.0, d.split(',').map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>()); }
        c.set_paint(color(col));
        c.set_stroke(s);
        c.stroke_path(path);
    };
    // areas, then every casing, then every line: roads of all kinds join cleanly
    for f in features.iter().filter(|f| style.rules[f.rule].area) {
        let r = &style.rules[f.rule];
        let path = path_of(&f.rings, true);
        if let Some(col) = r.props.get("fill") { c.set_paint(color(col)); c.fill_path(&path); }
        if let Some(col) = r.props.get("hatch") {
            c.push_clip_path(&path);
            let mut lines = BezPath::new();
            let mut x = -(size as f64);
            while x < size as f64 { lines.move_to((x, 0.0)); lines.line_to((x + size as f64, size as f64)); x += 9.0; }
            stroke(&mut c, &lines, col, 1.6, None);
            c.pop_clip();
        }
        if let Some(col) = r.props.get("outline") { stroke(&mut c, &path, col, r.len("outline_width", px_per_m).unwrap_or(0.8), None); }
    }
    for casing in [true, false] {
        for f in features.iter().filter(|f| !style.rules[f.rule].area) {
            let r = &style.rules[f.rule];
            let w = r.len("width", px_per_m).unwrap_or(1.0).max(0.7);
            let path = path_of(&f.rings, false);
            match (casing, r.props.get("casing"), r.props.get("line")) {
                (true, Some(col), _) => stroke(&mut c, &path, col, w + 2.0 * r.len("casing_width", px_per_m).unwrap_or(1.0), None),
                (false, _, Some(col)) => {
                    stroke(&mut c, &path, col, w, r.props.get("dash"));
                    if let Some(col) = r.props.get("centre") { stroke(&mut c, &path, col, 1.2, Some(&"7,6".to_string())); }
                }
                _ => {}
            }
            if let (false, Some(col)) = (casing, r.props.get("diamonds")) {
                let (gap, s) = (r.len("every", px_per_m).unwrap_or(14.0), r.len("size", px_per_m).unwrap_or(4.0));
                let mut at = gap / 2.0;
                while let Some((p, _)) = point_along(&f.rings[0], at) {
                    let diamond = path_of(&[vec![p - (0.0, s * 1.5), p + (s, 0.0), p + (0.0, s * 1.5), p - (s, 0.0)].into_iter().map(|v| Point::new(v.x, v.y)).collect()], true);
                    c.set_paint(color(col));
                    c.fill_path(&diamond);
                    stroke(&mut c, &diamond, r.props.get("casing").map_or("#444", |s| s), 0.8, None);
                    at += gap;
                }
            }
        }
    }
    // labels: names along lines (longest first) and in the middle of areas, never overlapping
    let mut taken: Vec<Rect> = vec![];
    let mut labelled: Vec<(String, Point)> = vec![];
    let length = |l: &Vec<Point>| l.windows(2).map(|s| s[0].distance(s[1])).sum::<f64>();
    let mut named: Vec<&Feature> = features.iter().filter(|f| f.name.is_some() && !f.rings.is_empty() && style.rules[f.rule].props.contains_key("label")).collect();
    named.sort_by(|a, b| length(&b.rings[0]).total_cmp(&length(&a.rings[0])));
    for f in named {
        let (r, name) = (&style.rules[f.rule], f.name.as_ref().unwrap());
        let em = r.len("label_size", px_per_m).unwrap_or(12.0);
        let (map, metrics) = (font.1.charmap(), font.1.glyph_metrics(Size::new(em as f32), LocationRef::default()));
        let glyphs: Vec<(u32, f64)> = name.chars().map(|ch| { let g = map.map(ch).unwrap_or_default(); (g.to_u32(), metrics.advance_width(g).unwrap_or(0.0) as f64) }).collect();
        let width: f64 = glyphs.iter().map(|g| g.1).sum();
        let mut line = f.rings[0].clone();
        let start = if r.area {
            let b = path_of(&f.rings, true).control_box();
            if b.width() < width * 0.8 { continue; }
            line = vec![b.center() - (width / 2.0 + 1.0, 0.0), b.center() + (width / 2.0 + 1.0, 0.0)].into_iter().map(|v| Point::new(v.x, v.y)).collect();
            0.0
        } else {
            let l = length(&line);
            if l < width + 8.0 { continue; }
            // reads left to right
            let (a, b) = (point_along(&line, (l - width) / 2.0).unwrap().0, point_along(&line, (l + width) / 2.0).unwrap().0);
            if a.x > b.x { line.reverse(); }
            (l - width) / 2.0
        };
        let mut at = start;
        let placed: Option<Vec<(u32, Point, f64)>> = glyphs.iter().map(|&(g, w)| { let r = point_along(&line, at + w / 2.0).map(|(p, a)| (g, p, a)); at += w; r }).collect();
        let Some(placed) = placed else { continue };
        if placed.windows(2).any(|w| (w[1].2 - w[0].2).abs() > 0.6) { continue; }
        let boxes: Vec<Rect> = placed.iter().map(|g| Rect::from_center_size(g.1, (em, em))).collect();
        if boxes.iter().any(|b| taken.iter().any(|t| t.overlaps(*b))) || labelled.iter().any(|(n, p)| n == name && p.distance(placed[0].1) < 300.0) { continue; }
        taken.extend(boxes);
        labelled.push((name.clone(), placed[0].1));
        for halo in [true, false] {
            for (&(g, p, a), &(_, w)) in placed.iter().zip(&glyphs) {
                c.set_transform(Affine::translate(p.to_vec2()) * Affine::rotate(a) * Affine::translate((-w / 2.0, em * 0.35)));
                let one = std::iter::once(Glyph { id: g, x: 0.0, y: 0.0 });
                c.set_paint(color(if halo { r.props.get("halo").map_or("#fff", |s| s) } else { &r.props["label"] }));
                c.set_stroke(Stroke::new(3.0).with_join(Join::Round));
                let run = c.glyph_run(&mut res, &font.0).font_size(em as f32).hint(false);
                let _ = if halo { run.stroke_glyphs(one) } else { run.fill_glyphs(one) };
            }
        }
        c.reset_transform();
    }
    c.flush();
    let mut out = Pixmap::new(size, size);
    c.render(&mut out, &mut res);
    out
}

fn main() {
    let mut d = osm::read_file(std::path::Path::new("../../rosm/data/jaques coeur.osm"), None).unwrap();
    // invented tags, put on existing objects of this copy in memory
    let mut edit = d.edit();
    let all: Vec<Primitive> = edit.dataset().live_prims().collect();
    for p in all {
        let (name, tag) = (edit.dataset().tag(p, "name").unwrap_or("").to_string(), |k: &str| edit.dataset().tag(p, k).map(str::to_string));
        let new = if ["Avenue Nina Simone", "Avenue Théroigne de Méricourt"].contains(&name.as_str()) { ("highway", "canal_street") }
            else if tag("natural").as_deref() == Some("tree_row") { ("natural", "crystal_row") }
            else if tag("landuse").as_deref() == Some("commercial") { ("landuse", "spice_market") } else { continue };
        edit.set_tag(p, new.0, Some(new.1));
    }
    edit.commit("invented tags");
    let bytes = std::fs::read("C:/Windows/Fonts/segoeui.ttf").unwrap();
    let font = (FontData::new(Blob::new(Arc::new(bytes.clone())), 0), FontRef::new(&bytes).unwrap());
    let center = latlon_to_mercator(43.6000, 3.9040);
    for file in std::env::args().skip(1) {
        let style = parse(&std::fs::read_to_string(format!("{file}.style")).unwrap());
        for z in [16, 17] {
            let half = 512.0 * 2.0 * std::f64::consts::PI * osm::EARTH_RADIUS_METRES / (256.0 * (1u64 << z) as f64);
            let origin = [center[0] - half, center[1] + half];
            draw(&d, &style, &font, z, origin, 1024);
            let t = Instant::now();
            let image = draw(&d, &style, &font, z, origin, 1024);
            let one = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            (0..40).into_par_iter().for_each(|_| { draw(&d, &style, &font, z, origin, 1024); });
            println!("{file} z{z}: 16 tiles in {one:.0} ms on one core; {:.0} tiles/s on all cores", 640.0 / t.elapsed().as_secs_f64());
            std::fs::write(format!("{file}-{z}.png"), image.into_png().unwrap()).unwrap();
        }
    }
}
