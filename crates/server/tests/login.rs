//! Who gets in: passwords, the browser login of rosm and JOSM, personal addresses, and what other sites may not do.

mod common;

use common::*;
use server::{Options, Reach, MIN_PASSWORD};
use store::Role;

const OWNER: i64 = 1;
/// A name that is not this computer's: whoever sends it may be anywhere.
const ELSEWHERE: (&str, &str) = ("Host", "world.example:8080");

impl Test {
    fn status(&self, path: &str, headers: &[(&str, &str)]) -> u16 {
        self.send("GET", path, headers, "").status
    }

    /// The name the server knows the sender by.
    fn whoami(&self, path: &str, headers: &[(&str, &str)]) -> Result<String, u16> {
        let reply = self.send("GET", &format!("{path}/user/details.json"), headers, "");
        if reply.status == 200 { Ok(reply.json()["user"]["display_name"].as_str().unwrap().into()) } else { Err(reply.status) }
    }
}

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const JOSM_REDIRECT: &str = "http://127.0.0.1:8111/oauth_authorization";

/// The address JOSM opens in the browser, with some parameters replaced.
fn josm_address(changes: &[(&str, &str)]) -> String {
    let challenge = api::pkce_challenge(VERIFIER);
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", "josm"),
        ("redirect_uri", JOSM_REDIRECT),
        ("scope", "read_gpx write_gpx read_prefs write_prefs write_api write_notes"),
        ("state", "a state&more"),
        ("code_challenge_method", "S256"),
        ("code_challenge", challenge.as_str()),
    ];
    for change in changes {
        fields.iter_mut().find(|field| field.0 == change.0).unwrap().1 = change.1;
    }
    format!("/oauth2/authorize?{}", form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish())
}

/// A parameter of the address the browser is sent to.
fn sent_back(reply: &Reply, redirect: &str, name: &str) -> Option<String> {
    assert_eq!(reply.status, 303, "{}", reply.text());
    let query = reply.header("location").unwrap().strip_prefix(redirect).unwrap().strip_prefix('?').unwrap();
    form_urlencoded::parse(query.as_bytes()).find(|pair| pair.0 == name).map(|pair| pair.1.into_owned())
}

fn trade<'a>(code: &'a str, changes: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut fields = vec![("grant_type", "authorization_code"), ("client_id", "josm"), ("redirect_uri", JOSM_REDIRECT), ("code", code), ("code_verifier", VERIFIER)];
    for change in changes {
        fields.iter_mut().find(|field| field.0 == change.0).unwrap().1 = change.1;
    }
    fields
}

#[test]
fn passwords() {
    let test = start();
    test.add("alice", Role::Editor, Some(PASSWORD));
    // even where nobody needs to log in, a program is told that it is not logged in; and nobody is asked for a password
    let refused = test.send("GET", "/api/0.6/node/1", &[BASIC], "");
    assert_eq!((refused.status, refused.header("www-authenticate")), (401, Some("Bearer realm=\"landleft\"")));
    assert!(refused.header("error").unwrap().contains("OAuth 2.0"));
    for header in ["Basic", "Basic !!!", "Bearer x", "Digest x", ""] {
        assert_eq!(test.whoami("/api/0.6", &[("Authorization", header)]), Err(401), "{header:?}");
    }
    // too many: every password waits, the right one too
    let page = || page_of(&test.send("GET", &josm_address(&[]), &[], ""));
    let enter = |page: &str, proof: &str| test.post("/oauth2/authorize", &[], &[("page", page), ("name", "alice"), ("proof", proof)]);
    for _ in 0..5 {
        assert!(enter(&page(), "x").text().contains("Wrong name or password."));
    }
    let page = page();
    assert!(enter(&page, &proof(&test, "alice", PASSWORD, &page)).text().contains("Too many wrong passwords."));
}

