//! Changesets: when they close, and what editors read and write of them.

use crate::api::{bbox, begin};
use crate::document::{json_answer, xml_answer, Document};
use crate::request::{answer, Answer, Call, Format, Refusal};
use crate::{parse, Shared};
use serde_json::{json, Value};
use std::fmt::Write;
use store::xml::{escaped, write_tags, Degrees};
use store::time;
use store::{Changeset, ChangesetFilter, Db, Edit, Error, Millis, User, DEGREE};

/// Changes a changeset may hold.
pub const MAX_CHANGES: usize = 10_000;
/// Changesets listed in one answer.
pub const MAX_CHANGESETS: usize = 100;

const HOUR: Millis = 60 * 60 * 1000;
/// Closed by itself after this long without a change, and in any case this long after it was opened.
const IDLE_TIME: Millis = HOUR;
const LONGEST_TIME: Millis = 24 * HOUR;

/// When a changeset closed or, if its editor forgot it, when its time ran out; None while it is open. The world file only
/// learns of the second case later, when somebody opens another changeset: ask here rather than there.
pub fn closed_at(changeset: &Changeset, now: Millis) -> Option<Millis> {
    let end = (changeset.last_change + IDLE_TIME).min(changeset.opened + LONGEST_TIME);
    changeset.closed.or((end <= now).then_some(end))
}

fn settled(changeset: Changeset, now: Millis) -> Changeset {
    Changeset { closed: closed_at(&changeset, now), ..changeset }
}

/// The refusal by which JOSM knows that it needs another changeset; it reads the date too.
pub fn is_closed(id: i64, at: Millis) -> Refusal {
    let at = time::format(at).replace('T', " ").replace('Z', " UTC");
    Refusal::conflict(format!("The changeset {id} was closed at {at}"))
}

/// A changeset this user may write in.
pub fn find_open(db: &Db, user: &User, id: i64) -> Result<Changeset, Refusal> {
    let changeset = find(db, id)?;
    if changeset.user != user.id {
        return Err(Refusal::conflict("The user doesn't own that changeset"));
    }
    match changeset.closed {
        Some(at) => Err(is_closed(id, at)),
        None => Ok(changeset),
    }
}

// ---------------- writing ----------------

fn text_answer(text: String) -> Answer {
    answer("text/plain; charset=utf-8", text.into_bytes())
}

pub fn create(shared: &Shared, call: &Call, user: &User) -> Result<Answer, Refusal> {
    let tags = parse::changeset(&call.text()?)?;
    let mut edit = begin(shared, user)?;
    close_forgotten(&mut edit)?;
    let id = edit.open_changeset(user.id, &tags)?;
    edit.commit()?;
    Ok(text_answer(id.to_string()))
}

fn close_forgotten(edit: &mut Edit) -> Result<(), Refusal> {
    let now = store::now();
    for changeset in edit.changesets(&ChangesetFilter { open: Some(true), ..Default::default() }, MAX_CHANGES)? {
        if let Some(at) = closed_at(&changeset, now) {
            edit.close_changeset(changeset.id, at)?;
        }
    }
    Ok(())
}

/// New tags, in place of all the old ones.
pub fn update(shared: &Shared, call: &Call, user: &User, id: i64) -> Result<Answer, Refusal> {
    let tags = parse::changeset(&call.text()?);
    let mut edit = begin(shared, user)?;
    find_open(&edit, user, id)?;
    edit.set_changeset_tags(id, &tags?)?;
    let answer = show(&edit, call, id)?;
    edit.commit()?;
    Ok(answer)
}

/// Whatever the body: JOSM sends an empty line, rosm and iD nothing.
pub fn close(shared: &Shared, _call: &Call, user: &User, id: i64) -> Result<Answer, Refusal> {
    let mut edit = begin(shared, user)?;
    find_open(&edit, user, id)?;
    edit.close_changeset(id, store::now())?;
    edit.commit()?;
    Ok(text_answer(String::new()))
}

