//! Login by the browser: OAuth 2.0 with an authorization code and PKCE, for programs that run on the user's
//! computer. They can keep no secret, so what protects the code is its verifier (RFC 7636) and the exact address it
//! is sent to.

use crate::login::{self, Given, LoginError, PROGRAM_PURPOSE};
use crate::request::{answer, value, Answer, Call, Refusal};
use crate::Shared;
use axum::http::{header, HeaderValue, Method, StatusCode};
use base64::prelude::*;
use i18n::tr;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};
use store::xml::escaped;
use store::User;

#[derive(Clone)]
struct Client {
    id: Cow<'static, str>,
    name: Cow<'static, str>,
    redirect: Cow<'static, str>,
}

impl Client {
    const fn known(id: &'static str, name: &'static str, redirect: &'static str) -> Client {
        Client { id: Cow::Borrowed(id), name: Cow::Borrowed(name), redirect: Cow::Borrowed(redirect) }
    }

    /// One of those below, at its own address, or any other that listens on the computer of its user (RFC 8252): the code
    /// cannot leave it.
    fn find(id: Option<&str>, redirect: Option<&str>) -> Option<Client> {
        if let Some(known) = CLIENTS.iter().find(|client| client.is_called(id)) {
            return (Some(&*known.redirect) == redirect).then(|| known.clone());
        }
        let (id, redirect) = (id.filter(|id| id.len() <= LONGEST_NAME)?, redirect.filter(|redirect| redirect.len() <= LONGEST_REDIRECT)?);
        let (host, path) = redirect.strip_prefix("http://")?.split_once('/')?;
        let (host, port) = host.split_once(':')?;
        // written as it is in two headers: nothing that means something there
        let is_plain = path.bytes().all(|c| c.is_ascii_alphanumeric() || b"/-_.~".contains(&c));
        (matches!(host, "127.0.0.1" | "localhost") && port.bytes().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok() && is_plain)
            .then(|| Client { id: id.to_string().into(), name: id.to_string().into(), redirect: redirect.to_string().into() })
    }

    /// JOSM only knows an id for the servers written in its source; it gives an empty one to all others.
    fn is_called(&self, id: Option<&str>) -> bool {
        id == Some(&*self.id) || self.id == JOSM && id.is_none_or(str::is_empty)
    }
}

const JOSM: &str = "josm";
/// Bytes.
const LONGEST_NAME: usize = 64;
const LONGEST_REDIRECT: usize = 200;

static CLIENTS: [Client; 2] = [
    // `api::Server::local` in Casing
    Client::known("local", "rosm", "http://127.0.0.1:8113/oauth/callback"),
    Client::known(JOSM, "JOSM", "http://127.0.0.1:8111/oauth_authorization"),
];

/// Accepted and given back, because programs ask for them. What a program may do only depends on its user's role.
const SCOPES: [&str; 7] = ["read_prefs", "write_prefs", "write_api", "write_changeset_comments", "read_gpx", "write_gpx", "write_notes"];

/// Time to fill in the page, then for the program to trade its code.
const PAGE_TIME: Duration = Duration::from_secs(10 * 60);
const CODE_TIME: Duration = Duration::from_secs(60);
/// The oldest leaves when someone opens more pages than this.
const MOST_TICKETS: usize = 1_000;

/// Secrets that work once, for a short time.
struct Tickets<T> {
    lifetime: Duration,
    issued: Mutex<Vec<(String, Instant, T)>>,
}

impl<T> Tickets<T> {
    fn new(lifetime: Duration) -> Tickets<T> {
        Tickets { lifetime, issued: Mutex::default() }
    }

    fn issue(&self, value: T) -> String {
        let secret = login::new_secret();
        let mut issued = self.issued.lock().unwrap_or_else(PoisonError::into_inner);
        issued.retain(|ticket| ticket.1.elapsed() < self.lifetime);
        if issued.len() >= MOST_TICKETS {
            issued.remove(0);
        }
        issued.push((secret.clone(), Instant::now(), value));
        secret
    }

    fn take(&self, secret: &str) -> Option<T> {
        let mut issued = self.issued.lock().unwrap_or_else(PoisonError::into_inner);
        let index = issued.iter().position(|ticket| ticket.0 == secret)?;
        let (_, since, value) = issued.remove(index);
        (since.elapsed() < self.lifetime).then_some(value)
    }
}

/// What a program asked for, while its user looks at the page.
struct Asked {
    client: Client,
    state: Option<String>,
    scope: String,
    challenge: String,
    /// The page only works from where it was opened: nobody can prepare one for somebody else.
    peer: IpAddr,
}

