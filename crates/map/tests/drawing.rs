//! What pictures promise, on simple shapes: colours where they are expected, and nothing that depends on the order of the
//! shapes or on where a block starts.

use map::{Block, Compression, Fonts, Icons, Image, Op, Painter, Style, View};
use store::{Base, Geometry, Kind, Shape};

/// A view of 256 × 256 pixels at zoom 16, far from the edges of the world.
const VIEW: View = View { zoom: 16, left: 8_569_000, top: 6_125_800, width: 256, height: 256, scale: 1 };
/// Units of the world for a pixel at zoom 16.
const UNITS: i64 = 256;

fn style(text: &str) -> Style {
    let (style, errors) = Style::parse(&format!("background land #ffffff\nbackground ocean #0000ff\ngroup Invented tags\n{text}"));
    assert!(errors.is_empty(), "{errors:?}");
    style
}

/// Coordinates in pixels of `VIEW`.
fn shape(id: i64, geometry: Geometry, tags: &[(&str, &str)], parts: &[&[(i64, i64)]]) -> Shape {
    let place = |&(x, y): &(i64, i64)| [((VIEW.left as i64 + x) * UNITS) as u32, ((VIEW.top as i64 + y) * UNITS) as u32];
    let tags = tags.iter().map(|tag| (tag.0.to_string(), tag.1.to_string())).collect();
    Shape { kind: Kind::Way, id, geometry, tags, models: vec![], parts: parts.iter().map(|part| part.iter().map(place).collect()).collect() }
}

fn draw(style: &Style, view: View, shapes: &[Shape]) -> Image {
    Painter::new(&Fonts::new(), &Icons::default()).draw(style, Base::Land, view, shapes, 1)
}

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

#[test]
fn an_area_has_its_colour_its_hole_and_its_edge() {
    let style = style("rule a A\n  for area a=b\n  fill #ff0000\n  outline #00ff00, width 6");
    let square = shape(1, Geometry::Area, &[("a", "b")], &[&[(40, 40), (200, 40), (200, 200), (40, 200)], &[(100, 100), (140, 100), (140, 140), (100, 140)]]);
    let image = draw(&style, VIEW, &[square]);
    assert_eq!([image.pixel(70, 70), image.pixel(120, 120), image.pixel(20, 20)], [RED, WHITE, WHITE]);
    assert_eq!([image.pixel(41, 120), image.pixel(38, 120), image.pixel(101, 120)], [GREEN; 3]);
    let empty = Painter::new(&Fonts::new(), &Icons::default()).draw(&style, Base::Ocean, VIEW, &[], 1);
    assert_eq!(empty.pixel(128, 128), BLUE);
}

#[test]
fn a_road_has_edges_that_open_at_crossings() {
    let style = style("rule a A\n  for line road=*\n  line #ff0000, width 20\n  outline #00ff00, width 5\nrule b B\n  for line path=*\n  line #0000ff, width 4, dash 10 10");
    let roads = [
        shape(1, Geometry::Line, &[("road", "x")], &[&[(20, 100), (230, 100)]]),
        shape(2, Geometry::Line, &[("road", "x")], &[&[(120, 20), (120, 230)]]),
        shape(3, Geometry::Line, &[("path", "x")], &[&[(20, 200), (100, 200)]]),
    ];
    let image = draw(&style, VIEW, &roads);
    assert_eq!([image.pixel(60, 100), image.pixel(60, 87), image.pixel(60, 113), image.pixel(60, 80)], [RED, GREEN, GREEN, WHITE]);
    assert_eq!([image.pixel(120, 87), image.pixel(107, 100)], [RED; 2]);
    // dashes start at the start of the line
    assert_eq!([25, 35, 45, 55].map(|x| image.pixel(x, 200)), [BLUE, WHITE, BLUE, WHITE]);

    // a bridge passes over: its edges, darker, cut the road below
    let mut above = roads.clone();
    above[1].tags.push(("bridge".into(), "yes".into()));
    let image = draw(&style, VIEW, &above);
    assert_eq!(image.pixel(120, 100), RED);
    let edge = image.pixel(107, 100);
    assert!(edge[1] > edge[0] && edge[1] < 200, "{edge:?}");
}

