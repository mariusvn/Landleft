//! Uploads. Each is one transaction that checks everything and applies everything, or leaves no trace.
//!
//! JOSM sends an upload again when the answer is a 5xx or when the connection breaks, up to five times. Therefore:
//! - the answer is ready before the commit; after it, nothing can fail;
//! - an upload received again is not applied again: it gets the answer of the first (`Uploads`);
//! - a body cut short is refused by its length, or by its missing end (`parse`).

use crate::activity::Deed;
use crate::api::begin;
use crate::changesets::{find_open, is_closed, MAX_CHANGES};
use crate::document::Output;
use crate::parse::{self, title};
use crate::request::{answer, Answer, Call, Refusal};
use crate::{Shared, VERSION};
use axum::http::StatusCode;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::sync::{Mutex, PoisonError};
use store::{Action, Change, Changeset, Edit, Kind, Outcome, Redrawn, Refusal as Reason, Revision, User, MAX_MEMBERS, MAX_TEXT, MAX_WAY_NODES};

/// Uploads whose answer is remembered.
const REMEMBERED: usize = 20;

/// The last uploads and their answers. Two different uploads are never the same text: what is created has other
/// placeholders or another changeset, and the rest cannot be applied twice.
#[derive(Default)]
pub struct Uploads(Mutex<Vec<(Vec<u8>, String)>>);

/// What an upload did to the world, for the window to follow edits.
#[derive(Clone, PartialEq, Debug)]
pub struct Uploaded {
    pub revision: Revision,
    pub changeset: i64,
    pub user: String,
    /// Changes received.
    pub objects: usize,
    /// Where the drawing changed. Empty when nothing that is drawn did.
    pub areas: Vec<Redrawn>,
}

/// Once the world has changed: nothing here may fail for the editor.
fn announce(shared: &Shared, call: &Call, user: &User, changeset: i64, objects: usize) {
    shared.activity.record(call, Some(user), Deed::Uploaded { objects });
    if let Some(Err(e)) = shared.tiles.as_ref().map(|tiles| tiles.world_changed()) {
        log::error!("tiles after an upload: {e}");
    }
    let Some(tell) = &shared.on_upload else { return };
    let find = || -> store::Result<Option<Uploaded>> {
        let db = shared.world.read()?;
        // another one may have come since
        for revision in (1..=db.revision).rev().take(REMEMBERED) {
            if db.revision_info(revision)?.changeset == changeset {
                // shortcut: with what came since, if anything did; `redrawn_since` has no end
                return Ok(Some(Uploaded { revision, changeset, user: user.name.clone(), objects, areas: db.redrawn_since(revision - 1)? }));
            }
        }
        Ok(None)
    };
    match find() {
        Ok(Some(uploaded)) => tell(&uploaded),
        Ok(None) => {}
        Err(e) => log::error!("what an upload changed: {e}"),
    }
}

pub fn upload(shared: &Shared, call: &Call, user: &User, id: i64) -> Result<Answer, Refusal> {
    let text = call.text()?;
    let fingerprint = Sha256::new().chain_update(format!("{}/{id}/", user.id)).chain_update(&*text).finalize().to_vec();
    // read before the world is locked, judged after its changeset: a closed one is what the editor must know first
    let changes = parse::changes(&text, id);
    drop(text);
    // held until the answer is kept: the same upload can arrive while the first is still being written
    let mut uploads = shared.uploads.0.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, known)) = uploads.iter().find(|upload| upload.0 == fingerprint) {
        return Ok(diff_answer(call, known.clone()));
    }
    let mut edit = begin(shared, user)?;
    let changeset = find_open(&edit, user, id)?;
    let changes = changes?;
    let outcomes = apply(&mut edit, &changeset, &changes)?;
    let diff = diff_result(&outcomes);
    let answer = diff_answer(call, diff.clone());
    if !changes.is_empty() {
        edit.commit()?;
    }
    if uploads.len() == REMEMBERED {
        uploads.remove(0);
    }
    uploads.push((fingerprint, diff));
    drop(uploads);
    if !changes.is_empty() {
        announce(shared, call, user, id, changes.len());
    }
    Ok(answer)
}

/// One object alone: `PUT node/create`, `PUT node/5`, `DELETE node/5`. Answers its number, or its new version.
pub fn one(shared: &Shared, call: &Call, user: &User, kind: Kind, action: Action, id: Option<i64>) -> Result<Answer, Refusal> {
    let (changeset, change) = parse::object(&call.text()?, kind, action, id)?;
    let mut edit = begin(shared, user)?;
    let changeset = find_open(&edit, user, changeset).map_err(|refusal| match refusal.status {
        // 404 would mean the object
        StatusCode::NOT_FOUND => Refusal::conflict("You need to supply a changeset to be able to make a change"),
        _ => refusal,
    })?;
    let sent = change.version;
    let outcomes = apply(&mut edit, &changeset, &[change])?;
    let number = match outcomes[0].now {
        Some((id, _)) if action == Action::Create => id,
        Some((_, version)) => version.into(),
        None => i64::from(sent) + 1,
    };
    let answer = answer("text/plain; charset=utf-8", number.to_string().into_bytes());
    edit.commit()?;
    announce(shared, call, user, changeset.id, 1);
    Ok(answer)
}

