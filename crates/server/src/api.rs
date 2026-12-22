//! OpenStreetMap's API 0.6: what editors read.

use crate::access::{self, Action};
use crate::document::{content_type, escaped, json_answer, write_xml_tags, xml_answer, Degrees, Document, Output};
use crate::request::{Answer, Call, Format, Refusal};
use crate::{time, Limits, Shared};
use axum::http::{header, HeaderValue, Method, StatusCode};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt::Write;
use store::{Area, Changeset, ChangesetFilter, Data, Db, Error, Kind, Millis, Object, User, DEGREE, MAX_MEMBERS, MAX_WAY_NODES};

/// Changes a changeset may hold.
const MAX_CHANGES: usize = 10_000;
/// Changesets listed in one answer.
const MAX_CHANGESETS: usize = 100;
/// The last visit written in the world file is precise to this much, so that reading a map does not write each time.
const VISIT_PRECISION: Millis = 10 * 60 * 1000;

/// `path` is what follows `/api`.
pub fn respond(shared: &Shared, call: &Call, path: &[&str]) -> Answer {
    let mut answer = if call.method == Method::OPTIONS { preflight(call) } else { read(shared, call, path).unwrap_or_else(Answer::from) };
    // any site may use the API, with a token or a personal address its user gave it. What needs neither is not open to
    // sites: see `Call::is_local` and `access::identify`
    let headers = answer.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("Error, Retry-After"));
    answer
}

/// What a browser asks before letting a site send more than a simple request.
fn preflight(call: &Call) -> Answer {
    let mut answer = crate::request::answer("text/plain; charset=utf-8", Vec::new());
    let headers = answer.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, DELETE"));
    if let Some(asked) = call.headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked.clone());
    }
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("7200"));
    answer
}

fn read(shared: &Shared, call: &Call, path: &[&str]) -> Result<Answer, Refusal> {
    let snapshot = shared.world.read()?;
    let db: &Db = &snapshot;
    let user = access::identify(shared, call, db)?;
    let is_reading = matches!(call.method, Method::GET | Method::HEAD);
    let path = match path {
        ["0.6", path @ ..] => path,
        // the only two without a version
        ["capabilities"] | ["versions"] => path,
        _ => return Err(nothing_here()),
    };
    // JOSM reads the capabilities without saying who it is, even when it has a password for the rest
    if !matches!(path, ["capabilities" | "versions" | "permissions"]) || !is_reading {
        access::check(shared, call, user.as_ref(), if is_reading { Action::Read } else { Action::Write })?;
    }
    if !is_reading {
        return Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "Only method GET is supported on this URI"));
    }
    shared.activity.record(call, user.as_ref(), path);
    if let Some(user) = &user {
        note_visit(shared, user);
    }
    let limits = &shared.options.limits;
    match *path {
        ["capabilities"] => Ok(capabilities(call, limits)),
        ["versions"] => Ok(match call.format {
            Format::Xml => xml_answer(call, |text| text.push_str("<api><version>0.6</version></api>\n")),
            Format::Json => json_answer(call, json!({ "api": { "versions": ["0.6"] } })),
        }),
        ["permissions"] => Ok(permissions(call, user.as_ref())),
        ["map"] => map(db, call, limits),
        ["nodes"] => objects(db, call, Kind::Node, "nodes"),
        ["ways"] => objects(db, call, Kind::Way, "ways"),
        ["relations"] => objects(db, call, Kind::Relation, "relations"),
        ["changesets"] => changesets(db, call),
        ["changeset", id] => changeset(db, call, id),
        ["changeset", id, "download"] => changeset_download(db, call, id),
        ["user", "details"] => user_details(db, call, user.as_ref()),
        ["user", "preferences"] => preferences(call, user.as_ref()),
        ["user", id] => {
            let found = db.user(number(id)?)?.ok_or_else(|| Refusal::not_found("Object not found"))?;
            users_answer(db, call, &[found], None)
        }
        ["users"] => users(db, call),
        ["trackpoints"] => Ok(trackpoints(call)),
        ["notes"] | ["notes", "search"] => Ok(match call.format {
            Format::Xml => xml_answer(call, |_| {}),
            // GeoJSON: no version or generator
            Format::Json => {
                let mut output = Output::new(call);
                output.text = json!({ "type": "FeatureCollection", "features": [] }).to_string();
                output.answer(content_type(Format::Json))
            }
        }),
        [kind, id, ref rest @ ..] => object(db, call, Kind::from_name(kind).ok_or_else(nothing_here)?, number(id)?, rest),
        _ => Err(nothing_here()),
    }
}

