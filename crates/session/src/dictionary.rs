//! The dictionary of the world. It is written by several people at once, as a live document that the world file keeps as a draft:
//! neither the map nor editors follow it until somebody applies it.

use crate::content::Entries;
use crate::copy::LiveCopy;
use crate::host::{Change, Host, Question};
use crate::live::{LongWork, News, Shared};
use crate::right::Refusal;
use i18n::tr;
use std::collections::{BTreeMap, BTreeSet};
use store::{Db, DictionaryEntry, Edit, Field, Geometry, Right, Tag, TaggedObjects, User, World, KNOWN_TAGS, LAST_ZOOM};

/// Tags that nobody knows, given at most.
const MOST_UNKNOWN: usize = 500;
/// Tags whose uses are told, at most.
const MOST_TAGS: usize = 10_000;

// ---------------- as a live document ----------------

// what follows its tag and a line break, which no tag holds, in the name of a value
/// An entry is there as long as this one is.
const GEOMETRY: &str = "geometry";
const SIMILAR_TO: &str = "similar_to";
const FIRST_ZOOM: &str = "first_zoom";
const DESCRIPTION: &str = "description";
const HIDDEN: &str = "hidden";
/// Key and kind of each, a line each: they are moved and removed together.
const FIELDS: &str = "fields";
/// Followed by the code of the language.
const NAME: &str = "name/";

const GEOMETRIES: [(&str, Geometry); 3] = [("point", Geometry::Point), ("line", Geometry::Line), ("area", Geometry::Area)];

/// "highway=canal_street"; None: not a tag.
pub fn read_tag(text: &str) -> Option<Tag> {
    let (key, value) = text.split_once('=')?;
    let (key, value) = (key.trim(), value.trim());
    let is_right = |part: &str| !part.is_empty() && part.chars().count() <= store::MAX_TEXT && !part.chars().any(char::is_control);
    (is_right(key) && is_right(value)).then(|| (key.into(), value.into()))
}

pub fn tag_text(tag: &Tag) -> String {
    format!("{}={}", tag.0, tag.1)
}

pub(crate) fn entries_of(dictionary: &[DictionaryEntry]) -> Entries {
    let mut entries = Entries::new();
    for entry in dictionary {
        let tag = tag_text(&entry.tag);
        // what is empty is left out
        let mut put = |name: &str, value: String| {
            if !value.is_empty() {
                entries.insert(format!("{tag}\n{name}"), value);
            }
        };
        put(GEOMETRY, GEOMETRIES[entry.geometry as usize].0.into());
        put(SIMILAR_TO, entry.similar_to.as_ref().map(tag_text).unwrap_or_default());
        put(FIRST_ZOOM, entry.first_zoom.map(|zoom| zoom.to_string()).unwrap_or_default());
        put(DESCRIPTION, entry.description.clone());
        put(HIDDEN, if entry.is_hidden { "yes".into() } else { String::new() });
        put(FIELDS, entry.fields.iter().flat_map(|field| [&field.key, &field.kind]).map(|text| text.replace('\n', " ")).collect::<Vec<_>>().join("\n"));
        for (language, name) in &entry.names {
            put(&format!("{NAME}{language}"), name.clone());
        }
    }
    entries
}

/// By tag. What makes no sense is left out, and what is left of an entry that somebody removed while somebody else wrote in it.
pub(crate) fn dictionary_of(entries: &Entries) -> Vec<DictionaryEntry> {
    let mut dictionary: BTreeMap<Tag, DictionaryEntry> = BTreeMap::new();
    let parts = || entries.iter().filter_map(|(name, value)| Some((name.split_once('\n')?, value)));
    for ((tag, name), value) in parts() {
        let geometry = GEOMETRIES.iter().find(|geometry| name == GEOMETRY && geometry.0 == value);
        if let (Some(&(_, geometry)), Some(tag)) = (geometry, read_tag(tag)) {
            dictionary.insert(tag.clone(), DictionaryEntry::new(tag, geometry));
        }
    }
    for ((tag, name), value) in parts() {
        let Some(tag) = read_tag(tag) else { continue };
        let Some(entry) = dictionary.get_mut(&tag) else { continue };
        match name {
            SIMILAR_TO => entry.similar_to = read_tag(value),
            FIRST_ZOOM => entry.first_zoom = value.parse().ok().filter(|zoom| *zoom <= LAST_ZOOM),
            DESCRIPTION => entry.description.clone_from(value),
            HIDDEN => entry.is_hidden = value == "yes",
            FIELDS => {
                let lines: Vec<&str> = value.split('\n').collect();
                entry.fields = lines.chunks_exact(2).map(|field| Field { key: field[0].into(), kind: field[1].into() }).collect();
            }
            _ => {
                if let Some(language) = name.strip_prefix(NAME) {
                    entry.names.push((language.into(), value.clone()));
                }
            }
        }
    }
    dictionary.into_values().collect()
}

