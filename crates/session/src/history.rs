//! What happened to a world: its uploads and changesets, undoing them, its restore points; and how windows learn that it changed.

use crate::geometry::{corners, from_place, MapSpot};
use crate::host::{Change, Host, Question, Telling};
use crate::live::{LongWork, News, Shared};
use crate::outline::{lighten, Outline};
use crate::right::Refusal;
use crate::wire::wire;
use map::Tiles;
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};
use store::{Changeset, Counts, Data, Db, Edit, Kind, Left, LeftBecause, Millis, RestorePoint, Revision, RevisionInfo, Right, Undo, User, World};

impl Host {
    /// Once, where the world opens: all windows are told of what changes in it, whoever does it.
    pub fn follow(self: &Arc<Host>, tiles: &Arc<Tiles>) {
        let _ = self.tiles.set(Arc::downgrade(tiles));
        self.keeper.follow(tiles);
        let host = Arc::downgrade(self);
        tiles.on_change(move |change| host.upgrade().inspect(|host| host.tell(News::WorldChanged(change.clone()))).is_some());
    }

    /// For `Change::committed`, when it wrote something that the map shows.
    pub(crate) fn map_changed(&self) {
        let Some(tiles) = self.tiles.get().and_then(Weak::upgrade) else { return };
        if let Err(e) = tiles.world_changed() {
            log::error!("tiles after a change: {e}");
        }
    }
}

// ---------------- what the world holds ----------------

/// Given with the first `WorldContent`: those that a panel shows at first.
const LATEST_CHANGESETS: u32 = 30;
/// Given at most by `ReadChangesets`.
pub const MOST_CHANGESETS: u32 = 200;

/// What a window knows of a world, whatever it shows. About 10 KB the first time, then 1 KB; and 16 bytes for each upload that it does not
/// know yet.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadContent {
    /// The last upload it knows; 0 at first.
    pub known: Revision,
}

#[derive(Clone, PartialEq, Debug)]
pub struct WorldContent {
    pub is_empty: bool,
    /// Around everything that was ever changed, but for a few far places.
    pub area: Option<[MapSpot; 2]>,
    /// To be written on the map; see `store::Db::credit`.
    pub credit: String,
    /// Those after `known`, the oldest first.
    pub uploads: Vec<(Revision, Millis)>,
    pub last_upload: Option<RevisionInfo>,
    pub changeset_count: u32,
    /// By their rank, see `ReadChangesets`: the last ones the first time, then those that the uploads after `known` changed.
    pub changesets: Vec<(u32, Changeset)>,
    pub counts: Counts,
    /// Bytes.
    pub file_size: u64,
}

impl Question for ReadContent {
    type Answer = WorldContent;

    fn answer(self, host: &Host) -> Result<WorldContent, Refusal> {
        Ok(read_content(&host.world, self.known)?)
    }
}

/// Also for whoever opens the world, before its window can ask anything. Takes a moment: not for the window's thread.
pub fn read_content(world: &World, known: Revision) -> store::Result<WorldContent> {
    let snapshot = world.read()?;
    let mut places = [vec![], vec![]];
    snapshot.shapes(store::Frame { min: [0; 2], max: [u32::MAX; 2] }, ZOOM_OF_LARGE_WORLDS, None, &mut |shape| {
        for place in shape.parts.iter().flatten() {
            (0..2).for_each(|axis| places[axis].push(place[axis]));
        }
        Ok(())
    })?;
    let changeset_count = snapshot.all_changesets_count()?;
    let counts = snapshot.counts()?;
    let changesets = if known > 0 {
        snapshot.changesets_changed_after(known)?
    } else {
        let first = changeset_count.saturating_sub(LATEST_CHANGESETS);
        (first..).zip(snapshot.changesets_from(first, LATEST_CHANGESETS)?).collect()
    };
    Ok(WorldContent {
        is_empty: counts.nodes == 0,
        area: snapshot.changed_area()?.map(|whole| without_far_places(corners(whole), places)),
        credit: snapshot.credit()?,
        uploads: snapshot.revisions_after(known)?,
        last_upload: (snapshot.revision > 0).then(|| snapshot.revision_info(snapshot.revision)).transpose()?,
        changeset_count,
        changesets,
        counts,
        file_size: std::fs::metadata(world.path()).map_or(0, |file| file.len()),
    })
}

