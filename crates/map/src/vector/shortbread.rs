//! The Shortbread 1.0 schema, https://shortbread-tiles.org/schema/1.0/: which tags go in which layer, from which zoom, and what is told
//! of them. An invented tag goes where the one it is similar to goes; one that is similar to nothing has no place there.
//!
//! What differs:
//! - Nothing is there before the zoom from which landleft keeps it: a capital that is a town comes at zoom 7 rather than 4.
//! - Rivers and canals are not measured to leave out the shortest, and `boundary=disputed` relations do not make a border disputed.
//! - `way_area` is that of the largest ring, islands included.

use super::{id_of, Layer, Square, Value};
use crate::draw::{is_ground, ring_extent};
use crate::view::METRES_PER_UNIT;
use std::borrow::Cow;
use store::Geometry::{self, Area, Line, Point};
use store::{Base, Shape};

pub const LAYERS: [&str; 26] = [
    "ocean",
    "water_polygons",
    "water_polygons_labels",
    "water_lines",
    "water_lines_labels",
    "dam_lines",
    "dam_polygons",
    "pier_lines",
    "pier_polygons",
    "boundaries",
    "boundary_labels",
    "place_labels",
    "land",
    "sites",
    "buildings",
    "addresses",
    "streets",
    "street_polygons",
    "street_labels",
    "streets_polygons_labels",
    "street_labels_points",
    "bridges",
    "aerialways",
    "ferries",
    "public_transport",
    "pois",
];

/// In the order of `LAYERS`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Subject {
    Ocean,
    WaterPolygons,
    WaterPolygonsLabels,
    WaterLines,
    WaterLinesLabels,
    DamLines,
    DamPolygons,
    PierLines,
    PierPolygons,
    Boundaries,
    BoundaryLabels,
    PlaceLabels,
    Land,
    Sites,
    Buildings,
    Addresses,
    Streets,
    StreetPolygons,
    StreetLabels,
    StreetsPolygonsLabels,
    StreetLabelsPoints,
    Bridges,
    Aerialways,
    Ferries,
    PublicTransport,
    Pois,
}
use Subject::*;