/// What its code gives.
struct Granted {
    client: Client,
    scope: String,
    challenge: String,
    user: i64,
    /// Its hash then: a new password also cancels the codes.
    password: Option<String>,
}

pub struct Logins {
    pages: Tickets<Asked>,
    codes: Tickets<Granted>,
}

impl Logins {
    pub fn new() -> Logins {
        Logins { pages: Tickets::new(PAGE_TIME), codes: Tickets::new(CODE_TIME) }
    }
}

fn method_not_allowed(allowed: &'static str) -> Answer {
    let mut answer = Answer::from(Refusal::new(StatusCode::METHOD_NOT_ALLOWED, format!("Only method {allowed} is supported on this URI")));
    answer.headers_mut().insert(header::ALLOW, HeaderValue::from_static(allowed));
    answer
}

// ---------------- the page ----------------

pub fn authorize(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    if call.method == Method::GET {
        open_page(shared, call)
    } else if call.method == Method::POST {
        read_page(shared, call)
    } else {
        Ok(method_not_allowed("GET, POST"))
    }
}

/// Back to the program, with a code or an error.
fn redirect(client: &Client, state: Option<&str>, name: &str, value: &str) -> Answer {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair(name, value);
    query.extend_pairs(state.map(|state| ("state", state)));
    let mut answer = answer("text/plain; charset=utf-8", Vec::new());
    // 303: the browser forgets the form, password included
    *answer.status_mut() = StatusCode::SEE_OTHER;
    answer.headers_mut().insert(header::LOCATION, HeaderValue::from_str(&format!("{}?{}", client.redirect, query.finish())).expect("escaped"));
    answer
}

fn open_page(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    let Some(client) = Client::find(call.parameter("client_id"), call.parameter("redirect_uri")) else {
        // never sent back: the address may be anyone's
        let text = tr!("This program is not known here. In JOSM, the client id is “{id}”.", id = JOSM);
        return Ok(message_page(StatusCode::BAD_REQUEST, &text));
    };
    let state = call.parameter("state");
    if call.parameter("response_type") != Some("code") {
        return Ok(redirect(&client, state, "error", "unsupported_response_type"));
    }
    let challenge = call.parameter("code_challenge").filter(|challenge| challenge.len() == 43);
    let Some(challenge) = challenge.filter(|_| call.parameter("code_challenge_method") == Some("S256")) else {
        return Ok(redirect(&client, state, "error", "invalid_request"));
    };
    let asked = call.parameter("scope").unwrap_or_default();
    let scope: Vec<&str> = asked.split_whitespace().filter(|scope| SCOPES.contains(scope)).collect();
    let asked = Asked { client, state: state.map(str::to_string), scope: scope.join(" "), challenge: challenge.into(), peer: call.peer };
    login_page(shared, call, asked, "", None)
}

fn read_page(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    let expired = || Ok(message_page(StatusCode::BAD_REQUEST, tr!("This page is no longer valid. Log in again from your editor.")));
    let form = call.form();
    if !call.is_same_origin() {
        return expired();
    }
    let page = value(&form, "page").unwrap_or_default();
    let Some(asked) = shared.logins.pages.take(page).filter(|asked| asked.peer == call.peer) else { return expired() };
    if value(&form, "refuse").is_some() {
        return Ok(redirect(&asked.client, asked.state.as_deref(), "error", "access_denied"));
    }
    let db = shared.world.read()?;
    let user = match value(&form, "owner") {
        Some(id) => {
            let owner = id.parse().ok().map(|id| db.user(id)).transpose()?.flatten();
            let Some(owner) = owner.filter(|owner| call.is_local() && login::needs_no_password(owner)) else { return expired() };
            owner
        }
        None => {
            let name = value(&form, "name").unwrap_or_default().trim();
            match shared.passwords.check(&db, name, Given::Proof { proof: value(&form, "proof").unwrap_or_default(), message: page }, call) {
                Ok(user) => user,
                Err(LoginError::Store(e)) => return Err(e.into()),
                Err(e) => return login_page(shared, call, asked, name, Some(e)),
            }
        }
    };
    let granted = Granted { client: asked.client.clone(), scope: asked.scope, challenge: asked.challenge, user: user.id, password: user.password };
    Ok(redirect(&asked.client, asked.state.as_deref(), "code", &shared.logins.codes.issue(granted)))
}

