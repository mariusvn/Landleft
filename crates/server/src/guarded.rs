//! What keeps a server open to others from being filled up: a limited number of connections, and none that stays idle.

use axum::serve::Listener;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{sleep, Instant, Sleep};

/// From other computers, all together. A browser opens about six.
pub const MOST_CONNECTIONS: usize = 512;
/// Without a byte in either direction. Longer than any answer takes to prepare; pages that wait for news get a sign more often.
pub const LONGEST_SILENCE: Duration = Duration::from_secs(5 * 60);

pub struct Guarded<L> {
    listener: L,
    places: Arc<Semaphore>,
    longest_silence: Duration,
}

impl<L> Guarded<L> {
    pub fn new(listener: L, most_connections: usize, longest_silence: Duration) -> Guarded<L> {
        Guarded { listener, places: Arc::new(Semaphore::new(most_connections)), longest_silence }
    }
}

impl<L: Listener<Addr = SocketAddr>> Listener for Guarded<L> {
    type Io = Watched<L::Io>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, SocketAddr) {
        loop {
            let (stream, peer) = self.listener.accept().await;
            // whoever sits at this computer always gets in
            let place = if peer.ip().is_loopback() { None } else { Some(self.places.clone().try_acquire_owned()) };
            match place.transpose() {
                Ok(place) => return (Watched { stream, _place: place, longest_silence: self.longest_silence, end: Box::pin(sleep(self.longest_silence)) }, peer),
                Err(_) => log::warn!("{peer}: too many connections, this one is closed"),
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

/// A connection that ends by itself once it is silent for too long.
pub struct Watched<S> {
    stream: S,
    _place: Option<OwnedSemaphorePermit>,
    longest_silence: Duration,
    end: Pin<Box<Sleep>>,
}

impl<S> Watched<S> {
    fn heard(&mut self) {
        self.end.as_mut().reset(Instant::now() + self.longest_silence);
    }

    /// `answer`, unless it has been awaited for too long.
    fn watch<T>(&mut self, context: &mut Context, answer: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if answer.is_ready() {
            self.heard();
            return answer;
        }
        ready!(self.end.as_mut().poll(context));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(mut self: Pin<&mut Self>, context: &mut Context, buffer: &mut ReadBuf) -> Poll<io::Result<()>> {
        let answer = Pin::new(&mut self.stream).poll_read(context, buffer);
        self.watch(context, answer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(mut self: Pin<&mut Self>, context: &mut Context, bytes: &[u8]) -> Poll<io::Result<usize>> {
        let answer = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.watch(context, answer)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, context: &mut Context, bytes: &[io::IoSlice]) -> Poll<io::Result<usize>> {
        let answer = Pin::new(&mut self.stream).poll_write_vectored(context, bytes);
        self.watch(context, answer)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream};

    /// Gives these connections, one after the other.
    struct Callers(VecDeque<(DuplexStream, SocketAddr)>);

    impl Listener for Callers {
        type Io = DuplexStream;
        type Addr = SocketAddr;

        async fn accept(&mut self) -> (DuplexStream, SocketAddr) {
            match self.0.pop_front() {
                Some(caller) => caller,
                None => std::future::pending().await,
            }
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(([127, 0, 0, 1], 1).into())
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn a_full_server_only_lets_this_computer_in() {
        runtime().block_on(async {
            let friend = |port| (duplex(8).0, SocketAddr::from(([192, 168, 1, 7], port)));
            let here = (duplex(8).0, SocketAddr::from(([127, 0, 0, 1], 9)));
            let mut server = Guarded::new(Callers([friend(1), friend(2), friend(3), here, friend(4), friend(5)].into()), 2, LONGEST_SILENCE);
            let (first, _) = server.accept().await;
            let (_second, _) = server.accept().await;
            // the third friend is sent away
            let (_here, peer) = server.accept().await;
            assert_eq!(peer.port(), 9);
            drop(first);
            let (_fourth, peer) = server.accept().await;
            assert_eq!(peer.port(), 4);
            assert!(tokio::time::timeout(Duration::from_millis(20), server.accept()).await.is_err(), "the place was taken again");
        });
    }

    #[test]
    fn silence_ends_a_connection_and_talking_does_not() {
        runtime().block_on(async {
            let (mut caller, stream) = duplex(64);
            let silence = Duration::from_millis(200);
            let mut server = Guarded::new(Callers([(stream, SocketAddr::from(([127, 0, 0, 1], 9)))].into()), 1, silence);
            let (mut stream, _) = server.accept().await;
            let start = Instant::now();
            for _ in 0..4 {
                tokio::time::sleep(silence / 2).await;
                caller.write_all(b"a").await.unwrap();
                assert_eq!(stream.read_u8().await.unwrap(), b'a');
            }
            assert!(start.elapsed() >= silence * 2);
            assert_eq!(stream.read_u8().await.unwrap_err().kind(), io::ErrorKind::TimedOut);
        });
    }
}