/// Subject, what it is drawn on, key, values ("*": any) and first zoom. The first row of a subject that fits a shape gives its kind; in the
/// streets, the most important come first.
const TABLE: &[(Subject, Geometry, &str, &str, u8)] = &[
    (WaterPolygons, Area, "natural", "glacier water", 4),
    (WaterPolygons, Area, "waterway", "riverbank", 4),
    (WaterPolygons, Area, "landuse", "reservoir basin", 4),
    (WaterPolygons, Area, "waterway", "dock canal", 10),
    (WaterPolygonsLabels, Area, "natural", "glacier water", 4),
    (WaterPolygonsLabels, Area, "waterway", "riverbank", 4),
    (WaterPolygonsLabels, Area, "landuse", "reservoir basin", 4),
    (WaterPolygonsLabels, Area, "waterway", "dock canal", 10),
    (WaterLines, Line, "waterway", "canal river", 9),
    (WaterLines, Line, "waterway", "stream ditch", 14),
    (WaterLinesLabels, Line, "waterway", "canal river", 12),
    (WaterLinesLabels, Line, "waterway", "stream ditch", 14),
    (DamLines, Line, "waterway", "dam", 12),
    (DamPolygons, Area, "waterway", "dam", 12),
    (PierLines, Line, "man_made", "pier breakwater groyne", 12),
    (PierPolygons, Area, "man_made", "pier breakwater groyne", 12),
    (Boundaries, Line, "admin_level", "2", 0),
    (Boundaries, Line, "admin_level", "4", 7),
    (BoundaryLabels, Area, "admin_level", "2", 2),
    (BoundaryLabels, Area, "admin_level", "4", 3),
    (PlaceLabels, Point, "place", "city", 6),
    (PlaceLabels, Point, "place", "town", 7),
    (PlaceLabels, Point, "place", "village hamlet suburb quarter neighbourhood isolated_dwelling farm island locality", 10),
    (Land, Area, "landuse", "forest", 7),
    (Land, Area, "natural", "wood", 7),
    (Land, Area, "natural", "sand beach", 10),
    (Land, Area, "landuse", "residential industrial commercial garages retail railway landfill brownfield greenfield farmyard farmland", 10),
    (Land, Area, "landuse", "grass meadow orchard vineyard allotments village_green recreation_ground greenhouse_horticulture plant_nursery quarry", 11),
    (Land, Area, "natural", "heath scrub grassland bare_rock scree shingle", 11),
    (Land, Area, "wetland", "swamp bog string_bog wet_meadow marsh", 11),
    (Land, Area, "leisure", "golf_course park garden playground miniature_golf", 11),
    (Land, Area, "landuse", "cemetery", 13),
    (Land, Area, "amenity", "grave_yard", 13),
    (Sites, Area, "military", "danger_area", 14),
    (Sites, Area, "leisure", "sports_centre", 14),
    (Sites, Area, "amenity", "university college school hospital prison parking bicycle_parking", 14),
    (Sites, Area, "landuse", "construction", 14),
    (Buildings, Area, "building", "*", 14),
    (Streets, Line, "highway", "motorway", 5),
    (Streets, Line, "highway", "trunk", 6),
    (Streets, Line, "highway", "primary", 8),
    (Streets, Line, "highway", "secondary", 9),
    (Streets, Line, "highway", "tertiary", 10),
    (Streets, Line, "highway", "unclassified residential busway bus_guideway", 12),
    (Streets, Line, "highway", "living_street service pedestrian track footway steps path cycleway", 13),
    (Streets, Line, "aeroway", "runway", 11),
    (Streets, Line, "aeroway", "taxiway", 13),
    (Streets, Line, "railway", "rail narrow_gauge", 8),
    (Streets, Line, "railway", "tram light_rail funicular subway monorail", 10),
    (StreetPolygons, Area, "highway", "pedestrian service", 14),
    (StreetPolygons, Area, "aeroway", "runway", 11),
    (StreetPolygons, Area, "aeroway", "taxiway", 13),
    (StreetPolygons, Area, "area:aeroway", "runway", 11),
    (StreetPolygons, Area, "area:aeroway", "taxiway", 13),
    (StreetLabels, Line, "highway", "motorway", 10),
    (StreetLabels, Line, "highway", "trunk primary", 12),
    (StreetLabels, Line, "highway", "motorway_link trunk_link primary_link secondary secondary_link tertiary", 13),
    (StreetLabels, Line, "highway", "tertiary_link unclassified residential living_street busway bus_guideway service pedestrian track footway steps path cycleway", 14),
    (StreetLabels, Line, "aeroway", "runway", 11),
    (StreetLabels, Line, "aeroway", "taxiway", 13),
    (StreetLabels, Line, "railway", "rail narrow_gauge tram light_rail funicular subway monorail", 10),
    (StreetsPolygonsLabels, Area, "highway", "pedestrian service", 14),
    (StreetsPolygonsLabels, Area, "aeroway", "runway taxiway", 14),
    (StreetsPolygonsLabels, Area, "area:aeroway", "runway taxiway", 14),
    (StreetLabelsPoints, Point, "highway", "motorway_junction", 12),
    (Bridges, Area, "man_made", "bridge", 12),
    (Aerialways, Line, "aerialway", "cable_car gondola goods chair_lift drag_lift t-bar j-bar platter rope_tow", 12),
    (Ferries, Line, "route", "ferry", 10),
    (PublicTransport, Point, "aeroway", "aerodrome", 11),
    (PublicTransport, Point, "amenity", "ferry_terminal", 12),
    (PublicTransport, Point, "railway", "station halt", 13),
    (PublicTransport, Point, "amenity", "bus_station", 13),
    (PublicTransport, Point, "aeroway", "helipad", 13),
    (PublicTransport, Point, "aerialway", "station", 13),
    (PublicTransport, Point, "railway", "tram_stop", 14),
    (PublicTransport, Point, "highway", "bus_stop", 14),
    (
        Pois,
        Point,
        "amenity",
        "arts_centre atm bank bar bench bicycle_rental biergarten cafe car_rental car_sharing car_wash cinema clinic college community_centre courthouse dentist doctors dog_park drinking_water embassy fast_food fire_station food_court fountain grave_yard hospital hunting_stand library marketplace nightclub nursing_home pharmacy place_of_worship playground police post_box post_office prison pub public_building recycling restaurant school shelter telephone theatre toilets townhall university vending_machine veterinary waste_basket",
        14,
    ),
    (Pois, Point, "leisure", "golf_course ice_rink pitch sports_centre stadium swimming_pool water_park", 14),
    (Pois, Point, "tourism", "artwork alpine_hut bed_and_breakfast camp_site caravan_site chalet guest_house hostel hotel information motel picnic_site theme_park viewpoint zoo", 14),
    (
        Pois,
        Point,
        "shop",
        "alcohol bakery beauty beverages bicycle books butcher car chemist clothes computer convenience department_store doityourself dry_cleaning florist furniture garden_centre general gift greengrocer hairdresser hardware jewelry kiosk laundry mall mobile_phone newsagent optician outdoor shoes sports stationery supermarket toys travel_agency video",
        14,
    ),
    (Pois, Point, "man_made", "lighthouse surveillance tower wastewater_plant water_well water_works watermill windmill", 14),
    (Pois, Point, "historic", "archaeological_site battlefield castle fort memorial monument ruins wayside_cross wayside_shrine", 14),
    (Pois, Point, "emergency", "defibrillator fire_hydrant phone", 14),
    (Pois, Point, "highway", "emergency_access_point", 14),
    (Pois, Point, "office", "diplomatic", 14),
];