#[test]
fn a_password_changed_from_a_window_opens_the_login() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let rosm = test.login("alice");
    let host = session::Host::open(test.world.clone()).unwrap();
    let person = session::Person { identity: session::Identity::Account(alice), window: 1 };
    let new = session::new_password(&host.offer_password(&person).unwrap(), PASSWORD, "battery staple").unwrap();
    let token = host.change_password(&person, &new).unwrap().unwrap();
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &rosm)]), Err(401));
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &format!("Bearer {token}"))]), Ok("alice".into()));
    let enter = |password: &str| {
        let page = page_of(&test.send("GET", &josm_address(&[]), &[], ""));
        test.post("/oauth2/authorize", &[], &[("page", &page), ("name", "alice"), ("proof", &proof(&test, "alice", password, &page))])
    };
    assert!(enter(PASSWORD).text().contains("Wrong name or password."));
    assert!(sent_back(&enter("battery staple"), JOSM_REDIRECT, "code").is_some());
}

#[test]
fn only_editors_write() {
    let test = start();
    test.add("alice", Role::Editor, Some(PASSWORD));
    test.add("victor", Role::Viewer, Some(PASSWORD));
    let write = |headers: &[(&str, &str)]| test.send("PUT", "/api/0.6/changeset/create", headers, "<osm><changeset/></osm>").status;
    let (alice, victor) = (test.login("alice"), test.login("victor"));
    assert_eq!((write(&[]), write(&[("Authorization", &victor)]), write(&[("Authorization", &alice)])), (401, 403, 200));
    let permissions = |auth: &str| test.send("GET", "/api/0.6/permissions.json", &[("Authorization", auth)], "").json()["permissions"].to_string();
    assert_eq!((permissions(&alice), permissions(&victor)), (r#"["allow_read_prefs","allow_write_api"]"#.into(), r#"["allow_read_prefs"]"#.into()));
}

#[test]
fn a_private_world_is_read_by_its_personal_address() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let get = |path: &str| test.status(path, &[ELSEWHERE]);
    assert_eq!((get("/api/0.6/node/1"), get("/api/capabilities"), get("/api/0.6/capabilities")), (401, 200, 200));
    let key = server::create_key(&test.world, alice).unwrap();
    let address = format!("/k/{key}/api");
    assert_eq!((get(&format!("{address}/0.6/{MAP}")), get(&format!("{address}/capabilities"))), (200, 200));
    assert_eq!(test.whoami(&format!("{address}/0.6"), &[ELSEWHERE]), Ok("alice".into()));
    // JOSM sends what was typed in its login window as well: the address is enough
    assert_eq!(test.whoami(&format!("{address}/0.6"), &[ELSEWHERE, BASIC]), Ok("alice".into()));
    assert_eq!(get("/k/wrong/api/0.6/node/1"), 403);
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &format!("Bearer {key}"))]), Err(401), "a key is not a token");
    // nothing but the API is behind it
    assert_eq!(get(&format!("/k/{key}/tiles")), 404);

    let shown = format!("{:?}", test.server.visitors());
    assert!(shown.contains("DownloadedArea") && shown.contains("alice") && !shown.contains(&key) && !shown.contains(PASSWORD), "{shown}");

    server::take_back_key(&test.world, &key).unwrap();
    assert_eq!(get(&format!("{address}/0.6/node/1")), 403);
    let take_back: [fn(&store::World, i64); 2] = [|world, user| server::disconnect(world, user).unwrap(), |world, user| server::set_password(world, user, "battery staple").unwrap()];
    for take_back in take_back {
        let key = server::create_key(&test.world, alice).unwrap();
        assert_eq!(get(&format!("/k/{key}/api/0.6/node/1")), 200);
        take_back(&test.world, alice);
        assert_eq!(get(&format!("/k/{key}/api/0.6/node/1")), 403);
    }
    assert!(server::set_password(&test.world, alice, &"x".repeat(MIN_PASSWORD - 1)).is_err());
}

