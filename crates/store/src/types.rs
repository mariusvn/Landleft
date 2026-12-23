//! Objects as OpenStreetMap knows them, with integer coordinates.

/// Number of an upload; see the crate's documentation.
pub type Revision = i64;
/// Milliseconds since 1970, UTC.
pub type Millis = i64;
/// Key and value.
pub type Tag = (String, String);
pub type Tags = Vec<Tag>;

/// Coordinates are integers of 1e-7 degree, as in OpenStreetMap's own database.
pub const DEGREE: f64 = 1e7;

pub fn now() -> Millis {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as Millis)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Kind {
    Node,
    Way,
    Relation,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Node, Kind::Way, Kind::Relation];

    /// OpenStreetMap's name, as in XML and addresses.
    pub fn name(self) -> &'static str {
        ["node", "way", "relation"][self as usize]
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub(crate) fn from_code(code: i64) -> Kind {
        Kind::ALL[code as usize]
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Member {
    pub kind: Kind,
    pub id: i64,
    pub role: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Data {
    Node { lat: i32, lon: i32 },
    /// Its nodes, in order.
    Way(Vec<i64>),
    Relation(Vec<Member>),
}

impl Data {
    pub fn kind(&self) -> Kind {
        match self {
            Data::Node { .. } => Kind::Node,
            Data::Way(_) => Kind::Way,
            Data::Relation(_) => Kind::Relation,
        }
    }
}

/// One version of an object.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Object {
    pub id: i64,
    pub version: u32,
    /// The upload that made this version.
    pub revision: Revision,
    /// False: this version deleted the object. A deleted node keeps its last place, a way or relation is empty.
    pub visible: bool,
    pub tags: Tags,
    pub data: Data,
}

impl Object {
    pub fn kind(&self) -> Kind {
        self.data.kind()
    }

    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.as_str())
    }
}

/// A box, bounds included; `min_lon` ≤ `max_lon` (a box never crosses the 180th meridian).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Area {
    pub min_lat: i32,
    pub min_lon: i32,
    pub max_lat: i32,
    pub max_lon: i32,
}

impl Area {
    pub fn point(lat: i32, lon: i32) -> Area {
        Area { min_lat: lat, min_lon: lon, max_lat: lat, max_lon: lon }
    }

    pub fn contains(&self, lat: i32, lon: i32) -> bool {
        (self.min_lat..=self.max_lat).contains(&lat) && (self.min_lon..=self.max_lon).contains(&lon)
    }

    pub fn union(self, other: Area) -> Area {
        Area { min_lat: self.min_lat.min(other.min_lat), min_lon: self.min_lon.min(other.min_lon), max_lat: self.max_lat.max(other.max_lat), max_lon: self.max_lon.max(other.max_lon) }
    }
}