fn is_listed(values: &str, value: &str) -> bool {
    if values == "*" { value != "no" } else { values.split(' ').any(|known| known == value) }
}

/// The tags of a shape, each invented one replaced by the one it is similar to.
struct Tags<'s>(Vec<(&'s str, &'s str)>);

impl<'s> Tags<'s> {
    fn of(shape: &'s Shape) -> Tags<'s> {
        let mut tags: Vec<(&str, &str)> = shape.tags.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
        for (key, model) in &shape.models {
            tags.retain(|tag| tag.0 != key);
            if !tags.iter().any(|tag| tag.0 == model.0) {
                tags.push((&model.0, &model.1));
            }
        }
        Tags(tags)
    }

    fn get(&self, key: &str) -> Option<&'s str> {
        self.0.iter().find(|tag| tag.0 == key).map(|tag| tag.1)
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.get(key) == Some(value)
    }

    fn is_tunnel(&self) -> bool {
        matches!(self.get("tunnel"), Some("yes" | "building_passage")) || self.is("covered", "yes")
    }

    fn is_bridge(&self) -> bool {
        matches!(self.get("bridge"), Some("yes" | "viaduct" | "boardwalk" | "cantilever" | "covered" | "low_water_crossing" | "movable" | "trestle"))
    }

    fn layer(&self) -> i64 {
        self.get("layer").and_then(|layer| layer.parse::<i8>().ok()).unwrap_or(0).into()
    }
}

/// What a layer tells of a shape.
type Attributes<'s> = Vec<(&'static str, Value<'s>)>;

fn text<'s>(value: impl Into<Cow<'s, str>>) -> Value<'s> {
    Value::Text(value.into())
}

fn add_names<'s>(tags: &Tags<'s>, attributes: &mut Attributes<'s>) {
    for (field, key) in [("name", "name"), ("name_en", "name:en"), ("name_de", "name:de")] {
        attributes.extend(tags.get(key).map(|name| (field, text(name))));
    }
}

fn add_address<'s>(tags: &Tags<'s>, attributes: &mut Attributes<'s>) {
    for (field, key) in [("housename", "addr:housename"), ("housenumber", "addr:housenumber")] {
        attributes.extend(tags.get(key).map(|value| (field, text(value))));
    }
}

