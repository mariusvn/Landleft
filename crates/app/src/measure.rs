//! Measure: distances and areas in real metres, with rosm's gestures and formulas.

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use crate::view::{lat_lon, MapView, Spot};
use egui::{pos2, vec2, Align2, Color32, FontId, Key, PointerButton, Pos2, Response, Shape, Stroke, Ui};
use i18n::tr;
use ui::theme;

/// Of the map projection for areas, as in JOSM's measurement plugin.
const AREA_EARTH_RADIUS_METRES: f64 = 6_367_000.0;
const PATH_COLOUR: Color32 = Color32::from_rgb(0, 255, 0);
/// Points from the first one where a click closes the path.
const CLOSING_REACH: f32 = 8.0;

/// Along a great circle, in metres.
pub fn distance(a: Spot, b: Spot) -> f64 {
    let ((lat, lon), (other_lat, other_lon)) = (lat_lon(a), lat_lon(b));
    let half = |degrees: f64| (degrees.to_radians() / 2.0).sin().powi(2);
    let h = half(other_lat - lat) + lat.to_radians().cos() * other_lat.to_radians().cos() * half(other_lon - lon);
    2.0 * osm::EARTH_RADIUS_METRES * h.sqrt().min(1.0).asin()
}

pub fn path_length(path: &[Spot]) -> f64 {
    path.windows(2).map(|pair| distance(pair[0], pair[1])).sum()
}

/// In square metres; the first spot may be repeated at the end or not.
pub fn ring_area(ring: &[Spot]) -> f64 {
    let projected = |spot: Spot| {
        let (lat, lon) = lat_lon(spot);
        [lon.to_radians() * lat.to_radians().cos() * AREA_EARTH_RADIUS_METRES, lat.to_radians() * AREA_EARTH_RADIUS_METRES]
    };
    let doubled: f64 = ring
        .iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(&a, &b)| {
            let (a, b) = (projected(a), projected(b));
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    (doubled / 2.0).abs()
}

pub fn distance_text(metres: f64) -> String {
    if metres >= 1000.0 {
        tr!("{value} km", value = i18n::format_decimal(metres / 1000.0, 3))
    } else {
        tr!("{value} m", value = i18n::format_decimal(metres, 1))
    }
}

pub fn area_text(square_metres: f64) -> String {
    if square_metres >= 1_000_000.0 {
        tr!("{value} km²", value = i18n::format_decimal(square_metres / 1_000_000.0, 3))
    } else {
        tr!("{value} m²", value = i18n::group_digits(square_metres.round() as i64))
    }
}

pub const TOOL: Tool = Tool { on_map, on_world: |app, _| app.tools.measure = State::default(), ..Tool::NONE };

/// Kept when the mode changes.
#[derive(Default)]
pub struct State {
    path: Vec<Spot>,
    /// It comes back to its first spot, which is not repeated.
    is_closed: bool,
}

fn on_map(app: &mut App, ui: &mut Ui, response: &Response, view: &MapView) {
    let is_measuring = app.mode == Action::ModeMeasure;
    let pointed = app.pointed.filter(|_| is_measuring);
    let state = &mut app.tools.measure;
    let pixels_per_point = ui.ctx().pixels_per_point();
    let to_pos = |spot: Spot| {
        let [x, y] = view.to_points(spot, pixels_per_point);
        pos2(x as f32, y as f32)
    };
    if is_measuring {
        if let Some(at) = response.interact_pointer_pos().filter(|_| response.clicked_by(PointerButton::Primary)) {
            if state.is_closed {
                *state = State::default();
            }
            if state.path.len() > 2 && to_pos(state.path[0]).distance(at) < CLOSING_REACH {
                state.is_closed = true;
            } else {
                state.path.extend(pointed);
            }
        }
        if response.clicked_by(PointerButton::Secondary) && !std::mem::take(&mut state.is_closed) {
            state.path.pop();
        }
        if ui.input(|input| input.key_pressed(Key::Escape)) && !ui.ctx().egui_wants_keyboard_input() {
            *state = State::default();
        }
    }
    if state.path.is_empty() {
        return;
    }
    let mut spots = state.path.clone();
    if state.is_closed {
        spots.push(spots[0]);
    } else {
        spots.extend(pointed);
    }
    let painter = ui.painter_at(view.rect);
    let points: Vec<Pos2> = spots.iter().map(|&spot| to_pos(spot)).collect();
    for stroke in [Stroke::new(4.0_f32, Color32::from_black_alpha(120)), Stroke::new(1.5_f32, PATH_COLOUR)] {
        painter.add(Shape::line(points.clone(), stroke));
        points[..state.path.len()].iter().for_each(|&point| {
            painter.circle_stroke(point, 3.0, stroke);
        });
    }
    let mut text = distance_text(path_length(&spots));
    if state.is_closed {
        text = format!("{text}\n{}", area_text(ring_area(&state.path)));
    }
    let text = painter.layout_no_wrap(text, FontId::proportional(12.0), theme::TEXT);
    let place = Align2::LEFT_TOP.anchor_size(points[points.len() - 1] + vec2(14.0, 14.0), text.size() + vec2(14.0, 8.0));
    let place = place.translate(vec2((view.rect.right() - place.right()).min(0.0), (view.rect.bottom() - place.bottom()).min(0.0)));
    crate::map_ui::overlay_box(&painter, place);
    painter.galley(place.min + vec2(7.0, 4.0), text, theme::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;

    #[test]
    fn a_100_metre_square_measures_400_m_and_10000_m2() {
        let dlat = 100.0 / (std::f64::consts::PI * osm::EARTH_RADIUS_METRES / 180.0);
        let dlon = dlat / 45f64.to_radians().cos();
        let mut square = vec![spot_of(45.0, 3.0), spot_of(45.0, 3.0 + dlon), spot_of(45.0 + dlat, 3.0 + dlon), spot_of(45.0 + dlat, 3.0)];
        assert!((ring_area(&square) - 10_000.0).abs() < 150.0, "{}", ring_area(&square));
        square.push(square[0]);
        assert!((ring_area(&square) - 10_000.0).abs() < 150.0 && (path_length(&square) - 400.0).abs() < 1.0);
        assert_eq!((distance_text(999.94), distance_text(1236.0)), ("999.9 m".into(), "1.236 km".into()));
        assert_eq!((area_text(1623.6), area_text(2_500_000.0)), ("1,624 m²".into(), "2.500 km²".into()));
    }
}
