//! What an export does on a thread of its own: its estimate while the dialog is open, then the export itself.

use super::{Estimate, Order};
use egui::Context;
use i18n::tr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Known {
    estimate: Mutex<(Estimate, Option<String>)>,
    is_stopped: AtomicBool,
}

/// Dropped or stopped, it ends at its next block.
pub struct Estimating {
    pub order: Order,
    known: Arc<Known>,
    thread: JoinHandle<()>,
}

impl Estimating {
    pub fn start(order: Order, ctx: &Context) -> Estimating {
        let known = Arc::new(Known::default());
        let thread = std::thread::spawn({
            let (order, known, ctx) = (order.clone(), known.clone(), ctx.clone());
            move || {
                let result = (order.choices.kind().estimate)(&order, &mut |estimate| {
                    lock(&known.estimate).0 = estimate;
                    ctx.request_repaint();
                    !known.is_stopped.load(Ordering::Relaxed)
                });
                lock(&known.estimate).1 = result.err();
                ctx.request_repaint();
            }
        });
        Estimating { order, known, thread }
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Asks it to stop; true once it has.
    pub fn is_stopped(&self) -> bool {
        self.known.is_stopped.store(true, Ordering::Relaxed);
        self.is_finished()
    }

    /// What is known, whether more may come, and what went wrong.
    pub fn latest(&self) -> (Estimate, bool, Option<String>) {
        let (estimate, failure) = lock(&self.known.estimate).clone();
        (estimate, !self.is_finished(), failure)
    }
}

impl Drop for Estimating {
    fn drop(&mut self) {
        self.known.is_stopped.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Shared {
    done: Mutex<f32>,
    is_cancelled: AtomicBool,
}

pub struct Task {
    file_name: String,
    started: Instant,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Result<String, String>>>,
}

impl Task {
    /// `work` makes `path`, with its progress as `Kind::run` tells it, and gives a line for the status bar.
    pub fn start(path: PathBuf, ctx: &Context, work: impl FnOnce(&mut dyn FnMut(f32) -> bool) -> Result<String, String> + Send + 'static) -> Task {
        let shared = Arc::new(Shared::default());
        let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let thread = std::thread::spawn({
            let (shared, ctx) = (shared.clone(), ctx.clone());
            move || {
                let result = work(&mut |done| {
                    *lock(&shared.done) = done;
                    !shared.is_cancelled.load(Ordering::Relaxed)
                });
                // the world may be closed since: `work` is gone, and its file is free when this is told
                ctx.request_repaint();
                result.map(|message| format!("{message}: {}", path.display()))
            }
        });
        Task { file_name, started: Instant::now(), shared, thread: Some(thread) }
    }

    /// Its result, once.
    pub fn finished(&mut self, ctx: &Context) -> Option<Result<String, String>> {
        if self.thread.as_ref().is_some_and(|thread| !thread.is_finished()) {
            ctx.request_repaint_after(Duration::from_millis(250));
            return None;
        }
        // a panic has already been written to the log
        self.thread.take().map(|thread| thread.join().unwrap_or_else(|_| Err(tr!("{file}: an unexpected error", file = self.file_name))))
    }

    pub fn cancel(&self) {
        self.shared.is_cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.shared.is_cancelled.load(Ordering::Relaxed)
    }

    /// From 0 to 1.
    pub fn done(&self) -> f32 {
        *lock(&self.shared.done)
    }

    /// None until it can be told.
    pub fn seconds_left(&self) -> Option<f64> {
        let done = self.done() as f64;
        (done > 0.01).then(|| self.started.elapsed().as_secs_f64() * (1.0 - done) / done)
    }

    pub fn describe(&self) -> String {
        tr!("Exporting {file}: {percent} %", file = self.file_name, percent = (self.done() * 100.0) as u32)
    }
}

/// The window may only close once what is half written is taken away.
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
