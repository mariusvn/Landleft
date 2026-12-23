//! The types of notes and what each one asks to fill in. The world file only holds their words, which never change; their names
//! are in English, for `i18n::translate`.

use LoreFieldKind::{Choice, Link, Number, Text, Year};

pub struct LoreKind {
    pub word: &'static str,
    pub name: &'static str,
    /// Of all the notes of this type.
    pub group: &'static str,
    /// One of Casing's icons.
    pub icon: &'static str,
    /// In the order they are shown.
    pub fields: &'static [LoreField],
}

pub struct LoreField {
    /// The same word means the same thing for every type that has it: a note that changes type keeps it.
    pub word: &'static str,
    pub name: &'static str,
    pub kind: LoreFieldKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoreFieldKind {
    Text,
    Number,
    /// A whole number, negative before the year 1.
    Year,
    /// Words and their names; another text can be typed.
    Choice(&'static [(&'static str, &'static str)]),
    /// To another note, or only a text while that note does not exist.
    Link,
}

impl LoreField {
    /// None: a text typed instead of one of the choices.
    pub fn choice_name(&self, value: &str) -> Option<&'static str> {
        let Choice(choices) = self.kind else { return None };
        choices.iter().find(|choice| choice.0 == value).map(|choice| choice.1)
    }
}

const fn field(word: &'static str, name: &'static str, kind: LoreFieldKind) -> LoreField {
    LoreField { word, name, kind }
}

const POPULATION: LoreField = field("population", "Population", Number);
const FOUNDED: LoreField = field("founded", "Founded", Year);
const PART_OF: LoreField = field("part_of", "Part of", Link);
const PEOPLE: LoreField = field("people", "Name of its people", Text);
const REASON: LoreField = field("reason", "Why it is there", Text);

pub(crate) const EVENT: &str = "event";
pub(crate) const EVENT_FROM: &str = "from_year";
pub(crate) const EVENT_TO: &str = "to_year";

const OTHER: LoreKind = LoreKind { word: "other", name: "Other", group: "Other", icon: "note", fields: &[] };

pub const LORE_KINDS: &[LoreKind] = &[
    LoreKind {
        word: "country",
        name: "Country or region",
        group: "Countries and regions",
        icon: "boundary",
        fields: &[field("capital", "Capital", Link), field("government", "Government", Text), field("languages", "Languages", Text), field("currency", "Currency", Text), POPULATION, FOUNDED, PEOPLE],
    },
    LoreKind {
        word: "town",
        name: "Town",
        group: "Towns",
        icon: "grid",
        fields: &[
            field("status", "Status", Choice(&[("capital", "Capital"), ("county_town", "County town"), ("market_town", "Market town"), ("port", "Port")])),
            POPULATION,
            FOUNDED,
            PART_OF,
            PEOPLE,
            REASON,
        ],
    },
    LoreKind { word: "village", name: "Village", group: "Villages", icon: "poi", fields: &[POPULATION, FOUNDED, PART_OF, field("lives_from", "Lives from", Text), REASON] },
    LoreKind {
        word: "district",
        name: "District",
        group: "Districts",
        icon: "landuse",
        fields: &[field("town", "Town", Link), field("built_from", "Built from", Year), field("built_to", "Built to", Year), field("character", "Character", Text)],
    },
    LoreKind {
        word: "building",
        name: "Building or monument",
        group: "Buildings and monuments",
        icon: "building",
        fields: &[
            field("use", "Use", Text),
            field("built", "Built", Year),
            field("architect", "Architect", Text),
            field("state", "State", Choice(&[("standing", "Standing"), ("ruined", "Ruined"), ("gone", "Gone")])),
        ],
    },
    LoreKind {
        word: "road",
        name: "Road or railway",
        group: "Roads and railways",
        icon: "road",
        fields: &[field("from_place", "From", Link), field("to_place", "To", Link), field("opened", "Opened", Year), field("closed", "Closed", Year), field("run_by", "Run by", Text)],
    },
    LoreKind {
        word: "nature",
        name: "Nature",
        group: "Nature",
        icon: "peak",
        fields: &[
            field(
                "kind",
                "Kind",
                Choice(&[("river", "River"), ("lake", "Lake"), ("mountain", "Mountain"), ("valley", "Valley"), ("forest", "Forest"), ("marsh", "Marsh"), ("island", "Island")]),
            ),
            field("height", "Height (m)", Number),
            field("length", "Length (km)", Number),
            field("name_origin", "Where its name comes from", Text),
        ],
    },
    LoreKind { word: EVENT, name: "Event", group: "Events", icon: "history", fields: &[field(EVENT_FROM, "From", Year), field(EVENT_TO, "To", Year), field("map_change", "What it changed on the map", Text)] },
    OTHER,
];

/// The type of a word of the file; Other for one that this program does not know.
pub fn lore_kind(word: &str) -> &'static LoreKind {
    LORE_KINDS.iter().find(|kind| kind.word == word).unwrap_or(&OTHER)
}

/// What a word of the file means, whatever the type of its note. None: a property that somebody named.
pub fn lore_field(word: &str) -> Option<&'static LoreField> {
    LORE_KINDS.iter().flat_map(|kind| kind.fields).find(|field| field.word == word)
}
