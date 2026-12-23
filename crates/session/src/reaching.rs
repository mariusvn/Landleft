//! How a guest reaches a host: one HTTP request for each connection, on the port of the host's server.

use crate::guests::{protocol, LineKind, LINE, RECEIVED, SITTING, WORLD};
use crate::lock;
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// A longer head is not that of a landleft.
const LONGEST_HEAD: usize = 16 * 1024;

/// Where the server of a host is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Address {
    pub host: String,
    pub port: u16,
    pub is_secure: bool,
}

impl Address {
    /// As it is pasted: "http://192.168.1.7:8080", "192.168.1.7:8080", "world.example.org". None: this is not an address.
    pub fn parse(text: &str) -> Option<Address> {
        let text = text.trim();
        let (scheme, rest) = text.split_once("://").map_or((None, text), |(scheme, rest)| (Some(scheme.to_ascii_lowercase()), rest));
        let (is_secure, usual_port) = match scheme.as_deref() {
            None => (false, 8080),
            Some("http") => (false, 80),
            Some("https") => (true, 443),
            Some(_) => return None,
        };
        let place = rest.split(['/', '?', '#']).next()?;
        let (host, port) = match place.strip_prefix('[') {
            // IPv6
            Some(rest) => {
                let (host, port) = rest.split_once(']')?;
                (host, if port.is_empty() { None } else { Some(port.strip_prefix(':')?) })
            }
            None => place.split_once(':').map_or((place, None), |(host, port)| (host, Some(port))),
        };
        let port = port.map_or(Some(usual_port), |port| port.parse().ok().filter(|&port| port != 0))?;
        let is_host = !host.is_empty() && host.chars().all(|c| c.is_alphanumeric() || ".-_:".contains(c));
        is_host.then(|| Address { host: host.to_string(), port, is_secure })
    }
}

impl Address {
    /// As a request names it.
    pub(crate) fn place(&self) -> String {
        if self.host.contains(':') { format!("[{}]:{}", self.host, self.port) } else { format!("{}:{}", self.host, self.port) }
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}://{}", if self.is_secure { "https" } else { "http" }, self.place())
    }
}

/// Why a host does not let this window in. Trying again changes nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refused {
    /// The version of landleft the host has.
    OtherVersion(String),
    /// The versions are the same, and the host was not told: something on the way only lets web pages through.
    RelayOnTheWay,
    /// The login is no longer valid.
    NotLoggedIn,
    /// Another world is served there now.
    OtherWorld,
    /// The account has as many as the host lets in, and all of them are there.
    TooManyWindows,
    /// No world that can be joined, or not a landleft: what it answered.
    NotThere(String),
}

#[derive(Debug)]
pub(crate) enum NotLetIn {
    /// Nobody answers for now.
    Unreachable(io::Error),
    Refused(Refused),
    /// The sitting asked for is no longer there, for Bulk; Live is only told so when the account has too many of them.
    Over,
}

pub(crate) struct Opened<S> {
    pub stream: S,
    pub sitting: String,
    /// What the host has of the line.
    pub received: u64,
}

/// Opens a connection. Another one is made in memory for tests.
pub(crate) trait Dial: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    /// `again`: the sitting there was, and what was received of the line.
    fn dial(&self, kind: LineKind, again: Option<(String, u64)>, token: String) -> impl Future<Output = Result<Opened<Self::Stream>, NotLetIn>> + Send;
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for S {}

pub(crate) struct Door {
    address: Address,
    tls: Option<TlsConnector>,
    /// Known from the first answer at the latest: what waits for one world must not go to another.
    world: Mutex<Option<String>>,
}

impl Door {
    pub fn new(address: Address, world: Option<String>) -> Door {
        let tls = address.is_secure.then(|| {
            let known = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider())).with_safe_default_protocol_versions();
            TlsConnector::from(Arc::new(config.expect("the provider has them").with_root_certificates(known).with_no_client_auth()))
        });
        Door { address, tls, world: Mutex::new(world) }
    }

    pub async fn connect(&self) -> io::Result<Box<dyn Stream>> {
        let stream = TcpStream::connect((self.address.host.as_str(), self.address.port)).await?;
        stream.set_nodelay(true)?;
        let Some(tls) = &self.tls else { return Ok(Box::new(stream)) };
        let name = ServerName::try_from(self.address.host.clone()).map_err(io::Error::other)?;
        Ok(Box::new(tls.connect(name, stream).await?))
    }
}

