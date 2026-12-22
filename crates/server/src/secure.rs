//! HTTPS, with a certificate and a key given by the user.

use crate::StartError;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

/// Given to a program to agree on its keys.
const GREETING: Duration = Duration::from_secs(10);
/// Programs greeted at once; the others wait to be let in.
const GREETED: usize = 256;

/// Who the server is, to the programs that check it.
#[derive(Clone)]
pub struct Certificate(Arc<rustls::ServerConfig>);

impl Certificate {
    /// PEM files, as all authorities give them. `chain`: the certificate of the server first, then those that vouch for it.
    pub fn read(chain: &Path, key: &Path) -> Result<Certificate, String> {
        let explain = |path: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let certificates = CertificateDer::pem_file_iter(chain).and_then(Iterator::collect::<Result<Vec<_>, _>>).map_err(|e| explain(chain, &e))?;
        let secret = PrivateKeyDer::from_pem_file(key).map_err(|e| explain(key, &e))?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .and_then(|builder| builder.with_no_client_auth().with_single_cert(certificates, secret))
            .map_err(|e| explain(chain, &e))?;
        Ok(Certificate(Arc::new(config)))
    }
}

/// Gives the connections that have agreed on their keys. The others do not hold up those behind them.
pub struct SecureListener {
    address: SocketAddr,
    ready: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
}

impl SecureListener {
    /// In a runtime. Stops listening once dropped.
    pub fn new(listener: TcpListener, certificate: Certificate) -> Result<SecureListener, StartError> {
        let address = listener.local_addr().map_err(StartError::Io)?;
        let (give, ready) = mpsc::channel(16);
        let (acceptor, places) = (TlsAcceptor::from(certificate.0), Arc::new(Semaphore::new(GREETED)));
        tokio::spawn(async move {
            loop {
                let Ok(place) = places.clone().acquire_owned().await else { return };
                // axum's own waits after an error, such as too many open files
                let (stream, peer) = tokio::select! {
                    accepted = accept(&listener) => accepted,
                    _ = give.closed() => return,
                };
                let (acceptor, give) = (acceptor.clone(), give.clone());
                tokio::spawn(async move {
                    let _place = place;
                    match tokio::time::timeout(GREETING, acceptor.accept(stream)).await {
                        Ok(Ok(stream)) => drop(give.send((stream, peer)).await),
                        Ok(Err(e)) => log::debug!("{peer}: {e}"),
                        Err(_) => log::debug!("{peer}: says nothing"),
                    }
                });
            }
        });
        Ok(SecureListener { address, ready })
    }
}

async fn accept(listener: &TcpListener) -> (TcpStream, SocketAddr) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let _ = stream.set_nodelay(true);
                return (stream, peer);
            }
            Err(e) => {
                log::warn!("a connection was lost: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

impl axum::serve::Listener for SecureListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(connection) => connection,
            // the runtime is ending
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.address)
    }
}