#[test]
fn other_sites_get_nothing_by_themselves() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let site = ("Origin", "https://site.example");
    let read = |headers: &[(&str, &str)]| test.status("/api/0.6/node/1", headers);
    assert_eq!(test.get("node/1").status, 200);
    assert_eq!((read(&[site]), read(&[("Origin", "null")])), (401, 401), "a page open in the browser of this computer");
    let port = test.server.port();
    let (here, renamed) = (format!("http://localhost:{port}"), format!("site.example:{port}"));
    assert_eq!((read(&[("Origin", &here)]), read(&[("Host", &renamed), ("Origin", &format!("http://{renamed}"))])), (200, 401), "a site whose name leads here");
    assert_eq!((read(&[("Host", "localhost")]), read(&[("Host", "[::1]:80")]), read(&[("Host", "127.0.0.1.site.example")])), (200, 200, 401));
    assert_eq!((read(&[("X-Forwarded-For", "8.8.8.8")]), read(&[("Forwarded", "for=8.8.8.8")])), (401, 401), "a relay on this computer");
    let key = server::create_key(&test.world, alice).unwrap();
    let reply = test.send("GET", &format!("/k/{key}/api/0.6/node/1"), &[site], "");
    assert_eq!((reply.status, reply.header("access-control-allow-origin"), reply.header("access-control-allow-credentials")), (200, Some("*"), None));
    assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
    let asked = test.send("OPTIONS", "/api/0.6/changeset/1/upload", &[site, ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "authorization,content-type")], "");
    assert_eq!((asked.status, asked.header("access-control-allow-headers")), (200, Some("authorization,content-type")));
    // the login page is not for scripts
    assert_eq!(test.send("GET", &josm_address(&[]), &[site], "").header("access-control-allow-origin"), None);
}

#[test]
fn rosm_logs_in() {
    let test = start();
    let rosm = api::Server::local(&test.server.address());
    let token = log_in_with_rosm(&test);
    assert_eq!(api::user_name(&rosm, &token).unwrap(), "Zoé <z>");
    assert_eq!(api::download(&rosm, Some(&token), [3.86, 43.59, 3.88, 43.61]).unwrap().ways.len(), 1);
    // also from elsewhere, where reading needs it
    let bearer = format!("Bearer {token}");
    assert_eq!((test.status("/api/0.6/node/1", &[ELSEWHERE, ("Authorization", &bearer)]), test.status("/api/0.6/node/1", &[ELSEWHERE])), (200, 401));
    assert_eq!(test.status(&format!("/k/{token}/api/0.6/node/1"), &[]), 403, "a token is not a personal address");
    let visitors = format!("{:?}", test.server.visitors());
    assert!(visitors.contains("casing") && !visitors.contains(&token), "{visitors}");
    assert_eq!(test.post("/oauth2/revoke", &[], &[("token", &token)]).status, 200);
    assert!(api::user_name(&rosm, &token).is_err());
    assert_eq!(test.post("/oauth2/revoke", &[], &[("token", "unknown")]).status, 200);
}

