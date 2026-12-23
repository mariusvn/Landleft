//! A bad line made in memory, for tests whose time is paused: whatever is connected through it shares its rate, waits for its delay, and
//! goes through its silences and cuts.

use crate::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{duplex, split, AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{sleep_until, Instant};

/// What a router carries at once, and what it keeps waiting.
const SEGMENT: usize = 1400;
const ROOM: usize = 64_000;
/// What a system keeps for a connection.
const SYSTEM: usize = 256 * 1024;

type Segment = (Vec<u8>, mpsc::UnboundedSender<(Instant, Vec<u8>)>);

pub struct BadLine {
    /// From the host, and to it.
    directions: [mpsc::Sender<Segment>; 2],
    silent_until: Arc<Mutex<Instant>>,
    cut_until: Mutex<Instant>,
    carrying: Mutex<JoinSet<()>>,
}

impl BadLine {
    /// `delay`: one way. In a runtime.
    pub fn new(delay: Duration, bytes_per_second: f64) -> BadLine {
        let silent_until = Arc::new(Mutex::new(Instant::now()));
        let directions = [(); 2].map(|()| {
            let (enter, waiting) = mpsc::channel(ROOM / SEGMENT);
            tokio::spawn(pass(waiting, delay, bytes_per_second, silent_until.clone()));
            enter
        });
        BadLine { directions, silent_until, cut_until: Mutex::new(Instant::now()), carrying: Mutex::new(JoinSet::new()) }
    }

    /// The end of the host, and that of the guest. None while the line is cut.
    pub fn connect(&self) -> Option<(DuplexStream, DuplexStream)> {
        if Instant::now() < *lock(&self.cut_until) {
            return None;
        }
        let ((host, near_host), (guest, near_guest)) = (duplex(SYSTEM), duplex(SYSTEM));
        let ((from_host, to_host), (from_guest, to_guest)) = (split(near_host), split(near_guest));
        let [down, up] = self.directions.clone();
        let mut carrying = lock(&self.carrying);
        carrying.spawn(carry(from_host, to_guest, down));
        carrying.spawn(carry(from_guest, to_host, up));
        Some((host, guest))
    }

    /// Nothing passes, and nobody is told. What was sent arrives afterwards.
    pub fn silence(&self, lasting: Duration) {
        *lock(&self.silent_until) = Instant::now() + lasting;
    }

    /// Every connection breaks, with what was on its way.
    pub fn cut(&self, lasting: Duration) {
        *lock(&self.cut_until) = Instant::now() + lasting;
        lock(&self.carrying).abort_all();
    }
}

/// All connections wait in the same queue, as in a router.
async fn pass(mut waiting: mpsc::Receiver<Segment>, delay: Duration, bytes_per_second: f64, silent_until: Arc<Mutex<Instant>>) {
    let mut free = Instant::now();
    while let Some((bytes, arrive)) = waiting.recv().await {
        // the clock goes by milliseconds: what is late by a few is caught up with
        if free + Duration::from_millis(20) < Instant::now() {
            free = Instant::now();
        }
        free += Duration::from_secs_f64(bytes.len() as f64 / bytes_per_second);
        sleep_until(free).await;
        loop {
            let until = *lock(&silent_until);
            if until <= Instant::now() {
                break;
            }
            sleep_until(until).await;
        }
        let _ = arrive.send((Instant::now() + delay, bytes));
    }
}

async fn carry(mut from: ReadHalf<DuplexStream>, mut to: WriteHalf<DuplexStream>, line: mpsc::Sender<Segment>) {
    let (arrive, mut arriving) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let entering = async move {
        let mut buffer = vec![0; SEGMENT];
        while let Ok(read @ 1..) = from.read(&mut buffer).await {
            if line.send((buffer[..read].to_vec(), arrive.clone())).await.is_err() {
                return;
            }
        }
    };
    let leaving = async move {
        while let Some((at, bytes)) = arriving.recv().await {
            sleep_until(at).await;
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = to.shutdown().await;
    };
    tokio::join!(entering, leaving);
}
