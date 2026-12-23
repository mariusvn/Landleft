//! A style: rules saying "this tag, from this zoom, looks like this". Its text is described in `format`.

use crate::format::Setting;
use crate::icon::OWN;
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, OnceLock};
use store::{Base, Geometry, Shape};

/// The last zoom that is drawn.
pub const LAST_ZOOM: u8 = store::BANDS[store::BANDS.len() - 1].1;

/// Subjects of the style panel. The order in which rules are drawn is that of the rules, whatever their group.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Group {
    Water,
    /// What covers the ground: neighbouring rules of this group are drawn together, the largest areas first, so that a
    /// meadow shows inside a forest and a grove inside a meadow.
    Land,
    Buildings,
    Roads,
    Rail,
    Boundaries,
    Places,
    PointsOfInterest,
    InventedTags,
}

impl Group {
    pub const ALL: [Group; 9] =
        [Group::Water, Group::Land, Group::Buildings, Group::Roads, Group::Rail, Group::Boundaries, Group::Places, Group::PointsOfInterest, Group::InventedTags];

    /// In English, as in the text of a style; `label` is for the screen.
    pub fn name(self) -> &'static str {
        ["Water", "Land", "Buildings", "Roads", "Rail", "Boundaries", "Places", "Points of interest", "Invented tags"][self as usize]
    }

    pub fn label(self) -> &'static str {
        use i18n::tr;
        [tr!("Water"), tr!("Land"), tr!("Buildings"), tr!("Roads"), tr!("Rail"), tr!("Boundaries"), tr!("Places"), tr!("Points of interest"), tr!("Invented tags")][self as usize]
    }
}

/// First and last zoom, both included.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Zooms {
    pub first: u8,
    pub last: u8,
}

impl Zooms {
    pub const ALL: Zooms = Zooms { first: 0, last: LAST_ZOOM };

