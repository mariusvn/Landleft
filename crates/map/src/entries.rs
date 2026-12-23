//! A style as names and values, so that several people can change it at once: two changes only meet when they are about the same
//! name.
//!
//! - One for each line of a rule and of a colour (`rule/lake/fill`, `colour/sea/rgb`), and one for each line of the head.
//! - Rules and colours keep a rank between those of their neighbours: moving one touches no other.
//! - Values are written as in the text of a style, which `format` describes.

use crate::format::{one_line, write_rgb, write_selector, Setting};
use crate::style::{Rule, Style, Swatch, Zooms};
use std::collections::{BTreeMap, HashMap, HashSet};

type Entries = BTreeMap<String, String>;
/// None: this name leaves.
type Changes = BTreeMap<String, Option<String>>;

const RANK: &str = "rank";

/// Something that has an identity and a place among its like.
trait Part: PartialEq {
    const KIND: &'static str;
    /// Without these lines there is no such part.
    const NEEDED: &'static [&'static str];
    fn id(&self) -> &str;
    fn lines(&self) -> Vec<(&'static str, String)>;
}

impl Part for Swatch {
    const KIND: &'static str = "colour";
    const NEEDED: &'static [&'static str] = &["rgb", RANK];

    fn id(&self) -> &str {
        &self.name
    }

    fn lines(&self) -> Vec<(&'static str, String)> {
        std::iter::once(("rgb", write_rgb(self.rgb))).chain(join(&self.comments).map(|comments| ("comments", comments))).collect()
    }
}

impl Part for Rule {
    const KIND: &'static str = "rule";
    const NEEDED: &'static [&'static str] = &["name", "group", "for", RANK];

    fn id(&self) -> &str {
        &self.id
    }

    fn lines(&self) -> Vec<(&'static str, String)> {
        let own = [
            ("name", Some(one_line(&self.name))),
            ("group", Some(self.group.name().to_string())),
            ("comments", join(&self.comments)),
            ("for", Some(write_selector(self))),
            ("zooms", (self.zooms != Zooms::ALL).then(|| self.zooms.write())),
            ("hidden", self.hidden.then(String::new)),
        ];
        own.into_iter().filter_map(|(word, value)| Some((word, value?))).chain(self.effects()).collect()
    }
}

/// None: there is no comment, which is not an empty one.
fn join(comments: &[String]) -> Option<String> {
    (!comments.is_empty()).then(|| comments.iter().map(|comment| one_line(comment)).collect::<Vec<_>>().join("\n"))
}

fn write_comments(text: &mut String, comments: Option<&str>) {
    comments.into_iter().flat_map(|comments| comments.split('\n')).for_each(|comment| *text += &format!("// {comment}\n"));
}

/// What is neither a colour nor a rule.
fn head(style: &Style) -> Entries {
    let all = [
        ("comments", join(&style.comments)),
        ("style", Some(one_line(&style.name))),
        ("font", (!style.fonts.is_empty()).then(|| style.fonts.write())),
        ("background/land", Some(style.land.write())),
        ("background/ocean", Some(style.ocean.write())),
        ("last_comments", join(&style.last_comments)),
    ];
    all.into_iter().filter_map(|(name, value)| Some((name.to_string(), value?))).collect()
}

fn names_of(kind: &str, id: &str, known: &Entries) -> Vec<String> {
    let start = format!("{kind}/{id}/");
    known.range(start.clone()..).map(|entry| entry.0).take_while(|name| name.starts_with(&start)).cloned().collect()
}

fn read_rank(text: &str) -> f64 {
    text.parse().ok().filter(|rank: &f64| rank.is_finite()).unwrap_or(0.0)
}

