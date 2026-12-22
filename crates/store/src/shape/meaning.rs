//! What the dictionary of the world changes in the drawing of its tags.

use super::{rules, Geometry};
use crate::dictionary::{models, DictionaryEntry};
use crate::osm_tags::known_tag;
use crate::types::{Tag, Tags};
use std::borrow::Cow;

#[derive(Clone, PartialEq, Eq, Debug)]
struct Meaning {
    /// It is drawn like this one by a style that does not know it.
    model: Option<Tag>,
    first_zoom: Option<u8>,
    is_area: bool,
}

/// Those of the tags whose drawing is not what `rules` alone would make of it, sorted.
#[derive(Default, Debug)]
pub struct Meanings(Vec<(Tag, Meaning)>);

impl Meanings {
    pub fn of(entries: &[DictionaryEntry]) -> Meanings {
        let mut meanings = Vec::new();
        for entry in entries {
            let models = models(entry, entries);
            let first_zoom = entry.first_zoom.or_else(|| models.iter().find_map(|model| model.1?.first_zoom));
            let model = models.last().map(|model| model.0.clone());
            let usual = |tag: &Tag| rules::is_area(std::slice::from_ref(tag));
            let like = model.as_ref().unwrap_or(&entry.tag);
            let is_area = match entry.geometry {
                // a runway is a line, but one that comes back to its start is an area
                geometry if known_tag(&like.0, &like.1).is_some_and(|known| known.geometry == geometry) => usual(like),
                Geometry::Area => true,
                Geometry::Line => false,
                Geometry::Point => usual(like),
            };
            if model.is_some() || first_zoom.is_some() || is_area != usual(&entry.tag) {
                meanings.push((entry.tag.clone(), Meaning { model, first_zoom, is_area }));
            }
        }
        meanings.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Meanings(meanings)
    }

    fn find(&self, key: &str, value: &str) -> Option<&Meaning> {
        self.0.binary_search_by(|(tag, _)| (tag.0.as_str(), tag.1.as_str()).cmp(&(key, value))).ok().map(|at| &self.0[at].1)
    }

    /// The tags that do not mean the same here and there.
    pub fn differences(&self, other: &Meanings) -> Vec<Tag> {
        let one_way = |a: &Meanings, b: &Meanings| a.0.iter().filter(|(tag, meaning)| b.find(&tag.0, &tag.1) != Some(meaning)).map(|(tag, _)| tag.clone()).collect::<Vec<_>>();
        let mut tags = [one_way(self, other), one_way(other, self)].concat();
        tags.sort_unstable();
        tags.dedup();
        tags
    }

    pub fn is_area(&self, tags: &[Tag]) -> bool {
        rules::is_area_unless(tags, |key, value| self.find(key, value).map(|meaning| meaning.is_area))
    }

    pub fn first_zoom(&self, tags: &[Tag], geometry: Geometry) -> Option<u8> {
        rules::first_zoom_of(tags, geometry, |key, value| match self.find(key, value) {
            Some(Meaning { first_zoom: Some(first_zoom), .. }) => Some(*first_zoom),
            Some(Meaning { model: Some(model), .. }) => rules::first_zoom_of_tag(&model.0, &model.1, geometry),
            _ => rules::first_zoom_of_tag(key, value, geometry),
        })
    }

    /// The tags to write in a shape: with the models, so that the past keeps those it was drawn with.
    pub fn with_models<'t>(&self, tags: &'t Tags) -> Cow<'t, Tags> {
        let mut out = Cow::Borrowed(tags);
        if !self.0.is_empty() {
            for (key, value) in tags {
                if let Some(Meaning { model: Some(model), .. }) = self.find(key, value) {
                    out.to_mut().push((format!("{MODEL}{key}"), format!("{}{MODEL}{}", model.0, model.1)));
                }
            }
        }
        out
    }
}

/// Before the key of a tag whose value is a model, in the blob of a shape. No editor can write it: XML forbids it.
const MODEL: char = '\0';

/// The opposite of `with_models`, for one tag of a blob: the key of an invented tag, and what it looks like.
pub fn read_model(key: &str, value: &str) -> Option<(String, Tag)> {
    let (model_key, model_value) = value.split_once(MODEL)?;
    Some((key.strip_prefix(MODEL)?.into(), (model_key.into(), model_value.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_takes_after_its_model() {
        let tag = |text: &str| text.split_once('=').map(|(key, value)| (key.to_string(), value.to_string())).unwrap();
        let entry = |own: &str, geometry, similar: &str| DictionaryEntry { similar_to: Some(tag(similar)), ..DictionaryEntry::new(tag(own), geometry) };
        let entries = [
            entry("highway=canal_street", Geometry::Line, "highway=primary"),
            entry("highway=grand_canal", Geometry::Line, "highway=canal_street"),
            entry("airship_field=yes", Geometry::Area, "aeroway=aerodrome"),
            DictionaryEntry { first_zoom: Some(3), ..entry("place=capital", Geometry::Point, "place=city") },
            // around in circles, and nothing but a name
            entry("a=b", Geometry::Line, "c=d"),
            entry("c=d", Geometry::Line, "a=b"),
            DictionaryEntry::new(tag("highway=primary"), Geometry::Line),
        ];
        let meanings = Meanings::of(&entries);
        assert_eq!(meanings.0.len(), 6);
        let zoom = |tags: &str, geometry| meanings.first_zoom(&[tag(tags)], geometry);
        assert_eq!([zoom("highway=canal_street", Geometry::Line), zoom("highway=grand_canal", Geometry::Line), zoom("highway=other", Geometry::Line)], [Some(7), Some(7), Some(13)]);
        assert_eq!([zoom("place=capital", Geometry::Point), zoom("airship_field=yes", Geometry::Area)], [Some(3), Some(11)]);
        assert!(meanings.is_area(&[tag("airship_field=yes")]) && !meanings.is_area(&[tag("airship_field=yes"), tag("area=no")]));
        assert!(!meanings.is_area(&[tag("highway=canal_street"), tag("landuse=grass")]));
        let tags = vec![tag("name=x"), tag("highway=canal_street")];
        let written = meanings.with_models(&tags);
        assert_eq!((written.len(), read_model(&written[2].0, &written[2].1)), (3, Some(("highway".into(), tag("highway=primary")))));
        assert!(read_model("highway", "primary").is_none());
        assert_eq!(meanings.differences(&Meanings::of(&entries[1..])), [tag("highway=canal_street"), tag("highway=grand_canal")]);
    }
}