/// The value of `kind`, and the zoom from which this shape shows when it is not that of its row.
fn kind<'s>(subject: Subject, key: &str, value: &'s str, tags: &Tags) -> (&'s str, Option<u8>) {
    match (subject, key, value) {
        (WaterPolygons | WaterPolygonsLabels, _, "riverbank") => ("river", None),
        (WaterPolygons | WaterPolygonsLabels, _, "water") if tags.is("water", "river") => ("river", None),
        (Land, _, "wood") => ("forest", None),
        (PlaceLabels, _, "city" | "town" | "village" | "hamlet") => match tags.get("capital") {
            Some("yes") => ("capital", Some(4)),
            Some("4") => ("state_capital", Some(4)),
            _ => (value, None),
        },
        (Streets, "railway", "rail" | "narrow_gauge") if tags.get("service").is_some() => (value, Some(10)),
        (Aerialways, _, "rope_tow") => ("rope-tow", None),
        (Ferries, _, _) if tags.is("motor_vehicle", "no") => (value, Some(12)),
        (PublicTransport, "aerialway", _) => ("aerialway_station", None),
        _ => (value, None),
    }
}

/// In square metres of the projection.
fn surface_of(shape: &Shape) -> f64 {
    shape.parts.iter().map(|ring| ring_extent(ring)).max().unwrap_or(0) as f64 * METRES_PER_UNIT * METRES_PER_UNIT
}

fn population_of(tags: &Tags, place: &str) -> i64 {
    let told: Option<i64> = tags.get("population").and_then(|number| number.replace([' ', ',', '\u{a0}'], "").parse().ok());
    told.unwrap_or(match place {
        "city" => 100_000,
        "town" => 5_000,
        "suburb" => 1_000,
        "quarter" => 500,
        "village" | "neighbourhood" => 100,
        "hamlet" => 50,
        "isolated_dwelling" | "farm" => 5,
        _ => 0,
    })
}