fn change_parts<T: Part>(before: &[T], after: &[T], known: &Entries, changes: &mut Changes) {
    let old: HashMap<&str, &T> = before.iter().map(|part| (part.id(), part)).collect();
    let kept: HashSet<&str> = after.iter().map(T::id).collect();
    let name = |id: &str, word: &str| format!("{}/{id}/{word}", T::KIND);
    for part in before.iter().filter(|part| !kept.contains(part.id())) {
        changes.extend(names_of(T::KIND, part.id(), known).into_iter().map(|name| (name, None)));
    }
    for part in after {
        match old.get(part.id()) {
            Some(old) if *old == part => {}
            Some(old) => {
                let (was, is) = (old.lines(), part.lines());
                changes.extend(was.iter().filter(|(word, _)| is.iter().all(|line| line.0 != *word)).map(|(word, _)| (name(part.id(), word), None)));
                changes.extend(is.into_iter().filter(|line| !was.contains(line)).map(|(word, value)| (name(part.id(), word), Some(value))));
            }
            None => {
                // what is left of one that was removed while somebody else changed it
                changes.extend(names_of(T::KIND, part.id(), known).into_iter().map(|name| (name, None)));
                changes.extend(part.lines().into_iter().map(|(word, value)| (name(part.id(), word), Some(value))));
            }
        }
    }
    if before.iter().map(T::id).eq(after.iter().map(T::id)) {
        return;
    }
    let ranks: Vec<(&str, Option<f64>)> = after
        .iter()
        .filter_map(|part| {
            if !old.contains_key(part.id()) {
                return Some((part.id(), None));
            }
            // none: somebody else removed it meanwhile, and it stays so
            Some((part.id(), Some(read_rank(known.get(&name(part.id(), RANK))?))))
        })
        .collect();
    let mut last = 0.0;
    for (at, &(id, rank)) in ranks.iter().enumerate() {
        let next = ranks[at + 1..].iter().filter_map(|other| other.1).find(|&next| next > last);
        if let Some(rank) = rank.filter(|&rank| rank > last && next.is_none_or(|next| rank < next)) {
            last = rank;
            continue;
        }
        let between = next.map(|next| (last + next) / 2.0).filter(|&between| between > last && next.is_some_and(|next| between < next));
        // nothing fits between two that are too close: those that follow move too
        last = between.unwrap_or(last + 1.0);
        changes.insert(name(id, RANK), Some(last.to_string()));
    }
}

/// In their order. One that somebody removed while another person changed it has lost what it needs, and does not come back.
fn parts<T: Part>(entries: &Entries) -> Vec<(&str, BTreeMap<&str, &str>)> {
    let start = format!("{}/", T::KIND);
    let mut parts: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
    for (name, value) in entries.range(start.clone()..).take_while(|entry| entry.0.starts_with(&start)) {
        if let Some((id, word)) = name[start.len()..].split_once('/') {
            parts.entry(id).or_default().insert(word, value);
        }
    }
    let mut parts: Vec<_> = parts.into_iter().filter(|(_, lines)| T::NEEDED.iter().all(|word| lines.contains_key(word))).collect();
    // two that were put at the same place at the same time follow their identities, the same for everybody
    parts.sort_by(|a, b| read_rank(a.1[RANK]).total_cmp(&read_rank(b.1[RANK])));
    parts
}

impl Style {
    /// All of it, as names and values.
    pub fn entries(&self) -> BTreeMap<String, String> {
        let (mut entries, mut changes) = (head(self), Changes::new());
        change_parts(&[], &self.palette, &entries, &mut changes);
        change_parts(&[], self.rules(), &entries, &mut changes);
        entries.extend(changes.into_iter().filter_map(|(name, value)| Some((name, value?))));
        entries
    }

    /// Any names and values give a style: what makes no sense is left out.
    pub fn from_entries(entries: &BTreeMap<String, String>) -> Style {
        let value = |name: &str| entries.get(name).map(String::as_str);
        let mut text = String::new();
        write_comments(&mut text, value("comments"));
        text += &format!("style {}\n", value("style").unwrap_or_default());
        for (word, name) in [("font", "font"), ("background land", "background/land"), ("background ocean", "background/ocean")] {
            if let Some(value) = value(name) {
                text += &format!("{word} {value}\n");
            }
        }
        for (name, lines) in parts::<Swatch>(entries) {
            write_comments(&mut text, lines.get("comments").copied());
            text += &format!("colour {name} {}\n", lines["rgb"]);
        }
        for (id, lines) in parts::<Rule>(entries) {
            text += &format!("group {}\n", lines["group"]);
            write_comments(&mut text, lines.get("comments").copied());
            text += &format!("rule {id} {}\nfor {}\n", lines["name"], lines["for"]);
            for (word, value) in lines.iter().filter(|(word, _)| !Rule::NEEDED.contains(word) && **word != "comments") {
                text += &format!("{word} {value}\n");
            }
        }
        write_comments(&mut text, value("last_comments"));
        Style::parse(&text).0
    }