fn nothing_here() -> Refusal {
    Refusal::not_found("There is nothing at this address")
}

/// A number in the path.
fn number(text: &str) -> Result<i64, Refusal> {
    text.parse().map_err(|_| nothing_here())
}

/// Apart from the answer, which must not wait: an import can keep the world file for minutes.
fn note_visit(shared: &Shared, user: &User) {
    let now = store::now();
    if user.last_visit.is_some_and(|last| now - last < VISIT_PRECISION) || !shared.activity.is_visit_due(user.id, now, VISIT_PRECISION) {
        return;
    }
    // always there, except in this crate's own tests
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    let (world, user) = (shared.world.clone(), user.id);
    runtime.spawn_blocking(move || {
        let written = world.write().and_then(|mut edit| {
            edit.visited(user)?;
            edit.commit()
        });
        if let Err(e) = written {
            log::warn!("last visit of user {user}: {e}");
        }
    });
}

// ---------------- about the server ----------------

fn capabilities(call: &Call, limits: &Limits) -> Answer {
    let area = limits.area;
    match call.format {
        Format::Xml => xml_answer(call, |text| {
            let _ = write!(
                text,
                "<api>\n<version minimum=\"0.6\" maximum=\"0.6\"/>\n<area maximum=\"{area}\"/>\n<note_area maximum=\"25\"/>\n<tracepoints per_page=\"5000\"/>\n\
                 <waynodes maximum=\"{MAX_WAY_NODES}\"/>\n<relationmembers maximum=\"{MAX_MEMBERS}\"/>\n\
                 <changesets maximum_elements=\"{MAX_CHANGES}\" default_query_limit=\"{MAX_CHANGESETS}\" maximum_query_limit=\"{MAX_CHANGESETS}\"/>\n\
                 <notes default_query_limit=\"100\" maximum_query_limit=\"10000\"/>\n<timeout seconds=\"300\"/>\n\
                 <status database=\"online\" api=\"online\" gpx=\"offline\"/>\n</api>\n<policy>\n<imagery/>\n</policy>\n"
            );
        }),
        Format::Json => json_answer(
            call,
            json!({
                "api": {
                    "version": { "minimum": "0.6", "maximum": "0.6" },
                    "area": { "maximum": area },
                    "note_area": { "maximum": 25 },
                    "tracepoints": { "per_page": 5000 },
                    "waynodes": { "maximum": MAX_WAY_NODES },
                    "relationmembers": { "maximum": MAX_MEMBERS },
                    "changesets": { "maximum_elements": MAX_CHANGES, "default_query_limit": MAX_CHANGESETS, "maximum_query_limit": MAX_CHANGESETS },
                    "notes": { "default_query_limit": 100, "maximum_query_limit": 10000 },
                    "timeout": { "seconds": 300 },
                    "status": { "database": "online", "api": "online", "gpx": "offline" },
                },
                "policy": { "imagery": { "blacklist": [] } },
            }),
        ),
    }
}