    pub fn contains(self, zoom: u8) -> bool {
        (self.first..=self.last).contains(&zoom)
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Paint {
    /// A colour of the palette.
    Named(String),
    Exact([u8; 3]),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Colour {
    pub paint: Paint,
    /// In percent.
    pub opacity: u8,
}

impl Colour {
    pub const fn exact(rgb: [u8; 3]) -> Colour {
        Colour { paint: Paint::Exact(rgb), opacity: 100 }
    }

    pub fn named(name: &str) -> Colour {
        Colour { paint: Paint::Named(name.to_string()), opacity: 100 }
    }
}

impl Default for Colour {
    fn default() -> Colour {
        Colour::exact([0x80; 3])
    }
}

/// One named colour of a style.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Swatch {
    pub name: String,
    pub rgb: [u8; 3],
    pub comments: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// Of a 256 px tile.
    Pixels,
    /// On the ground.
    Metres,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stop {
    pub zoom: u8,
    pub value: f64,
    pub unit: Unit,
}

/// A width or a length that changes with the zoom: stops in increasing zooms, never empty. The zoom of a lone stop does
/// not count.
#[derive(Clone, Debug)]
pub struct Size(pub Vec<Stop>);

/// Two that are written the same are the same.
impl PartialEq for Size {
    fn eq(&self, other: &Size) -> bool {
        match (&self.0[..], &other.0[..]) {
            ([only], [other]) => (only.value, only.unit) == (other.value, other.unit),
            (stops, others) => stops == others,
        }
    }
}

impl Size {
    pub fn pixels(value: f64) -> Size {
        Size(vec![Stop { zoom: 0, value, unit: Unit::Pixels }])
    }

    /// In pixels. Between two stops the value is multiplied by the same factor at each zoom, as a map's scale is; before the
    /// first and after the last, pixels stay what they are and metres follow the ground.
    pub fn at(&self, zoom: u8, pixels_per_metre: f64) -> f64 {
        let pixels_at = |stop: &Stop, zoom_of_value: u8| match stop.unit {
            Unit::Pixels => stop.value,
            Unit::Metres => stop.value * pixels_per_metre * 2f64.powi(zoom_of_value as i32 - zoom as i32),
        };
        let after = self.0.partition_point(|stop| stop.zoom <= zoom);
        match (after.checked_sub(1).and_then(|before| self.0.get(before)), self.0.get(after)) {
            (Some(before), Some(after)) => {
                let (from, to) = (pixels_at(before, before.zoom), pixels_at(after, after.zoom));
                let part = (zoom - before.zoom) as f64 / (after.zoom - before.zoom) as f64;
                // no factor leads from or to nothing
                if from > 0.0 && to > 0.0 { from * (to / from).powf(part) } else { from + (to - from) * part }
            }
            (Some(only), None) | (None, Some(only)) => pixels_at(only, zoom),
            (None, None) => 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caps {
    Round,
    Flat,
    Square,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Along lines; names of points and areas are in the middle all the same.
    Along,
    Middle,
}

/// Declares an effect: its fields, their word in the text and the value they have when the text does not say.
macro_rules! effect {
    ($(#[$doc:meta])* $name:ident { $(#[$head_doc:meta])* $head:ident: $head_type:ty = $head_default:expr, $($(#[$field_doc:meta])* $field:ident $word:literal: $type:ty = $default:expr,)* }) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Debug)]
        pub struct $name {
            $(#[$head_doc])*
            pub $head: $head_type,
            $($(#[$field_doc])* pub $field: $type,)*
        }

        impl Default for $name {
            fn default() -> $name {
                $name { $head: $head_default, $($field: $default,)* }
            }
        }

        impl Setting for $name {
            #[allow(unused_variables)]
            fn read(text: &str) -> Result<$name, String> {
                let mut parts = crate::format::split(text, ',').into_iter();
                let words: &[&str] = &[$($word),*];
                #[allow(unused_mut, clippy::needless_update)]
                let mut effect = $name { $head: Setting::read(parts.next().unwrap_or_default())?, ..$name::default() };
                for part in parts {
                    let (word, value) = part.split_once(char::is_whitespace).unwrap_or((part, ""));
                    let result = match word {
                        $($word => Setting::read(value.trim()).map(|value| effect.$field = value),)*
                        _ => Err(i18n::tr!("not known here, only: {words}", words = words.join(", "))),
                    };
                    result.map_err(|problem| format!("{word}: {problem}"))?;
                }
                Ok(effect)
            }

            fn write(&self) -> String {
                #[allow(unused_variables)]
                let default = $name::default();
                #[allow(unused_mut)]
                let mut text = self.$head.write();
                $(if self.$field != default.$field {
                    text += format!(", {} {}", $word, self.$field.write()).trim_end();
                })*
                text
            }
        }
    };
}

effect!(
    /// The inside of an area.
    Fill { colour: Colour = Colour::default(), }
);
effect!(
    /// Slanted lines inside an area, drawn over its fill and aligned on the world.
    Hatch {
        colour: Colour = Colour::default(),
        spacing "spacing": Size = Size::pixels(9.0),
        width "width": Size = Size::pixels(1.2),
        /// Degrees, clockwise from an horizontal line.
        angle "angle": f64 = 45.0,
        /// A second set of lines, across the first.
        crossed "crossed": bool = false,
    }
);
effect!(
    /// A symbol repeated inside an area, aligned on the world.
    Pattern {
        icon: String = String::new(),
        colour "colour": Colour = Colour::default(),
        size "size": Size = Size::pixels(10.0),
        spacing "spacing": Size = Size::pixels(28.0),
    }
);
effect!(
    Line {
        colour: Colour = Colour::default(),
        width "width": Size = Size::pixels(1.0),
        /// Pixels drawn, not drawn, drawn…; empty: solid.
        dash "dash": Vec<f64> = Vec::new(),
        /// None: round, or flat for dashes.
        caps "caps": Option<Caps> = None,
    }
);
effect!(
    /// The edge of an area, or both sides of a line.
    Outline {
        colour: Colour = Colour::default(),
        width "width": Size = Size::pixels(0.8),
        dash "dash": Vec<f64> = Vec::new(),
    }
);
effect!(
    /// The same shape under it, moved down and right.
    Shadow {
        colour: Colour = Colour { opacity: 15, ..Colour::exact([0; 3]) },
        offset "offset": Size = Size::pixels(2.0),
    }
);
effect!(
    /// A line in the middle of a line.
    Centre {
        colour: Colour = Colour::default(),
        width "width": Size = Size::pixels(1.0),
        dash "dash": Vec<f64> = Vec::new(),
    }
);
effect!(
    /// Short strokes across a line, like railway sleepers.
    Ticks {
        colour: Colour = Colour::default(),
        length "length": Size = Size::pixels(5.0),
        width "width": Size = Size::pixels(1.0),
        spacing "spacing": Size = Size::pixels(8.0),
    }
);
effect!(
    /// Symbols following a line.
    Symbols {
        icon: String = String::new(),
        colour "colour": Colour = Colour::default(),
        size "size": Size = Size::pixels(8.0),
        spacing "spacing": Size = Size::pixels(60.0),
    }
);
effect!(
    /// Arrows in the direction of traffic, on lines that say `oneway=yes` or `-1`.
    Arrows {
        colour: Colour = Colour::default(),
        size "size": Size = Size::pixels(8.0),
        spacing "spacing": Size = Size::pixels(110.0),
    }
);
effect!(
    /// Lines that follow the inside of an area's edge, further and further apart, as old maps draw the sea. The area needs an
    /// opaque fill. Those of the rule for `natural=sea` follow every coast, that of an island in the ocean included.
    Shore {
        colour: Colour = Colour::default(),
        lines "lines": u8 = 4,
        /// Between the edge and the first line; the next gaps grow by half of it each time.
        spacing "spacing": Size = Size::pixels(3.0),
        width "width": Size = Size::pixels(0.9),
    }
);
impl Shore {
    /// Distance from the edge to a line, counted from 1, in pixels.
    pub(crate) fn distance(&self, line: u8, zoom: u8, pixels_per_metre: f64) -> f64 {
        self.spacing.at(zoom, pixels_per_metre) * line as f64 * (line as f64 + 3.0) / 4.0
    }

    pub(crate) fn reach(&self, zoom: u8, pixels_per_metre: f64) -> f64 {
        self.distance(self.lines, zoom, pixels_per_metre) + self.width.at(zoom, pixels_per_metre)
    }
}
effect!(
    /// A name.
    Label {
        /// The tag that holds it.
        tag: String = "name".to_string(),
        size "size": Size = Size::pixels(11.0),
        colour "colour": Colour = Colour::exact([0x30; 3]),
        halo "halo": Option<Colour> = None,
        halo_width "halo-width": f64 = 1.3,
        /// The first one that is there is used; empty: those of the style.
        fonts "font": Vec<String> = Vec::new(),
        bold "bold": bool = false,
        italic "italic": bool = false,
        capitals "capitals": bool = false,
        /// Added between letters.
        spacing "spacing": Size = Size::pixels(0.0),
        place "place": Place = Place::Along,
        /// Width after which a name in the middle takes another line, in heights of its letters; 0: never.
        wrap "wrap": f64 = 8.5,
        /// Distance between two copies along a line.
        every "every": Size = Size::pixels(480.0),
        zooms "zooms": Zooms = Zooms::ALL,
    }
);
effect!(
    /// A road number in a box.
    Shield {
        tag: String = "ref".to_string(),
        size "size": Size = Size::pixels(9.5),
        colour "colour": Colour = Colour::exact([0xff; 3]),
        fill "fill": Colour = Colour::default(),
        outline "outline": Option<Colour> = None,
        every "every": Size = Size::pixels(420.0),
        zooms "zooms": Zooms = Zooms::ALL,
    }
);
effect!(
    Icon {
        /// `auto`: the one named after a tag of the shape, or a dot.
        name: String = "auto".to_string(),
        /// None: its own colours.
        colour "colour": Option<Colour> = None,
        size "size": Size = Size::pixels(14.0),
        halo "halo": Option<Colour> = None,
        zooms "zooms": Zooms = Zooms::ALL,
    }
);

/// `key=one,two`: the tag has one of the values; `*` stands for any value but "no".
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Condition {
    pub key: String,
    pub values: Vec<String>,
}

impl Condition {
    pub(crate) fn accepts(&self, value: &str) -> bool {
        self.values.iter().any(|accepted| if accepted == "*" { value != "no" } else { accepted == value })
    }
}

/// Declares a rule and the lines of text that hold its effects, in the order of the rule panel.
macro_rules! rule {
    ($($(#[$doc:meta])* $field:ident $word:literal: $type:ident,)*) => {
        #[derive(Clone, PartialEq, Debug)]
        pub struct Rule {
            /// Its identity, which stays when everything else changes; unique in the style.
            pub id: String,
            /// Shown in the style panel.
            pub name: String,
            pub group: Group,
            pub comments: Vec<String>,
            pub geometry: Geometry,
            /// It draws a shape that fulfils all the conditions of one of these lists. An empty list accepts any shape, but
            /// only those that no other rule of the style knows.
            pub any_of: Vec<Vec<Condition>>,
            pub zooms: Zooms,
            pub hidden: bool,
            $($(#[$doc])* pub $field: Option<$type>,)*
        }

        impl Rule {
            pub fn new(id: &str, name: &str, group: Group, geometry: Geometry, any_of: Vec<Vec<Condition>>) -> Rule {
                Rule { id: id.into(), name: name.into(), group, comments: Vec::new(), geometry, any_of, zooms: Zooms::ALL, hidden: false, $($field: None,)* }
            }

            /// Reads one line of its text; None: no effect has this name.
            pub(crate) fn read_effect(&mut self, word: &str, text: &str) -> Option<Result<(), String>> {
                match word {
                    $($word => Some(if self.$field.is_some() { Err(i18n::tr!("given twice").to_string()) } else { Setting::read(text).map(|effect| self.$field = Some(effect)) }),)*
                    _ => None,
                }
            }

            /// The word and the text of each of its effects.
            pub fn effects(&self) -> Vec<(&'static str, String)> {
                [$(($word, self.$field.as_ref().map(|effect| effect.write())),)*].into_iter().filter_map(|(word, text)| Some((word, text?))).collect()
            }
        }
    };
}

rule!(
    fill "fill": Fill,
    hatch "hatch": Hatch,
    pattern "pattern": Pattern,
    line "line": Line,
    outline "outline": Outline,
    shadow "shadow": Shadow,
    centre "centre": Centre,
    ticks "ticks": Ticks,
    symbols "symbols": Symbols,
    arrows "arrows": Arrows,
    shore "shore": Shore,
    label "label": Label,
    shield "shield": Shield,
    icon "icon": Icon,
);

impl Rule {
    /// The icons of the world that it draws, by name.
    pub fn own_icons(&self) -> impl Iterator<Item = &str> {
        let named = [self.pattern.as_ref().map(|pattern| &pattern.icon), self.symbols.as_ref().map(|symbols| &symbols.icon), self.icon.as_ref().map(|icon| &icon.name)];
        named.into_iter().flatten().map(String::as_str).filter(|name| name.starts_with(OWN))
    }

    fn colours_mut(&mut self) -> impl Iterator<Item = &mut Colour> {
        let plain = [
            self.fill.as_mut().map(|fill| &mut fill.colour),
            self.hatch.as_mut().map(|hatch| &mut hatch.colour),
            self.pattern.as_mut().map(|pattern| &mut pattern.colour),
            self.line.as_mut().map(|line| &mut line.colour),
            self.outline.as_mut().map(|outline| &mut outline.colour),
            self.shadow.as_mut().map(|shadow| &mut shadow.colour),
            self.centre.as_mut().map(|centre| &mut centre.colour),
            self.ticks.as_mut().map(|ticks| &mut ticks.colour),
            self.symbols.as_mut().map(|symbols| &mut symbols.colour),
            self.arrows.as_mut().map(|arrows| &mut arrows.colour),
            self.shore.as_mut().map(|shore| &mut shore.colour),
        ];
        let label = self.label.as_mut().map(|label| [Some(&mut label.colour), label.halo.as_mut(), None]);
        let shield = self.shield.as_mut().map(|shield| [Some(&mut shield.colour), Some(&mut shield.fill), shield.outline.as_mut()]);
        let icon = self.icon.as_mut().map(|icon| [icon.colour.as_mut(), icon.halo.as_mut(), None]);
        plain.into_iter().chain([label, shield, icon].into_iter().flatten().flatten()).flatten()
    }
}

/// Tags about the data, not about the thing, as when shapes are prepared: alone, they draw nothing.
fn tells_something(key: &str, value: &str) -> bool {
    let about_data = ["FIXME", "attribution", "comment", "converted_by", "created_by", "fixme", "note", "source"].contains(&key.split(':').next().unwrap_or(key));
    // of a thing that other tags name
    let describes = ["access", "area", "bus", "door", "end_date", "height", "level", "lit", "location", "operator", "population", "start_date", "surface", "tactile_paving"].contains(&key);
    let assembles = key == "type" && ["multipolygon", "boundary"].contains(&value);
    !about_data && !describes && !assembles && value != "no"
}

/// `disused:shop=bakery`: the name of what is not there, or not yet.
fn is_gone(key: &str) -> bool {
    key.split_once(':').is_some_and(|(state, _)| ["abandoned", "demolished", "destroyed", "disused", "planned", "proposed", "razed", "removed", "was"].contains(&state))
}

/// What a thing that is gone may still have.
fn outlives(key: &str) -> bool {
    key.contains(':') || ["alt_name", "description", "image", "name", "old_name", "ref", "short_name", "website", "wikidata", "wikipedia"].contains(&key)
}

/// Where to look for the rules of a shape: key -> (rule, one of its lists of conditions).
#[derive(Debug, Default)]
struct Index(OnceLock<HashMap<String, Vec<(usize, usize)>>>);

impl Clone for Index {
    fn clone(&self) -> Index {
        Index::default()
    }
}

impl PartialEq for Index {
    fn eq(&self, _: &Index) -> bool {
        true
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Style {
    pub name: String,
    /// Those at the head of its text.
    pub comments: Vec<String>,
    /// The first one that is there is used.
    pub fonts: Vec<String>,
    /// What a world made of land is covered with before anything is drawn.
    pub land: Colour,
    /// The same for an ocean.
    pub ocean: Colour,
    pub palette: Vec<Swatch>,
    rules: Vec<Rule>,
    index: Index,
    /// Those at the end of its text.
    pub last_comments: Vec<String>,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            name: String::new(),
            comments: Vec::new(),
            fonts: Vec::new(),
            land: Colour::exact([0xf4, 0xf2, 0xee]),
            ocean: Colour::exact([0xaa, 0xcf, 0xdf]),
            palette: Vec::new(),
            rules: Vec::new(),
            index: Index::default(),
            last_comments: Vec::new(),
        }
    }
}

/// A colour no style uses on purpose: the palette has lost a name that is still used.
const MISSING: [u8; 3] = [0xff, 0x00, 0xff];

/// Draws what a style without rules for "any tag" does not know.
pub(crate) static UNKNOWN: LazyLock<Style> = LazyLock::new(|| built_in(include_str!("../styles/unknown.style")));

/// A style shipped with the program, whose text a test reads without error.
fn built_in(text: &str) -> Style {
    Style::parse(text).0
}

impl Style {
    /// Close to openstreetmap.org, light and clean.
    pub fn atlas() -> Style {
        built_in(include_str!("../styles/atlas.style"))
    }

    /// An old engraved chart.
    pub fn chart() -> Style {
        built_in(include_str!("../styles/chart.style"))
    }

    /// Dark.
    pub fn night() -> Style {
        built_in(include_str!("../styles/night.style"))
    }

    /// In the order in which they are drawn. When several rules of a group know a shape, the last one draws it; names take
    /// their place starting from the last rule. Land and sea, `natural=land` and `natural=sea`, are under everything.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn rules_mut(&mut self) -> &mut Vec<Rule> {
        self.index = Index::default();
        &mut self.rules
    }

    /// The rules that draw a shape at a zoom, the topmost first: the only place where this is decided. A shape can be several
    /// things, such as a river that is also a border: each group has its say, with the last of its rules that knows the shape.
    ///
    /// What no rule knows, at any zoom, falls to the rules for "any tag", those of the style or else built-in ones; it is never
    /// left out without being told to.
    pub fn rules_for(&self, shape: &Shape, zoom: u8) -> Vec<&Rule> {
        self.find(shape, zoom).into_iter().map(|found| found.1).collect()
    }

    /// Also gives the rank of each rule, `rules().len()` and more for those that are not in the style.
    pub(crate) fn find(&self, shape: &Shape, zoom: u8) -> Vec<(usize, &Rule)> {
        if shape.models.is_empty() {
            return self.find_by_tags(shape.geometry, &shape.tags, zoom);
        }
        // an invented tag that no rule names is drawn like its model
        let mut tags = shape.tags.clone();
        for (key, model) in &shape.models {
            let Some(at) = tags.iter().position(|tag| tag.0 == *key) else { continue };
            let names_it = |condition: &Condition| condition.key == *key && condition.values.contains(&tags[at].1);
            if self.rules.iter().any(|rule| rule.geometry == shape.geometry && rule.any_of.iter().flatten().any(names_it)) {
                continue;
            }
            tags.remove(at);
            if !tags.iter().any(|tag| tag.0 == model.0) {
                tags.push(model.clone());
            }
        }
        self.find_by_tags(shape.geometry, &tags, zoom)
    }

    fn find_by_tags(&self, geometry: Geometry, tags: &[(String, String)], zoom: u8) -> Vec<(usize, &Rule)> {
        let value_of = |key: &str| tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.as_str());
        let index = self.index.0.get_or_init(|| {
            let mut index: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
            for (rank, rule) in self.rules.iter().enumerate() {
                for (list, conditions) in rule.any_of.iter().enumerate() {
                    if let Some(first) = conditions.first() {
                        index.entry(first.key.clone()).or_default().push((rank, list));
                    }
                }
            }
            index
        });
        let (mut known, mut is_border, mut last) = (false, false, [None; Group::ALL.len()]);
        for (key, value) in tags {
            for &(rank, list) in index.get(key).into_iter().flatten() {
                let rule = &self.rules[rank];
                let (first, others) = rule.any_of[list].split_first().expect("only lists with conditions are in the index");
                if rule.geometry == geometry && first.accepts(value) && others.iter().all(|condition| value_of(&condition.key).is_some_and(|value| condition.accepts(value))) {
                    match rule.group {
                        Group::Boundaries => is_border = true,
                        _ => known = true,
                    }
                    if rule.zooms.contains(zoom) {
                        let last = &mut last[rule.group as usize];
                        *last = (*last).max(Some(rank));
                    }
                }
            }
        }
        // a hidden rule keeps its shapes: they do not come back with the look of another
        let mut found: Vec<(usize, &Rule)> = last.into_iter().flatten().map(|rank| (rank, &self.rules[rank])).filter(|found| !found.1.hidden).collect();
        // an invented road that is also a border is not only a border: its key is one that names things, unlike those that only
        // describe a border, such as the class of a nature park
        let names_thing = |key: &str, value: &str| {
            let has_rule = |is_of_borders: bool, accepts: bool| {
                let is_one = |&(rank, list): &(usize, usize)| {
                    let rule = &self.rules[rank];
                    rule.geometry == geometry && (rule.group == Group::Boundaries) == is_of_borders && (!accepts || rule.any_of[list][0].accepts(value))
                };
                index.get(key).is_some_and(|entries| entries.iter().any(is_one))
            };
            has_rule(false, false) && !has_rule(true, true)
        };
        let has_gone = !known && tags.iter().any(|tag| is_gone(&tag.0));
        if !known && tags.iter().any(|(key, value)| tells_something(key, value) && (!has_gone || !outlives(key)) && (!is_border || names_thing(key, value))) {
            let any_tag = |rule: &&Rule| rule.geometry == geometry && rule.any_of.iter().any(|conditions| conditions.is_empty());
            if self.rules.iter().any(|rule| any_tag(&rule)) {
                let last = self.rules.iter().rposition(|rule| any_tag(&rule) && rule.zooms.contains(zoom));
                found.extend(last.map(|rank| (rank, &self.rules[rank])).filter(|found| !found.1.hidden));
            } else {
                let rank = UNKNOWN.rules.iter().position(|rule| any_tag(&rule) && rule.zooms.contains(zoom));
                found.extend(rank.map(|rank| (self.rules.len() + rank, &UNKNOWN.rules[rank])));
            }
        }
        found.sort_by_key(|found| std::cmp::Reverse(found.0));
        found
    }

    /// How many rules use each colour, the two backgrounds counting as one each.
    pub fn colour_uses(&self) -> HashMap<Paint, usize> {
        let mut uses = HashMap::new();
        for rule in &self.rules {
            let mut rule = rule.clone();
            let paints: std::collections::HashSet<Paint> = rule.colours_mut().map(|colour| colour.paint.clone()).collect();
            paints.into_iter().for_each(|paint| *uses.entry(paint).or_default() += 1);
        }
        for ground in [&self.land, &self.ocean] {
            *uses.entry(ground.paint.clone()).or_default() += 1;
        }
        uses
    }

    /// As `Rule::own_icons`, of all of them.
    pub fn own_icons(&self) -> impl Iterator<Item = &str> {
        self.rules.iter().flat_map(Rule::own_icons)
    }

    /// Gives other names to the icons it draws, all at once: one may take the name another one leaves.
    pub fn rename_icons(&mut self, names: &BTreeMap<String, String>) {
        for rule in &mut self.rules {
            let named = [rule.pattern.as_mut().map(|pattern| &mut pattern.icon), rule.symbols.as_mut().map(|symbols| &mut symbols.icon), rule.icon.as_mut().map(|icon| &mut icon.name)];
            for name in named.into_iter().flatten() {
                if let Some(new) = names.get(name.as_str()) {
                    name.clone_from(new);
                }
            }
        }
    }

    /// Puts a colour everywhere another one is used; how much each lets through stays.
    pub fn repaint(&mut self, from: &Paint, to: &Paint) {
        let grounds = [&mut self.land, &mut self.ocean];
        for colour in self.rules.iter_mut().flat_map(Rule::colours_mut).chain(grounds) {
            if colour.paint == *from {
                colour.paint = to.clone();
            }
        }
    }

    pub fn background(&self, base: Base) -> &Colour {
        match base {
            Base::Land => &self.land,
            Base::Ocean => &self.ocean,
        }
    }

    /// Red, green, blue, opacity.
    pub fn rgba(&self, colour: &Colour) -> [u8; 4] {
        let [r, g, b] = match &colour.paint {
            Paint::Exact(rgb) => *rgb,
            Paint::Named(name) => self.palette.iter().find(|swatch| swatch.name == *name).map_or(MISSING, |swatch| swatch.rgb),
        };
        [r, g, b, (colour.opacity.min(100) as f64 * 2.55).round() as u8]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Kind;

    fn shape(geometry: Geometry, tags: &[(&str, &str)]) -> Shape {
        Shape { kind: Kind::Way, id: 1, geometry, tags: tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect(), models: vec![], parts: vec![] }
    }

    fn style(text: &str) -> Style {
        let (style, errors) = Style::parse(text);
        assert!(errors.is_empty(), "{errors:?}");
        style
    }

    #[test]
    fn a_width_grows_by_the_same_factor_at_each_zoom() {
        // the curve of docs/mockups/style.png: "At zoom 15 now: 6.7 px"
        let width = <Size as Setting>::read("9:0.8 12:2.2 14:4.5 16:10 18:22").unwrap();
        assert_eq!(format!("{:.1}", width.at(15, 1.0)), "6.7");
        assert_eq!([5, 9, 14, 18, 20].map(|zoom| width.at(zoom, 1.0)), [0.8, 0.8, 4.5, 22.0, 22.0]);
        assert!((width.at(11, 1.0) / width.at(10, 1.0) - width.at(10, 1.0) / width.at(9, 1.0)).abs() < 1e-9);
        assert_eq!(<Size as Setting>::read("10:0 12:4").unwrap().at(11, 1.0), 2.0);
    }

    #[test]
    fn an_invented_tag_looks_like_its_model() {
        let like = |tags: &[(&str, &str)], key: &str, model: (&str, &str)| Shape { models: vec![(key.into(), (model.0.into(), model.1.into()))], ..shape(Geometry::Line, tags) };
        let atlas = Style::atlas();
        let id = |style: &Style, shape: &Shape| style.rules_for(shape, 15).first().map(|rule| rule.id.clone());
        let canal = like(&[("highway", "canal_street"), ("name", "x")], "highway", ("highway", "residential"));
        assert_eq!(id(&atlas, &canal), id(&atlas, &shape(Geometry::Line, &[("highway", "residential")])));
        let row = like(&[("crystal", "row")], "crystal", ("natural", "tree_row"));
        assert_eq!(id(&atlas, &row), id(&atlas, &shape(Geometry::Line, &[("natural", "tree_row")])));
        // once a rule names it, its own look; one for any value does not name it
        let own = style("rule roads \"Roads\"\nfor line highway=*\nline #112233\n\nrule canal \"Canal streets\"\nfor line highway=canal_street\nline #445566\n");
        assert_eq!(id(&own, &canal).as_deref(), Some("canal"));
    }

    #[test]
    fn metres_follow_the_ground() {
        // half a pixel per metre at the zoom asked for
        assert_eq!(<Size as Setting>::read("12m").unwrap().at(16, 0.5), 6.0);
        let width = <Size as Setting>::read("14:2 16:8m").unwrap();
        assert_eq!(width.at(16, 0.5), 4.0);
        assert_eq!(width.at(17, 1.0), 8.0);
        // 8 m are 4 px at zoom 16
        assert!((width.at(15, 0.25) - 8f64.sqrt()).abs() < 1e-9);
    }

    #[test]
    fn the_last_rule_that_knows_a_shape_draws_it() {
        let style = style(
            "group Roads
            rule road Road
              for line highway=*
            rule big Big road
              for line highway=primary,secondary & lanes=* | highway=motorway
              zooms 8-14
            rule off Off
              for line highway=corridor
              hidden",
        );
        let rule = |tags: &[(&str, &str)], zoom| style.rules_for(&shape(Geometry::Line, tags), zoom).first().map(|rule| rule.id.as_str());
        assert_eq!(rule(&[("highway", "motorway")], 10), Some("big"));
        assert_eq!(rule(&[("lanes", "4"), ("highway", "secondary")], 14), Some("big"));
        assert_eq!(rule(&[("highway", "secondary")], 14), Some("road"));
        assert_eq!(rule(&[("highway", "motorway")], 15), Some("road"));
        assert_eq!(rule(&[("highway", "corridor")], 15), None);
        // "no" is not any value, and says nothing by itself
        assert_eq!(rule(&[("highway", "no")], 15), None);
        assert_eq!(rule(&[("highway", "no"), ("magic", "yes")], 15), Some("unknown-line"));
    }

    #[test]
    fn each_group_has_its_say() {
        for style in [Style::atlas(), Style::chart(), Style::night()] {
            let groups = |tags: &[(&str, &str)]| style.rules_for(&shape(Geometry::Line, tags), 14).iter().map(|rule| rule.group).collect::<Vec<_>>();
            // topmost first
            assert_eq!(groups(&[("waterway", "river"), ("admin_level", "2")]), [Group::Boundaries, Group::Water], "{}", style.name);
            assert_eq!(groups(&[("admin_level", "4"), ("highway", "primary")]), [Group::Roads, Group::Boundaries]);
            assert_eq!(groups(&[("highway", "primary"), ("railway", "tram")]), [Group::Rail, Group::Roads]);
            assert_eq!(groups(&[("admin_level", "6"), ("source", "cadastre"), ("name", "X")]), [Group::Boundaries]);
            let park = shape(Geometry::Area, &[("boundary", "protected_area"), ("protect_class", "5"), ("operator", "X"), ("name", "Parc")]);
            assert!(style.rules_for(&park, 10).iter().all(|rule| rule.group == Group::Boundaries), "{}", style.name);
            for (tags, is_drawn) in [
                // ghosts, and what only describes: as real data has them
                (&[("disused:boundary", "political"), ("name", "Canton"), ("type", "boundary")][..], false),
                (&[("demolished:building", "yes"), ("height", "4")], false),
                (&[("boundary", "local_authority"), ("place", "region"), ("name", "Pays")], false),
                // what a world invents
                (&[("boundary", "realm_of_mists"), ("type", "boundary"), ("name", "Brumes")], true),
                (&[("place", "floating_city"), ("lit", "yes")], true),
            ] {
                for geometry in [Geometry::Line, Geometry::Area] {
                    // a division covers whole countries: it never hides or tints what is in it
                    let covers = |rule: &&Rule| rule.fill.is_some() || rule.hatch.is_some() || rule.pattern.is_some();
                    assert!(tags[0].0 == "place" || !style.rules_for(&shape(geometry, tags), 14).iter().any(covers), "{}: {tags:?}", style.name);
                    assert_eq!(!style.rules_for(&shape(geometry, tags), 14).is_empty(), is_drawn, "{}: {geometry:?} {tags:?}", style.name);
                }
            }
            // an invented road stays one along a border
            assert_eq!(groups(&[("highway", "canal_street"), ("admin_level", "2")]), [Group::Boundaries, Group::InventedTags]);
        }
    }

    #[test]
    fn an_edited_style_finds_its_new_rules() {
        let mut style = style("group Land\nrule a A\n  for area landuse=spice_market");
        let market = shape(Geometry::Area, &[("landuse", "spice_market")]);
        assert_eq!(style.rules_for(&market, 14)[0].id, "a");
        style.rules_mut()[0].any_of[0][0].values = vec!["salt_market".into()];
        assert_eq!(style.rules_for(&market, 14)[0].id, "unknown-area");
    }

    #[test]
    fn invented_tags_are_never_left_out() {
        for style in [Style::default(), Style::atlas(), Style::chart(), Style::night()] {
            for geometry in [Geometry::Point, Geometry::Line, Geometry::Area] {
                let rule = style.rules_for(&shape(geometry, &[("magic", "crystal"), ("name", "Ys")]), 15)[0];
                assert!(rule.label.is_some() && (rule.fill.is_some() || rule.hatch.is_some() || rule.line.is_some() || rule.icon.is_some()), "{}: {}", style.name, rule.id);
            }
            assert!(style.rules_for(&shape(Geometry::Area, &[("type", "multipolygon")]), 15).is_empty());
            // a value invented for a usual key: what a style leaves out, it must name
            for key in "highway railway waterway aerialway aeroway route building landuse natural amenity shop craft office leisure tourism historic man_made military barrier power place boundary public_transport emergency".split(' ') {
                for geometry in [Geometry::Point, Geometry::Line, Geometry::Area] {
                    assert!(!style.rules_for(&shape(geometry, &[(key, "of_dragons")]), 18).is_empty(), "{}: {geometry:?} {key}", style.name);
                }
            }
        }
        // a rule for any tag never takes what another one knows, even at a zoom where that one is silent
        let style = style("group Invented tags\nrule any Any\n  for line *\ngroup Roads\nrule road Road\n  for line highway=*\n  zooms 12-20");
        assert!(style.rules_for(&shape(Geometry::Line, &[("highway", "path")]), 10).is_empty());
        assert_eq!(style.rules_for(&shape(Geometry::Line, &[("canal", "path")]), 10)[0].id, "any");
    }

    #[test]
    fn no_use_of_a_colour_is_forgotten() {
        for (_, mut style) in crate::built_in_styles() {
            let named: Vec<Paint> = style.palette.iter().map(|swatch| Paint::Named(swatch.name.clone())).collect();
            let uses = style.colour_uses();
            for (paint, swatch) in named.iter().zip(style.palette.clone()) {
                style.repaint(paint, &Paint::Named(format!("new-{}", swatch.name)));
                assert!(uses.contains_key(paint), "{} has {} for nothing", style.name, swatch.name);
            }
            style.palette.iter_mut().for_each(|swatch| swatch.name.insert_str(0, "new-"));
            // the text tells of every name that is not in the palette
            assert_eq!(Style::parse(&style.to_string()).1, []);
        }
        // every effect there is, each with its colours
        let all = "background land $a\nbackground ocean $a\ncolour a #111111\ngroup Roads\nrule r R\n  for line x=y\n  fill $a\n  hatch $a\n  pattern dot, colour $a\n  line $a\n  outline $a\n  shadow $a\n  centre $a\n  ticks $a\n  symbols dot, colour $a\n  arrows $a\n  shore $a\n  label name, colour $a, halo $a\n  shield ref, colour $a, fill $a, outline $a\n  icon auto, colour $a, halo $a\n";
        let mut style = style(all);
        assert_eq!(style.colour_uses()[&Paint::Named("a".into())], 3);
        style.repaint(&Paint::Named("a".into()), &Paint::Exact([1, 2, 3]));
        assert!(!style.to_string().contains("$a"), "{}", style.to_string());
    }

    #[test]
    fn colours_come_from_the_palette() {
        let style = style("colour sea #102030");
        assert_eq!(style.rgba(&Colour { opacity: 40, ..Colour::named("sea") }), [16, 32, 48, 102]);
        assert_eq!(style.rgba(&Colour::named("lost")), [255, 0, 255, 255]);
    }
}