/// A world with this much to show from so far is large, and may have a ferry line that leaves it by a thousand kilometres.
const ZOOM_OF_LARGE_WORLDS: u8 = 5;
const PLACES_OF_LARGE_WORLDS: usize = 1000;

/// The part of `whole` that holds 98 % of the columns and of the rows of the places, and a margin; all of it if they are few.
fn without_far_places(whole: [MapSpot; 2], places: [Vec<u32>; 2]) -> [MapSpot; 2] {
    let mut area = whole;
    for (axis, mut places) in places.into_iter().enumerate() {
        if places.len() < PLACES_OF_LARGE_WORLDS {
            continue;
        }
        let last = places.len() - 1;
        let mut at = |rank: usize| from_place(*places.select_nth_unstable(rank).1);
        let (first, last) = (at(last / 100), at(last - last / 100));
        let margin = (last - first) * 0.05;
        area[0][axis] = area[0][axis].max(first - margin);
        area[1][axis] = area[1][axis].min(last + margin);
    }
    area
}

/// Some of the changesets, by their rank: 0 for the oldest one, and it never changes. About 300 bytes each.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadChangesets {
    pub first: u32,
    /// `MOST_CHANGESETS` at most.
    pub count: u32,
}

impl Question for ReadChangesets {
    /// The oldest first.
    type Answer = Vec<Changeset>;

    fn answer(self, host: &Host) -> Result<Vec<Changeset>, Refusal> {
        Ok(host.world.read()?.changesets_from(self.first, self.count.min(MOST_CHANGESETS))?)
    }
}

// ---------------- what an upload or a changeset did ----------------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Deed {
    Created,
    Modified,
    Deleted,
}

/// 16 bytes for each place of its outlines.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadUpload {
    pub revision: Revision,
    /// Places of all its outlines together, which are made coarser if they have more.
    pub most_places: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct UploadDone {
    pub changeset: i64,
    pub user_name: String,
    pub comment: Option<String>,
    /// By `Deed`.
    pub counts: [u32; 3],
    /// None: it changed no object.
    pub corners: Option<[MapSpot; 2]>,
    /// By what shows: a way for the nodes that bend it. Empty for a large upload.
    pub objects: Vec<(Deed, Outline)>,
}

/// A larger upload is only shown by its rectangle.
const MOST_OBJECTS_OF_UPLOAD: usize = 1000;

impl Question for ReadUpload {
    type Answer = UploadDone;

    fn answer(self, host: &Host) -> Result<UploadDone, Refusal> {
        let mut upload = read_upload(&*host.world.read()?, self.revision)?;
        lighten(upload.objects.iter_mut().map(|object| &mut object.1), self.most_places);
        Ok(upload)
    }
}

fn read_upload(db: &Db, revision: Revision) -> store::Result<UploadDone> {
    let made = db.revision_info(revision)?;
    let changes = db.changes_in(revision)?;
    let mut counts = [0; 3];
    let mut objects: BTreeMap<(Kind, i64), Deed> = BTreeMap::new();
    for &(kind, id, version) in &changes {
        let object = db.version(kind, id, version)?;
        let deed = if version == 1 { Deed::Created } else if object.as_ref().is_some_and(|object| !object.visible) { Deed::Deleted } else { Deed::Modified };
        counts[deed as usize] += 1;
        if objects.len() > MOST_OBJECTS_OF_UPLOAD {
            continue;
        }
        // a node without tags is not seen: the ways it bends are
        let ways = if kind == Kind::Node && object.is_some_and(|object| object.tags.is_empty()) { db.ways_of(id)? } else { vec![] };
        if ways.is_empty() {
            objects.insert((kind, id), deed);
        } else if deed == Deed::Modified {
            ways.into_iter().for_each(|way| {
                objects.entry((Kind::Way, way)).or_insert(deed);
            });
        }
    }
    let mut outlines = Vec::new();
    if objects.len() <= MOST_OBJECTS_OF_UPLOAD {
        for ((kind, id), deed) in objects {
            outlines.push((deed, Outline::of_object(db, kind, id, Some(revision))?));
        }
    }
    let changeset = db.changeset(made.changeset)?;
    if let Some(changeset) = changeset.as_ref().filter(|_| changes.is_empty()) {
        // an import: its objects are not listed
        counts = [changeset.created, changeset.modified, changeset.deleted];
    }
    let around = |a: [MapSpot; 2], b: [MapSpot; 2]| [[a[0][0].min(b[0][0]), a[0][1].min(b[0][1])], [a[1][0].max(b[1][0]), a[1][1].max(b[1][1])]];
    let outlined = outlines.iter().filter_map(|(_, outline)| outline.corners()).reduce(around);
    let comment = changeset.as_ref().and_then(|changeset| changeset.tags.iter().find(|tag| tag.0 == "comment")).map(|tag| tag.1.clone());
    Ok(UploadDone {
        changeset: made.changeset,
        user_name: made.user_name,
        comment: comment.filter(|comment| !comment.is_empty()),
        counts,
        corners: outlined.or(changeset.and_then(|changeset| changeset.area).map(corners)),
        objects: outlines,
    })
}