#[test]
fn an_icon_larger_than_the_picture_is_in_its_middle() {
    let view = View { width: 20, height: 36, ..VIEW };
    // near a corner, from one that fits to one that is larger than both sides
    let point = shape(1, Geometry::Point, &[("a", "b")], &[&[(2, 3)]]);
    for size in [8, 14, 18, 19, 30, 80] {
        let style = style(&format!("rule a A\n  for point a=b\n  icon shape/dot, colour #ff0000, size {size}"));
        let image = draw(&style, view, std::slice::from_ref(&point));
        let red = |x: u32, y: u32| image.pixel(x, y) == RED;
        assert!((0..20).any(|x| (0..36).any(|y| red(x, y))), "{size}");
        assert!(size < 30 || red(10, 18), "{size}");
    }
}

#[test]
fn widths_in_metres_follow_the_ground() {
    // 100 m at 43.6° N are 57.8 px at zoom 16
    let style = style("rule a A\n  for line road=*\n  line #ff0000, width 100m");
    let image = draw(&style, VIEW, &[shape(1, Geometry::Line, &[("road", "x")], &[&[(0, 128), (256, 128)]])]);
    let red = (0..256).filter(|&y| image.pixel(128, y) == RED).count();
    assert!((56..=58).contains(&red), "{red}");
}

#[test]
fn hatching_shows_the_fill_between_its_lines() {
    let style = style("rule a A\n  for area a=b\n  fill #ff0000\n  hatch #0000ff, spacing 16, width 6, angle 0");
    let image = draw(&style, VIEW, &[shape(1, Geometry::Area, &[("a", "b")], &[&[(40, 40), (200, 40), (200, 200), (40, 200)]])]);
    let column: Vec<[u8; 3]> = (60..180).map(|y| image.pixel(100, y)).collect();
    assert!(column.iter().filter(|pixel| **pixel == RED).count() > 60 && column.iter().filter(|pixel| **pixel == BLUE).count() > 30);
    assert!((60..164).all(|y| image.pixel(100, y) == image.pixel(100, y + 16)));
    assert!((0..256).all(|y| image.pixel(20, y) == WHITE));
}

#[test]
fn small_areas_of_the_ground_show_on_large_ones() {
    let style = style(
        "group Land
        rule small Small
          for area ground=small
          fill #ff0000
        rule large Large
          for area ground=large
          fill #00ff00
        group Water
        rule sea Sea
          for area natural=sea
          fill #0000ff",
    );
    let square = |id, value: (&str, &str), side: i64| shape(id, Geometry::Area, &[value], &[&[(0, 0), (side, 0), (side, side), (0, side)]]);
    let image = draw(&style, VIEW, &[square(1, ("ground", "small"), 100), square(2, ("ground", "large"), 200), square(3, ("natural", "sea"), 50)]);
    // the sea is the ground: under them all the same
    assert_eq!([image.pixel(25, 25), image.pixel(75, 75), image.pixel(150, 150)], [RED, RED, GREEN]);
}