/// What the user may do; nothing for someone who did not log in.
fn permissions(call: &Call, user: Option<&User>) -> Answer {
    let names: &[&str] = match user {
        Some(user) if user.role.may_upload() => &["allow_read_prefs", "allow_write_api"],
        Some(_) => &["allow_read_prefs"],
        None => &[],
    };
    match call.format {
        Format::Xml => xml_answer(call, |text| {
            text.push_str("<permissions>\n");
            for name in names {
                let _ = writeln!(text, "<permission name=\"{name}\"/>");
            }
            text.push_str("</permissions>\n");
        }),
        Format::Json => json_answer(call, json!({ "permissions": names })),
    }
}

/// GPS traces are not kept: a file without any, so that editors do not complain.
fn trackpoints(call: &Call) -> Answer {
    let mut output = Output::new(call);
    output.text.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx version=\"1.0\" creator=\"landleft\" xmlns=\"http://www.topografix.com/GPX/1/0\"/>\n");
    output.answer("application/gpx+xml; charset=utf-8")
}

// ---------------- objects ----------------

/// The area of `bbox=min_lon,min_lat,max_lon,max_lat`, in the words of cgimap when it is wrong.
fn bbox(text: Option<&str>) -> Result<Area, Refusal> {
    let numbers: Option<Vec<f64>> = text.and_then(|text| text.split(',').map(|number| number.trim().parse().ok()).collect());
    let Some(&[min_lon, min_lat, max_lon, max_lat]) = numbers.as_deref() else {
        return Err(Refusal::bad_request("The parameter bbox is required, and must be of the form min_lon,min_lat,max_lon,max_lat."));
    };
    let is_valid = [min_lon, max_lon].iter().all(|lon| (-180.0..=180.0).contains(lon)) && [min_lat, max_lat].iter().all(|lat| (-90.0..=90.0).contains(lat));
    if !is_valid || min_lon > max_lon || min_lat > max_lat {
        return Err(Refusal::bad_request("The latitudes must be between -90 and 90, longitudes between -180 and 180 and the minima must be less than the maxima."));
    }
    let scaled = |degrees: f64| (degrees * DEGREE).round() as i32;
    Ok(Area { min_lat: scaled(min_lat), min_lon: scaled(min_lon), max_lat: scaled(max_lat), max_lon: scaled(max_lon) })
}

fn map(db: &Db, call: &Call, limits: &Limits) -> Result<Answer, Refusal> {
    let area = bbox(call.parameter("bbox"))?;
    // whole numbers: a box of exactly the largest size passes, wherever it is
    let size = (area.max_lon as i64 - area.min_lon as i64) as f64 * (area.max_lat as i64 - area.min_lat as i64) as f64 / (DEGREE * DEGREE);
    // JOSM recognises how both sentences start
    if size > limits.area {
        return Err(Refusal::bad_request(format!("The maximum bbox size is {}, and your request was too large. Either request a smaller area, or use planet.osm", limits.area)));
    }
    let data = db.map(area, limits.nodes).map_err(|e| match e {
        Error::TooManyNodes(limit) => Refusal::bad_request(format!("You requested too many nodes (limit is {limit}). Either request a smaller area, or use planet.osm")),
        e => e.into(),
    })?;
    let mut document = Document::new(db, call, Some(area));
    document.objects(&data.nodes)?;
    document.objects(&data.ways)?;
    document.objects(&data.relations)?;
    let mut answer = document.answer();
    answer.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"map.osm\""));
    Ok(answer)
}

/// `nodes?nodes=1,2v3`: deleted objects come marked as such; a number or version that never existed refuses the whole.
fn objects(db: &Db, call: &Call, kind: Kind, name: &str) -> Result<Answer, Refusal> {
    let wrong = || Refusal::bad_request(format!("The parameter {name} is required, and must be of the form {name}=ID[vVER][,ID[vVER][,ID[vVER]...]]."));
    let mut wanted: BTreeSet<(i64, Option<u32>)> = BTreeSet::new();
    for item in call.parameter(name).unwrap_or_default().split(',').map(str::trim).filter(|item| !item.is_empty()) {
        wanted.insert(match item.split_once('v') {
            Some((id, version)) => (id.parse().map_err(|_| wrong())?, Some(version.parse().map_err(|_| wrong())?)),
            None => (item.parse().map_err(|_| wrong())?, None),
        });
    }
    if wanted.is_empty() {
        return Err(wrong());
    }
    let mut document = Document::new(db, call, None);
    for (id, version) in wanted {
        let found = match version {
            Some(version) => db.version(kind, id, version)?,
            None => db.object(kind, id)?,
        };
        document.object(&found.ok_or_else(|| Refusal::not_found(format!("One or more of the {name} were not found.")))?)?;
    }
    Ok(document.answer())
}