/// Outlined at once. shortcut: those beyond are not shown; to be drawn as a picture when someone misses them.
const MOST_OBJECTS_OF_CHANGESET: usize = 3000;

/// Each object once, by what the changeset made of it from beginning to end. 16 bytes for each place of its outlines.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadChangesetObjects {
    pub changeset: i64,
    /// Places of all outlines together, which are made coarser if they have more.
    pub most_places: u32,
}

impl Question for ReadChangesetObjects {
    type Answer = Vec<(Deed, Outline)>;

    fn answer(self, host: &Host) -> Result<Vec<(Deed, Outline)>, Refusal> {
        let mut objects = objects_of(&*host.world.read()?, self.changeset)?;
        lighten(objects.iter_mut().map(|object| &mut object.1), self.most_places);
        Ok(objects)
    }
}

fn objects_of(db: &Db, changeset: i64) -> store::Result<Vec<(Deed, Outline)>> {
    let mut versions: BTreeMap<(Kind, i64), (u32, u32)> = BTreeMap::new();
    for (kind, id, version) in db.changes_of(changeset)? {
        versions.entry((kind, id)).or_insert((version, version)).1 = version;
    }
    let mut changed = Vec::new();
    // nodes that show with their way
    let mut in_ways = HashSet::new();
    for ((kind, id), (first, last)) in versions {
        let Some(after) = db.version(kind, id, last)? else { continue };
        let before = if first > 1 { db.version(kind, id, first - 1)?.filter(|before| before.visible) } else { None };
        let deed = match (&before, after.visible) {
            (None, false) => continue,
            (None, true) => Deed::Created,
            (Some(_), true) => Deed::Modified,
            (Some(_), false) => Deed::Deleted,
        };
        for version in [before.as_ref(), Some(&after)].into_iter().flatten() {
            if let Data::Way(nodes) = &version.data {
                in_ways.extend(nodes.iter().copied());
            }
        }
        let is_plain = after.tags.is_empty() && before.is_none_or(|before| before.tags.is_empty());
        changed.push((kind, id, after.revision, deed, is_plain));
    }
    // a relation would light up all its members, changed or not
    let has_places = changed.iter().any(|object| object.0 != Kind::Relation);
    changed.retain(|&(kind, id, _, _, is_plain)| match kind {
        Kind::Node => !(is_plain && in_ways.contains(&id)),
        Kind::Way => true,
        Kind::Relation => !has_places,
    });
    changed.into_iter().take(MOST_OBJECTS_OF_CHANGESET).map(|(kind, id, revision, deed, _)| Ok((deed, Outline::of_object(db, kind, id, Some(revision))?))).collect()
}

// ---------------- undoing ----------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UndoTarget {
    /// One changeset, by its number.
    Changeset(i64),
    /// Everything since this upload.
    Since(Revision),
}

impl UndoTarget {
    fn undo(self, db: &Db, overwrite: bool) -> store::Result<Undo> {
        match self {
            UndoTarget::Changeset(changeset) => db.undo_of(changeset, overwrite),
            UndoTarget::Since(revision) => db.way_back_to(revision),
        }
    }
}