/// What a layer tells of a shape besides its kind, and its rank there: the lowest come first. None: it has no place there.
fn describe<'s>(subject: Subject, shape: &Shape, key: &str, value: &'s str, tags: &Tags<'s>, zoom: u8) -> Option<(Attributes<'s>, i64)> {
    let mut attributes: Attributes<'s> = Vec::new();
    let has_name = tags.get("name").is_some();
    let rank = match subject {
        WaterPolygons => {
            attributes.push(("way_area", Value::Real(surface_of(shape) as f32)));
            0
        }
        WaterPolygonsLabels if has_name => {
            let surface = surface_of(shape);
            attributes.push(("way_area", Value::Real(surface as f32)));
            add_names(tags, &mut attributes);
            -(surface as i64)
        }
        WaterLines | WaterLinesLabels => {
            if subject == WaterLinesLabels {
                if !has_name {
                    return None;
                }
                add_names(tags, &mut attributes);
            }
            attributes.extend([("tunnel", Value::Yes(tags.is_tunnel())), ("bridge", Value::Yes(tags.is_bridge()))]);
            tags.layer()
        }
        Boundaries => {
            attributes.push(("admin_level", Value::Whole(value.parse().ok()?)));
            attributes.push(("maritime", Value::Yes(tags.is("maritime", "yes") || tags.is("natural", "coastline"))));
            attributes.push(("disputed", Value::Yes(tags.is("disputed", "yes"))));
            0
        }
        BoundaryLabels if has_name => {
            let surface = surface_of(shape);
            // by square kilometres
            let first_zoom = match surface / 1e6 {
                2e6.. if value == "2" => 2,
                7e5.. => 3,
                1e5.. => 4,
                _ => 5,
            };
            if zoom < first_zoom {
                return None;
            }
            attributes.push(("admin_level", Value::Whole(value.parse().ok()?)));
            attributes.push(("way_area", Value::Real((surface / 1e4) as f32)));
            add_names(tags, &mut attributes);
            -(surface as i64)
        }
        PlaceLabels if has_name => {
            let population = population_of(tags, value);
            add_names(tags, &mut attributes);
            attributes.push(("population", Value::Whole(population)));
            -population
        }
        Buildings => {
            attributes.push(("dummy", Value::Whole(1)));
            0
        }
        Streets | StreetPolygons => {
            let (is_line, is_rail) = (subject == Streets, key == "railway");
            attributes.push(("rail", Value::Yes(is_rail)));
            if zoom >= 11 {
                attributes.extend([("tunnel", Value::Yes(tags.is_tunnel())), ("bridge", Value::Yes(tags.is_bridge()))]);
                attributes.push(("surface", text(tags.get("surface").unwrap_or_default())));
                attributes.extend(tags.get("service").map(|service| ("service", text(service))));
            }
            if zoom >= 11 && is_line {
                attributes.push(("link", Value::Yes(value.ends_with("_link"))));
                attributes.extend(tags.get("tracktype").map(|tracktype| ("tracktype", text(tracktype))));
            }
            if zoom >= 14 && is_line {
                let is_reverse = !is_rail && tags.is("oneway", "-1");
                let is_oneway = is_reverse || !is_rail && matches!(tags.get("oneway"), Some("yes" | "1" | "true"));
                attributes.extend([("oneway", Value::Yes(is_oneway)), ("oneway_reverse", Value::Yes(is_reverse))]);
                attributes.extend(["bicycle", "horse"].map(|key| (key, text(tags.get(key).unwrap_or_default()))));
            }
            // tunnels, the ground, then bridges
            (tags.is_bridge() as i64 - tags.is_tunnel() as i64) * 1000 + tags.layer()
        }
        StreetLabels | StreetLabelsPoints if has_name || tags.get("ref").is_some() => {
            add_names(tags, &mut attributes);
            if let Some(number) = tags.get("ref") {
                if subject == StreetLabels {
                    let rows: Vec<&str> = number.split(';').map(str::trim).collect();
                    let longest = rows.iter().map(|row| row.chars().count()).max().unwrap_or(0);
                    attributes.extend([("ref_rows", Value::Whole(rows.len() as i64)), ("ref_cols", Value::Whole(longest as i64))]);
                    attributes.push(("ref", text(rows.join("\n"))));
                } else {
                    attributes.push(("ref", text(number)));
                }
            }
            if subject == StreetLabels {
                attributes.push(("tunnel", Value::Yes(tags.is_tunnel())));
            }
            0
        }
        StreetsPolygonsLabels if has_name => {
            add_names(tags, &mut attributes);
            0
        }
        Ferries | PublicTransport => {
            add_names(tags, &mut attributes);
            if subject == PublicTransport {
                attributes.extend(tags.get("iata").map(|iata| ("iata", text(iata))));
            }
            0
        }
        Pois => {
            for &(_, _, key, values, _) in TABLE.iter().filter(|row| row.0 == Pois) {
                attributes.extend(tags.get(key).filter(|value| is_listed(values, value)).map(|value| (key, text(value))));
            }
            add_names(tags, &mut attributes);
            add_address(tags, &mut attributes);
            let told: &[&'static str] = match (tags.get("amenity"), tags.get("leisure"), tags.get("tourism"), tags.get("man_made")) {
                (Some("restaurant" | "fast_food" | "pub" | "bar" | "cafe"), ..) => &["cuisine"],
                (Some("vending_machine"), ..) => &["vending"],
                (Some("place_of_worship"), ..) => &["religion", "denomination"],
                (_, Some("pitch" | "sports_centre"), ..) => &["sport"],
                (_, _, Some("information"), _) => &["information"],
                (_, _, _, Some("tower")) => &["tower:type"],
                _ => &[],
            };
            attributes.extend(told.iter().filter_map(|&key| Some((key, text(tags.get(key)?)))));
            let asked: &[&'static str] = match tags.get("amenity") {
                Some("recycling") => &["recycling:glass_bottles", "recycling:paper", "recycling:clothes", "recycling:scrap_metal"],
                Some("bank") => &["atm"],
                _ => &[],
            };
            attributes.extend(asked.iter().map(|&key| (key, Value::Yes(tags.is(key, "yes")))));
            0
        }
        DamLines | DamPolygons | PierLines | PierPolygons | Land | Sites | Bridges | Aerialways => 0,
        // a label without a name; the ocean and the addresses are not in the table
        _ => return None,
    };
    Some((attributes, rank))
}

struct Found<'s> {
    subject: Subject,
    rank: i64,
    shape: &'s Shape,
    geometry: Geometry,
    commands: Vec<u64>,
    attributes: Attributes<'s>,
}