fn object(db: &Db, call: &Call, kind: Kind, id: i64, rest: &[&str]) -> Result<Answer, Refusal> {
    let missing = || {
        let name = ["Node", "Way", "Relation"][kind as usize];
        Refusal::not_found(format!("{name} {id} was not found."))
    };
    let current = || -> Result<Object, Refusal> {
        let object = db.object(kind, id)?.ok_or_else(missing)?;
        if object.visible {
            return Ok(object);
        }
        Err(Refusal::new(StatusCode::GONE, format!("The {} with the id {id} has already been deleted", kind.name())))
    };
    let mut document = Document::new(db, call, None);
    match *rest {
        [] => document.object(&current()?)?,
        ["full"] if kind != Kind::Node => write_full(db, &mut document, &current()?)?,
        ["history"] => {
            let versions = db.history(kind, id)?;
            if versions.is_empty() {
                return Err(missing());
            }
            document.objects(&versions)?;
        }
        // nothing uses an object that does not exist: an empty list
        ["ways"] if kind == Kind::Node => document.objects(&visible(db, Kind::Way, db.ways_of(id)?)?)?,
        ["relations"] => document.objects(&visible(db, Kind::Relation, db.relations_of(kind, id)?)?)?,
        // a past version is given even if it is a deletion
        [version] => document.object(&db.version(kind, id, version.parse().map_err(|_| nothing_here())?)?.ok_or_else(missing)?)?,
        _ => return Err(nothing_here()),
    }
    Ok(document.answer())
}

fn visible(db: &Db, kind: Kind, ids: impl IntoIterator<Item = i64>) -> Result<Vec<Object>, Refusal> {
    let mut objects = Vec::new();
    for id in ids {
        objects.extend(db.object(kind, id)?.filter(|object| object.visible));
    }
    Ok(objects)
}

/// A way with its nodes, or a relation with its members and the nodes of its ways. Relations among the members come
/// without theirs.
fn write_full(db: &Db, document: &mut Document, object: &Object) -> Result<(), Refusal> {
    let mut wanted: [BTreeSet<i64>; 3] = Default::default();
    if let Data::Relation(members) = &object.data {
        for member in members {
            wanted[member.kind as usize].insert(member.id);
        }
    }
    let [mut nodes, mut ways, mut relations] = wanted;
    [&mut nodes, &mut ways, &mut relations][object.kind() as usize].insert(object.id);
    let ways = visible(db, Kind::Way, ways)?;
    for way in &ways {
        if let Data::Way(refs) = &way.data {
            nodes.extend(refs);
        }
    }
    document.objects(&visible(db, Kind::Node, nodes)?)?;
    document.objects(&ways)?;
    document.objects(&visible(db, Kind::Relation, relations)?)?;
    Ok(())
}

// ---------------- changesets ----------------

