//! Moving in a map or along an axis with a mouse wheel or a trackpad, as in rosm. A wheel zooms by notches; on a trackpad two
//! fingers move what is under them and a pinch zooms.

use crate::view::{zoom_after_steps, MapView, LAST_ZOOM, STEPS_PER_LEVEL};
use egui::{Event, MouseWheelUnit, Pos2, TouchPhase, Ui, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};

/// Two-finger scroll worth one wheel notch when it zooms (Cmd or Ctrl held), in points.
const POINTS_PER_NOTCH: f64 = 50.0;
/// Set by macOS for a double tap with two fingers (`mac.rs`), which egui does not pass on.
pub static TWO_FINGER_DOUBLE_TAP: AtomicBool = AtomicBool::new(false);

/// What the wheel and the trackpad did this frame.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Navigation {
    /// Two-finger scroll, in points: what is shown follows the fingers.
    pub scroll: Vec2,
    /// Whole notches of a mouse wheel, positive to zoom in.
    wheel_notches: i32,
    /// Two-finger scroll with Cmd or Ctrl held, counted in notches.
    scrolled_notches: f64,
    /// Pinch, in levels: 1.0 shows everything twice as large.
    pinch: f64,
    double_tap: bool,
}

impl Navigation {
    /// The gestures of this frame. To be read once, for what is under the pointer.
    pub fn read(ui: &Ui) -> Navigation {
        let latch_id = egui::Id::new(("scroll_may_zoom", ui.ctx().viewport_id()));
        let mut scroll_may_zoom = ui.data(|data| data.get_temp(latch_id)).unwrap_or(true);
        let mut navigation = ui.input(|input| Navigation::of_events(&input.events, &mut scroll_may_zoom));
        ui.data_mut(|data| data.insert_temp(latch_id, scroll_may_zoom));
        // a finger that brushes the trackpad must not pull the map from under a drag
        if ui.input(|input| input.pointer.any_down()) {
            navigation.scroll = Vec2::ZERO;
        }
        navigation.double_tap = TWO_FINGER_DOUBLE_TAP.load(Ordering::Relaxed);
        navigation
    }

    /// `scroll_may_zoom`: false during a scroll begun without Cmd. macOS goes on scrolling after the fingers left: pressing Cmd+Z
    /// meanwhile must not zoom.
    fn of_events(events: &[Event], scroll_may_zoom: &mut bool) -> Navigation {
        let mut navigation = Navigation::default();
        for event in events {
            match *event {
                Event::MouseWheel { unit: MouseWheelUnit::Point, delta, modifiers, phase } => {
                    let has_zoom_key = modifiers.command || modifiers.ctrl;
                    if phase == TouchPhase::Start {
                        *scroll_may_zoom = has_zoom_key;
                    }
                    if has_zoom_key && *scroll_may_zoom {
                        navigation.scrolled_notches += delta.y as f64 / POINTS_PER_NOTCH;
                    } else {
                        navigation.scroll += delta;
                    }
                    if matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
                        *scroll_may_zoom = true;
                    }
                }
                // 0 when it only scrolls sideways, whose `signum` is 1
                Event::MouseWheel { delta, .. } if delta.y != 0.0 => navigation.wheel_notches += delta.y.signum() as i32,
                Event::Zoom(factor) if factor > 0.0 => navigation.pinch += (factor as f64).log2(),
                _ => {}
            }
        }
        navigation
    }

    /// By whole steps with a wheel, continuously with the fingers. A double tap shows one level closer.
    pub fn zoom_after(&self, zoom: f64) -> f64 {
        let notches = self.wheel_notches + if self.double_tap { STEPS_PER_LEVEL as i32 } else { 0 };
        let zoom = if notches == 0 { zoom } else { zoom_after_steps(zoom, notches) };
        (zoom + self.scrolled_notches / STEPS_PER_LEVEL + self.pinch).clamp(0.0, LAST_ZOOM)
    }

    /// The same for what is not a map: how many times closer.
    pub fn enlargement(&self) -> f64 {
        ((self.wheel_notches as f64 + self.scrolled_notches) / STEPS_PER_LEVEL + self.pinch + if self.double_tap { 1.0 } else { 0.0 }).exp2()
    }

    /// Moves and zooms a map, the pointer being at `at`.
    pub fn apply_to(&self, view: &mut MapView, at: Pos2) {
        if self.scroll != Vec2::ZERO {
            view.pan(self.scroll);
        }
        let zoom = self.zoom_after(view.zoom);
        if zoom != view.zoom {
            view.zoom_to(zoom, at);
        }
    }
}