pub(crate) fn read_draft(db: &Db) -> store::Result<Entries> {
    let draft = db.dictionary_draft()?;
    Ok(entries_of(&draft.map_or_else(|| db.dictionary(), Ok)?))
}

/// There is no draft while it says the same as the dictionary.
pub(crate) fn write_draft(edit: &mut Edit, entries: &Entries) -> store::Result<()> {
    let draft = dictionary_of(entries);
    let is_applied = entries_of(&edit.dictionary()?) == entries_of(&draft);
    edit.set_dictionary_draft((!is_applied).then_some(draft.as_slice()))
}

/// What a `DocumentKey::Dictionary` holds.
impl LiveCopy {
    /// By tag.
    pub fn dictionary(&self) -> Vec<DictionaryEntry> {
        dictionary_of(self.entries())
    }

    /// Changes only what differs. Typing in the same place is one step of undo, with the entry that its first letter makes; removing or
    /// renaming a tag is one by itself.
    pub fn set_dictionary(&mut self, dictionary: &[DictionaryEntry]) {
        let after = entries_of(dictionary);
        let tags = |entries: &Entries| entries.keys().filter_map(|name| name.split_once('\n')).filter(|(_, part)| *part == GEOMETRY).map(|(tag, _)| tag.to_string()).collect::<BTreeSet<_>>();
        let (tags_before, tags_after) = (tags(self.entries()), tags(&after));
        if tags_before == tags_after {
            return self.set_entries(&after);
        }
        self.end_step();
        self.set_entries(&after);
        if tags_before.is_subset(&tags_after) { self.widen_step() } else { self.end_step() }
    }
}

// ---------------- what the world has ----------------

#[derive(Clone, PartialEq, Debug)]
pub struct ReadDictionary {
    /// Those whose uses are also wanted, beside the tags of OpenStreetMap and those of the dictionary: they are being written.
    pub tags: Vec<Tag>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct DictionaryReport {
    /// The dictionary that the map and editors follow, by tag.
    pub applied: Vec<DictionaryEntry>,
    /// Those that are not there are not used.
    pub uses: Vec<(Tag, u64)>,
    /// The first ones that neither OpenStreetMap nor this dictionary has, see `store::Db::unknown_tags`.
    pub unknown: Vec<(Tag, u64)>,
    pub unknown_count: u64,
}

impl Question for ReadDictionary {
    type Answer = DictionaryReport;

    fn answer(self, host: &Host) -> Result<DictionaryReport, Refusal> {
        let db = host.world.read()?;
        // written as the live document would be, to be compared with it
        let applied = dictionary_of(&entries_of(&db.dictionary()?));
        let known = KNOWN_TAGS.iter().flat_map(|group| group.1).map(|known| (known.key.to_string(), known.value.to_string()));
        let mut uses = BTreeMap::new();
        for tag in known.chain(applied.iter().map(|entry| entry.tag.clone())).chain(self.tags).take(MOST_TAGS) {
            let count = db.tag_uses(&tag.0, &tag.1)?;
            if count > 0 {
                uses.insert(tag, count);
            }
        }
        let mut unknown = db.unknown_tags()?;
        let unknown_count = unknown.len() as u64;
        unknown.truncate(MOST_UNKNOWN);
        Ok(DictionaryReport { applied, uses: uses.into_iter().collect(), unknown, unknown_count })
    }
}

/// Makes this the dictionary of the world. Objects whose tags mean something else now are prepared again for the map: on a large world,
/// uploads wait meanwhile, and `News::Applying` says so.
#[derive(Clone, PartialEq, Debug)]
pub struct ApplyDictionary {
    /// As the window shows it: what somebody else types at this very moment stays to be applied.
    pub entries: Vec<DictionaryEntry>,
}

impl ApplyDictionary {
    fn apply(self, edit: &mut Edit, by: &User, reached: &mut dyn FnMut(f32)) -> Result<(), Refusal> {
        let entries = dictionary_of(&entries_of(&self.entries));
        edit.set_dictionary(by.id, &entries, &mut |done| {
            reached(done);
            true
        })?;
        if let Some(draft) = edit.dictionary_draft()? {
            write_draft(edit, &entries_of(&draft))?;
        }
        Ok(())
    }
}

impl Change for ApplyDictionary {
    type Done = ();
    const RIGHT: Right = Right::Styles;