fn changesets(db: &Db, call: &Call) -> Result<Answer, Refusal> {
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
        None => (Millis::MIN, Millis::MAX),
        Some(text) => {
            let read = |text: &str| time::parse(text).ok_or_else(|| Refusal::bad_request(format!("no time information in {text:?}")));
            match text.split_once(',') {
                None => (read(text)?, Millis::MAX),
                // `parse` gives whole seconds: the last one counts to its end
                Some((from, to)) => (read(from)?, read(to)? + 999),
            }
        }
    };
    let area = call.parameter("bbox").map(|text| bbox(Some(text))).transpose()?;
    let is_asked = |name: &str| call.parameter(name).is_some_and(|value| value != "false");
    let mut found = Vec::new();
    if !(is_asked("open") && is_asked("closed")) {
        let open = if is_asked("open") { Some(true) } else { is_asked("closed").then_some(false) };
        let mut filter = ChangesetFilter { ids, user, open, area, before: None };
        // shortcut: dates are compared here, page after page; ask `store` for them once a world has 100,000 changesets
        while found.len() < limit {
            let page = db.changesets(&filter, MAX_CHANGESETS)?;
            let Some(last) = page.last() else { break };
            filter.before = Some(last.id);
            found.extend(page.into_iter().filter(|changeset| changeset.opened <= opened_before && changeset.closed.is_none_or(|closed| closed >= closed_after)));
        }
        found.truncate(limit);
    }
    Ok(match call.format {
        Format::Xml => xml_answer(call, |text| found.iter().for_each(|changeset| write_changeset(text, changeset, false))),
        Format::Json => json_answer(call, json!({ "changesets": found.iter().map(|changeset| changeset_json(changeset, false)).collect::<Vec<_>>() })),
    })
}

fn find_changeset(db: &Db, id: &str) -> Result<Changeset, Refusal> {
    db.changeset(number(id)?)?.ok_or_else(|| Refusal::not_found(format!("Changeset {id} was not found.")))
}

fn changeset(db: &Db, call: &Call, id: &str) -> Result<Answer, Refusal> {
    let changeset = find_changeset(db, id)?;
    let with_discussion = call.parameter("include_discussion").is_some_and(|value| !value.is_empty());
    Ok(match call.format {
        Format::Xml => xml_answer(call, |text| write_changeset(text, &changeset, with_discussion)),
        Format::Json => json_answer(call, json!({ "changeset": changeset_json(&changeset, with_discussion) })),
    })
}

fn write_changeset(text: &mut String, changeset: &Changeset, with_discussion: bool) {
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
    write_xml_tags(text, &changeset.tags);
    if with_discussion {
        text.push_str("<discussion/>\n");
    }
    text.push_str("</changeset>\n");
}

fn changeset_json(changeset: &Changeset, with_discussion: bool) -> Value {
    let Changeset { id, user, user_name, created, modified, deleted, .. } = changeset;
    let mut json = json!({
        "id": id, "created_at": time::format(changeset.opened), "open": changeset.closed.is_none(),
        "comments_count": 0, "changes_count": created + modified + deleted, "created_count": created, "modified_count": modified, "deleted_count": deleted,
        "uid": user, "user": user_name,
    });
    if let Some(closed) = changeset.closed {
        json["closed_at"] = time::format(closed).into();
    }
    if let Some(area) = changeset.area {
        for (name, value) in [("min_lat", area.min_lat), ("min_lon", area.min_lon), ("max_lat", area.max_lat), ("max_lon", area.max_lon)] {
            json[name] = (value as f64 / DEGREE).into();
        }
    }
    if !changeset.tags.is_empty() {
        json["tags"] = changeset.tags.iter().map(|(key, value)| (key.clone(), Value::from(value.as_str()))).collect();
    }
    if with_discussion {
        json["comments"] = json!([]);
    }
    json
}

/// Every version the changeset made, each in its own action, in the order they were uploaded.
fn changeset_download(db: &Db, call: &Call, id: &str) -> Result<Answer, Refusal> {
    let changeset = find_changeset(db, id)?;
    let mut document = Document::changes(db, call);
    for (kind, id, version) in db.changes_of(changeset.id)? {
        let object = db.version(kind, id, version)?.ok_or_else(|| Error::Damaged(format!("{} {id} without its version {version}", kind.name())))?;
        document.change(&object)?;
    }
    Ok(document.answer())
}

// ---------------- users ----------------

