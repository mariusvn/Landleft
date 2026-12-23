//! What a line typed in Search means, and how what was found is said.

use crate::object::title;
use crate::view::{spot_of, Spot, LAST_ZOOM};
use i18n::tr;
use session::FoundObject;
use store::{fold, Kind};

#[derive(Clone, PartialEq, Debug)]
pub enum Query {
    /// With a zoom when it says one.
    Place(Spot, Option<f64>),
    Object(Kind, i64),
    /// None: any value.
    Tag(String, Option<String>),
    /// Folded.
    Name(String),
}

impl Query {
    /// None: nothing to look for yet.
    pub fn parse(text: &str) -> Option<Query> {
        let text = text.trim();
        if let Some((spot, zoom)) = place(text) {
            return Some(Query::Place(spot, zoom));
        }
        if let Some((kind, id)) = object(text) {
            return Some(Query::Object(kind, id));
        }
        if let Some((key, value)) = text.split_once('=') {
            let (key, value) = (key.trim(), value.trim());
            return (!key.is_empty() && !value.is_empty()).then(|| Query::Tag(key.into(), (value != "*").then(|| value.into())));
        }
        let name = fold(text);
        (name.chars().count() > 1).then_some(Query::Name(name))
    }
}

/// "43.41, 3.7", "43,41 3,7", "14/43.41/3.7", or an address that holds one of them after its `#`.
pub fn place(text: &str) -> Option<(Spot, Option<f64>)> {
    let text = text.rsplit('#').next()?.trim_start_matches("map=").trim_start_matches("geo:");
    let read = |words: Vec<&str>| words.iter().map(|word| word.trim().parse::<f64>().ok()).collect::<Option<Vec<f64>>>();
    let numbers = if text.contains('/') {
        // the page of a server also writes its style there
        read(text.split('/').take(3).collect()).filter(|numbers| numbers.len() == 3)?
    } else if let Some(numbers) = read(text.split([',', ';']).collect()).filter(|numbers| numbers.len() == 2) {
        numbers
    } else {
        let with_points = text.replace(',', ".").replace(';', " ");
        read(with_points.split_whitespace().map(|word| word.trim_end_matches('.')).collect()).filter(|numbers| numbers.len() == 2)?
    };
    let (zoom, lat, lon) = match numbers[..] {
        [zoom, lat, lon] => (Some(zoom), lat, lon),
        [lat, lon] => (None, lat, lon),
        _ => return None,
    };
    let is_right = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && zoom.is_none_or(|zoom| (0.0..=LAST_ZOOM).contains(&zoom));
    is_right.then(|| (spot_of(lat, lon), zoom))
}

/// "way 123", "w123", "https://www.openstreetmap.org/way/123".
fn object(text: &str) -> Option<(Kind, i64)> {
    let text = text.to_lowercase();
    let mut parts = text.trim_end_matches('/').rsplit('/');
    let (last, before) = (parts.next()?, parts.next());
    let digits = last.find(|c: char| c.is_ascii_digit())?;
    let kind = match (last[..digits].trim(), before) {
        ("", Some(kind)) => Kind::from_name(kind)?,
        ("n", _) => Kind::Node,
        ("w", _) => Kind::Way,
        ("r", _) => Kind::Relation,
        (word, _) => Kind::from_name(word)?,
    };
    Some((kind, last[digits..].parse().ok()?))
}

#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    Place(Spot, Option<f64>),
    Object { kind: Kind, id: i64, name: String, note: String },
    /// Found by the session, see `search`.
    Lore(store::LoreHit),
}

impl Hit {
    /// In words.
    pub fn of(found: FoundObject) -> Hit {
        let FoundObject { kind, id, name, what, metres, is_deleted } = found;
        let what = if is_deleted {
            tr!("deleted").to_string()
        } else if what.is_empty() {
            title(kind, id)
        } else {
            what
        };
        let far = metres.map(|metres| tr!("{value} km", value = i18n::format_decimal(metres / 1000.0, usize::from(metres < 10_000.0))));
        Hit::Object { kind, id, name: name.unwrap_or_else(|| title(kind, id)), note: far.map_or(what.clone(), |far| format!("{what}, {far}")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_it_looks_for() {
        let place = |lat, lon, zoom| Some(Query::Place(spot_of(lat, lon), zoom));
        for text in ["43.41, 3.7", "43.41 3.7", "43,41 3,7", "43,41; 3,7", "geo:43.41,3.7", " 43.41,3.7 "] {
            assert_eq!(Query::parse(text), place(43.41, 3.7, None), "{text}");
        }
        for text in ["14/43.41/3.7", "http://127.0.0.1:8080/#14/43.41/3.7/atlas", "https://www.openstreetmap.org/#map=14/43.41/3.7"] {
            assert_eq!(Query::parse(text), place(43.41, 3.7, Some(14.0)), "{text}");
        }
        for text in ["way 12", "w12", "way12", "https://www.openstreetmap.org/way/12", "Way 12"] {
            assert_eq!(Query::parse(text), Some(Query::Object(Kind::Way, 12)), "{text}");
        }
        assert_eq!(Query::parse("highway = canal_street"), Some(Query::Tag("highway".into(), Some("canal_street".into()))));
        assert_eq!((Query::parse("shop=*"), Query::parse("shop="), Query::parse("a")), (Some(Query::Tag("shop".into(), None)), None, None));
        for (text, name) in [("Sète", "sete"), ("95 3000", "95 3000"), ("rue 12", "rue 12"), ("L’Œuvre", "l'oeuvre"), ("way station", "way station")] {
            assert_eq!(Query::parse(text), Some(Query::Name(name.into())), "{text}");
        }
    }

    #[test]
    fn what_is_found_is_said_in_words() {
        let found = |name: Option<&str>, what: &str, metres, is_deleted| {
            let Hit::Object { name, note, .. } = Hit::of(FoundObject { kind: Kind::Node, id: 4, name: name.map(str::to_string), what: what.into(), metres, is_deleted }) else { panic!() };
            (name, note)
        };
        assert_eq!(found(Some("Café"), "amenity=cafe", Some(5_566.0), false), ("Café".into(), "amenity=cafe, 5.6 km".into()));
        assert_eq!(found(Some("Cafe"), "amenity=cafe", Some(11_132.0), false).1, "amenity=cafe, 11 km");
        assert_eq!((found(None, "", None, false), found(None, "", None, true).1), (("node 4".into(), "node 4".into()), "deleted".into()));
    }
}