/// What undoing would do, to be shown before it is done. A few kilobytes at most.
#[derive(Clone, PartialEq, Debug)]
pub struct PlanUndo {
    pub target: UndoTarget,
    /// What was edited since goes back too.
    pub overwrite: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct UndoPlan {
    /// Of all it does: `ApplyUndo` does that and nothing else.
    pub signature: u64,
    /// Objects that will be deleted, get back an earlier content, or come back.
    pub deleted: u32,
    pub modified: u32,
    pub revived: u32,
    pub edited_since: LeftObjects,
    /// Those that something else uses now, or that miss a part.
    pub stuck: LeftObjects,
}

impl UndoPlan {
    pub fn is_nothing(&self) -> bool {
        self.deleted + self.modified + self.revived == 0
    }
}

/// Objects that stay as they are.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct LeftObjects {
    pub count: u32,
    /// `NAMED` at most.
    pub first: Vec<Left>,
}

/// The others are only counted.
const NAMED: usize = 6;

/// Only compared within one run of the host.
fn signature(undo: &Undo) -> u64 {
    let mut hasher = DefaultHasher::new();
    undo.hash(&mut hasher);
    hasher.finish()
}

impl Question for PlanUndo {
    type Answer = UndoPlan;

    fn answer(self, host: &Host) -> Result<UndoPlan, Refusal> {
        let undo = self.target.undo(&*host.world.read()?, self.overwrite)?;
        let signature = signature(&undo);
        let (edited_since, stuck): (Vec<Left>, Vec<Left>) = undo.left.into_iter().partition(|left| left.because == LeftBecause::EditedSince);
        let told = |mut left: Vec<Left>| {
            let count = left.len() as u32;
            left.truncate(NAMED);
            LeftObjects { count, first: left }
        };
        Ok(UndoPlan { signature, deleted: undo.deleted as u32, modified: undo.modified as u32, revived: undo.revived as u32, edited_since: told(edited_since), stuck: told(stuck) })
    }
}

/// As long as an upload of that many objects.
#[derive(Clone, PartialEq, Debug)]
pub struct ApplyUndo {
    pub target: UndoTarget,
    pub overwrite: bool,
    /// `UndoPlan::signature` of what was shown and accepted.
    pub signature: u64,
    /// Of the changeset that it makes.
    pub comment: String,
}

impl Change for ApplyUndo {
    /// False: the world changed meanwhile, and so would what it does. Nothing was done.
    type Done = bool;
    const RIGHT: Right = Right::History;

    fn make(self, edit: &mut Edit, by: &User) -> Result<bool, Refusal> {
        let undo = self.target.undo(edit, self.overwrite)?;
        if signature(&undo) != self.signature {
            return Ok(false);
        }
        let comment: String = self.comment.chars().take(store::MAX_TEXT).collect();
        edit.apply_undo(by.id, &undo, &comment)?;
        Ok(true)
    }

    fn make_telling(self, host: &Host, edit: &mut Edit, by: &User) -> Result<bool, Refusal> {
        let _telling = Telling::start(host, by, LongWork::Undo);
        self.make(edit, by)
    }

    fn committed(host: &Host, is_done: &bool) {
        if *is_done {
            host.map_changed();
        }
    }
}

// ---------------- restore points ----------------

/// The oldest moment first. 50 bytes each.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadRestorePoints;

impl Question for ReadRestorePoints {
    type Answer = Vec<RestorePoint>;

    fn answer(self, host: &Host) -> Result<Vec<RestorePoint>, Refusal> {
        Ok(host.world.read()?.restore_points()?)
    }
}

/// `Forget`: the world does not change, only the name goes.
#[derive(Clone, PartialEq, Debug)]
pub enum ChangeRestorePoints {
    Add { name: String, revision: Revision },
    Forget { id: i64 },
}

impl Change for ChangeRestorePoints {
    type Done = ();
    const RIGHT: Right = Right::History;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        match self {
            ChangeRestorePoints::Add { name, revision } => edit.add_restore_point(&name.chars().take(store::MAX_TEXT).collect::<String>(), revision)?,
            ChangeRestorePoints::Forget { id } => edit.remove_restore_point(id)?,
        }
        Ok(())
    }

    fn committed(host: &Host, _: &()) {
        host.tell(News::ReadAgain(Shared::RestorePoints));
    }
}

