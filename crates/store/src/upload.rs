//! What an editor sends: a list of changes, all of them applied or none.

use crate::edit::Edit;
use crate::types::*;
use crate::Error;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    Create,
    Modify,
    /// `if_unused`: an object still used by others is left alone instead of refusing the whole upload.
    Delete { if_unused: bool },
}

/// One change of an osmChange document.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Change {
    pub action: Action,
    /// Negative: a placeholder, for an object created earlier in the same upload (or by this change).
    pub id: i64,
    /// The version the editor changed; ignored when creating.
    pub version: u32,
    pub tags: Tags,
    /// Its nodes and members may be placeholders. When deleting, only its kind counts.
    pub data: Data,
}

/// What became of a change, in the order of the upload.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Outcome {
    pub kind: Kind,
    /// As the editor wrote it.
    pub old_id: i64,
    /// Its number and version now; None once deleted.
    pub now: Option<(i64, u32)>,
}

/// Why an upload is refused. The server gives each one the exact words editors expect.
///
/// An object is named by its number in the world where the world is at fault (versions, deletions, what is missing), and
/// as the editor wrote it, possibly a placeholder, where the change itself is, as well as in `way` and `relation`.
#[derive(Debug)]
pub enum Refusal {
    VersionMismatch { kind: Kind, id: i64, sent: u32, current: u32 },
    NotFound { kind: Kind, id: i64 },
    AlreadyDeleted { kind: Kind, id: i64 },
    /// Deleting what visible ways or relations still use.
    UsedByWays { node: i64, ways: Vec<i64> },
    UsedByRelations { kind: Kind, id: i64, relations: Vec<i64> },
    /// Nodes of a way that do not exist or are deleted.
    MissingNodes { way: i64, nodes: Vec<i64> },
    MissingMembers { relation: i64, kind: Kind, ids: Vec<i64> },
    /// A placeholder no earlier change created; `by`: the object that refers to it, or itself.
    UnknownPlaceholder { kind: Kind, id: i64, by: (Kind, i64) },
    /// An object created with a number that is not negative.
    NotAPlaceholder { kind: Kind, id: i64 },
    /// Two objects created with the same placeholder.
    RepeatedPlaceholder { kind: Kind, id: i64 },
    WayWithoutNodes { way: i64 },
    TooManyNodes { way: i64, found: usize },
    TooManyMembers { relation: i64, found: usize },
    OutsideWorld { node: i64 },
    RepeatedKey { kind: Kind, id: i64, key: String },
    /// A key, value or role over `MAX_TEXT` characters.
    TextTooLong { kind: Kind, id: i64 },
    Store(Error),
}

pub const MAX_WAY_NODES: usize = 2_000;
pub const MAX_MEMBERS: usize = 32_000;
/// Characters, not bytes.
pub const MAX_TEXT: usize = 255;

impl<E: Into<Error>> From<E> for Refusal {
    fn from(e: E) -> Refusal {
        Refusal::Store(e.into())
    }
}

/// The numbers given to the objects this upload creates.
struct Numbers {
    /// By placeholder, which stays valid once the object is deleted.
    given: HashMap<(Kind, i64), i64>,
    next: [i64; 3],
}

impl Numbers {
    fn give(&mut self, kind: Kind, placeholder: i64) -> i64 {
        let id = self.next[kind as usize];
        self.next[kind as usize] += 1;
        self.given.insert((kind, placeholder), id);
        id
    }

    /// The number in the world of what the editor wrote in this change.
    fn real(&self, kind: Kind, id: i64, change: &Change) -> Result<i64, Refusal> {
        if id >= 0 {
            return Ok(id);
        }
        self.given.get(&(kind, id)).copied().ok_or(Refusal::UnknownPlaceholder { kind, id, by: (change.data.kind(), change.id) })
    }

    fn real_data(&self, change: &Change) -> Result<Data, Refusal> {
        Ok(match &change.data {
            Data::Node { .. } => change.data.clone(),
            Data::Way(nodes) => Data::Way(nodes.iter().map(|&node| self.real(Kind::Node, node, change)).collect::<Result<_, _>>()?),
            Data::Relation(members) => {
                Data::Relation(members.iter().map(|member| Ok(Member { id: self.real(member.kind, member.id, change)?, ..member.clone() })).collect::<Result<_, Refusal>>()?)
            }
        })
    }
}

