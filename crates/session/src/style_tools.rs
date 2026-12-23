//! What the style tools of a window ask of the world: which rules draw what it shows. The style comes with the question, for the one
//! on screen may be ahead of the draft of the host; only what its rules apply to counts, see `selectors`.

use crate::geometry::{from_place, MapSpot};
use crate::host::{Host, Question};
use crate::objects::{level_of, shapes_near, FindNear, NearShape};
use crate::outline::{lighten, Outline};
use crate::right::Refusal;
use crate::wire::wire;
use map::{Fonts, Rule, Style};
use std::collections::HashSet;
use store::{Db, Frame, Geometry, Revision, Shape};

/// Places read for one outline: beyond, it tells no more.
const MOST_READ: usize = 200_000;

/// What a window shows of the map.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SeenPart {
    pub frame: Frame,
    /// The zoom of its shapes, see `level_of`.
    pub zoom: u8,
    /// None: as it is now.
    pub at: Option<Revision>,
}

/// The rules of a style without what they draw: enough to know which one draws a shape, and the same as long as only looks change.
pub fn selectors(style: &Style) -> Style {
    let bare = |rule: &Rule| Rule { zooms: rule.zooms, hidden: rule.hidden, ..Rule::new(&rule.id, &rule.id, rule.group, rule.geometry, rule.any_of.clone()) };
    let mut selectors = Style::default();
    selectors.name.clone_from(&style.name);
    *selectors.rules_mut() = style.rules().iter().map(bare).collect();
    selectors
}

/// The identities of the rules that draw something there.
#[derive(Clone, PartialEq, Debug)]
pub struct FindRulesUsed {
    pub selectors: Style,
    pub seen: SeenPart,
}

impl Question for FindRulesUsed {
    type Answer = Vec<String>;

    fn answer(self, host: &Host) -> Result<Vec<String>, Refusal> {
        Ok(rules_used(&*host.world.read()?, &self)?)
    }
}

fn rules_used(db: &Db, FindRulesUsed { selectors, seen }: &FindRulesUsed) -> store::Result<Vec<String>> {
    let mut used: HashSet<&str> = HashSet::new();
    db.shapes(seen.frame, seen.zoom, seen.at, &mut |shape| {
        used.extend(selectors.rules_for(&shape, seen.zoom).into_iter().map(|rule| rule.id.as_str()));
        Ok(())
    })?;
    Ok(used.into_iter().map(str::to_string).collect())
}

/// What one rule draws there. 16 bytes for each place.
#[derive(Clone, PartialEq, Debug)]
pub struct FindRuleOutline {
    pub selectors: Style,
    /// Its identity.
    pub rule: String,
    pub seen: SeenPart,
    /// Of the outline, which is made coarser if it has more.
    pub most_places: u32,
}

impl Question for FindRuleOutline {
    type Answer = Outline;

    fn answer(self, host: &Host) -> Result<Outline, Refusal> {
        Ok(rule_outline(&*host.world.read()?, &self)?)
    }
}

fn rule_outline(db: &Db, FindRuleOutline { selectors, rule, seen, most_places }: &FindRuleOutline) -> store::Result<Outline> {
    let (mut outline, mut places) = (Outline::default(), 0);
    db.shapes(seen.frame, seen.zoom, seen.at, &mut |shape| {
        if places > MOST_READ || !selectors.rules_for(&shape, seen.zoom).iter().any(|found| found.id == *rule) {
            return Ok(());
        }
        for part in &shape.parts {
            places += part.len();
            let mut line: Vec<MapSpot> = part.iter().map(|place| place.map(from_place)).collect();
            match shape.geometry {
                Geometry::Point => outline.points.append(&mut line),
                Geometry::Line => outline.lines.push(line),
                Geometry::Area => {
                    line.extend(line.first().copied());
                    outline.lines.push(line);
                }
            }
        }
        Ok(())
    })?;
    lighten([&mut outline].into_iter(), *most_places);
    Ok(outline)
}

/// All that is drawn at a spot, for the window to find the rule that draws it.
#[derive(Clone, PartialEq, Debug)]
pub struct FindUnder {
    pub spot: MapSpot,
    /// As in `FindNear`.
    pub zoom: f64,
    /// None: as it is now.
    pub at: Option<Revision>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Under {
    pub near: Vec<NearShape>,
    /// The land or the sea there, without its geometry. None: what covers a world where nothing is drawn.
    pub ground: Option<Shape>,
}

impl Question for FindUnder {
    type Answer = Under;