fn needs_user(user: Option<&User>) -> Result<&User, Refusal> {
    user.ok_or_else(|| Refusal::new(StatusCode::UNAUTHORIZED, "Couldn't authenticate you"))
}

fn user_details(db: &Db, call: &Call, user: Option<&User>) -> Result<Answer, Refusal> {
    let user = needs_user(user)?;
    users_answer(db, call, std::slice::from_ref(user), Some(user.id))
}

/// None are kept: an empty list.
fn preferences(call: &Call, user: Option<&User>) -> Result<Answer, Refusal> {
    needs_user(user)?;
    Ok(match call.format {
        Format::Xml => xml_answer(call, |text| text.push_str("<preferences/>\n")),
        Format::Json => json_answer(call, json!({ "preferences": {} })),
    })
}

/// `users?users=1,2`: those that do not exist are left out.
fn users(db: &Db, call: &Call) -> Result<Answer, Refusal> {
    let Some(list) = call.parameter("users") else {
        return Err(Refusal::bad_request("The parameter users is required, and must be of the form users=id[,id[,id...]]"));
    };
    let ids: Vec<i64> = list.split(',').filter_map(|id| id.trim().parse().ok()).collect();
    if ids.is_empty() {
        return Err(Refusal::bad_request("No users were given to search for"));
    }
    let mut found: Vec<User> = Vec::new();
    for id in ids {
        found.extend(db.user(id)?.filter(|user| found.iter().all(|other| other.id != user.id)));
    }
    match call.format {
        Format::Xml => users_answer(db, call, &found, None),
        Format::Json => {
            let users: Vec<Value> = found.iter().map(|user| user_json(db, user, false)).collect::<Result<_, _>>()?;
            Ok(json_answer(call, json!({ "users": users })))
        }
    }
}

/// `own`: whoever asks, who sees more about themselves.
fn users_answer(db: &Db, call: &Call, users: &[User], own: Option<i64>) -> Result<Answer, Refusal> {
    if call.format == Format::Json {
        return Ok(json_answer(call, user_json(db, &users[0], own == Some(users[0].id))?));
    }
    let mut content = String::new();
    for user in users {
        let is_own = own == Some(user.id);
        let _ = write!(
            content,
            "<user id=\"{}\" display_name=\"{}\" account_created=\"{}\">\n<contributor-terms agreed=\"true\"{}/>\n<roles/>\n<changesets count=\"{}\"/>\n<traces count=\"0\"/>\n\
             <blocks>\n<received count=\"0\" active=\"0\"/>\n</blocks>\n",
            user.id,
            escaped(&user.name),
            time::format(user.created),
            if is_own { " pd=\"false\"" } else { "" },
            changesets_of(db, user)?,
        );
        if is_own {
            content.push_str("<messages>\n<received count=\"0\" unread=\"0\"/>\n<sent count=\"0\"/>\n</messages>\n");
        }
        content.push_str("</user>\n");
    }
    Ok(xml_answer(call, |text| text.push_str(&content)))
}

fn user_json(db: &Db, user: &User, is_own: bool) -> Result<Value, Refusal> {
    let mut json = json!({
        "id": user.id, "display_name": user.name, "account_created": time::format(user.created),
        "contributor_terms": { "agreed": true }, "roles": [], "changesets": { "count": changesets_of(db, user)? }, "traces": { "count": 0 },
        "blocks": { "received": { "count": 0, "active": 0 } },
    });
    if is_own {
        json["contributor_terms"]["pd"] = false.into();
        json["messages"] = json!({ "received": { "count": 0, "unread": 0 }, "sent": { "count": 0 } });
    }
    Ok(json!({ "user": json }))
}

// shortcut: reads them all to count them; ask `store` for the number once someone has 100,000
fn changesets_of(db: &Db, user: &User) -> Result<usize, Refusal> {
    Ok(db.changesets(&ChangesetFilter { user: Some(user.id), ..Default::default() }, u32::MAX as usize)?.len())
}