    /// What to change in `known` to go from `before` to this style; None: this name leaves. `known` may hold more than `before`: what
    /// somebody else did meanwhile stays.
    pub fn changes_since(&self, before: &Style, known: &BTreeMap<String, String>) -> BTreeMap<String, Option<String>> {
        let (was, is) = (head(before), head(self));
        let mut changes: Changes = was.keys().filter(|name| !is.contains_key(*name)).map(|name| (name.clone(), None)).collect();
        changes.extend(is.into_iter().filter(|(name, value)| was.get(name) != Some(value)).map(|(name, value)| (name, Some(value))));
        change_parts(&before.palette, &self.palette, known, &mut changes);
        change_parts(before.rules(), self.rules(), known, &mut changes);
        changes
    }

    /// This style, with what somebody changed from `before` to `after` in a copy of their own.
    pub fn with_changes(&self, before: &Style, after: &Style) -> Style {
        if self == before {
            return after.clone();
        }
        let mut entries = self.entries();
        for (name, value) in after.changes_since(before, &entries) {
            match value {
                Some(value) => drop(entries.insert(name, value)),
                None => drop(entries.remove(&name)),
            }
        }
        Style::from_entries(&entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::built_in_styles;

    fn apply(entries: &mut Entries, changes: &Changes) {
        for (name, value) in changes {
            match value {
                Some(value) => drop(entries.insert(name.clone(), value.clone())),
                None => drop(entries.remove(name)),
            }
        }
    }

    #[test]
    fn styles_come_back_the_same() {
        for (word, style) in built_in_styles() {
            let entries = style.entries();
            assert!(Style::from_entries(&entries) == style, "{word}");
            assert!(style.changes_since(&style, &entries).is_empty());
        }
        let odd = Style::parse("//\n// b\nstyle S\nfont A | \"B, C\"\n//\ncolour b #000001\ncolour a #000002\n\n// r\n//\nrule b-2 One  two\nfor line *\nhidden\nrule b\nfor area x=\"a|b\"\nzooms 3-4\nfill $a 4%\n// tail").0;
        let back = Style::from_entries(&odd.entries());
        assert!(back == odd, "{back}\n{odd}");
        assert!(Style::from_entries(&Entries::new()) == Style::default());
    }

    #[test]
    fn a_change_only_says_what_it_changes() {
        let before = Style::atlas();
        let entries = before.entries();
        let names = |after: &Style| after.changes_since(&before, &entries).into_keys().collect::<Vec<_>>();
        let mut after = before.clone();
        after.rules_mut()[10].name = "Named".into();
        after.palette[1].rgb = [1, 2, 3];
        let id = before.rules()[10].id.clone();
        assert_eq!(names(&after), [format!("colour/{}/rgb", before.palette[1].name), format!("rule/{id}/name")]);
        let mut moved = before.clone();
        let rule = moved.rules_mut().remove(10);
        moved.rules_mut().insert(4, rule);
        assert_eq!(names(&moved), [format!("rule/{id}/rank")]);
        // of one who had an older copy: the rest stays
        let mut merged = before.clone();
        merged.rules_mut()[10].name = "Named".into();
        merged.palette[1].rgb = [1, 2, 3];
        let rule = merged.rules_mut().remove(10);
        merged.rules_mut().insert(4, rule);
        assert!(after.with_changes(&before, &moved) == merged);
    }

    #[test]
    fn the_order_holds_however_often_it_changes() {
        let mut style = Style::night();
        let mut entries = style.entries();
        // always between the same two: there is no more room after some fifty times
        for step in 0..400 {
            let before = style.clone();
            let from = if step % 3 == 0 { style.rules().len() - 1 } else { 5 + step % 7 };
            let rule = style.rules_mut().remove(from);
            style.rules_mut().insert(3, rule);
            if step % 5 == 0 {
                style.palette.rotate_right(1);
            }
            let changes = style.changes_since(&before, &entries);
            apply(&mut entries, &changes);
            assert!(Style::from_entries(&entries) == style, "step {step}");
        }
    }
}
