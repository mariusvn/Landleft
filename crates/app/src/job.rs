//! What takes too long for the window's thread: opening a world, filling a new one.

use crate::command;
use crate::open_world::{in_words, OpenWorld};
use i18n::tr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;
use store::Step;

#[derive(Clone)]
pub enum Task {
    Open,
    Create { name: String, base: store::Base },
    /// This file, into the world, made if it does not exist. The world must not be open elsewhere in the window.
    Import(PathBuf),
}

pub struct Done {
    pub world: OpenWorld,
    /// For the status bar.
    pub message: Option<String>,
}

#[derive(Default)]
struct Shared {
    progress: Mutex<Option<(Step, f32)>>,
    is_cancelled: AtomicBool,
}

pub struct Job {
    /// The world's file.
    pub path: PathBuf,
    /// What is being read or made, for the status bar.
    file_name: String,
    pub is_import: bool,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Result<Done, String>>>,
}

impl Job {
    /// `closing`: the world to close first, which also takes a moment.
    pub fn start(task: Task, path: PathBuf, closing: Option<OpenWorld>, ctx: &egui::Context) -> Job {
        let shared = Arc::new(Shared::default());
        let named = if let Task::Import(file) = &task { file } else { &path };
        let file_name = named.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let is_import = matches!(task, Task::Import(_));
        let thread = std::thread::spawn({
            let (shared, path, ctx) = (shared.clone(), path.clone(), ctx.clone());
            move || {
                drop(closing);
                let done = run(&task, &path, &shared, &ctx);
                ctx.request_repaint();
                done
            }
        });
        Job { path, file_name, is_import, shared, thread: Some(thread) }
    }

    /// Its result, once.
    pub fn finished(&mut self, ctx: &egui::Context) -> Option<Result<Done, String>> {
        if self.thread.as_ref().is_some_and(|thread| !thread.is_finished()) {
            ctx.request_repaint_after(Duration::from_millis(50));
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

    pub fn describe(&self) -> String {
        if !self.is_import {
            return tr!("Opening {file}…", file = self.file_name);
        }
        let progress = *self.shared.progress.lock().unwrap_or_else(PoisonError::into_inner);
        let (step, done) = progress.unwrap_or((Step::Reading, 0.0));
        tr!("Importing {file}: {step} {percent} %", file = self.file_name, step = command::step_name(step).to_lowercase(), percent = (done * 100.0) as u32)
    }
}

/// The window may only close once the file is.
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(task: &Task, path: &std::path::Path, shared: &Shared, ctx: &egui::Context) -> Result<Done, String> {
    let explain = |e: Box<dyn std::error::Error>| match e.downcast::<store::Error>() {
        Ok(e) => in_words(*e, path),
        Err(e) => e.to_string(),
    };
    let mut message = None;
    match task {
        Task::Open => {}
        Task::Create { name, base } => drop(command::create(path, Some(name.clone()), *base, None).map_err(explain)?),
        Task::Import(file) => {
            let report = command::fill(path, file, &mut |step, done| {
                *shared.progress.lock().unwrap_or_else(PoisonError::into_inner) = Some((step, done));
                !shared.is_cancelled.load(Ordering::Relaxed)
            });
            message = Some(command::imported(&report.map_err(explain)?));
        }
    }
    let world = OpenWorld::open(path, ctx)?;
    if world.claim.is_open_elsewhere {
        message.get_or_insert_with(|| tr!("{path} is also open in another landleft: each sees what the other changes", path = path.display()));
    }
    Ok(Done { world, message })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(mut job: Job, ctx: &egui::Context) -> Result<Done, String> {
        loop {
            if let Some(result) = job.finished(ctx) {
                return result;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn worlds_are_made_filled_and_left_clean() {
        let directory = tempfile::tempdir().unwrap();
        let (path, file) = (directory.path().join("w.landleft"), directory.path().join("one.osm"));
        let ctx = egui::Context::default();
        let start = |task: Task, closing: Option<OpenWorld>| Job::start(task, path.clone(), closing, &ctx);
        // a file that cannot be read leaves no world behind
        std::fs::write(&file, "<osm><node").unwrap();
        assert!(wait(start(Task::Import(file.clone()), None), &ctx).is_err() && !path.exists());
        // nor does one that is given up
        std::fs::write(&file, "<osm version='0.6'><node id='1' version='1' lat='1' lon='1'/></osm>").unwrap();
        let cancelled = Shared { is_cancelled: true.into(), ..Default::default() };
        assert_eq!(run(&Task::Import(file.clone()), &path, &cancelled, &ctx).err().unwrap(), "import cancelled");
        assert!(!path.exists());
        let create = || Task::Create { name: "Bréval".into(), base: store::Base::Land };
        let made = wait(start(create(), None), &ctx).ok().unwrap();
        assert_eq!((made.world.name.as_str(), made.world.base, made.world.content.is_empty), ("Bréval", store::Base::Land, true));
        assert!(wait(start(create(), None), &ctx).err().unwrap().contains("already exists"));
        // into the world that is open
        let filled = wait(start(Task::Import(file.clone()), Some(made.world)), &ctx).ok().unwrap();
        assert!(!filled.world.content.is_empty && filled.message.unwrap().contains('1'));
        drop(filled.world);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2, "the world and the imported file");
    }
}