#[test]
fn land_and_sea_are_inside_each_other_and_under_the_rest() {
    let style = style(
        "group Land
        rule field Field
          for area landuse=*
          fill #ff0000
        rule land Land
          for area natural=land
          fill #ffffff
        group Water
        rule sea Sea
          for area natural=sea
          fill #0000ff
          shore #00ff00, lines 1, spacing 8, width 4",
    );
    let square = |id, value: (&str, &str), from: i64, to: i64| shape(id, Geometry::Area, &[value], &[&[(from, from), (to, from), (to, to), (from, to)]]);
    // an island in the ocean, its inland sea, an island there, a field on the coast
    let ground = [square(3, ("natural", "land"), 30, 230), square(2, ("natural", "sea"), 60, 200), square(1, ("natural", "land"), 100, 160)];
    let mut shapes = Vec::new();
    // in the order they are painted; the field anywhere among them
    for at in 0..4 {
        shapes = ground.to_vec();
        shapes.insert(at, square(4, ("landuse", "x"), 20, 50));
        let image = Painter::new(&Fonts::new(), &Icons::default()).draw(&style, Base::Ocean, VIEW, &shapes, 1);
        assert_eq!([5, 25, 55, 80, 130].map(|at| image.pixel(at, at)), [BLUE, RED, WHITE, BLUE, WHITE]);
        // shore lines on the side of the water, all along each coast
        assert_eq!([(22, 130), (68, 130), (92, 130)].map(|(x, y)| image.pixel(x, y)), [GREEN; 3]);
        assert_eq!([(38, 130), (108, 130)].map(|(x, y)| image.pixel(x, y)), [WHITE; 2]);
    }
    // a style that says nothing of them
    let image = Painter::new(&Fonts::new(), &Icons::default()).draw(&Style::default(), Base::Ocean, VIEW, &shapes, 1);
    let (land, ocean) = ([0xf4, 0xf2, 0xee], [0xaa, 0xcf, 0xdf]);
    assert_eq!([5, 55, 80, 130].map(|at| image.pixel(at, at)), [ocean, land, ocean, land]);
}

#[test]
fn every_effect_draws_something() {
    let effects = [
        ("area", "fill #ff0000"),
        ("area", "hatch #ff0000, crossed"),
        ("area", "pattern shape/tree, colour #ff0000"),
        ("area", "outline #ff0000, width 2"),
        ("area", "shadow #ff0000, offset 9"),
        ("area", "fill #ffffff\n  shore #ff0000"),
        ("area", "label name, colour #ff0000"),
        ("area", "icon shape/square, colour #ff0000"),
        ("line", "line #ff0000"),
        ("line", "line #ffffff, width 8\n  outline #ff0000"),
        ("line", "line #ffffff, width 8\n  shadow #ff0000, offset 5"),
        ("line", "centre #ff0000"),
        ("line", "ticks #ff0000, length 9"),
        ("line", "symbols shape/tree, colour #ff0000"),
        ("line", "arrows #ff0000"),
        ("line", "label name, colour #ff0000"),
        ("line", "label name, colour #ff0000, place middle"),
        ("line", "shield ref, colour #ffffff, fill #ff0000"),
        ("point", "icon auto, colour #ff0000"),
        ("point", "label name, colour #ff0000, halo #ffffff"),
    ];
    let fonts = Fonts::usual();
    for (geometry, effect) in effects {
        let shown = if geometry == "area" { &[(30i64, 30i64), (230, 30), (230, 230), (30, 230)][..] } else { &[(20, 128), (236, 128)] };
        let shape = match geometry {
            "area" => shape(1, Geometry::Area, &[("a", "b"), ("name", "Ys")], &[shown]),
            "line" => shape(1, Geometry::Line, &[("a", "b"), ("name", "Ys"), ("oneway", "yes"), ("ref", "A 1")], &[shown]),
            _ => shape(1, Geometry::Point, &[("a", "b"), ("name", "Ys")], &[&[(128, 128)]]),
        };
        let style = style(&format!("rule a A\n  for {geometry} a=b\n  {effect}"));
        let image = Painter::new(&fonts, &Icons::default()).draw(&style, Base::Land, VIEW, &[shape], 1);
        let red = image.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[0] > 200 && pixel[1] < 170).count();
        assert!(red > 8, "{geometry}: {effect}");
    }
}

