//! What tags mean for the drawing: line or area, and from which zoom. The only place that knows OpenStreetMap's keys;
//! a tag nobody has heard of is drawn all the same, since inventing them is what worlds are for.

use super::Geometry::{self, Area, Line, Point};

/// Tags about the data, not about the thing: alone, they draw nothing. `source` also stands for `source:name`, etc.
const SILENT_KEYS: [&str; 8] = ["FIXME", "attribution", "comment", "converted_by", "created_by", "fixme", "note", "source"];

fn is_silent(key: &str, value: &str) -> bool {
    // the type of a relation says how it is assembled, not what it is
    value == "no" || SILENT_KEYS.contains(&key.split(':').next().unwrap_or(key)) || (key == "type" && is_assembled_type(value))
}

fn is_assembled_type(value: &str) -> bool {
    matches!(value, "multipolygon" | "boundary")
}

fn value_of<'t>(tags: &'t [(String, String)], key: &str) -> Option<&'t str> {
    tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.as_str())
}

pub fn is_coastline(tags: &[(String, String)]) -> bool {
    value_of(tags, "natural") == Some("coastline")
}

/// Whether a relation is an area, made of its member ways.
pub fn is_assembled(tags: &[(String, String)]) -> bool {
    value_of(tags, "type").is_some_and(is_assembled_type)
}

/// The level a relation gives to the ways of its border: 2 for a country, more for smaller divisions.
pub fn border_level(tags: &[(String, String)]) -> Option<u8> {
    value_of(tags, "boundary").filter(|_| is_assembled(tags))?;
    value_of(tags, "admin_level")?.parse().ok()
}

/// Keys that make an area of a closed way, but for these values. Sorted.
const AREA_KEYS: &[(&str, &[&str])] = &[
    ("aeroway", &["parking_position", "taxiway"]),
    ("amenity", &[]),
    ("building", &[]),
    ("building:part", &[]),
    ("craft", &[]),
    ("historic", &["citywalls"]),
    ("landuse", &[]),
    ("leisure", &["slipway"]),
    ("man_made", &["breakwater", "cutline", "dyke", "embankment", "groyne", "pipeline"]),
    ("military", &["trench"]),
    ("natural", &["arete", "cliff", "coastline", "ridge", "tree_row"]),
    ("office", &[]),
    ("place", &[]),
    ("power", &["cable", "line", "minor_line"]),
    ("shop", &[]),
    ("tourism", &[]),
    ("water", &[]),
];

/// Whether a closed way is an area rather than a line that comes back to its start. `area=yes` and `area=no` decide;
/// an invented tag needs the former.
pub fn is_area(tags: &[(String, String)]) -> bool {
    is_area_unless(tags, |_, _| None)
}

/// `decided`: what the dictionary of the world says of a tag.
pub fn is_area_unless(tags: &[(String, String)], decided: impl Fn(&str, &str) -> Option<bool>) -> bool {
    match value_of(tags, "area") {
        Some("yes") => return true,
        Some("no") => return false,
        _ => {}
    }
    // a roundabout stays a road, even with grass in the middle
    if let Some(highway) = value_of(tags, "highway").filter(|&value| value != "no") {
        return decided("highway", highway).unwrap_or(matches!(highway, "rest_area" | "services"));
    }
    let is_usual = |key: &str, value: &str| match key {
        "waterway" => matches!(value, "boatyard" | "dock" | "riverbank"),
        key => value != "no" && AREA_KEYS.binary_search_by_key(&key, |entry| entry.0).is_ok_and(|at| !AREA_KEYS[at].1.contains(&value)),
    };
    tags.iter().any(|(key, value)| decided(key, value).unwrap_or_else(|| is_usual(key, value)))
}

/// Values (none: any), geometries, first zoom.
type FirstZoom = (&'static [&'static str], &'static [Geometry], u8);