/// What can be refused without looking at the world.
fn check_content(change: &Change) -> Result<(), Refusal> {
    let (kind, id) = (change.data.kind(), change.id);
    let too_long = |text: &str| text.len() > MAX_TEXT && text.chars().count() > MAX_TEXT;
    if let Data::Node { lat, lon } = change.data
        && !(Area { min_lat: -900_000_000, min_lon: -1_800_000_000, max_lat: 900_000_000, max_lon: 1_800_000_000 }).contains(lat, lon)
    {
        return Err(Refusal::OutsideWorld { node: id });
    }
    let mut keys = HashSet::new();
    for (key, value) in &change.tags {
        if too_long(key) || too_long(value) {
            return Err(Refusal::TextTooLong { kind, id });
        }
        if !keys.insert(key) {
            return Err(Refusal::RepeatedKey { kind, id, key: key.clone() });
        }
    }
    match &change.data {
        Data::Way(nodes) if nodes.is_empty() => Err(Refusal::WayWithoutNodes { way: id }),
        Data::Way(nodes) if nodes.len() > MAX_WAY_NODES => Err(Refusal::TooManyNodes { way: id, found: nodes.len() }),
        Data::Relation(members) if members.iter().any(|member| too_long(&member.role)) => Err(Refusal::TextTooLong { kind, id }),
        Data::Relation(members) if members.len() > MAX_MEMBERS => Err(Refusal::TooManyMembers { relation: id, found: members.len() }),
        _ => Ok(()),
    }
}

fn check_version(change: &Change, current: &Object) -> Result<(), Refusal> {
    if change.version == current.version {
        return Ok(());
    }
    Err(Refusal::VersionMismatch { kind: current.kind(), id: current.id, sent: change.version, current: current.version })
}

/// Consecutive changes that openstreetmap.org judges together, by the state of the world after the last one.
fn same_run(a: &Change, b: &Change) -> bool {
    match (a.action, b.action) {
        (Action::Modify, Action::Modify) => true,
        (Action::Delete { .. }, Action::Delete { .. }) => a.data.kind() == Kind::Relation && b.data.kind() == Kind::Relation,
        _ => false,
    }
}