/// For the login page, before it proves that it knows the password.
pub fn salt(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    if call.method != Method::POST {
        return Ok(method_not_allowed("POST"));
    }
    let salt = shared.passwords.salt_for(&*shared.world.read()?, value(&call.form(), "name").unwrap_or_default().trim())?;
    Ok(answer("text/plain; charset=utf-8", salt.into_bytes()))
}

/// See `page::SCRIPT`.
static SCRIPT: LazyLock<String> = LazyLock::new(|| include_str!("page/login.js").replace("\r\n", "\n"));

const STYLE: &str = "
body{margin:0;min-height:100vh;display:grid;place-items:center;background:#17191c;color:#d3d7dc;font:14px/1.5 'Segoe UI',system-ui,sans-serif}
main{box-sizing:border-box;width:100%;max-width:360px;padding:24px;background:#1b1d21;border:1px solid #2b2e34;border-radius:6px}
h1{margin:0 0 4px;font-size:16px;font-weight:600;color:#e6edf5}
p{margin:0 0 16px;color:#9aa0a8}
label{display:block;margin:0 0 12px}
input{box-sizing:border-box;width:100%;margin-top:4px;padding:7px 8px;background:#15171a;color:#d3d7dc;border:1px solid #363a41;border-radius:4px;font:inherit}
button{padding:7px 14px;background:#25282d;color:#dfe3e8;border:1px solid #363a41;border-radius:4px;font:inherit;cursor:pointer}
button:hover{background:#2c3036}
button.main{background:#2a3a4f;border-color:#3d5a7d;color:#e6edf5}
button.wide{width:100%;margin-bottom:16px}
:focus-visible{outline:2px solid #6aa3e6;outline-offset:1px}
.buttons{display:flex;justify-content:space-between}
.error{color:#ee7a72}
hr{margin:0 0 16px;border:0;border-top:1px solid #2b2e34}
";

fn page(status: StatusCode, title: &str, content: &str, sends_to: &str) -> Answer {
    let language = i18n::language().code();
    let title = escaped(title);
    let html = format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>{STYLE}</style></head><body><main><h1>{title}</h1>{content}</main></body></html>"
    );
    // browsers also apply `form-action` to where the form's answer leads: the program's address must be in it
    let style = BASE64_STANDARD.encode(Sha256::digest(STYLE));
    let script = BASE64_STANDARD.encode(Sha256::digest(SCRIPT.as_bytes()));
    let policy = format!("default-src 'none'; style-src 'sha256-{style}'; script-src 'sha256-{script}'; connect-src 'self'; form-action 'self' {sends_to}; frame-ancestors 'none'; base-uri 'none'");
    let mut answer = answer("text/html; charset=utf-8", html.into_bytes());
    *answer.status_mut() = status;
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&policy).expect("plain text"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // not "no-referrer": the form would then say it comes from "null"
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    answer
}

fn message_page(status: StatusCode, text: &str) -> Answer {
    page(status, tr!("Log in"), &format!("<p>{}</p>", escaped(text)), "")
}

fn login_page(shared: &Shared, call: &Call, asked: Asked, name: &str, error: Option<LoginError>) -> Result<Answer, Refusal> {
    let db = shared.world.read()?;
    let program = &asked.client.name;
    let title = tr!("Log in to {world}", world = db.settings()?.name);
    let purpose = tr!("{program} will be able to read this world and to change it in your name, as far as your role allows.", program = program);
    let error = match error {
        Some(LoginError::Wait(seconds)) => tr!("Too many wrong passwords. Try again in {seconds} seconds.", seconds = seconds),
        Some(_) => tr!("Wrong name or password.").to_string(),
        None => String::new(),
    };
    let owners: Vec<User> = if call.is_local() { db.users()?.into_iter().filter(login::needs_no_password).collect() } else { Vec::new() };
    let sends_to = asked.client.redirect.clone();
    let ticket = shared.logins.pages.issue(asked);
    let form = |more: &str| format!("<form method=\"post\" action=\"/oauth2/authorize\"{more}><input type=\"hidden\" name=\"page\" value=\"{ticket}\">");
    // a form of their own: Enter in the fields below must not press one of these buttons
    let owner_form = if owners.is_empty() {
        String::new()
    } else {
        let button = |owner: &User| format!("<button class=\"main wide\" name=\"owner\" value=\"{}\">{}</button>", owner.id, escaped(&tr!("Continue as {name}", name = owner.name)));
        format!("{}{}</form><hr>", form(""), owners.iter().map(button).collect::<String>())
    };
    // the password's field has no name: browsers never send it, even when the script does not run
    let content = format!(
        "<p>{purpose}</p>{error}<noscript><p class=\"error\">{no_script}</p></noscript>{owner_form}{form}<input type=\"hidden\" name=\"proof\">\
         <label>{name_label}<input name=\"name\" value=\"{name}\" autocomplete=\"username\" required></label>\
         <label>{password_label}<input id=\"password\" type=\"password\" autocomplete=\"current-password\" required></label>\
         <div class=\"buttons\"><button name=\"allow\" value=\"1\"{allow_class}>{allow}</button><button name=\"refuse\" value=\"1\" formnovalidate>{refuse}</button></div></form><script>{SCRIPT}</script>",
        SCRIPT = *SCRIPT,
        form = form(&format!(" id=\"login\" data-rounds=\"{}\" data-working=\"{}\"", login::ROUNDS, escaped(tr!("Logging in…")))),
        no_script = escaped(tr!("This page needs JavaScript, so that your password is never sent as it is.")),
        purpose = escaped(&purpose),
        error = if error.is_empty() { String::new() } else { format!("<p class=\"error\" role=\"alert\">{}</p>", escaped(&error)) },
        name_label = escaped(tr!("Name")),
        name = escaped(name),
        password_label = escaped(tr!("Password")),
        allow_class = if owners.is_empty() { " class=\"main\"" } else { "" },
        allow = escaped(tr!("Log in")),
        refuse = escaped(tr!("Refuse")),
    );
    Ok(page(StatusCode::OK, &title, &content, &sends_to))
}

// ---------------- for programs ----------------

fn json_answer(status: StatusCode, json: serde_json::Value) -> Answer {
    let mut answer = answer("application/json; charset=utf-8", json.to_string().into_bytes());
    *answer.status_mut() = status;
    answer
}

pub fn token(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    if call.method != Method::POST {
        return Ok(method_not_allowed("POST"));
    }
    let refused = |error: &str, text: &str| Ok(json_answer(StatusCode::BAD_REQUEST, json!({ "error": error, "error_description": text })));
    let form = call.form();
    if value(&form, "grant_type") != Some("authorization_code") {
        return refused("unsupported_grant_type", "Only authorization_code is supported");
    }
    // whatever is wrong below, the code is spent
    let granted = value(&form, "code").and_then(|code| shared.logins.codes.take(code)).filter(|granted| {
        let verifier = value(&form, "code_verifier").unwrap_or_default();
        granted.client.is_called(value(&form, "client_id"))
            && value(&form, "redirect_uri") == Some(&*granted.client.redirect)
            && BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)) == granted.challenge
    });
    let expired = || refused("invalid_grant", "The code is wrong, was used already or is too old");
    let Some(granted) = granted else { return expired() };
    let mut edit = shared.world.write()?;
    if !edit.user(granted.user)?.is_some_and(|user| !user.disabled && user.password == granted.password) {
        return expired();
    }
    let token = login::new_secret();
    edit.add_token(&login::hash_secret(&token), granted.user, &format!("{PROGRAM_PURPOSE}{}", granted.client.name))?;
    edit.commit()?;
    Ok(json_answer(StatusCode::OK, json!({ "access_token": token, "token_type": "Bearer", "scope": granted.scope, "created_at": store::now() / 1000 })))
}

/// Answers the same whether the token existed or not (RFC 7009).
pub fn revoke(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    if call.method != Method::POST {
        return Ok(method_not_allowed("POST"));
    }
    let hash = login::hash_secret(value(&call.form(), "token").unwrap_or_default());
    // looked up first: anyone may ask, and writing waits for uploads
    let is_token = shared.world.read()?.token(&hash)?.is_some_and(|token| token.purpose.starts_with(PROGRAM_PURPOSE));
    if is_token {
        let mut edit = shared.world.write()?;
        edit.remove_token(&hash)?;
        edit.commit()?;
    }
    Ok(json_answer(StatusCode::OK, json!({})))
}

/// Where the rest is (RFC 8414): JOSM asks before anything else.
pub fn metadata(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    let host = call.host().ok_or_else(|| Refusal::bad_request("The Host header is required"))?;
    let issuer = format!("{}://{host}", shared.scheme());
    let json = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth2/authorize"),
        "token_endpoint": format!("{issuer}/oauth2/token"),
        "revocation_endpoint": format!("{issuer}/oauth2/revoke"),
        "scopes_supported": SCOPES,
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
    });
    Ok(json_answer(StatusCode::OK, json))
}
