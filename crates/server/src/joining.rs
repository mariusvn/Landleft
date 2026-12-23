//! The door of the guests: another landleft asks for `/session`, and once it is let in, the connection carries the packets of
//! `session::line` instead of HTTP.
//!
//! - Nothing of ours is read before the version and the token were accepted. Until then it is a request like the others, whose refusal
//!   is an ordinary answer.
//! - axum forgets a connection it gave away: `Shared::joined` holds them, so that the server can wait for their goodbye.

use crate::activity::Deed;
use crate::request::{Answer, Call, Refusal};
use crate::{access, work, Shared};
use axum::body::Body;
use axum::http::{header, HeaderName, HeaderValue, Method, Response, StatusCode};
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use session::{Guests, LineKind, Seat, LINE, RECEIVED, SITTING};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

pub async fn join(shared: Arc<Shared>, call: Call, upgrade: Option<OnUpgrade>) -> Response<Body> {
    let entering = {
        let shared = shared.clone();
        work(move || let_in(&shared, &call, upgrade))
    };
    let (seat, upgrade) = match entering.await.and_then(|entered| entered) {
        Ok(entered) => entered,
        Err(refusal) => return Answer::from(refusal).map(Body::from),
    };
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let (protocol, received) = (session::protocol(), seat.received().to_string());
    for (name, value) in [
        (header::CONNECTION, "upgrade"),
        (header::UPGRADE, protocol.as_str()),
        (HeaderName::from_static(SITTING), seat.sitting()),
        (HeaderName::from_static(RECEIVED), received.as_str()),
    ] {
        answer.headers_mut().insert(name, HeaderValue::from_str(value).expect("plain text"));
    }
    let mut joined = shared.joined.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(joined) = joined.as_mut() else {
        return Answer::from(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "The server is stopping")).map(Body::from);
    };
    while joined.try_join_next().is_some() {}
    joined.spawn(async move {
        // an error: the guest left before the answer. They may come back to their seat
        if let Ok(connection) = upgrade.await {
            seat.keep(TokioIo::new(connection)).await;
        }
    });
    answer
}

fn let_in(shared: &Shared, call: &Call, upgrade: Option<OnUpgrade>) -> Result<(Seat, OnUpgrade), Refusal> {
    // a personal address is given to map programs: it must not open more than the map
    let guests = shared.guests.as_ref().filter(|_| call.key.is_none()).ok_or_else(|| Refusal::not_found("There is nothing at this address"))?;
    if call.method != Method::GET {
        return Err(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "A session is only opened with GET"));
    }
    // before the token: another version may have other ones
    let protocol = session::protocol();
    let wrong_version = |text: String| Refusal::new(StatusCode::UPGRADE_REQUIRED, text);
    let upgrade = match (call.header(header::UPGRADE), upgrade) {
        (Some(asked), Some(upgrade)) if asked == protocol => upgrade,
        (Some(asked), _) => return Err(wrong_version(format!("This world is served by {protocol}, not {asked}: both sides need the same version"))),
        (None, _) => return Err(wrong_version(format!("This address is for landleft, which asks for {protocol}: if it did, something on the way removed it"))),
    };
    let user = access::identify(shared, call, &*shared.world.read()?)?.ok_or_else(access::not_authenticated)?;
    shared.activity.record(call, Some(&user), Deed::Connected);
    let kind = [LineKind::Live, LineKind::Bulk].into_iter().find(|kind| call.header(HeaderName::from_static(LINE)) == Some(kind.word()));
    let kind = kind.ok_or_else(|| Refusal::bad_request("A session has two lines: live and bulk"))?;
    // `identify` has read it already
    let token = call.header(header::AUTHORIZATION).and_then(|value| value.trim().split_once(' ')).map_or("", |(_, token)| token.trim());
    let received = call.header(HeaderName::from_static(RECEIVED)).and_then(|received| received.parse().ok());
    let again = call.header(HeaderName::from_static(SITTING)).zip(received);
    let seat = guests.let_in(user.id, token, kind, again).ok_or_else(|| Refusal::new(StatusCode::GONE, "This session is over"))?;
    Ok((seat, upgrade))
}

/// Runs as long as the server.
pub async fn sweep(guests: Arc<Guests>) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let guests = guests.clone();
        let _ = tokio::task::spawn_blocking(move || guests.sweep()).await;
    }
}