impl Dial for Door {
    type Stream = Box<dyn Stream>;

    async fn dial(&self, kind: LineKind, again: Option<(String, u64)>, token: String) -> Result<Opened<Box<dyn Stream>>, NotLetIn> {
        let mut stream = self.connect().await.map_err(NotLetIn::Unreachable)?;
        let place = self.address.place();
        let mut request = format!("GET /session HTTP/1.1\r\nHost: {place}\r\nUser-Agent: {0}\r\nConnection: Upgrade\r\nUpgrade: {0}\r\nAuthorization: Bearer {token}\r\n{LINE}: {1}\r\n", protocol(), kind.word());
        if let Some((sitting, received)) = again {
            request += &format!("{SITTING}: {sitting}\r\n{RECEIVED}: {received}\r\n");
        }
        if let Some(world) = &*lock(&self.world) {
            request += &format!("{WORLD}: {world}\r\n");
        }
        request += "\r\n";
        let answer = async {
            stream.write_all(request.as_bytes()).await?;
            stream.flush().await?;
            read_head(&mut stream).await
        };
        let head = answer.await.map_err(NotLetIn::Unreachable)?;
        if head.status != 101 {
            return Err(head.refusal());
        }
        let (Some(sitting), Some(received)) = (head.get(SITTING), head.get(RECEIVED).and_then(|received| received.parse().ok())) else {
            return Err(NotLetIn::Refused(Refused::NotThere(head.first_line.clone())));
        };
        if let Some(world) = head.get(WORLD) {
            lock(&self.world).get_or_insert_with(|| world.to_string());
        }
        Ok(Opened { sitting: sitting.to_string(), received, stream })
    }
}

struct Head {
    first_line: String,
    status: u16,
    /// Names in lower case.
    headers: Vec<(String, String)>,
}

/// Not a byte more: what follows is no longer HTTP.
async fn read_head(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Head> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() == LONGEST_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        bytes.push(stream.read_u8().await?);
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    let first_line = lines.next().unwrap_or_default().to_string();
    let status = first_line.strip_prefix("HTTP/1.").and_then(|rest| rest.split(' ').nth(1)?.parse().ok()).ok_or(io::ErrorKind::InvalidData)?;
    let headers = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string())).collect();
    Ok(Head { first_line, status, headers })
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|header| header.0 == name).map(|header| header.1.as_str())
    }

    fn refusal(&self) -> NotLetIn {
        NotLetIn::Refused(match self.status {
            426 => match self.get("upgrade").and_then(|theirs| theirs.strip_prefix("landleft/")) {
                Some(theirs) if protocol().strip_prefix("landleft/") == Some(theirs) => Refused::RelayOnTheWay,
                Some(theirs) => Refused::OtherVersion(theirs.to_string()),
                None => Refused::NotThere(self.first_line.clone()),
            },
            401 | 403 => Refused::NotLoggedIn,
            421 => Refused::OtherWorld,
            410 => return NotLetIn::Over,
            // it is stopping, or a relay does not reach it: another try may find it
            500.. => return NotLetIn::Unreachable(io::Error::other(self.first_line.clone())),
            _ => Refused::NotThere(self.first_line.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_as_they_are_pasted() {
        for (text, address) in [
            (" http://192.168.1.7:8080/ ", Some("http://192.168.1.7:8080")),
            ("192.168.1.7", Some("http://192.168.1.7:8080")),
            ("HTTPS://world.example.org/k/x?y", Some("https://world.example.org:443")),
            ("http://[2001:db8::1]:81", Some("http://[2001:db8::1]:81")),
            ("[::1]", Some("http://[::1]:8080")),
            ("", None),
            ("ftp://a", None),
            ("a:0", None),
            ("a:b", None),
            ("a b", None),
            ("a\r\nX: y", None),
        ] {
            assert_eq!(Address::parse(text).map(|address| address.to_string()).as_deref(), address, "{text:?}");
        }
    }
}