#[test]
fn josm_logs_in_with_a_password() {
    let test = start();
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    // from another computer: no button for the owner
    let opened = test.send("GET", &josm_address(&[]), &[ELSEWHERE], "");
    assert!(!opened.text().contains("name=\"owner\"") && opened.text().contains("Log in to Bréval &amp; co") && opened.text().contains("JOSM will be able"), "{}", opened.text());
    let policy = opened.header("content-security-policy").unwrap();
    assert!(policy.contains("frame-ancestors 'none'") && policy.contains(&format!("form-action 'self' {JOSM_REDIRECT};")), "{policy}");
    assert_eq!((opened.header("x-frame-options"), opened.header("cache-control")), (Some("DENY"), Some("private, no-store")));
    let wrong = test.post("/oauth2/authorize", &[ELSEWHERE], &[("page", &page_of(&opened)), ("name", "alice\"><b>"), ("proof", "x")]);
    assert!(wrong.text().contains("Wrong name or password.") && wrong.text().contains("value=\"alice&quot;&gt;&lt;b&gt;\""), "{}", wrong.text());
    let page = page_of(&wrong);
    let right = proof(&test, "alice", PASSWORD, &page);
    let fields = [("page", page.as_str()), ("name", " alice "), ("proof", right.as_str())];
    let done = test.post("/oauth2/authorize", &[ELSEWHERE], &fields);
    assert_eq!(sent_back(&done, JOSM_REDIRECT, "state").as_deref(), Some("a state&more"));
    let code = sent_back(&done, JOSM_REDIRECT, "code").unwrap();
    assert_eq!(test.post("/oauth2/authorize", &[ELSEWHERE], &fields).status, 400, "a page works once");
    // what someone who listens could send again, on a page of their own; and a password is no proof
    for proof in [&right, PASSWORD] {
        let page = page_of(&test.send("GET", &josm_address(&[]), &[ELSEWHERE], ""));
        let again = test.post("/oauth2/authorize", &[ELSEWHERE], &[("page", &page), ("name", "alice"), ("proof", proof), ("password", PASSWORD)]);
        assert!(again.text().contains("Wrong name or password."));
    }
    let salt = |name: &str| test.post("/oauth2/salt", &[ELSEWHERE], &[("name", name)]).text().to_string();
    assert!(salt("nobody") == salt("Nobody") && salt("nobody").len() == salt("alice").len() && salt("alice") != salt("nobody"));

    let answered = test.post("/oauth2/token", &[ELSEWHERE], &trade(&code, &[]));
    let json = answered.json();
    assert_eq!((answered.status, json["token_type"].as_str(), json["scope"].as_str()), (200, Some("Bearer"), Some("read_gpx write_gpx read_prefs write_prefs write_api write_notes")));
    let bearer = format!("Bearer {}", json["access_token"].as_str().unwrap());
    assert_eq!(test.whoami("/api/0.6", &[ELSEWHERE, ("Authorization", &bearer)]), Ok("alice".into()));
    let again = test.post("/oauth2/token", &[], &trade(&code, &[]));
    assert_eq!((again.status, again.json()["error"].as_str()), (400, Some("invalid_grant")), "a code works once");

    let mut edit = test.world.write().unwrap();
    edit.set_disabled(alice, true).unwrap();
    edit.commit().unwrap();
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &bearer)]), Err(401));
}

#[test]
fn over_the_internet_personal_addresses_do_not_work() {
    let test = start_with(Options { reach: Reach::Internet, ..Default::default() });
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let key = server::create_key(&test.world, alice).unwrap();
    assert_eq!(test.status(&format!("/k/{key}/api/0.6/node/1"), &[]), 403);
    let page = page_of(&test.send("GET", &josm_address(&[]), &[ELSEWHERE], ""));
    let proof = proof(&test, "alice", PASSWORD, &page);
    let code = sent_back(&test.post("/oauth2/authorize", &[ELSEWHERE], &[("page", &page), ("name", "alice"), ("proof", &proof)]), JOSM_REDIRECT, "code").unwrap();
    let token = test.post("/oauth2/token", &[ELSEWHERE], &trade(&code, &[])).json()["access_token"].as_str().unwrap().to_string();
    assert_eq!(test.whoami("/api/0.6", &[ELSEWHERE, ("Authorization", &format!("Bearer {token}"))]), Ok("alice".into()));
}

#[test]
fn a_code_is_only_for_who_asked() {
    let test = start();
    let new_code = |address: &str| {
        let page = page_of(&test.send("GET", address, &[], ""));
        sent_back(&test.post("/oauth2/authorize", &[], &[("page", &page), ("owner", "1")]), JOSM_REDIRECT, "code").unwrap()
    };
    for change in [("code_verifier", "x"), ("client_id", "local"), ("redirect_uri", "http://127.0.0.1:8111/other"), ("code", "x")] {
        let code = new_code(&josm_address(&[]));
        assert_eq!(test.post("/oauth2/token", &[], &trade(&code, &[change])).json()["error"], "invalid_grant", "{change:?}");
        if change.0 != "code" {
            assert_eq!(test.post("/oauth2/token", &[], &trade(&code, &[])).status, 400, "a wrong try spends the code");
        }
    }
    // a new password cancels what was started before it
    let code = new_code(&josm_address(&[]));
    server::set_password(&test.world, OWNER, PASSWORD).unwrap();
    assert_eq!(test.post("/oauth2/token", &[], &trade(&code, &[])).status, 400);
}