/// To be called at the end of a frame: a double tap nobody took is forgotten.
pub fn end_frame() {
    TWO_FINGER_DOUBLE_TAP.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, Rect};

    fn wheel(unit: MouseWheelUnit, delta: Vec2, modifiers: Modifiers, phase: TouchPhase) -> Event {
        Event::MouseWheel { unit, delta, modifiers, phase }
    }

    #[test]
    fn a_wheel_zooms_and_fingers_move() {
        let (none, moved) = (Modifiers::NONE, TouchPhase::Move);
        let read = |events: &[Event]| Navigation::of_events(events, &mut true);
        assert_eq!(read(&[wheel(MouseWheelUnit::Line, Vec2::new(0.0, 0.3), none, moved)]).wheel_notches, 1);
        assert_eq!(read(&[wheel(MouseWheelUnit::Line, Vec2::new(4.0, 0.0), none, moved)]), Navigation::default());
        let scrolled = read(&[wheel(MouseWheelUnit::Point, Vec2::new(3.0, -8.0), none, moved)]);
        assert_eq!(scrolled, Navigation { scroll: Vec2::new(3.0, -8.0), ..Default::default() });
        let zoomed = read(&[wheel(MouseWheelUnit::Point, Vec2::new(3.0, 100.0), Modifiers::COMMAND, moved)]);
        assert_eq!(zoomed, Navigation { scrolled_notches: 2.0, ..Default::default() });
        assert_eq!(read(&[Event::Zoom(2.0), Event::Zoom(2.0)]).pinch, 2.0);
    }

    #[test]
    fn cmd_pressed_while_the_scroll_runs_out_does_not_zoom() {
        let mut scroll_may_zoom = true;
        let mut read = |modifiers, phase| Navigation::of_events(&[wheel(MouseWheelUnit::Point, Vec2::new(0.0, 60.0), modifiers, phase)], &mut scroll_may_zoom).scrolled_notches;
        assert_eq!(read(Modifiers::NONE, TouchPhase::Start), 0.0);
        assert_eq!(read(Modifiers::COMMAND, TouchPhase::Move), 0.0);
        assert_eq!(read(Modifiers::NONE, TouchPhase::End), 0.0);
        assert!(read(Modifiers::COMMAND, TouchPhase::Start) > 0.0);
    }

    #[test]
    fn a_wheel_zooms_by_steps_and_fingers_continuously() {
        let zoomed = |navigation: Navigation| navigation.zoom_after(14.0);
        assert_eq!(zoomed(Navigation { wheel_notches: -1, ..Default::default() }), 13.5);
        assert_eq!(zoomed(Navigation { double_tap: true, ..Default::default() }), 15.0);
        assert_eq!(zoomed(Navigation { pinch: 0.125, ..Default::default() }), 14.125);
        assert_eq!(zoomed(Navigation { scrolled_notches: -0.5, ..Default::default() }), 13.75);
        assert_eq!(zoomed(Navigation { pinch: 100.0, ..Default::default() }), LAST_ZOOM);
        assert_eq!(Navigation { wheel_notches: 1, pinch: 0.5, ..Default::default() }.enlargement(), 2.0);
        assert_eq!(Navigation::default().enlargement(), 1.0);
    }

    #[test]
    fn a_map_follows_two_fingers_and_a_pinch_keeps_what_is_under_the_pointer() {
        let mut view = MapView { center: crate::view::spot_of(43.41, 3.7), zoom: 14.0, rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0)) };
        let at = Pos2::new(200.0, 300.0);
        let held = view.to_spot(at);
        let is_near = |spot: [f64; 2]| (0..2).all(|i| (held[i] - spot[i]).abs() < 1e-12);
        Navigation { scroll: Vec2::new(35.0, -12.0), ..Default::default() }.apply_to(&mut view, at);
        assert!(view.zoom == 14.0 && is_near(view.to_spot(Pos2::new(235.0, 288.0))));
        Navigation { pinch: 0.3, ..Default::default() }.apply_to(&mut view, Pos2::new(235.0, 288.0));
        assert!(view.zoom == 14.3 && is_near(view.to_spot(Pos2::new(235.0, 288.0))));
    }
}