impl Edit<'_> {
    /// Applies an upload to an open changeset. On a refusal, drop the edit: it holds the changes made so far.
    /// That the changeset is open and belongs to the user is for the caller to check, in this same edit.
    ///
    /// Follows cgimap, the program that receives uploads at openstreetmap.org, where the website's own code differs:
    /// - an object is created with a negative number only;
    /// - in consecutive modifications, an object may use one that a later modification brings back from deletion;
    /// - in consecutive deletions of relations, the order does not matter, and a relation that is a member of itself, or
    ///   of another one deleted with it, is not in use.
    ///
    /// Otherwise each change sees the world as the ones before it left it: modifying an object twice takes the version the
    /// first modification made. The first wrong change is the one reported.
    pub fn upload(&mut self, changeset: i64, changes: &[Change]) -> Result<Vec<Outcome>, Refusal> {
        self.begin_upload(changeset)?;
        let mut numbers = Numbers { given: HashMap::new(), next: [self.new_id(Kind::Node)?, self.new_id(Kind::Way)?, self.new_id(Kind::Relation)?] };
        let mut outcomes = Vec::with_capacity(changes.len());
        for run in changes.chunk_by(same_run) {
            let settled = self.settled_by(run, &numbers)?;
            for change in run {
                let now = match change.action {
                    Action::Create => self.create(change, &mut numbers)?,
                    Action::Modify => self.modify(change, &numbers, &settled)?,
                    Action::Delete { if_unused } => self.delete(change, if_unused, &numbers, &settled)?,
                };
                outcomes.push(Outcome { kind: change.data.kind(), old_id: change.id, now });
            }
        }
        Ok(outcomes)
    }

    fn create(&mut self, change: &Change, numbers: &mut Numbers) -> Result<Option<(i64, u32)>, Refusal> {
        let (kind, placeholder) = (change.data.kind(), change.id);
        check_content(change)?;
        if placeholder >= 0 {
            return Err(Refusal::NotAPlaceholder { kind, id: placeholder });
        }
        if numbers.given.contains_key(&(kind, placeholder)) {
            return Err(Refusal::RepeatedPlaceholder { kind, id: placeholder });
        }
        // before it has a number: an object cannot use itself while it is created
        let data = numbers.real_data(change)?;
        self.check_used(placeholder, &data, &HashSet::new())?;
        let id = numbers.give(kind, placeholder);
        self.save(&Object { id, version: 1, revision: 0, visible: true, tags: change.tags.clone(), data })?;
        Ok(Some((id, 1)))
    }

    /// Also brings back a deleted object.
    fn modify(&mut self, change: &Change, numbers: &Numbers, settled: &HashSet<(Kind, i64)>) -> Result<Option<(i64, u32)>, Refusal> {
        check_content(change)?;
        let id = numbers.real(change.data.kind(), change.id, change)?;
        let data = numbers.real_data(change)?;
        let current = self.current(change, id)?;
        check_version(change, &current)?;
        self.check_used(change.id, &data, settled)?;
        let version = current.version + 1;
        self.save(&Object { id, version, revision: 0, visible: true, tags: change.tags.clone(), data })?;
        Ok(Some((id, version)))
    }

    fn delete(&mut self, change: &Change, if_unused: bool, numbers: &Numbers, settled: &HashSet<(Kind, i64)>) -> Result<Option<(i64, u32)>, Refusal> {
        let kind = change.data.kind();
        let id = numbers.real(kind, change.id, change)?;
        let current = self.current(change, id)?;
        let left_alone = Ok(Some((id, current.version)));
        if !current.visible {
            return if if_unused { left_alone } else { Err(Refusal::AlreadyDeleted { kind, id }) };
        }
        check_version(change, &current)?;
        let ways = if kind == Kind::Node { self.ways_of(id)? } else { Vec::new() };
        let mut relations = self.relations_of(kind, id)?;
        relations.retain(|&relation| !settled.contains(&(Kind::Relation, relation)));
        if ways.is_empty() && relations.is_empty() {
            let data = match current.data {
                Data::Node { .. } => current.data,
                Data::Way(_) => Data::Way(Vec::new()),
                Data::Relation(_) => Data::Relation(Vec::new()),
            };
            self.save(&Object { id, version: current.version + 1, revision: 0, visible: false, tags: Tags::new(), data })?;
            Ok(None)
        } else if if_unused {
            left_alone
        } else if !ways.is_empty() {
            Err(Refusal::UsedByWays { node: id, ways })
        } else {
            Err(Refusal::UsedByRelations { kind, id, relations })
        }
    }

    fn current(&self, change: &Change, id: i64) -> Result<Object, Refusal> {
        let kind = change.data.kind();
        self.object(kind, id)?.ok_or(Refusal::NotFound { kind, id })
    }

    /// Nodes of a way and members of a relation must be visible, or in `settled`. `user` is that way or relation.
    fn check_used(&self, user: i64, data: &Data, settled: &HashSet<(Kind, i64)>) -> Result<(), Refusal> {
        let missing = |kind: Kind, ids: BTreeSet<i64>| -> Result<Vec<i64>, Refusal> {
            let mut visible = self.0.prepare_cached(&format!("SELECT 1 FROM {} WHERE id=? AND visible", kind.name()))?;
            let mut missing = Vec::new();
            for id in ids {
                if !visible.exists([id])? && !settled.contains(&(kind, id)) {
                    missing.push(id);
                }
            }
            Ok(missing)
        };
        match data {
            Data::Node { .. } => {}
            Data::Way(nodes) => {
                let nodes = missing(Kind::Node, nodes.iter().copied().collect())?;
                if !nodes.is_empty() {
                    return Err(Refusal::MissingNodes { way: user, nodes });
                }
            }
            Data::Relation(members) => {
                for kind in Kind::ALL {
                    let ids = missing(kind, members.iter().filter(|member| member.kind == kind).map(|member| member.id).collect())?;
                    if !ids.is_empty() {
                        return Err(Refusal::MissingMembers { relation: user, kind, ids });
                    }
                }
            }
        }
        Ok(())
    }

    /// The objects whose state at the end of a run is known before it starts, unless the upload is refused: visible after
    /// modifications, deleted after deletions of relations.
    fn settled_by(&self, run: &[Change], numbers: &Numbers) -> Result<HashSet<(Kind, i64)>, Refusal> {
        // alone, only a relation can use itself
        if run[0].action == Action::Create || run.len() == 1 && run[0].data.kind() != Kind::Relation {
            return Ok(HashSet::new());
        }
        let real = |change: &Change| Some((change.data.kind(), numbers.real(change.data.kind(), change.id, change).ok()?));
        let mut settled: HashSet<(Kind, i64)> = run.iter().filter_map(real).collect();
        if run[0].action == Action::Modify {
            return Ok(settled);
        }
        // a relation used from outside stays, therefore its members stay too
        let mut staying = Vec::new();
        for &(kind, id) in &settled {
            if self.relations_of(kind, id)?.iter().any(|&user| !settled.contains(&(Kind::Relation, user))) {
                staying.push((kind, id));
            }
        }
        while let Some((kind, id)) = staying.pop() {
            if settled.remove(&(kind, id))
                && let Some(Object { data: Data::Relation(members), .. }) = self.object(kind, id)?
            {
                staying.extend(members.iter().map(|member| (member.kind, member.id)));
            }
        }
        Ok(settled)
    }
}