fn apply(edit: &mut Edit, changeset: &Changeset, changes: &[Change]) -> Result<Vec<Outcome>, Refusal> {
    // a full changeset is said to be closed: JOSM then goes on in another one
    let check_room = |count: usize| {
        let before = (changeset.created + changeset.modified + changeset.deleted) as usize;
        if before >= MAX_CHANGES || before + count > MAX_CHANGES { Err(is_closed(changeset.id, store::now())) } else { Ok(()) }
    };
    check_room(0)?;
    if changes.len() > MAX_CHANGES {
        return Err(is_closed(changeset.id, store::now()));
    }
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    let outcomes = edit.upload(changeset.id, changes).map_err(refusal)?;
    // what "if-unused" left alone is no change
    let left_alone = changes.iter().zip(&outcomes).filter(|(change, outcome)| matches!(change.action, Action::Delete { .. }) && outcome.now.is_some()).count();
    check_room(changes.len() - left_alone)?;
    Ok(outcomes)
}

/// `<node old_id new_id new_version/>` for each change in order; without the last two once deleted.
fn diff_result(outcomes: &[Outcome]) -> String {
    let mut text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<diffResult version=\"0.6\" generator=\"landleft {VERSION}\">\n");
    for Outcome { kind, old_id, now } in outcomes {
        let _ = write!(text, "<{} old_id=\"{old_id}\"", kind.name());
        if let Some((id, version)) = now {
            let _ = write!(text, " new_id=\"{id}\" new_version=\"{version}\"");
        }
        text.push_str("/>\n");
    }
    text.push_str("</diffResult>\n");
    text
}

fn diff_answer(call: &Call, diff: String) -> Answer {
    let mut output = Output::new(call);
    output.text = diff;
    output.answer("application/xml; charset=utf-8")
}

/// The words of cgimap: JOSM and rosm take the numbers out of those of 409, 410 and 412.
fn refusal(reason: Reason) -> Refusal {
    let list = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let precondition = |text: String| Refusal::new(StatusCode::PRECONDITION_FAILED, format!("Precondition failed: {text}"));
    let missing = |user: Kind, id: i64, kind: Kind, ids: &[i64]| {
        // commas without spaces or brackets, or JOSM does not find them
        precondition(format!("{} {id} requires the {}s with id in {}, which either do not exist, or are not visible.", title(user), kind.name(), list(ids)))
    };
    let too_many = |what: &str, kind: Kind, id: i64, found: usize, limit: usize| Refusal::bad_request(format!("You tried to add {found} {what} to {} {id}, however only {limit} are allowed", kind.name()));
    match reason {
        Reason::VersionMismatch { kind, id, sent, current } => Refusal::conflict(format!("Version mismatch: Provided {sent}, server had: {current} of {} {id}", title(kind))),
        Reason::NotFound { kind: Kind::Node, id } => Refusal::not_found(format!("The following node ids are not known on the database: {id}")),
        Reason::NotFound { kind, id } => Refusal::not_found(format!("The following {} ids are unknown: {id}", kind.name())),
        Reason::AlreadyDeleted { kind, id } => Refusal::gone(kind, id),
        Reason::UsedByWays { node, ways } => precondition(format!("Node {node} is still used by ways {}.", list(&ways))),
        Reason::UsedByRelations { kind: Kind::Relation, id, relations } => precondition(format!("The relation {id} is used in relations {}.", list(&relations))),
        Reason::UsedByRelations { kind, id, relations } => precondition(format!("{} {id} is still used by relations {}.", title(kind), list(&relations))),
        Reason::MissingNodes { way, nodes } => missing(Kind::Way, way, Kind::Node, &nodes),
        Reason::MissingMembers { relation, kind, ids } => missing(Kind::Relation, relation, kind, &ids),
        Reason::UnknownPlaceholder { kind, id, by } if by == (kind, id) => Refusal::bad_request(format!("Placeholder id not found for {} reference {id}", kind.name())),
        Reason::UnknownPlaceholder { kind, id, by: (user, by) } => Refusal::bad_request(format!("Placeholder {} not found for reference {id} in {} {by}", kind.name(), user.name())),
        Reason::NotAPlaceholder { .. } => Refusal::bad_request("Placeholder IDs must be negative for created elements."),
        Reason::RepeatedPlaceholder { .. } => Refusal::bad_request("Placeholder IDs must be unique for created elements."),
        Reason::WayWithoutNodes { way } => precondition(format!("Way {way} must have at least one node")),
        Reason::TooManyNodes { way, found } => too_many("nodes", Kind::Way, way, found, MAX_WAY_NODES),
        Reason::TooManyMembers { relation, found } => too_many("members", Kind::Relation, relation, found, MAX_MEMBERS),
        Reason::RepeatedKey { kind, id, key } => Refusal::bad_request(format!("{} {id} has duplicate tags with key {key}", title(kind))),
        // `parse` refused both of these already
        Reason::OutsideWorld { node } => Refusal::bad_request(format!("Node {node} is outside of the world")),
        Reason::TextTooLong { kind, id } => Refusal::bad_request(format!("A text has more than {MAX_TEXT} unicode characters in {} {id}", title(kind))),
        Reason::Store(e) => e.into(),
    }
}
