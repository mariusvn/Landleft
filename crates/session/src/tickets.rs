use crate::lock;
use crate::scram::new_secret;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The oldest leaves when more than this are asked for.
const MOST_TICKETS: usize = 1_000;

/// Secrets that work once, for a short time, and what each stands for.
pub struct Tickets<T> {
    lifetime: Duration,
    issued: Mutex<Vec<(String, Instant, T)>>,
}

impl<T> Tickets<T> {
    pub fn new(lifetime: Duration) -> Tickets<T> {
        Tickets { lifetime, issued: Mutex::default() }
    }

    pub fn issue(&self, value: T) -> String {
        let secret = new_secret();
        let mut issued = lock(&self.issued);
        issued.retain(|ticket| ticket.1.elapsed() < self.lifetime);
        if issued.len() >= MOST_TICKETS {
            issued.remove(0);
        }
        issued.push((secret.clone(), Instant::now(), value));
        secret
    }

    pub fn take(&self, secret: &str) -> Option<T> {
        let mut issued = lock(&self.issued);
        let index = issued.iter().position(|ticket| ticket.0 == secret)?;
        let (_, since, value) = issued.remove(index);
        (since.elapsed() < self.lifetime).then_some(value)
    }
}