    fn long_work(&self) -> Option<LongWork> {
        Some(LongWork::Dictionary { percent: 0 })
    }

    fn find(&self, world: &World, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Option<TaggedObjects>, Refusal> {
        let tags = world.read()?.tags_changed_by(&dictionary_of(&entries_of(&self.entries)))?;
        Ok(Some(world.find_tagged(tags, is_wanted)?))
    }

    fn make(self, edit: &mut Edit, by: &User) -> Result<(), Refusal> {
        self.apply(edit, by, &mut |_| ())
    }

    fn make_telling(self, edit: &mut Edit, by: &User, tell: &dyn Fn(LongWork)) -> Result<(), Refusal> {
        let mut told = 0;
        self.apply(edit, by, &mut |done| {
            let percent = (done * 100.0) as u8;
            if std::mem::replace(&mut told, percent) != percent {
                tell(LongWork::Dictionary { percent });
            }
        })
    }

    fn committed(host: &Host, _: &()) {
        host.tell(News::ReadAgain(Shared::Dictionary));
        host.map_changed();
    }
}

/// Writes a tag instead of another one wherever it is, in a changeset like any other: it takes the right to upload. Gives how many
/// objects changed.
#[derive(Clone, PartialEq, Debug)]
pub struct CorrectTag {
    pub from: Tag,
    pub to: Tag,
}

impl Change for CorrectTag {
    type Done = u64;
    const RIGHT: Right = Right::Map;

    fn long_work(&self) -> Option<LongWork> {
        Some(LongWork::Tag)
    }

