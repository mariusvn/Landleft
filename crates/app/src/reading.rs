//! What a tool reads of the world when it takes too long for the window's thread.

use std::sync::mpsc::{channel, Receiver};
use std::thread::JoinHandle;

/// Dropped, it waits for its thread: the file of a world is only closed once nobody reads it.
pub struct Reading<T> {
    result: Option<Receiver<T>>,
    thread: Option<JoinHandle<()>>,
}

impl<T> Default for Reading<T> {
    fn default() -> Reading<T> {
        Reading { result: None, thread: None }
    }
}

impl<T: Send + 'static> Reading<T> {
    /// The window draws itself again once it is done.
    pub fn start(ctx: &egui::Context, read: impl FnOnce() -> T + Send + 'static) -> Reading<T> {
        let ((sender, result), ctx) = (channel(), ctx.clone());
        let thread = std::thread::spawn(move || {
            let _ = sender.send(read());
            ctx.request_repaint();
        });
        Reading { result: Some(result), thread: Some(thread) }
    }

    /// For what does not read the world: nobody waits for it when it is dropped.
    pub fn left_alone(mut self) -> Reading<T> {
        self.thread = None;
        self
    }

    pub fn is_running(&self) -> bool {
        self.result.is_some()
    }

    /// Its result as soon as there is one, for whoever cannot go on without it.
    pub fn wait(mut self) -> Option<T> {
        self.result.take()?.recv().ok()
    }

    /// Its result, once.
    pub fn finished(&mut self) -> Option<T> {
        match self.result.as_ref()?.try_recv() {
            Ok(result) => {
                self.result = None;
                Some(result)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            // a panic, which has already been written to the log
            Err(_) => {
                self.result = None;
                None
            }
        }
    }
}

impl<T> Drop for Reading<T> {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