// ---------------- reading ----------------

pub fn list(db: &Db, call: &Call) -> Result<Answer, Refusal> {
    let limit = match call.parameter("limit") {
        None => MAX_CHANGESETS,
        Some(text) => text.parse().ok().filter(|limit| (1..=MAX_CHANGESETS).contains(limit)).ok_or_else(|| Refusal::bad_request(format!("Changeset limit must be between 1 and {MAX_CHANGESETS}")))?,
    };
    let unknown_user = || Refusal::not_found("Object not found");
    let user = match (call.parameter("user"), call.parameter("display_name")) {
        (Some(_), Some(_)) => return Err(Refusal::bad_request("provide either the user ID or display name, but not both")),
        (Some(id), None) => {
            let id = id.parse().ok().filter(|id| *id > 0).ok_or_else(|| Refusal::bad_request("invalid user ID"))?;
            Some(db.user(id)?.ok_or_else(unknown_user)?.id)
        }
        (None, Some(name)) => Some(db.user_named(name)?.ok_or_else(unknown_user)?.id),
        (None, None) => None,
    };
    let ids: Vec<i64> = match call.parameter("changesets") {
        None => Vec::new(),
        Some(list) => {
            let ids: Vec<i64> = list.split(',').filter_map(|id| id.trim().parse().ok()).collect();
            if ids.is_empty() {
                return Err(Refusal::bad_request("No changesets were given to search for"));
            }
            ids
        }
    };
    // one date: closed after it. Two: also opened before the second
    let (closed_after, opened_before) = match call.parameter("time") {
        None => (None, None),
        Some(text) => {
            let read = |text: &str| time::parse(text).ok_or_else(|| Refusal::bad_request(format!("no time information in {text:?}")));
            match text.split_once(',') {
                None => (Some(read(text)?), None),
                // `parse` gives whole seconds: the last one counts to its end
                Some((from, to)) => (Some(read(from)?), Some(read(to)? + 999)),
            }
        }
    };
    let area = call.parameter("bbox").map(|text| bbox(Some(text))).transpose()?;
    // JOSM writes "open=false" for "I did not ask"
    let is_asked = |name: &str| call.parameter(name).is_some_and(|value| value != "false");
    let (only_open, only_closed) = (is_asked("open"), is_asked("closed"));
    let now = store::now();
    let mut found = Vec::new();
    // those forgotten by their editor are still open in the world file: `open` and `closed_after` only narrow the search
    let mut filter = ChangesetFilter { ids, user, open: only_open.then_some(true), closed_after, opened_before, area, before: None };
    while found.len() < limit {
        let page = db.changesets(&filter, MAX_CHANGESETS)?;
        let Some(last) = page.last() else { break };
        filter.before = Some(last.id);
        found.extend(page.into_iter().map(|changeset| settled(changeset, now)).filter(|changeset| match changeset.closed {
            None => !only_closed,
            Some(closed) => !only_open && closed_after.is_none_or(|after| closed >= after),
        }));
    }
    found.truncate(limit);
    Ok(match call.format {
        Format::Xml => xml_answer(call, |text| found.iter().for_each(|changeset| write_xml(text, changeset, false))),
        Format::Json => json_answer(call, json!({ "changesets": found.iter().map(|changeset| to_json(changeset, false)).collect::<Vec<_>>() })),
    })
}

/// As it is at this moment.
pub fn find(db: &Db, id: i64) -> Result<Changeset, Refusal> {
    db.changeset(id)?.map(|changeset| settled(changeset, store::now())).ok_or_else(|| Refusal::not_found(format!("Changeset {id} was not found.")))
}

pub fn show(db: &Db, call: &Call, id: i64) -> Result<Answer, Refusal> {
    let changeset = find(db, id)?;
    let with_discussion = call.parameter("include_discussion").is_some_and(|value| !value.is_empty());
    Ok(match call.format {
        Format::Xml => xml_answer(call, |text| write_xml(text, &changeset, with_discussion)),
        Format::Json => json_answer(call, json!({ "changeset": to_json(&changeset, with_discussion) })),
    })
}

