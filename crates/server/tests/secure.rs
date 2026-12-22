//! HTTPS, with a certificate made for the test.

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use server::{Certificate, Extras, Options, Server};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;
use store::{Base, NewWorld, World};

#[test]
fn only_https_is_spoken_with_a_certificate() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    std::fs::write(at("chain.pem"), made.cert.pem()).unwrap();
    std::fs::write(at("key.pem"), made.signing_key.serialize_pem()).unwrap();
    let of_another = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    std::fs::write(at("other.pem"), of_another.signing_key.serialize_pem()).unwrap();
    for (chain, key) in [("absent.pem", "key.pem"), ("chain.pem", "absent.pem"), ("key.pem", "key.pem"), ("chain.pem", "chain.pem"), ("chain.pem", "other.pem")] {
        assert!(Certificate::read(&at(chain), &at(key)).is_err(), "{chain} {key}");
    }

    let world = Arc::new(World::create(&at("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap());
    let certificate = Certificate::read(&at("chain.pem"), &at("key.pem")).unwrap();
    let server = Server::start_with(world, Options { port: 0, ..Default::default() }, Extras { certificate: Some(certificate), ..Default::default() }).unwrap();
    assert_eq!(server.address(), format!("https://127.0.0.1:{}", server.port()));
    let connect = || {
        let stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
    };
    // someone who says nothing does not hold up the others
    let _silent = connect();
    let mut known = RootCertStore::empty();
    known.add(made.cert.der().clone()).unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().unwrap().with_root_certificates(known).with_no_client_auth();
    let ask = |path: &str| {
        let session = ClientConnection::new(Arc::new(config.clone()), ServerName::try_from("127.0.0.1").unwrap()).unwrap();
        let mut stream = StreamOwned::new(session, connect());
        write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", server.port()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    };
    let answer = ask("/api/capabilities");
    assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("<osm"), "{answer}");
    assert!(ask("/.well-known/oauth-authorization-server").contains(&format!("\"issuer\":\"https://127.0.0.1:{}\"", server.port())));

    let mut plain = connect();
    plain.write_all(b"GET /api/capabilities HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    let _ = plain.read_to_end(&mut answer);
    assert!(!answer.starts_with(b"HTTP"));
}