/// A small world with a bit of everything, on several views of `VIEW`'s size around it.
fn town() -> Vec<Shape> {
    let mut shapes = vec![
        shape(1, Geometry::Area, &[("natural", "sea")], &[&[(-900, 300), (-200, 340), (100, 420), (500, 380), (1400, 500), (1400, 1400), (-900, 1400)], &[(500, 700), (600, 720), (560, 800)]]),
        shape(13, Geometry::Area, &[("natural", "land")], &[&[(150, 480), (330, 500), (300, 620), (130, 560)]]),
        shape(2, Geometry::Area, &[("landuse", "forest"), ("name", "Bois du Roi")], &[&[(-300, -300), (400, -250), (700, 200), (100, 330), (-250, 200)]]),
        shape(3, Geometry::Area, &[("natural", "wetland")], &[&[(600, 0), (1000, 40), (900, 330), (640, 300)]]),
        shape(4, Geometry::Area, &[("landuse", "spice_market"), ("name", "Marché")], &[&[(700, -200), (1100, -200), (1100, -20), (700, -20)]]),
        shape(5, Geometry::Line, &[("highway", "primary"), ("name", "Route de la Mer"), ("ref", "D 5"), ("oneway", "yes")], &[&[(-800, 100), (-100, 130), (300, 90), (800, 260), (1500, 240)]]),
        shape(6, Geometry::Line, &[("railway", "rail")], &[&[(-800, 40), (200, 20), (1500, 180)]]),
        shape(7, Geometry::Line, &[("highway", "footway"), ("bridge", "yes")], &[&[(250, -400), (260, 300), (300, 600)]]),
        shape(8, Geometry::Line, &[("waterway", "river"), ("name", "La Grande Rivière")], &[&[(180, -900), (150, -300), (230, 0), (170, 200), (240, 420)]]),
        shape(14, Geometry::Line, &[("waterway", "river"), ("admin_level", "4")], &[&[(-600, 330), (0, 250), (700, 330)]]),
        shape(9, Geometry::Line, &[("admin_level", "2")], &[&[(-700, -500), (500, 250), (1400, -300)]]),
        shape(10, Geometry::Line, &[("highway", "canal_street"), ("name", "Rue-canal")], &[&[(420, -300), (430, 340)]]),
        shape(11, Geometry::Point, &[("place", "town"), ("name", "Sainte-Énimie-sur-Mer"), ("population", "9000")], &[&[(250, 120)]]),
    ];
    // dashes counted from a start that no view shows
    let winding: Vec<(i64, i64)> = (0..200).map(|at| (-1000 + at * 13, 60 + (at * at * 31 + at * 7) % 45)).collect();
    shapes.push(shape(12, Geometry::Line, &[("highway", "track")], &[&winding]));
    for at in 0..300 {
        let (x, y) = (-500 + at * 173 % 1500, -400 + at * 97 % 700);
        shapes.push(shape(100 + at, Geometry::Area, &[("building", "yes")], &[&[(x, y), (x + 22, y + 3), (x + 20, y + 19), (x - 2, y + 15)]]));
        shapes.push(shape(100 + at, Geometry::Point, &[("shop", if at % 3 == 0 { "bakery" } else { "potion" }), ("name", "Boutique")], &[&[(x + 40, y + 9)]]));
    }
    shapes
}

/// Any order but for land and sea, which keep theirs.
fn reverse(shapes: &mut Vec<Shape>) {
    let is_ground = |shape: &Shape| matches!(shape.tag("natural"), Some("land" | "sea"));
    let ground: Vec<Shape> = shapes.iter().filter(|shape| is_ground(shape)).cloned().collect();
    shapes.retain(|shape| !is_ground(shape));
    shapes.reverse();
    let middle = shapes.len() / 2;
    shapes.splice(middle..middle, ground);
}

#[test]
fn the_order_of_shapes_and_the_number_of_cores_change_nothing() {
    let (fonts, view) = (Fonts::usual(), View { left: VIEW.left - 256, top: VIEW.top - 256, width: 1024, height: 1024, ..VIEW });
    let mut shapes = town();
    for style in [Style::atlas(), Style::chart(), Style::night()] {
        let mut painter = Painter::new(&fonts, &Icons::default());
        let first = painter.draw(&style, Base::Land, view, &shapes, 1);
        // the same painter, which now remembers names, then a new one
        reverse(&mut shapes);
        assert!(painter.draw(&style, Base::Land, view, &shapes, 1) == first, "{}", style.name);
        let middle = shapes.len() / 3;
        shapes.rotate_left(middle);
        reverse(&mut shapes);
        assert!(Painter::new(&fonts, &Icons::default()).draw(&style, Base::Land, view, &shapes, 1) == first, "{}", style.name);
        assert!(painter.draw(&style, Base::Land, view, &shapes, 4) == first, "{} on 4 cores", style.name);
    }
}