#[test]
fn older_editors_find_the_login_too() {
    let test = start();
    let json = test.send("GET", "/.well-known/oauth-authorization-server", &[ELSEWHERE], "").json();
    assert_eq!((json["issuer"].as_str(), json["token_endpoint"].as_str()), (Some("http://world.example:8080"), Some("http://world.example:8080/oauth2/token")));
    // under the address of the API, and parameters in the address
    let page = page_of(&test.send("GET", &josm_address(&[]).replace("/oauth2/", "/api/"), &[], ""));
    let code = sent_back(&test.post("/api/authorize", &[], &[("page", &page), ("owner", "1")]), JOSM_REDIRECT, "code").unwrap();
    let query = form_urlencoded::Serializer::new(String::new()).extend_pairs(trade(&code, &[])).finish();
    assert_eq!(test.send("POST", &format!("/api/token?{query}"), &[], "").status, 200);
    assert_eq!(test.send("GET", &format!("/oauth2/token?{query}"), &[], "").status, 405);
    // what JOSM really sends to a server it does not know: no client id, neither time
    let page = page_of(&test.send("GET", &josm_address(&[("client_id", "")]).replace("/oauth2/", "/api/"), &[], ""));
    let code = sent_back(&test.post("/api/authorize", &[], &[("page", &page), ("owner", "1")]), JOSM_REDIRECT, "code").unwrap();
    let token = test.post("/api/token", &[], &trade(&code, &[("client_id", "")])).json()["access_token"].as_str().unwrap().to_string();
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &format!("Bearer {token}"))]), Ok("Zoé <z>".into()));
    assert_eq!(test.send("GET", &josm_address(&[("client_id", ""), ("redirect_uri", "http://127.0.0.1:8113/oauth/callback")]), &[], "").status, 400, "only to JOSM's own address");
}

#[test]
fn the_login_page_cannot_be_abused() {
    let test = start();
    let open = |changes: &[(&str, &str)]| test.send("GET", &josm_address(changes), &[], "");
    // an address that is not the program's is never used, not even to say no
    for change in [("redirect_uri", "http://127.0.0.1:8111/oauth_authorization/"), ("redirect_uri", "https://site.example/"), ("client_id", "local")] {
        let reply = open(&[change]);
        assert_eq!((reply.status, reply.header("location")), (400, None), "{change:?}");
    }
    // a program nobody knows, as long as it listens on the computer of its user
    let other = |redirect: &str| open(&[("client_id", "<other>"), ("redirect_uri", redirect)]);
    for redirect in ["https://127.0.0.1:80/", "http://127.0.0.1.site.example:80/", "http://127.0.0.1:80@site.example/", "http://127.0.0.1:80", "http://127.0.0.1:/", "http://127.0.0.1:99999/", "http://127.0.0.1:80/;script-src", "http://127.0.0.1:80/a b", "http://127.0.0.1:80/?a", "other://back/"] {
        assert_eq!(other(redirect).status, 400, "{redirect}");
    }
    assert_eq!(open(&[("client_id", &"x".repeat(65)), ("redirect_uri", "http://127.0.0.1:80/")]).status, 400);
    let redirect = "http://localhost:4000/back";
    let opened = other(redirect);
    assert!(opened.text().contains("&lt;other&gt; will be able"));
    let code = sent_back(&test.post("/oauth2/authorize", &[], &[("page", &page_of(&opened)), ("owner", "1")]), redirect, "code").unwrap();
    assert_eq!(test.post("/oauth2/token", &[], &trade(&code, &[("client_id", "<other>"), ("redirect_uri", redirect)])).status, 200);
    for (change, error) in [(("response_type", "token"), "unsupported_response_type"), (("code_challenge_method", "plain"), "invalid_request"), (("code_challenge", ""), "invalid_request")] {
        assert_eq!(sent_back(&open(&[change]), JOSM_REDIRECT, "error").as_deref(), Some(error));
    }
    let post = |headers: &[(&str, &str)], fields: &[(&str, &str)]| test.post("/oauth2/authorize", headers, fields);
    let page = page_of(&open(&[]));
    assert_eq!(post(&[("Origin", "https://site.example")], &[("page", &page), ("owner", "1")]).status, 400, "sent by another site");
    assert_eq!(post(&[], &[("owner", "1")]).status, 400, "without having opened the page");
    let page = page_of(&open(&[]));
    assert_eq!(post(&[ELSEWHERE], &[("page", &page), ("owner", "1")]).status, 400, "the owner's button is only for this computer");
    // only for an owner without a password
    let alice = test.add("alice", Role::Editor, None).to_string();
    assert_eq!(post(&[], &[("page", &page_of(&open(&[]))), ("owner", &alice)]).status, 400);
    let refused = post(&[], &[("page", &page_of(&open(&[]))), ("refuse", "1")]);
    assert_eq!(sent_back(&refused, JOSM_REDIRECT, "error").as_deref(), Some("access_denied"));
    let page = page_of(&open(&[]));
    server::set_password(&test.world, OWNER, PASSWORD).unwrap();
    assert_eq!(post(&[], &[("page", &page), ("owner", "1")]).status, 400);
    assert!(!open(&[]).text().contains("name=\"owner\""));
}