/// The first line that fits a tag gives its first zoom. Areas may start low: they wait until they are large enough to be
/// seen anyway. Sorted by key.
const FIRST_ZOOMS: &[(&str, &[FirstZoom])] = &[
    ("addr:housenumber", &[(&[], &[Point], 17), (&[], &[Line, Area], 14)]),
    (
        "admin_level",
        &[(&["1", "2"], &[Line, Area], 2), (&["3", "4"], &[Line, Area], 4), (&["5", "6"], &[Line, Area], 7), (&["7"], &[Line, Area], 10), (&["8"], &[Line, Area], 12), (&[], &[Line, Area], 13)],
    ),
    ("aerialway", &[(&[], &[Point], 16), (&[], &[Line, Area], 12)]),
    ("aeroway", &[(&["aerodrome"], &[Point], 11), (&[], &[Point], 16), (&[], &[Line, Area], 11)]),
    ("amenity", &[(&[], &[Point], 16), (&[], &[Line, Area], 12)]),
    ("barrier", &[(&[], &[Point], 17), (&[], &[Line, Area], 15)]),
    ("boundary", &[(&[], &[Line, Area], 8)]),
    ("building", &[(&[], &[Point], 16), (&[], &[Line, Area], 14)]),
    ("building:part", &[(&[], &[Line, Area], 16)]),
    ("craft", &[(&[], &[Point], 16), (&[], &[Line, Area], 14)]),
    ("emergency", &[(&[], &[Point], 17), (&[], &[Line, Area], 15)]),
    ("entrance", &[(&[], &[Point], 18)]),
    (
        "highway",
        &[
            (&["bus_stop"], &[Point], 16),
            (&["motorway_junction"], &[Point], 13),
            (&[], &[Point], 17),
            (&["motorway"], &[Line, Area], 5),
            (&["trunk"], &[Line, Area], 6),
            (&["primary"], &[Line, Area], 7),
            (&["secondary"], &[Line, Area], 9),
            (&["tertiary", "motorway_link", "trunk_link"], &[Line, Area], 10),
            (&["unclassified", "residential", "living_street", "primary_link", "secondary_link", "tertiary_link"], &[Line, Area], 12),
            (&["footway", "path", "steps", "cycleway", "bridleway", "corridor", "proposed", "construction"], &[Line, Area], 14),
            // services, tracks, pedestrian streets, and canal streets
            (&[], &[Line, Area], 13),
        ],
    ),
    ("historic", &[(&[], &[Point], 16), (&[], &[Line, Area], 13)]),
    ("landuse", &[(&[], &[Point], 15), (&[], &[Line], 13), (&[], &[Area], 0)]),
    ("leisure", &[(&[], &[Point], 16), (&[], &[Line], 14), (&[], &[Area], 5)]),
    ("man_made", &[(&[], &[Point], 16), (&[], &[Line, Area], 14)]),
    (
        "natural",
        &[
            (&["peak", "volcano"], &[Point], 12),
            (&["tree"], &[Point], 17),
            (&[], &[Point], 15),
            (&["coastline"], &[Line], 0),
            (&[], &[Line], 14),
            (&[], &[Area], 0),
        ],
    ),
    ("office", &[(&[], &[Point], 16), (&[], &[Line, Area], 14)]),
    (
        "place",
        &[
            (&["continent", "ocean"], &[Point], 0),
            (&["country", "sea"], &[Point], 2),
            (&["state", "region", "province"], &[Point], 4),
            (&["city"], &[Point], 5),
            (&["town"], &[Point], 8),
            (&["village", "suburb", "island"], &[Point], 11),
            (&[], &[Point], 14),
            (&["island", "islet"], &[Area], 5),
            (&[], &[Line, Area], 12),
        ],
    ),
    ("power", &[(&["tower"], &[Point], 14), (&[], &[Point], 17), (&["line"], &[Line], 12), (&[], &[Line, Area], 14)]),
    ("public_transport", &[(&[], &[Point], 16), (&[], &[Line, Area], 15)]),
    (
        "railway",
        &[
            (&["station", "halt"], &[Point], 12),
            (&[], &[Point], 17),
            (&["rail"], &[Line, Area], 8),
            (&["tram", "light_rail", "subway", "narrow_gauge", "funicular", "monorail"], &[Line, Area], 12),
            (&[], &[Line, Area], 14),
        ],
    ),
    ("shop", &[(&[], &[Point], 16), (&[], &[Line, Area], 14)]),
    ("tourism", &[(&[], &[Point], 16), (&[], &[Line, Area], 12)]),
    ("water", &[(&[], &[Area], 0)]),
    ("waterway", &[(&[], &[Point], 16), (&["river"], &[Line], 7), (&["canal"], &[Line], 9), (&[], &[Line], 13), (&[], &[Area], 5)]),
];

/// For objects without any key of the table: a point crowds the map, a line less, and an area waits for its size.
fn first_zoom_of_unknown(geometry: Geometry) -> u8 {
    match geometry {
        Point => 15,
        Line => 12,
        Area => 0,
    }
}

