//! How a guest logs in: the browser shows the page of the host, as for rosm, and brings back a code that only this window can trade for a
//! token (OAuth 2.0 with PKCE). No password goes through this program.

use crate::reaching::{Address, Door};
use crate::scram::new_secret;
use base64::prelude::*;
use i18n::tr;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// As long as the page of the host works.
const PAGE_TIME: Duration = Duration::from_secs(10 * 60);
const TRADE_TIME: Duration = Duration::from_secs(15);
/// A browser may open a connection in advance and say nothing on it.
const PATIENCE: Duration = Duration::from_millis(500);
/// Bytes of a request of the browser, and of an answer of the host.
const LONGEST: usize = 64 * 1024;
/// Shown by the page as the program that asks. Any name is accepted from a program that listens on the computer of its user.
const CLIENT: &str = "landleft";
const PATH: &str = "/landleft";

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LoginFailure {
    Cancelled,
    /// By the person, in the browser.
    Refused,
    TooLate,
    Failed(String),
}

impl std::fmt::Display for LoginFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            LoginFailure::Cancelled => tr!("Cancelled"),
            LoginFailure::Refused => tr!("You refused in the browser"),
            LoginFailure::TooLate => tr!("Nobody logged in: the page of the browser is no longer valid"),
            LoginFailure::Failed(what) => what,
        })
    }
}

impl From<io::Error> for LoginFailure {
    fn from(e: io::Error) -> LoginFailure {
        log::warn!("logging in: {e}");
        LoginFailure::Failed(tr!("The connection failed. Try again, and ask the host whether the world is still open.").into())
    }
}

/// One login, from the page to the token.
pub struct Login {
    address: Address,
    listener: TcpListener,
    /// Where the browser brings the code.
    redirect: String,
    /// Only its hash is in the address of the page: whoever sees the code cannot use it.
    verifier: String,
    /// Only the page of this login repeats it.
    state: String,
}