/// `layers`: one for each of `LAYERS`.
pub(super) fn fill(layers: &mut [Layer], base: Base, shapes: &[Shape], square: Square) {
    let (ground, others): (Vec<&Shape>, Vec<&Shape>) = shapes.iter().partition(|shape| is_ground(shape));
    let ocean = square.ocean(base, &ground);
    if !ocean.is_empty() {
        layers[Ocean as usize].add(0, Area, &ocean, std::iter::empty());
    }
    let mut found: Vec<Found> = Vec::new();
    for shape in others {
        let tags = Tags::of(shape);
        // each is made at most once
        let (mut whole, mut middle): (Option<Vec<u64>>, Option<Vec<u64>>) = (None, None);
        let mut add = |subject: Subject, attributes, rank: i64| {
            let is_point = shape.geometry == Area && matches!(subject, WaterPolygonsLabels | BoundaryLabels | StreetsPolygonsLabels | PublicTransport | Pois | Addresses);
            let commands = if is_point { middle.get_or_insert_with(|| square.middle(shape, 0.0)) } else { whole.get_or_insert_with(|| square.geometry(shape)) };
            if !commands.is_empty() {
                found.push(Found { subject, rank, shape, geometry: if is_point { Point } else { shape.geometry }, commands: commands.clone(), attributes });
            }
        };
        let mut last = None;
        for (row, &(subject, geometry, key, values, first_zoom)) in TABLE.iter().enumerate() {
            let is_drawn_so = geometry == shape.geometry || shape.geometry == Area && matches!(subject, PublicTransport | Pois);
            if last == Some(subject) || !is_drawn_so {
                continue;
            }
            let Some(value) = tags.get(key) else { continue };
            // the slip roads of a motorway are motorways
            let class = if subject == Streets { value.strip_suffix("_link").unwrap_or(value) } else { value };
            if !is_listed(values, class) {
                continue;
            }
            last = Some(subject);
            let (kind, own_zoom) = kind(subject, key, class, &tags);
            if square.zoom < own_zoom.unwrap_or(first_zoom) {
                continue;
            }
            if let Some((mut attributes, rank)) = describe(subject, shape, key, value, &tags, square.zoom) {
                if !matches!(subject, Boundaries | BoundaryLabels | Buildings | Pois) {
                    attributes.push(("kind", text(kind)));
                }
                // at the same height, by importance
                add(subject, attributes, if matches!(subject, Streets | StreetPolygons) { rank * 1000 + row as i64 } else { rank });
            }
        }
        if square.zoom >= 14 && shape.geometry != Line && last != Some(Pois) {
            let mut attributes = Vec::new();
            add_address(&tags, &mut attributes);
            if !attributes.is_empty() {
                add(Addresses, attributes, 0);
            }
        }
    }
    found.sort_by_key(|found| (found.subject, found.rank));
    for Found { subject, shape, geometry, commands, attributes, .. } in found {
        layers[subject as usize].add(id_of(shape), geometry, &commands, attributes.into_iter());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{read_tile, shape};
    use super::super::{tile, TileLayers};
    use super::*;
    use store::Place;

    #[test]
    fn a_town_in_the_words_of_shortbread() {
        // tile 14/8192/8192 starts in the middle of the world; one unit of the tile is 2^6 of the world
        let place = |x: i64, y: i64| [x, y].map(|axis| ((1i64 << 31) + (axis << 6)) as u32);
        let square = |from: i64, to: i64| -> Vec<Vec<Place>> { vec![vec![place(from, from), place(from, to), place(to, to), place(to, from)]] };
        let line = || vec![vec![place(0, 9), place(99, 9)]];
        let mut canal_street = shape(Line, &[("highway", "canal_street"), ("name", "Rue é"), ("name:en", "E street"), ("oneway", "-1"), ("ref", "D 1;D 22")], line());
        canal_street.models = vec![("highway".into(), ("highway".into(), "residential".into()))];
        let mut crystal = shape(Point, &[("crystal", "tavern")], vec![vec![place(50, 50)]]);
        crystal.models = vec![("crystal".into(), ("amenity".into(), "pub".into()))];
        let world = [
            shape(Area, &[("natural", "land")], square(-1000, 9000)),
            shape(Area, &[("natural", "wood"), ("name", "Bois")], square(100, 900)),
            shape(Area, &[("natural", "water"), ("water", "river"), ("name", "Loire")], square(200, 300)),
            shape(Area, &[("building", "school"), ("amenity", "school"), ("addr:housenumber", "7")], square(400, 500)),
            shape(Area, &[("building", "yes"), ("addr:housenumber", "9")], square(500, 600)),
            shape(Line, &[("highway", "motorway_link"), ("bridge", "viaduct")], line()),
            shape(Line, &[("highway", "motorway")], line()),
            shape(Line, &[("highway", "footway"), ("tunnel", "yes")], line()),
            canal_street,
            crystal,
            shape(Point, &[("place", "town"), ("capital", "yes"), ("name", "Ys"), ("population", "12 000")], vec![vec![place(1, 1)]]),
            shape(Point, &[("place", "city"), ("name", "Is")], vec![vec![place(1, 1)]]),
            // similar to nothing
            shape(Point, &[("dragon", "red"), ("name", "Smaug")], vec![vec![place(1, 1)]]),
        ];
        let found = read_tile(&tile(TileLayers::Shortbread, Base::Ocean, &world, 14, 8192, 8192));
        assert!(found.iter().all(|feature| LAYERS.contains(&feature.0.as_str())));
        let of = |layer: &str| found.iter().filter(|feature| feature.0 == layer).map(|feature| feature.1.join(", ")).collect::<Vec<_>>();
        assert!(of("ocean").is_empty(), "land covers the tile");
        assert_eq!(of("land"), ["kind=forest"]);
        assert_eq!((of("buildings"), of("sites")), (vec!["dummy=1".to_string(); 2], vec!["kind=school".to_string()]));
        assert_eq!((of("pois"), of("addresses")), (vec!["amenity=school, housenumber=7".to_string(), "amenity=pub".into()], vec!["housenumber=9".to_string()]));
        assert_eq!(of("street_labels"), ["name=Rue é, name_en=E street, ref_rows=2, ref_cols=4, ref=D 1\nD 22, tunnel=false, kind=residential"]);
        assert_eq!(of("place_labels"), ["name=Is, population=100000, kind=city", "name=Ys, population=12000, kind=capital"]);
        // tunnels first, bridges last
        assert_eq!(
            of("streets"),
            [
                "rail=false, tunnel=true, bridge=false, surface=, link=false, oneway=false, oneway_reverse=false, bicycle=, horse=, kind=footway",
                "rail=false, tunnel=false, bridge=false, surface=, link=false, oneway=false, oneway_reverse=false, bicycle=, horse=, kind=motorway",
                "rail=false, tunnel=false, bridge=false, surface=, link=false, oneway=true, oneway_reverse=true, bicycle=, horse=, kind=residential",
                "rail=false, tunnel=false, bridge=true, surface=, link=true, oneway=false, oneway_reverse=false, bicycle=, horse=, kind=motorway",
            ]
        );
        // a label is a point, and tells the surface: 100 units of 0.6 m on a side
        let label = found.iter().find(|feature| feature.0 == "water_polygons_labels").unwrap();
        let surface: f64 = label.1[0].strip_prefix("way_area=").unwrap().parse().unwrap();
        assert!((surface - (6400.0 * METRES_PER_UNIT).powi(2)).abs() < 1.0, "{surface}");
        assert_eq!((&label.1[1..], label.2.len(), label.2[0].len()), (&["name=Loire".to_string(), "kind=river".into()][..], 1, 1));

        // far from there, all is sea; and each thing has its first zoom
        let empty = |base| read_tile(&tile(TileLayers::Shortbread, base, &[], 14, 0, 0)).into_iter().map(|feature| feature.0).collect::<Vec<_>>();
        assert_eq!((empty(Base::Ocean), empty(Base::Land)), (vec!["ocean".to_string()], vec![]));
        let road = [shape(Line, &[("highway", "primary")], vec![vec![place(0, 0), place(1 << 20, 9)]])];
        assert_eq!([7, 8].map(|zoom| tile(TileLayers::Shortbread, Base::Land, &road, zoom, 1 << (zoom - 1), 1 << (zoom - 1)).is_empty()), [true, false]);
    }

    #[test]
    fn every_row_is_of_a_layer() {
        assert_eq!(LAYERS.len(), Pois as usize + 1);
        assert!(TABLE.is_sorted_by_key(|row| row.0));
    }
}
