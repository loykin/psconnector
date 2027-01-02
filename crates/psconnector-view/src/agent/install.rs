//! An installation or update under way, for the panel to follow.
use std::sync::mpsc::{self, Receiver};

use super::{Provider, Stop};

pub(crate) enum Event {
    /// What it does now
    Doing(String),
    /// The version there is now, and whether it is new
    Done(Result<(String, bool), String>),
    Removed(Result<(), String>),
}

pub(crate) struct Job {
    pub events: Receiver<Event>,
    pub doing: String,
    stop: Stop,
}

impl Job {
    /// Installs the newest version, unless that is there.
    pub fn start(provider: Provider) -> Self {
        let (tx, events) = mpsc::channel();
        let stop = Stop::default();
        let job = Self { events, doing: "Starting…".into(), stop: stop.clone() };
        std::thread::spawn(move || {
            let doing = |text| drop(tx.send(Event::Doing(text)));
            let result = match provider.installs() {
                Some(i) => i.install(&doing, &stop),
                None => Err("There is nothing to install.".into()),
            };
            let _ = tx.send(Event::Done(result));
        });
        job
    }

    /// Takes it off this computer.
    pub fn remove(provider: Provider) -> Self {
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            let result = provider.installs().map_or(Ok(()), |i| i.remove());
            let _ = tx.send(Event::Removed(result));
        });
        Self { events, doing: "Removing…".into(), stop: Stop::default() }
    }

    #[cfg(test)]
    pub fn synthetic() -> (Self, mpsc::Sender<Event>) {
        let (tx, events) = mpsc::channel();
        (Self { events, doing: "Starting…".into(), stop: Stop::default() }, tx)
    }
}

/// Nobody waits for it any more.
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.now();
    }
}