    fn answer(self, host: &Host) -> Result<Under, Refusal> {
        let db = host.world.read()?;
        let FindUnder { spot, zoom, at } = self;
        Ok(Under { near: shapes_near(&db, &FindNear { spot, zoom, at, is_for_name: false })?, ground: ground(&db, &self)? })
    }
}

/// The smallest that is around the spot: an island in a sea.
fn ground(db: &Db, &FindUnder { spot, zoom, at }: &FindUnder) -> store::Result<Option<Shape>> {
    let mut ground: Option<(f64, Shape)> = None;
    let place = spot.map(|axis| (axis * u32::MAX as f64) as u32);
    db.shapes(Frame { min: place, max: place }, level_of(zoom), at, &mut |mut shape| {
        if shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea")) {
            let rings: Vec<Vec<MapSpot>> = std::mem::take(&mut shape.parts).iter().map(|ring| ring.iter().map(|place| place.map(from_place)).collect()).collect();
            let width = osm::bbox(rings.iter().flatten().copied()).map_or(0.0, |[left, _, right, _]| right - left);
            if rings.iter().filter(|ring| osm::point_in_ring(spot, ring)).count() % 2 == 1 && ground.as_ref().is_none_or(|ground| width < ground.0) {
                ground = Some((width, shape));
            }
        }
        Ok(())
    })?;
    Ok(ground.map(|ground| ground.1))
}

/// The fonts that a style may name: those of the computer that draws the map, in the order of their names.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadFontFamilies;

impl Question for ReadFontFamilies {
    type Answer = Vec<String>;

    fn answer(self, _: &Host) -> Result<Vec<String>, Refusal> {
        Ok(Fonts::usual().families())
    }
}

wire!(struct SeenPart { frame, zoom, at });
wire!(struct FindRulesUsed { selectors, seen });
wire!(struct FindRuleOutline { selectors, rule, seen, most_places });
wire!(struct FindUnder { spot, zoom, at });
wire!(struct Under { near, ground });
wire!(struct ReadFontFamilies {});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, encode};
    use store::{Action, Change, Data, World};

    #[test]
    fn rules_are_found_from_the_map() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        let create = |id, tag: Option<(&str, &str)>, data| Change { action: Action::Create, id, version: 0, tags: tag.into_iter().map(|(key, value)| (key.into(), value.into())).collect(), data };
        // an island of 0.02 degrees, its coast with the land on the left, and a road from west to east
        let corners = [(0, 0), (0, 200_000), (200_000, 200_000), (200_000, 0), (100_000, 50_000), (100_000, 150_000)];
        let mut changes: Vec<Change> = (1..).zip(corners).map(|(id, (lat, lon))| create(-id, None, Data::Node { lat, lon })).collect();
        changes.push(create(-1, Some(("natural", "coastline")), Data::Way(vec![-1, -2, -3, -4, -1])));
        changes.push(create(-2, Some(("highway", "primary")), Data::Way(vec![-5, -6])));
        edit.upload(changeset, &changes).unwrap();
        edit.commit().unwrap();

        let db = world.read().unwrap();
        let selectors = selectors(&Style::atlas());
        let [north_west, south_east] = [(300_000, -100_000), (-100_000, 300_000)].map(|(lat, lon)| store::project(lat, lon));
        let seen = SeenPart { frame: Frame { min: north_west, max: south_east }, zoom: 14, at: None };
        let used = rules_used(&db, &FindRulesUsed { selectors: selectors.clone(), seen }).unwrap();
        let is_used = |rule: &str| used.iter().any(|used| used == rule);
        assert!(is_used("primary") && is_used("land") && !is_used("motorway"), "{used:?}");
        let outline = |rule: &str| rule_outline(&db, &FindRuleOutline { selectors: selectors.clone(), rule: rule.into(), seen, most_places: 1000 }).unwrap();
        assert_eq!((outline("primary").lines.len(), outline("primary").lines[0].len(), outline("primary").points.len()), (1, 2, 0));
        assert!(outline("motorway").corners().is_none());

        let under = |lat, lon| {
            let shape = ground(&db, &FindUnder { spot: store::project(lat, lon).map(from_place), zoom: 14.0, at: None }).unwrap();
            shape.and_then(|shape| shape.tag("natural").map(str::to_string))
        };
        assert_eq!([under(50_000, 100_000), under(-100_000, 100_000)], [Some("land".to_string()), None]);
    }

    #[test]
    fn looks_do_not_change_what_rules_apply_to() {
        for (word, style) in map::built_in_styles() {
            let bare = selectors(&style);
            assert!(decode::<Style>(&encode(&bare)).is_ok_and(|back| back == bare), "{word}");
            let mut changed = style.clone();
            changed.palette[0].rgb = [1, 2, 3];
            changed.rules_mut().iter_mut().for_each(|rule| (rule.line, rule.name) = (None, "Other".into()));
            assert!(selectors(&changed) == bare, "{word}");
            changed.rules_mut()[0].hidden ^= true;
            assert!(selectors(&changed) != bare, "{word}");
        }
    }
}