fn write_xml(text: &mut String, changeset: &Changeset, with_discussion: bool) {
    let Changeset { id, user, created, modified, deleted, .. } = changeset;
    let _ = write!(text, "<changeset id=\"{id}\" created_at=\"{}\"", time::format(changeset.opened));
    if let Some(closed) = changeset.closed {
        let _ = write!(text, " closed_at=\"{}\"", time::format(closed));
    }
    let _ = write!(text, " open=\"{}\" user=\"{}\" uid=\"{user}\"", changeset.closed.is_none(), escaped(&changeset.user_name));
    if let Some(area) = changeset.area {
        let _ = write!(text, " min_lat=\"{}\" min_lon=\"{}\" max_lat=\"{}\" max_lon=\"{}\"", Degrees(area.min_lat), Degrees(area.min_lon), Degrees(area.max_lat), Degrees(area.max_lon));
    }
    let _ = writeln!(
        text,
        " comments_count=\"0\" changes_count=\"{}\" created_count=\"{created}\" modified_count=\"{modified}\" deleted_count=\"{deleted}\">",
        created + modified + deleted
    );
    write_tags(text, &changeset.tags);
    if with_discussion {
        text.push_str("<discussion/>\n");
    }
    text.push_str("</changeset>\n");
}

fn to_json(changeset: &Changeset, with_discussion: bool) -> Value {
    let Changeset { id, user, user_name, created, modified, deleted, .. } = changeset;
    let mut json = json!({
        "id": id, "created_at": time::format(changeset.opened), "open": changeset.closed.is_none(),
        "comments_count": 0, "changes_count": created + modified + deleted, "created_count": created, "modified_count": modified, "deleted_count": deleted,
        "uid": user, "user": user_name,
        // even without any, unlike the website: iD reads the comment of each without looking first
        "tags": changeset.tags.iter().map(|(key, value)| (key.clone(), Value::from(value.as_str()))).collect::<serde_json::Map<_, _>>(),
    });
    if let Some(closed) = changeset.closed {
        json["closed_at"] = time::format(closed).into();
    }
    if let Some(area) = changeset.area {
        for (name, value) in [("min_lat", area.min_lat), ("min_lon", area.min_lon), ("max_lat", area.max_lat), ("max_lon", area.max_lon)] {
            json[name] = (value as f64 / DEGREE).into();
        }
    }
    if with_discussion {
        json["comments"] = json!([]);
    }
    json
}

/// Every version the changeset made, each in its own action, in the order they were uploaded.
pub fn download(db: &Db, call: &Call, id: i64) -> Result<Answer, Refusal> {
    let changeset = find(db, id)?;
    let mut document = Document::changes(db, call);
    for (kind, id, version) in db.changes_of(changeset.id)? {
        let object = db.version(kind, id, version)?.ok_or_else(|| Error::Damaged(format!("{} {id} without its version {version}", kind.name())))?;
        document.change(&object)?;
    }
    Ok(document.answer())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_after_an_hour_or_a_day() {
        let at = |opened: Millis, last_change: Millis, closed: Option<Millis>| {
            let changeset = Changeset { id: 1, user: 1, user_name: "a".into(), opened, closed, last_change, tags: vec![], created: 0, modified: 0, deleted: 0, area: None };
            move |now: Millis| closed_at(&changeset, now)
        };
        let idle = at(0, HOUR / 2, None);
        assert_eq!((idle(HOUR), idle(HOUR * 3 / 2), idle(5 * HOUR)), (None, Some(HOUR * 3 / 2), Some(HOUR * 3 / 2)));
        let busy = at(0, 24 * HOUR - 1, None);
        assert_eq!((busy(24 * HOUR - 1), busy(24 * HOUR)), (None, Some(24 * HOUR)));
        assert_eq!(at(0, 0, Some(7))(HOUR), Some(7));
    }
}