    fn find(&self, world: &World, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Option<TaggedObjects>, Refusal> {
        Ok(Some(world.find_tagged(vec![self.from.clone()], is_wanted)?))
    }

    fn make(self, edit: &mut Edit, by: &User) -> Result<u64, Refusal> {
        let count = edit.replace_tag(by.id, &self.from, &self.to).map_err(|refusal| match refusal {
            store::Refusal::Store(e) => Refusal::from(e),
            store::Refusal::TooManyNodes { way, .. } => Refusal::Failed(tr!("way {id} has too many nodes to be changed: nothing was", id = way)),
            other => Refusal::Failed(format!("{other:?}")),
        })?;
        Ok(count as u64)
    }

    fn committed(host: &Host, _: &u64) {
        host.tell(News::ReadAgain(Shared::Dictionary));
        host.map_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentKey, Documents, Identity, Local};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use store::{Action, Base, Data, NewUser, NewWorld, Rights, Role};

    fn tag(text: &str) -> Tag {
        read_tag(text).unwrap()
    }

    fn canal_street() -> DictionaryEntry {
        DictionaryEntry {
            names: vec![("en".into(), "Canal street".into()), ("fr".into(), "Rue-canal".into())],
            fields: vec![Field { key: "width".into(), kind: "metres".into() }, Field::default()],
            similar_to: Some(tag("highway=residential")),
            first_zoom: Some(11),
            description: "Two lines\nof text".into(),
            is_hidden: true,
            ..DictionaryEntry::new(tag("highway=canal_street"), Geometry::Line)
        }
    }

    /// A window with the dictionary open.
    struct Window {
        session: Local,
        documents: Documents,
        news: Vec<News>,
    }

    impl Window {
        fn new(host: &Arc<Host>, identity: Identity) -> Window {
            let mut window = Window { session: host.join(identity, || ()), documents: Documents::default(), news: vec![] };
            window.until(|window| window.documents.open(&DocumentKey::Dictionary).is_some());
            window
        }

        fn until(&mut self, is_done: impl Fn(&mut Window) -> bool) {
            let since = Instant::now();
            loop {
                for news in self.session.news() {
                    self.news.extend(self.documents.came(news));
                }
                self.documents.open(&DocumentKey::Dictionary);
                self.documents.outgoing().into_iter().for_each(|say| self.session.say(say));
                if is_done(self) {
                    return;
                }
                assert!(since.elapsed() < Duration::from_secs(20), "it never comes");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn entries(&mut self) -> Vec<DictionaryEntry> {
            self.documents.open(&DocumentKey::Dictionary).unwrap().dictionary()
        }

        /// As the window does: one frame changes a list, which was that of the document, and sends it.
        fn edit(&mut self, change: impl FnOnce(&mut Vec<DictionaryEntry>)) {
            let mut entries = self.entries();
            change(&mut entries);
            self.documents.open(&DocumentKey::Dictionary).unwrap().set_dictionary(&entries);
            self.documents.outgoing().into_iter().for_each(|say| self.session.say(say));
        }

        fn is_safe(&mut self) -> bool {
            self.documents.unsafe_changes() == 0
        }
    }

    /// With a way that has a tag of its own, and three members: alice and bob may write in the dictionary, carol only uploads.
    fn new_world(path: &Path) -> (Arc<Host>, [i64; 3]) {
        let world = World::create(path, &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let people = ["alice", "bob", "carol"].map(|name| edit.add_user(&NewUser { name, role: Role::Viewer, password: None }).unwrap());
        edit.set_rights(people[0], Rights::NONE.with(Right::Styles, true)).unwrap();
        edit.set_rights(people[1], Rights::NONE.with(Right::Styles, true)).unwrap();
        edit.set_rights(people[2], Rights::NONE.with(Right::Map, true)).unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        let create = |id, tags: Vec<Tag>, data| store::Change { action: Action::Create, id, version: 0, tags, data };
        let node = |id, lon| create(id, vec![], Data::Node { lat: 0, lon });
        edit.upload(changeset, &[node(-1, 0), node(-2, 90_000), create(-1, vec![tag("highway=canal_street")], Data::Way(vec![-1, -2])), create(-2, vec![tag("highway=canal_steet")], Data::Way(vec![-1, -2]))]).unwrap();
        edit.commit().unwrap();
        (Host::open(Arc::new(world)).unwrap(), people)
    }

    #[test]
    fn a_dictionary_comes_back_the_same() {
        let dictionary = [DictionaryEntry::new(tag("a=b=c"), Geometry::Point), canal_street()];
        let mut entries = entries_of(&dictionary);
        assert_eq!(dictionary_of(&entries), dictionary);
        // removed by one while another one wrote in it, and what nobody writes
        entries.remove("a=b=c\ngeometry");
        for (name, value) in [("a=b=c\ndescription", "left over"), ("highway=canal_street\nfirst_zoom", "99"), ("rubbish", "x"), ("=\ngeometry", "line")] {
            entries.insert(name.into(), value.into());
        }
        assert_eq!(dictionary_of(&entries), [DictionaryEntry { first_zoom: None, ..canal_street() }]);
        assert!(["", "highway", "=x", "highway=", "a\nb=c"].iter().all(|text| read_tag(text).is_none()));
    }

    #[test]
    fn a_tag_that_comes_and_goes_is_two_steps() {
        let directory = tempfile::tempdir().unwrap();
        let (host, people) = new_world(&directory.path().join("w.landleft"));
        let mut alice = Window::new(&host, Identity::Account(people[0]));
        alice.edit(|entries| entries.push(canal_street()));
        alice.edit(|entries| entries.clear());
        assert_eq!(alice.documents.undo_steps(Some(&DocumentKey::Dictionary)), 2);
        alice.documents.undo(Some(&DocumentKey::Dictionary));
        assert_eq!(alice.entries(), [canal_street()]);

        // the first letter typed for a tag of OpenStreetMap makes its entry
        let river = |name: &str| DictionaryEntry { names: vec![("en".into(), name.into())], ..DictionaryEntry::new(tag("waterway=river"), Geometry::Line) };
        alice.edit(|entries| entries.push(river("C")));
        for name in ["Ca", "Canal"] {
            alice.edit(|entries| entries[1] = river(name));
        }
        alice.edit(|entries| entries[1].description = "Wide".into());
        assert_eq!(alice.documents.undo_steps(Some(&DocumentKey::Dictionary)), 3);
        alice.documents.undo(Some(&DocumentKey::Dictionary));
        assert_eq!(alice.entries()[1], river("Canal"));
        alice.documents.undo(Some(&DocumentKey::Dictionary));
        assert_eq!(alice.entries(), [canal_street()]);
    }

    #[test]
    fn two_people_write_it_and_one_applies_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("w.landleft");
        let (host, people) = new_world(&path);
        let [mut alice, mut bob, mut carol] = people.map(|user| Window::new(&host, Identity::Account(user)));
        let new = DictionaryEntry { similar_to: Some(tag("highway=primary")), ..DictionaryEntry::new(tag("highway=canal_street"), Geometry::Line) };
        alice.edit(|entries| entries.push(new.clone()));
        for name in ["C", "Ca", "Canal"] {
            alice.edit(|entries| entries[0].names = vec![("en".into(), name.into())]);
        }
        alice.until(Window::is_safe);
        bob.until(|bob| bob.entries().first().is_some_and(|entry| !entry.names.is_empty()));
        // two places of the same entry at the same moment
        alice.edit(|entries| entries[0].description = "On the water".into());
        bob.edit(|entries| entries[0].fields.push(Field { key: "boats".into(), kind: "yes/no".into() }));
        let both = |window: &mut Window| window.entries().first().is_some_and(|entry| !entry.description.is_empty() && !entry.fields.is_empty());
        for window in [&mut alice, &mut bob, &mut carol] {
            window.until(both);
        }
        // each undoes what they did; typing a name was one step
        assert_eq!(alice.documents.undo_steps(Some(&DocumentKey::Dictionary)), 3);
        // whoever may not, may not
        carol.edit(|entries| entries.clear());
        carol.until(|carol| carol.news.iter().any(|news| matches!(news, News::Refused { .. })) && both(carol));
        let written = alice.entries();
        assert!(matches!(carol.session.change(ApplyDictionary { entries: vec![] }).wait(), Err(Refusal::NotAllowed { right: Right::Styles, .. })));
        assert!(matches!(alice.session.change(CorrectTag { from: tag("highway=canal_steet"), to: tag("highway=canal_street") }).wait(), Err(Refusal::NotAllowed { right: Right::Map, .. })));

        // nothing follows it yet, and it is kept when the world closes
        alice.until(Window::is_safe);
        bob.until(Window::is_safe);
        drop((alice, bob, carol, host));
        let world = World::open(&path).unwrap();
        let first_revision = {
            let snapshot = world.read().unwrap();
            assert_eq!((snapshot.dictionary().unwrap(), snapshot.dictionary_draft().unwrap()), (vec![], Some(written.clone())));
            snapshot.revision
        };
        let host = Host::open(Arc::new(world)).unwrap();
        let [mut alice, mut bob] = [people[0], people[1]].map(|user| Window::new(&host, Identity::Account(user)));
        assert_eq!(alice.entries(), written);
        let report = alice.session.ask(ReadDictionary { tags: vec![] }).wait().unwrap();
        assert_eq!((report.applied.len(), report.unknown, report.unknown_count), (0, vec![(tag("highway=canal_steet"), 1), (tag("highway=canal_street"), 1)], 2));

        // applied by one, for everybody; what the other one writes meanwhile stays to be applied
        bob.edit(|entries| entries.push(DictionaryEntry::new(tag("place=quay"), Geometry::Point)));
        bob.until(Window::is_safe);
        assert_eq!(alice.session.change(ApplyDictionary { entries: written.clone() }).wait(), Ok(()));
        bob.until(|bob| bob.news.contains(&News::ReadAgain(Shared::Dictionary)));
        assert!(bob.news.iter().any(|news| matches!(news, News::Applying(_))));
        {
            let snapshot = host.world.read().unwrap();
            assert_eq!((snapshot.dictionary().unwrap(), snapshot.dictionary_draft().unwrap().map(|draft| draft.len())), (written.clone(), Some(2)));
            assert_eq!((snapshot.revision, snapshot.changesets(&Default::default(), 1).unwrap()[0].user), (first_revision + 1, people[0]));
        }
        let entries = bob.entries();
        assert_eq!(bob.session.change(ApplyDictionary { entries: entries.clone() }).wait(), Ok(()));
        let report = bob.session.ask(ReadDictionary { tags: vec![tag("highway=canal_steet")] }).wait().unwrap();
        assert_eq!((report.applied, report.unknown), (entries, vec![(tag("highway=canal_steet"), 1)]));
        assert!(report.uses.contains(&(tag("highway=canal_street"), 1)) && report.uses.contains(&(tag("highway=canal_steet"), 1)));
        assert_eq!(host.world.read().unwrap().dictionary_draft().unwrap(), None);

        // the map itself: with the right to upload
        let carol = Window::new(&host, Identity::Account(people[2]));
        assert_eq!(carol.session.change(CorrectTag { from: tag("highway=canal_steet"), to: tag("highway=canal_street") }).wait(), Ok(1));
        assert_eq!(host.world.read().unwrap().tag_uses("highway", "canal_street").unwrap(), 2);
    }
}
