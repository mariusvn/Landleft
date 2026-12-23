//! OpenStreetMap's API 0.6: which function answers what, and objects, users and the server itself as editors read them.

use crate::access::{self, Action};
use crate::activity::Deed;
use crate::changesets::{MAX_CHANGES, MAX_CHANGESETS};
use crate::document::{content_type, json_answer, xml_answer, Document, Output};
use crate::parse::title;
use crate::request::{Answer, Call, Format, Refusal};
use crate::{changesets, upload, Limits, Shared};
use axum::http::{header, HeaderValue, Method, StatusCode};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt::Write;
use store::xml::escaped;
use store::{time, Action as StoreAction, Area, Data, Db, Edit, Error, Kind, Millis, Object, Right, User, DEGREE, MAX_MEMBERS, MAX_WAY_NODES};

/// The last visit written in the world file is precise to this much, so that reading a map does not write each time.
const VISIT_PRECISION: Millis = 10 * 60 * 1000;

/// `path` is what follows `/api`.
pub fn respond(shared: &Shared, call: &Call, path: &[&str]) -> Answer {
    let answer = if call.method == Method::OPTIONS {
        preflight(call)
    } else {
        let answer = if call.is_reading() { read(shared, call, path) } else { write(shared, call, path) };
        answer.unwrap_or_else(Answer::from)
    };
    open_to_sites(answer)
}

/// Any site may use the API, with a token or a personal address its user gave it. What needs neither is not open to sites:
/// see `Call::is_local` and `access::identify`.
pub fn open_to_sites(mut answer: Answer) -> Answer {
    let headers = answer.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("Error, Retry-After"));
    answer
}

/// What a browser asks before letting a site send more than a simple request.
pub fn preflight(call: &Call) -> Answer {
    let mut answer = crate::request::answer("text/plain; charset=utf-8", Vec::new());
    let headers = answer.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, DELETE"));
    if let Some(asked) = call.headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked.clone());
    }
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("7200"));
    answer
}

/// What follows the version in the address.
fn without_version<'a, 'p>(path: &'a [&'p str]) -> Result<&'a [&'p str], Refusal> {
    match path {
        ["0.6", path @ ..] => Ok(path),
        // the only two without a version
        ["capabilities"] | ["versions"] => Ok(path),
        _ => Err(nothing_here()),
    }
}

fn read(shared: &Shared, call: &Call, path: &[&str]) -> Result<Answer, Refusal> {
    let snapshot = shared.world.read()?;
    let db: &Db = &snapshot;
    let user = access::identify(shared, call, db)?;
    let path = without_version(path)?;
    // JOSM reads the capabilities without saying who it is, even when it has a password for the rest
    if !matches!(path, ["capabilities" | "versions" | "permissions"]) {
        access::check(shared, call, user.as_ref(), Action::Read)?;
    }
    let deed = match path {
        ["map"] => Deed::DownloadedArea,
        [.., "history"] | ["changesets" | "changeset", ..] => Deed::ReadHistory,
        ["node" | "way" | "relation" | "nodes" | "ways" | "relations", ..] => Deed::ReadObjects,
        _ => Deed::Connected,
    };
    shared.activity.record(call, user.as_ref(), deed);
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
        ["changesets"] => changesets::list(db, call),
        ["changeset", id] => changesets::show(db, call, number(id)?),
        ["changeset", id, "download"] => changesets::download(db, call, number(id)?),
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

/// Whoever may change the world. Asked before the body of a request is read, then again with it.
pub fn writer(shared: &Shared, call: &Call) -> Result<User, Refusal> {
    let user = access::identify(shared, call, &*shared.world.read()?)?;
    access::check(shared, call, user.as_ref(), Action::Write)?;
    needs_user(user)
}

/// The only transaction that writes, for this user as they are now: the wait for it can be long.
pub fn begin<'w>(shared: &'w Shared, user: &User) -> Result<Edit<'w>, Refusal> {
    let edit = shared.world.write()?;
    match edit.user(user.id)? {
        Some(now) if session::may(&now, Right::Map) => Ok(edit),
        _ => Err(Refusal::new(StatusCode::FORBIDDEN, "You may no longer change this world")),
    }
}

fn write(shared: &Shared, call: &Call, path: &[&str]) -> Result<Answer, Refusal> {
    let user = writer(shared, call)?;
    note_visit(shared, &user);
    let kind_named = |name: &str| Kind::from_name(name).ok_or_else(nothing_here);
    let (is_put, is_post, is_delete) = (call.method == Method::PUT, call.method == Method::POST, call.method == Method::DELETE);
    match *without_version(path)? {
        ["changeset", "create"] if is_put => changesets::create(shared, call, &user),
        ["changesets"] if is_post => changesets::create(shared, call, &user),
        ["changeset", id] if is_put => changesets::update(shared, call, &user, number(id)?),
        ["changeset", id, "close"] if is_put => changesets::close(shared, call, &user, number(id)?),
        ["changeset", id, "upload"] if is_post => upload::upload(shared, call, &user, number(id)?),
        [kind @ ("node" | "way" | "relation"), "create"] if is_put => upload::one(shared, call, &user, kind_named(kind)?, StoreAction::Create, None),
        [kinds @ ("nodes" | "ways" | "relations")] if is_post => upload::one(shared, call, &user, kind_named(kinds.trim_end_matches('s'))?, StoreAction::Create, None),
        [kind @ ("node" | "way" | "relation"), id] if is_put => upload::one(shared, call, &user, kind_named(kind)?, StoreAction::Modify, Some(number(id)?)),
        [kind @ ("node" | "way" | "relation"), id] if is_delete => upload::one(shared, call, &user, kind_named(kind)?, StoreAction::Delete { if_unused: false }, Some(number(id)?)),
        _ => Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "Only method GET is supported on this URI")),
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
        Some(user) if session::may(user, Right::Map) => &["allow_read_prefs", "allow_write_api"],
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
pub fn bbox(text: Option<&str>) -> Result<Area, Refusal> {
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
        Refusal::not_found(format!("{} {id} was not found.", title(kind)))
    };
    let current = || -> Result<Object, Refusal> {
        let object = db.object(kind, id)?.ok_or_else(missing)?;
        if object.visible {
            return Ok(object);
        }
        Err(Refusal::gone(kind, id))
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

// ---------------- users ----------------

fn needs_user<U>(user: Option<U>) -> Result<U, Refusal> {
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
            db.changeset_count(user.id)?,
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
        "contributor_terms": { "agreed": true }, "roles": [], "changesets": { "count": db.changeset_count(user.id)? }, "traces": { "count": 0 },
        "blocks": { "received": { "count": 0, "active": 0 } },
    });
    if is_own {
        json["contributor_terms"]["pd"] = false.into();
        json["messages"] = json!({ "received": { "count": 0, "unread": 0 }, "sent": { "count": 0 } });
    }
    Ok(json!({ "user": json }))
}
