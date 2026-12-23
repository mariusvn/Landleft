//! Opened to the internet, against a router made up here: the real one is never asked.

use server::{Door, Extras, Options, Reach, Server, ShutBecause};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::{Base, NewWorld, World};

const ROOT: &str = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType><deviceList><device><deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType><deviceList><device><deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId><controlURL>/control</controlURL><eventSubURL>/events</eventSubURL><SCPDURL>/actions.xml</SCPDURL></service></serviceList></device></deviceList></device></deviceList></device></root>"#;

fn actions() -> String {
    let action = |name: &str, arguments: &[&str]| {
        let arguments: String = arguments.iter().map(|argument| format!("<argument><name>{argument}</name><direction>in</direction></argument>")).collect();
        format!("<action><name>{name}</name><argumentList>{arguments}</argumentList></action>")
    };
    let add = ["NewRemoteHost", "NewExternalPort", "NewProtocol", "NewInternalPort", "NewInternalClient", "NewEnabled", "NewPortMappingDescription", "NewLeaseDuration"];
    format!(r#"<?xml version="1.0"?><scpd xmlns="urn:schemas-upnp-org:service-1-0"><actionList>{}{}</actionList></scpd>"#, action("AddPortMapping", &add), action("DeletePortMapping", &add[..3]))
}

/// What is between two tags.
fn field(text: &str, name: &str) -> String {
    text.split_once(&format!("<{name}>")).and_then(|rest| rest.1.split_once(&format!("</{name}>"))).map_or(String::new(), |found| found.0.to_string())
}

/// A router with this address outside. `taken`: a port that somebody else has; `only_for_ever`: it knows no end to an opening.
/// Gives where it is asked, then each port opened ("open 8080 3600") or closed ("close 8080").
fn router(outside: &'static str, taken: u16, only_for_ever: bool) -> (SocketAddr, Receiver<String>) {
    let (web, search) = (TcpListener::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
    let (web_address, address) = (web.local_addr().unwrap(), search.local_addr().unwrap());
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let mut buffer = [0; 1500];
        while let Ok((_, from)) = search.recv_from(&mut buffer) {
            let answer = format!("HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nLOCATION: http://{web_address}/root.xml\r\n\r\n");
            let _ = search.send_to(answer.as_bytes(), from);
        }
    });
    std::thread::spawn(move || {
        for stream in web.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let head: Vec<String> = reader.by_ref().lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
            let length = head.iter().find_map(|line| line.to_lowercase().strip_prefix("content-length: ").and_then(|length| length.parse().ok())).unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let port = field(&body, "NewExternalPort");
            let done = |action: &str, inside: &str| ("200 OK", format!(r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><u:{action}Response xmlns:u="urn:schemas-upnp-org:service:WANIPConnection:1">{inside}</u:{action}Response></s:Body></s:Envelope>"#));
            let refused = |code: u16| ("500 Internal Server Error", format!(r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns="urn:schemas-upnp-org:control-1-0"><errorCode>{code}</errorCode><errorDescription>no</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"#));
            let (status, text) = if head[0].contains("/root.xml") {
                ("200 OK", ROOT.to_string())
            } else if head[0].contains("/actions.xml") {
                ("200 OK", actions())
            } else if body.contains("GetExternalIPAddress") {
                done("GetExternalIPAddress", &format!("<NewExternalIPAddress>{outside}</NewExternalIPAddress>"))
            } else if body.contains("DeletePortMapping") {
                let _ = tell.send(format!("close {port}"));
                done("DeletePortMapping", "")
            } else if port == taken.to_string() {
                refused(718)
            } else if only_for_ever && field(&body, "NewLeaseDuration") != "0" {
                refused(725)
            } else {
                let _ = tell.send(format!("open {port} {}", field(&body, "NewLeaseDuration")));
                done("AddPortMapping", "")
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        }
    });
    (address, told)
}

fn start(reach: Reach, router: Option<SocketAddr>) -> (tempfile::TempDir, Server) {
    let directory = tempfile::tempdir().unwrap();
    let world = Arc::new(World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Ocean, owner: "o" }).unwrap());
    (directory, Server::start_with(world, Options { port: 0, reach, ..Default::default() }, Extras { is_kept_local: true, router, ..Default::default() }).unwrap())
}

fn settled(server: &Server) -> Door {
    let start = Instant::now();
    loop {
        match server.door().unwrap() {
            Door::Opening => assert!(start.elapsed() < Duration::from_secs(20)),
            door => return door,
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_router_opens_with_the_server_and_closes_with_it() {
    let (address, told) = router("203.0.113.5", 0, false);
    let (_directory, server) = start(Reach::Internet, Some(address));
    let port = server.port();
    assert_eq!(settled(&server), Door::Open(format!("203.0.113.5:{port}").parse().unwrap()));
    assert_eq!(server.internet_address(), Some(format!("http://203.0.113.5:{port}")));
    assert!(server.network_address().is_some_and(|address| address.ends_with(&format!(":{port}"))));
    server.stop();
    assert_eq!(told.iter().take(2).collect::<Vec<_>>(), [format!("open {port} 3600"), format!("close {port}")]);
}

#[test]
fn a_router_with_ideas_of_its_own() {
    // the first port is somebody else's, and it only opens for ever
    let probe = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (address, told) = router("203.0.113.5", probe, true);
    let directory = tempfile::tempdir().unwrap();
    let world = Arc::new(World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Ocean, owner: "o" }).unwrap());
    let server = Server::start_with(world, Options { port: probe, reach: Reach::Internet, ..Default::default() }, Extras { is_kept_local: true, router: Some(address), ..Default::default() }).unwrap();
    assert_eq!(settled(&server), Door::Open(format!("203.0.113.5:{}", probe + 1).parse().unwrap()));
    server.stop();
    assert_eq!(told.iter().take(2).collect::<Vec<_>>(), [format!("open {} 0", probe + 1), format!("close {}", probe + 1)]);
}

#[test]
fn says_why_nobody_can_come_in() {
    let (address, told) = router("100.70.1.2", 0, false);
    let (_directory, server) = start(Reach::Internet, Some(address));
    assert_eq!(settled(&server), Door::Shut(ShutBecause::NoPublicAddress));
    assert_eq!(server.internet_address(), None);
    drop(server);
    assert!(told.try_recv().is_err(), "nothing was opened");
    // nobody there
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (_directory, server) = start(Reach::Internet, Some(silent.local_addr().unwrap()));
    assert_eq!(settled(&server), Door::Shut(ShutBecause::NoRouter));
    // not asked for
    let (_directory, server) = start(Reach::Network, Some(address));
    assert_eq!(server.door(), None);
}
