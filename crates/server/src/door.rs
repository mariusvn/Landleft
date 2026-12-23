//! The way in from the internet: asks the router to send a port here (UPnP), and to stop when the server does.

use igd_next::{search_gateway, AddPortError, Gateway, PortMappingProtocol::TCP, SearchError, SearchOptions};
use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// In seconds. The router closes it by itself after that, should this program end without a word.
const LEASE: u32 = 3600;
const RENEWED_EVERY: Duration = Duration::from_secs(LEASE as u64 / 3);
const SEARCH_TIME: Duration = Duration::from_secs(5);
/// Tried after the port of the server, when somebody else at home has it.
const OTHER_PORTS: u16 = 10;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Door {
    Opening,
    /// The address to give.
    Open(SocketAddr),
    Shut(ShutBecause),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ShutBecause {
    NoNetwork,
    /// None answers, or UPnP is off in its settings.
    NoRouter,
    /// The router has no address of its own on the internet: the operator shares one between several customers, or there is
    /// another router behind it.
    NoPublicAddress,
    /// Its words.
    Refused(String),
}

pub(crate) struct Doorman {
    door: Arc<Mutex<Door>>,
    /// Dropped to ask for the end.
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Doorman {
    /// `inside`: where the server is, on the network of the router. `router`: where to ask for it; None: everywhere.
    pub fn new(inside: Option<SocketAddr>, router: Option<SocketAddr>) -> Doorman {
        let door = Arc::new(Mutex::new(Door::Opening));
        let (stop, stopped) = channel::<()>();
        let thread = std::thread::spawn({
            let door = door.clone();
            move || {
                let say = |now: Door| *door.lock().unwrap_or_else(PoisonError::into_inner) = now;
                let Some(inside) = inside else { return say(Door::Shut(ShutBecause::NoNetwork)) };
                let mut held: Option<(Gateway, u16)> = None;
                loop {
                    // again each time: the router may have been changed, or given another address
                    match open(inside, router, held.as_ref().map(|held| held.1)) {
                        Ok((gateway, address)) => {
                            held = Some((gateway, address.port()));
                            say(Door::Open(address));
                        }
                        Err(because) => {
                            log::warn!("the router does not open: {because:?}");
                            say(Door::Shut(because));
                        }
                    }
                    if !matches!(stopped.recv_timeout(RENEWED_EVERY), Err(RecvTimeoutError::Timeout)) {
                        break;
                    }
                }
                if let Some((gateway, port)) = held
                    && let Err(e) = gateway.remove_port(TCP, port)
                {
                    log::warn!("the router keeps port {port} open: {e}");
                }
            }
        });
        Doorman { door, stop: Some(stop), thread: Some(thread) }
    }

    pub fn door(&self) -> Door {
        self.door.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Doorman {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open(inside: SocketAddr, router: Option<SocketAddr>, held: Option<u16>) -> Result<(Gateway, SocketAddr), ShutBecause> {
    let refused = |e: &dyn std::fmt::Display| ShutBecause::Refused(e.to_string());
    let mut search = SearchOptions::default();
    // the card that leads to the router, when there are several
    search.bind_addr = SocketAddr::new(router.map_or(inside.ip(), |router| router.ip()), 0);
    search.broadcast_address = router.unwrap_or(search.broadcast_address);
    // the one of the tests is on this computer, which is otherwise not believed
    search.allowed_gateway_ips = router.map(|router| router.ip()).into_iter().collect();
    search.timeout = Some(SEARCH_TIME);
    search.single_search_timeout = Some(SEARCH_TIME);
    let gateway = search_gateway(search).map_err(|e| match e {
        SearchError::NoResponseWithinTimeout | SearchError::IoError(_) => ShutBecause::NoRouter,
        e => refused(&e),
    })?;
    let outside = gateway.get_external_ip().map_err(|e| refused(&e))?;
    if !is_public(outside) {
        return Err(ShutBecause::NoPublicAddress);
    }
    let first = held.unwrap_or(inside.port());
    for port in (first..=u16::MAX).take(1 + OTHER_PORTS as usize) {
        let ask = |lease| gateway.add_port(TCP, port, inside, lease, "landleft");
        let answer = match ask(LEASE) {
            Err(AddPortError::OnlyPermanentLeasesSupported) => ask(0),
            answer => answer,
        };
        match answer {
            Ok(()) => return Ok((gateway, SocketAddr::new(outside, port))),
            Err(AddPortError::PortInUse) => {}
            Err(e) => return Err(refused(&e)),
        }
    }
    Err(refused(&AddPortError::PortInUse))
}

fn is_public(address: IpAddr) -> bool {
    match address {
        // 100.64.0.0/10: what operators give to customers who share one address (RFC 6598)
        IpAddr::V4(v4) => !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64),
        IpAddr::V6(v6) => !(v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_public_address() {
        for (address, expected) in [("82.64.1.2", true), ("192.168.1.1", false), ("10.0.0.4", false), ("100.64.0.1", false), ("100.127.255.254", false), ("100.128.0.1", true), ("0.0.0.0", false), ("fe80::1", false), ("2a01:e0a::1", true)] {
            assert_eq!(is_public(address.parse().unwrap()), expected, "{address}");
        }
    }
}