wire!(struct ReadContent { known });
wire!(struct WorldContent { is_empty, area, credit, uploads, last_upload, changeset_count, changesets, counts, file_size });
wire!(struct ReadChangesets { first, count });
wire!(enum Deed { 0 Created, 1 Modified, 2 Deleted });
wire!(struct ReadUpload { revision, most_places });
wire!(struct UploadDone { changeset, user_name, comment, counts, corners, objects });
wire!(struct ReadChangesetObjects { changeset, most_places });
wire!(enum UndoTarget { 0 Changeset(changeset), 1 Since(revision) });
wire!(struct PlanUndo { target, overwrite });
wire!(struct UndoPlan { signature, deleted, modified, revived, edited_since, stuck });
wire!(struct LeftObjects { count, first });
wire!(struct ApplyUndo { target, overwrite, signature, comment });
wire!(struct ReadRestorePoints {});
wire!(enum ChangeRestorePoints { 0 Add { name, revision }, 1 Forget { id } });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, encode};
    use crate::{ChangeAccount, Identity};
    use map::{Fonts, Icons, TileLimits};
    use store::{Action, Base, NewWorld, Rights};

    fn new_world(directory: &tempfile::TempDir) -> World {
        World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Ocean, owner: "mvan" }).unwrap()
    }

    fn send(world: &World, changes: &[store::Change]) -> i64 {
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![("comment".into(), "The quay".into())]).unwrap();
        edit.upload(changeset, changes).unwrap();
        edit.commit().unwrap();
        changeset
    }

    fn change(action: Action, id: i64, version: u32, name: &str, data: Data) -> store::Change {
        store::Change { action, id, version, tags: if name.is_empty() { vec![] } else { vec![("name".into(), name.into())] }, data }
    }

    const DELETE: Action = Action::Delete { if_unused: false };

    fn node(lon: i32) -> Data {
        Data::Node { lat: 0, lon }
    }

    #[test]
    fn objects_are_told_by_what_happened_to_them() {
        let directory = tempfile::tempdir().unwrap();
        let world = new_world(&directory);
        let send = |changes: &[store::Change]| {
            let changeset = send(&world, changes);
            objects_of(&world.read().unwrap(), changeset).unwrap().into_iter().map(|(deed, outline)| (outline.lines.len(), outline.points.len(), deed)).collect::<Vec<_>>()
        };
        // the nodes of the way show with it, but for the one that is something
        let made = send(&[change(Action::Create, -1, 0, "", node(1)), change(Action::Create, -2, 0, "a", node(2)), change(Action::Create, -1, 0, "", Data::Way(vec![-1, -2]))]);
        assert_eq!(made, [(0, 1, Deed::Created), (1, 0, Deed::Created)]);
        let changed = send(&[change(Action::Modify, 1, 1, "", node(5)), change(DELETE, 1, 1, "", Data::Way(vec![])), change(DELETE, 2, 1, "", node(0))]);
        assert_eq!(changed, [(0, 1, Deed::Deleted), (1, 0, Deed::Deleted)]);
        assert_eq!(send(&[change(Action::Modify, 1, 2, "", node(7))]), [(0, 1, Deed::Modified)]);
    }

    #[test]
    fn an_upload_is_told_by_what_shows() {
        let directory = tempfile::tempdir().unwrap();
        let world = new_world(&directory);
        let send = |changes: &[store::Change]| {
            send(&world, changes);
            let db = world.read().unwrap();
            read_upload(&db, db.revision).unwrap()
        };
        let made = send(&[change(Action::Create, -1, 0, "", node(0)), change(Action::Create, -2, 0, "", node(900_000_000)), change(Action::Create, -1, 0, "", Data::Way(vec![-1, -2]))]);
        assert_eq!(made.objects.iter().map(|(deed, outline)| (*deed, outline.lines.len(), outline.points.len())).collect::<Vec<_>>(), [(Deed::Created, 1, 0)], "not the nodes of the way");
        assert_eq!((made.corners, made.comment.as_deref(), made.user_name.as_str(), made.counts), (Some([[0.5, 0.5], [0.75, 0.5]]), Some("The quay"), "mvan", [3, 0, 0]));
        assert_eq!(decode::<UploadDone>(&encode(&made)), Ok(made));
        let bent = send(&[change(Action::Modify, 2, 1, "", node(450_000_000))]);
        assert_eq!((bent.objects[0].0, bent.corners), (Deed::Modified, Some([[0.5, 0.5], [0.625, 0.5]])));
        let gone = send(&[change(DELETE, 1, 1, "", Data::Way(vec![]))]);
        assert_eq!((gone.objects[0].0, gone.corners), (Deed::Deleted, bent.corners));
    }

    #[test]
    fn a_ferry_does_not_move_the_first_view() {
        let whole = [[0.4, 0.2], [0.9, 0.8]];
        let place = |spot: f64| (spot * 4_294_967_296.0) as u32;
        let places = |count: usize| vec![place(0.9); 5].into_iter().chain((0..count).map(|i| place(0.5 + 0.1 * i as f64 / count as f64))).collect::<Vec<u32>>();
        let area = without_far_places(whole, [places(2000), places(20)]);
        assert!((0.49..0.5).contains(&area[0][0]) && (0.6..0.61).contains(&area[1][0]), "{area:?}");
        assert_eq!((area[0][1], area[1][1]), (0.2, 0.8), "too few to tell");
    }

    #[test]
    fn only_what_was_shown_is_undone() {
        let directory = tempfile::tempdir().unwrap();
        let world = Arc::new(new_world(&directory));
        let host = Host::open(world.clone()).unwrap();
        let tiles = Arc::new(Tiles::with(world.clone(), None, Fonts::new(), Icons::default(), TileLimits::default()).unwrap());
        host.follow(&tiles);
        let owner = host.join(Identity::Here, || ());
        let alice = owner.change(ChangeAccount::Add { name: "alice".into(), rights: Some(Rights::NEW), password: "hash".into() }).wait().unwrap()[1].id;
        let guest = host.join(Identity::Account(alice), || ());
        let changes = |news: Vec<News>| news.into_iter().filter_map(|news| if let News::WorldChanged(change) = news { Some(change.revision) } else { None }).collect::<Vec<_>>();

        send(&world, &[change(Action::Create, -1, 0, "a", node(1)), change(Action::Create, -2, 0, "b", node(2))]);
        let second = send(&world, &[change(Action::Modify, 1, 1, "c", node(1)), change(Action::Modify, 2, 1, "d", node(2))]);
        tiles.world_changed().unwrap();
        assert_eq!((changes(owner.news()), changes(guest.news())), (vec![2], vec![2]));

        let target = UndoTarget::Changeset(second);
        let plan = |overwrite| guest.ask(PlanUndo { target, overwrite }).wait().unwrap();
        let shown = plan(false);
        assert_eq!((shown.modified, shown.edited_since.count), (2, 0));
        let undo = |signature| guest.change(ApplyUndo { target, overwrite: false, signature, comment: "Undo".into() }).wait();
        assert!(matches!(undo(shown.signature), Err(Refusal::NotAllowed { right: Right::History, .. })));
        owner.change(ChangeAccount::SetRights { user: alice, rights: Some(Rights::NEW.with(Right::History, true)) }).wait().unwrap();
        // somebody edits meanwhile
        send(&world, &[change(Action::Modify, 1, 2, "e", node(1))]);
        assert_eq!(undo(shown.signature), Ok(false));
        assert_eq!(world.read().unwrap().revision, 3, "nothing was done");
        let shown = plan(false);
        assert_eq!((shown.modified, shown.edited_since.count, shown.edited_since.first[0].id), (1, 1, 1));
        assert_eq!(undo(shown.signature), Ok(true));
        let made = read_content(&world, 3).unwrap();
        assert_eq!((made.uploads.len(), made.last_upload.unwrap().user_name.as_str(), made.changeset_count), (1, "alice", 4));
        assert_eq!((made.changesets.len(), made.changesets[0].0, made.changesets[0].1.modified), (1, 3, 1));
        assert_eq!(read_content(&world, 0).unwrap().changesets.iter().map(|changeset| changeset.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(world.read().unwrap().object(Kind::Node, 2).unwrap().unwrap().tag("name"), Some("b"));
        assert_eq!((changes(owner.news()), changes(guest.news())), (vec![4], vec![4]), "one for the last two uploads");

        guest.change(ChangeRestorePoints::Add { name: "Before".into(), revision: 2 }).wait().unwrap();
        assert!(owner.news().contains(&News::ReadAgain(Shared::RestorePoints)));
        assert_eq!(owner.ask(ReadRestorePoints).wait().unwrap().len(), 1);
        assert_eq!(owner.ask(ReadChangesets { first: 1, count: 2 }).wait().unwrap().iter().map(|changeset| changeset.id).collect::<Vec<_>>(), [second, second + 1]);
    }
}