impl Login {
    pub fn new(address: Address) -> io::Result<Login> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let redirect = format!("http://127.0.0.1:{}{PATH}", listener.local_addr()?.port());
        Ok(Login { address, listener, redirect, verifier: new_secret(), state: new_secret() })
    }

    /// The page to open in the browser.
    pub fn page(&self) -> String {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier));
        let (redirect, state) = (self.escaped_redirect(), &self.state);
        format!("{}/oauth2/authorize?response_type=code&client_id={CLIENT}&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&state={state}", self.address)
    }

    fn escaped_redirect(&self) -> String {
        self.redirect.replace(':', "%3A").replace('/', "%2F")
    }

    /// Waits for the person, then for the host: not for the window's thread.
    pub fn token(self, is_cancelled: &AtomicBool) -> Result<String, LoginFailure> {
        let start = Instant::now();
        let code = loop {
            if is_cancelled.load(Ordering::Relaxed) {
                return Err(LoginFailure::Cancelled);
            }
            if start.elapsed() > PAGE_TIME {
                return Err(LoginFailure::TooLate);
            }
            match self.listener.accept() {
                Ok((browser, _)) => {
                    if let Some(answer) = self.hear(browser).unwrap_or_default() {
                        break answer?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.into()),
            }
        };
        self.trade(&code)
    }

    fn hear(&self, mut browser: TcpStream) -> io::Result<Option<Result<String, LoginFailure>>> {
        browser.set_nonblocking(false)?;
        browser.set_read_timeout(Some(PATIENCE))?;
        let mut lines = BufReader::new(Read::take(&browser, LONGEST as u64));
        let mut first_line = String::new();
        lines.read_line(&mut first_line)?;
        // to its end: closed with something left to read, the connection would lose the answer
        let mut line = String::new();
        while lines.read_line(&mut line)? > 2 {
            line.clear();
        }
        let answer = self.brought(&first_line);
        let text = match answer {
            Some(Ok(_)) => tr!("You are logged in: go back to landleft."),
            Some(Err(_)) => tr!("You did not log in. You can close this page."),
            None => tr!("There is nothing here."),
        };
        let page = format!("<!doctype html><meta charset=\"utf-8\"><title>landleft</title><body style=\"font:16px system-ui,sans-serif;margin:15% auto;max-width:30em;text-align:center\">{text}");
        let status = if answer.is_some() { "200 OK" } else { "404 Not Found" };
        // the browser may already be gone: what it brought is what counts
        let _ = write!(browser, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        Ok(answer)
    }

    /// The code. None: this request does not come from the page of this login.
    fn brought(&self, first_line: &str) -> Option<Result<String, LoginFailure>> {
        let query = first_line.strip_prefix("GET ")?.split(' ').next()?.strip_prefix(PATH)?.strip_prefix('?')?;
        // all that a host gives is plain letters and digits
        let value = |name: &str| query.split('&').filter_map(|pair| pair.split_once('=')).find(|pair| pair.0 == name).map(|pair| pair.1);
        (value("state")? == self.state).then(|| value("code").map(str::to_string).ok_or(LoginFailure::Refused))
    }

    fn trade(&self, code: &str) -> Result<String, LoginFailure> {
        let form = format!("grant_type=authorization_code&code={code}&redirect_uri={}&client_id={CLIENT}&code_verifier={}", self.escaped_redirect(), self.verifier);
        let request = format!(
            "POST /oauth2/token HTTP/1.1\r\nHost: {}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n{form}",
            self.address.place(),
            form.len()
        );
        let ask = async {
            let mut host = Door::new(self.address.clone(), None).connect().await?;
            host.write_all(request.as_bytes()).await?;
            host.flush().await?;
            let mut answer = Vec::new();
            while answer.len() < LONGEST {
                let mut part = [0; 4096];
                let count = host.read(&mut part).await?;
                answer.extend_from_slice(&part[..count]);
                if let Some(token) = token_in(&answer) {
                    return Ok(token);
                }
                if count == 0 {
                    break;
                }
            }
            Err::<String, LoginFailure>(LoginFailure::Failed(tr!("the host did not accept the login").into()))
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let traded = runtime.block_on(async { tokio::time::timeout(TRADE_TIME, ask).await.unwrap_or_else(|_| Err(io::Error::from(io::ErrorKind::TimedOut).into())) });
        // a name that is still being looked for is not waited for
        runtime.shutdown_background();
        traded
    }
}

/// It goes into a header: only what a landleft gives is taken.
fn token_in(answer: &[u8]) -> Option<String> {
    let answer = String::from_utf8_lossy(answer);
    let (token, _) = answer.split_once("\"access_token\":")?.1.trim_start().strip_prefix('"')?.split_once('"')?;
    (!token.is_empty() && token.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))).then(|| token.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_of_this_login_brings_a_code() {
        let login = Login::new(Address::parse("192.168.1.7").unwrap()).unwrap();
        assert!(login.page().starts_with("http://192.168.1.7:8080/oauth2/authorize?"), "{}", login.page());
        let state = login.state.clone();
        let brought = |target: &str| login.brought(&format!("GET {target} HTTP/1.1\r\n"));
        assert_eq!(brought(&format!("/landleft?code=a-b_c&state={state}")), Some(Ok("a-b_c".into())));
        assert_eq!(brought(&format!("/landleft?error=access_denied&state={state}")), Some(Err(LoginFailure::Refused)));
        for other in ["/landleft?code=a&state=b".to_string(), "/landleft?code=a".into(), "/favicon.ico".into(), format!("/other?code=a&state={state}")] {
            assert_eq!(brought(&other), None, "{other}");
        }
    }

    #[test]
    fn a_token_is_read_once_it_is_whole() {
        assert_eq!(token_in(b"HTTP/1.1 200 OK\r\n\r\n{\"access_token\":\"abc-_9\",\"token_type\":\"Bearer\"}"), Some("abc-_9".into()));
        for other in ["{\"access_token\":\"abc", "{\"error\":\"invalid_grant\"}", "{\"access_token\": \"a\\r\\nb\"}", "{\"access_token\":\"\"}"] {
            assert_eq!(token_in(other.as_bytes()), None, "{other}");
        }
    }
}
