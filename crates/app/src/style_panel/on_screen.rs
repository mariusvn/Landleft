//! Which rules draw what is in the window. The host reads the world, and the window decides with its own style.

use crate::pick::hits;
use crate::view::MapView;
use map::Style;
use session::{SeenPart, Under};
use store::{Frame, Revision, Shape};

/// All that decides which rules draw what in the window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moment {
    pub view: MapView,
    /// `Selectors::number`.
    pub selectors: u64,
    pub revision: Revision,
    pub past: Option<Revision>,
}

impl Moment {
    pub fn seen(&self) -> SeenPart {
        let place = |at| self.view.to_spot(at).map(|axis| (axis.clamp(0.0, 1.0) * u32::MAX as f64) as u32);
        SeenPart { frame: Frame { min: place(self.view.rect.min), max: place(self.view.rect.max) }, zoom: self.view.level(), at: self.past }
    }
}

/// What the rules of the style on screen apply to. It has the same number as long as only colours and sizes change: what somebody
/// moves without pause in another window must not have the world read again each time.
pub struct Selectors {
    /// `WorldStyles::version` when they were compared last.
    pub version: u64,
    pub number: u64,
    pub style: Style,
}

impl Selectors {
    pub fn follow(known: Option<Selectors>, style: &Style, version: u64) -> Selectors {
        match known {
            Some(known) if known.version == version => known,
            known => {
                let now = session::selectors(style);
                let number = known.map_or(0, |known| known.number + u64::from(known.style != now));
                Selectors { version, number, style: now }
            }
        }
    }
}

#[derive(PartialEq, Debug)]
pub enum Picked {
    Rule(String),
    /// By those of the program for what a style does not know.
    BuiltIn,
    Nothing,
}

/// The rule that draws the thing at a spot, the topmost one; that of the land or of the sea where there is nothing else.
pub fn rule_at(under: &Under, style: &Style, view: &MapView) -> Picked {
    let picked = |shape: &Shape| {
        let rule = style.rules_for(shape, view.level()).first().map(|rule| rule.id.clone())?;
        Some(if style.rules().iter().any(|own| own.id == rule) { Picked::Rule(rule) } else { Picked::BuiltIn })
    };
    let found = hits(&under.near, style, view).into_iter().find_map(|found| {
        let near = under.near.iter().find(|near| (near.shape.kind, near.shape.id) == (found.kind, found.id))?;
        picked(&near.shape)
    });
    found.or_else(|| under.ground.as_ref().and_then(picked)).unwrap_or(Picked::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Rect};
    use session::NearShape;
    use store::{Geometry, Kind};

    #[test]
    fn a_rule_is_picked_from_what_is_under_the_pointer() {
        let shape = |geometry, key: &str, value: &str| Shape { kind: Kind::Way, id: 1, geometry, tags: vec![(key.into(), value.into())], models: vec![], parts: vec![] };
        let near = |shape, distance| NearShape { shape, is_inside: false, distance, size: 0.0 };
        let view = MapView { center: [0.5; 2], zoom: 14.0, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)) };
        let style = Style::atlas();
        let picked = |near: Vec<NearShape>, ground: Option<Shape>| rule_at(&Under { near, ground }, &style, &view);
        let land = || Some(shape(Geometry::Area, "natural", "land"));
        assert_eq!(picked(vec![near(shape(Geometry::Line, "highway", "primary"), 1.0)], land()), Picked::Rule("primary".into()));
        assert_eq!(picked(vec![near(shape(Geometry::Line, "highway", "primary"), 39.0)], land()), Picked::Rule("land".into()));
        assert_eq!(picked(vec![], None), Picked::Nothing);
    }

    #[test]
    fn a_colour_does_not_have_the_world_read_again() {
        let mut style = Style::atlas();
        let first = Selectors::follow(None, &style, 1);
        style.palette[0].rgb = [1, 2, 3];
        let second = Selectors::follow(Some(first), &style, 2);
        style.rules_mut()[0].hidden ^= true;
        assert_eq!((second.number, Selectors::follow(Some(second), &style, 3).number), (0, 1));
    }
}