#[test]
fn views_that_overlap_draw_the_same_thing() {
    let shapes = town();
    for zoom_scale in [1, 2] {
        let view = |left: u32, top: u32| View { left: VIEW.left + left - 256, top: VIEW.top + top - 256, width: 512, height: 512, scale: zoom_scale, ..VIEW };
        for style in [Style::atlas(), Style::chart(), Style::night()] {
            // names belong to one view: without fonts there are none, and icons are left out here
            let mut style = style;
            style.rules_mut().iter_mut().for_each(|rule| (rule.icon, rule.shield) = (None, None));
            let shapes: Vec<Shape> = shapes.iter().filter(|shape| shape.geometry != Geometry::Point).cloned().collect();
            let whole = draw(&style, view(0, 0), &shapes);
            for (dx, dy) in [(256, 0), (0, 256), (131, 77)] {
                let shifted = view(dx, dy);
                // what a store would give for this frame, and no more
                let frame = shifted.frame(&style);
                let near: Vec<Shape> = shapes
                    .iter()
                    .filter(|shape| {
                        let axis = |axis: usize| shape.parts.iter().flatten().map(move |place| place[axis]);
                        (0..2).all(|at| axis(at).max().unwrap() >= frame.min[at] && axis(at).min().unwrap() <= frame.max[at])
                    })
                    .cloned()
                    .collect();
                let other = draw(&style, shifted, &near);
                let (dx, dy, side) = (dx * zoom_scale, dy * zoom_scale, 512 * zoom_scale);
                let mut worst = 0;
                for y in dy..side {
                    for x in dx..side {
                        let (a, b) = (whole.pixel(x, y), other.pixel(x - dx, y - dy));
                        worst = worst.max((0..3).map(|channel| a[channel].abs_diff(b[channel])).max().unwrap());
                    }
                }
                // numbers rounded elsewhere may move an edge by a hair, never by something one sees
                assert!(worst <= 3, "{}: {worst} at a shift of {dx} {dy}, scale {zoom_scale}", style.name);
            }
        }
    }
}

#[test]
fn names_are_whole_in_their_view() {
    use kurbo::Shape as _;
    let fonts = Fonts::usual();
    let view = View { left: VIEW.left - 128, top: VIEW.top - 128, width: 512, height: 512, ..VIEW };
    // names alone: letters and icons are the only fills
    let mut style = Style::atlas();
    for rule in style.rules_mut() {
        (rule.fill, rule.shadow, rule.pattern, rule.symbols, rule.arrows) = (None, None, None, None, None);
    }
    let list = Painter::new(&fonts, &Icons::default()).list(&style, Base::Land, view, &town());
    let mut names = 0;
    for op in &list.ops {
        if let Op::Fill { path, .. } = op {
            let bounds = path.bounding_box();
            assert!(bounds.x0 >= 0.0 && bounds.y0 >= 0.0 && bounds.x1 <= 512.0 && bounds.y1 <= 512.0, "{bounds:?}");
            names += 1;
        }
    }
    assert!(names >= 5, "{names}");
}

#[test]
fn a_block_becomes_64_tiles_twice_as_fine_when_asked() {
    let block = Block::of_tile(16, VIEW.left / 256, VIEW.top / 256).0;
    let style = Style::atlas();
    let mut painter = Painter::new(&Fonts::new(), &Icons::default());
    let sizes = [1, 2].map(|scale| {
        let image = painter.draw(&style, Base::Land, block.view(scale), &town(), 1);
        let tiles = image.tiles_png(map::TILE * scale, Compression::Fast);
        assert_eq!(tiles.len(), 64);
        // what is in the last tile is what the picture shows there
        let mut reader = png::Decoder::new(std::io::Cursor::new(&tiles[63])).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width, info.color_type), (256 * scale, png::ColorType::Rgb));
        assert_eq!(pixels[..3], image.pixel(7 * 256 * scale, 7 * 256 * scale));
        assert!(image.png(Compression::Balanced).len() <= image.png(Compression::Fast).len());
        image.width
    });
    assert_eq!(sizes, [2048, 4096]);
}