/// The first zoom where an object is worth showing: that of its most visible tag. None: nothing to draw.
///
/// The keys of the table decide alone: `surface`, `name` and the like only describe the thing. An object that has none
/// of them is something this program does not know, and is drawn too.
pub fn first_zoom(tags: &[(String, String)], geometry: Geometry) -> Option<u8> {
    first_zoom_of(tags, geometry, |key, value| first_zoom_of_tag(key, value, geometry))
}

/// `of_tag`: that of one tag, None for one that does not decide.
pub fn first_zoom_of(tags: &[(String, String)], geometry: Geometry, of_tag: impl Fn(&str, &str) -> Option<u8>) -> Option<u8> {
    let telling = || tags.iter().filter(|(key, value)| !is_silent(key, value));
    let known = telling().filter_map(|(key, value)| of_tag(key, value));
    known.min().or_else(|| telling().next().map(|_| first_zoom_of_unknown(geometry)))
}

/// None: its key is not in the table.
pub fn first_zoom_of_tag(key: &str, value: &str, geometry: Geometry) -> Option<u8> {
    let at = FIRST_ZOOMS.binary_search_by_key(&key, |entry| entry.0).ok()?;
    FIRST_ZOOMS[at].1.iter().find(|(values, geometries, _)| geometries.contains(&geometry) && (values.is_empty() || values.contains(&value))).map(|line| line.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(text: &str) -> Vec<(String, String)> {
        text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect()
    }

    #[test]
    fn tables_are_sorted() {
        assert!(FIRST_ZOOMS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(AREA_KEYS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(FIRST_ZOOMS.iter().flat_map(|entry| entry.1).all(|line| line.2 <= super::super::LAST_ZOOM));
    }

    #[test]
    fn areas_and_lines() {
        for area in [
            "area=yes", "highway=pedestrian area=yes", "building=yes", "landuse=spice_market", "leisure=park", "natural=water", "natural=crystal_field", "waterway=riverbank", "amenity=school",
            "highway=services", "highway=no building=yes", "landuse=forest barrier=fence",
        ] {
            assert!(is_area(&tags(area)), "{area}");
        }
        for line in [
            "", "area=no building=yes", "highway=residential", "highway=primary landuse=grass", "natural=coastline", "natural=cliff", "natural=tree_row", "waterway=river", "building=no", "barrier=wall",
            "boundary=administrative admin_level=2", "airship_line=yes", "name=Loop",
        ] {
            assert!(!is_area(&tags(line)), "{line}");
        }
    }

    #[test]
    fn first_zooms() {
        for (text, geometry, zoom) in [
            ("highway=motorway name=A9 surface=asphalt", Line, Some(5)),
            ("highway=residential", Line, Some(12)),
            ("highway=crossing", Point, Some(17)),
            // a road that is also a border shows with the border
            ("highway=residential admin_level=2", Line, Some(2)),
            ("place=city", Point, Some(5)),
            ("natural=coastline", Line, Some(0)),
            ("building=yes roof:shape=flat", Area, Some(14)),
            // nobody knows these values, then these keys
            ("highway=canal_street", Line, Some(13)),
            ("landuse=spice_market", Area, Some(0)),
            ("natural=crystal_row", Line, Some(14)),
            ("airship_line=yes", Line, Some(12)),
            ("dragon=red name=Smaug", Point, Some(15)),
            ("magic=strong", Area, Some(0)),
            ("name=Somewhere", Point, Some(15)),
            // and there is nothing to see here
            ("", Line, None),
            ("source=survey source:name=sign created_by=JOSM note=check", Point, None),
            ("building=no", Area, None),
            ("type=multipolygon source=x", Area, None),
            ("type=airship", Line, Some(12)),
        ] {
            assert_eq!(first_zoom(&tags(text), geometry), zoom, "{text}");
        }
    }

    #[test]
    fn relations() {
        assert!(is_assembled(&tags("type=multipolygon")) && is_assembled(&tags("type=boundary")) && !is_assembled(&tags("type=route")) && !is_assembled(&[]));
        assert_eq!(border_level(&tags("type=boundary boundary=kingdom admin_level=2")), Some(2));
        assert_eq!(border_level(&tags("type=multipolygon boundary=administrative admin_level=10")), Some(10));
        for none in ["type=boundary boundary=administrative", "type=boundary admin_level=2", "type=route boundary=administrative admin_level=2", "type=boundary boundary=x admin_level=high"] {
            assert_eq!(border_level(&tags(none)), None, "{none}");
        }
    }
}