#[test]
fn visits_are_written_once_in_a_while() {
    let test = start();
    let last_visit = || test.world.read().unwrap().user(OWNER).unwrap().unwrap().last_visit;
    assert_eq!(last_visit(), None);
    let owner = test.login("Zoé <z>");
    assert_eq!(test.whoami("/api/0.6", &[("Authorization", &owner)]), Ok("Zoé <z>".into()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while last_visit().is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let first = last_visit().expect("written after the answer");
    test.whoami("/api/0.6", &[("Authorization", &owner)]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(last_visit(), Some(first));
    assert_eq!(Options::default().reach, Reach::ThisComputer, "open to others only when asked");
}

#[test]
fn requests_are_logged_without_their_secrets() {
    let (test, _tiles) = start_with_map(Options::default(), |_| ());
    let alice = test.add("alice", Role::Editor, Some(PASSWORD));
    let key = server::create_key(&test.world, alice).unwrap();
    let agent = |name: &'static str| ("User-Agent", name);
    test.send("GET", "/api/0.6/user/details?token=secret", &[agent("JOSM/1.5 (x)"), ("Authorization", &test.login("alice"))], "");
    test.send("GET", &format!("/k/{key}"), &[agent("curl")], "");
    test.send("GET", &format!("/k/{key}/api/capabilities"), &[agent("curl")], "");
    test.send("GET", "/api/0.6/user/details", &[agent("curl"), BASIC], "");
    for x in 0..3 {
        test.send("GET", &format!("/tiles/atlas/3/{x}/0.png"), &[agent("QGIS")], "");
    }
    let requests = test.server.requests();
    let told: Vec<_> = requests.iter().map(|request| (request.program.as_str(), request.user.as_deref(), request.path.as_str(), request.status, request.count)).collect();
    assert_eq!(
        told,
        [("QGIS", None, "tiles", 200, 3), ("curl", None, "/api/0.6/user/details", 401, 1), ("curl", Some("alice"), "/api/capabilities", 200, 1), ("curl", None, "/k/…", 308, 1), ("JOSM", Some("alice"), "/api/0.6/user/details", 200, 1)]
    );
    for _ in 0..1000 {
        test.send("GET", "/api/capabilities", &[], "");
    }
    assert_eq!(test.server.requests().len(), 1000);
}
