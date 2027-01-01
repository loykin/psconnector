//! A sign-in or sign-out under way, for the panel to follow.
use std::sync::mpsc::{self, Receiver, Sender};

use super::Provider;
use super::ai::Account;

pub(crate) enum State {
    /// The page to open, and the code to enter there
    Browser(String, Option<String>),
    /// The account there is now, also after a sign-in that did not work: the one before is kept
    Done(Result<(), String>, Account),
}

pub(crate) struct Login {
    pub events: Receiver<State>,
    pub input: Sender<String>,
    pub url: Option<String>,
    /// The code to enter in the browser
    pub shown: Option<String>,
    /// The code typed here
    pub code: String,
    pub verifying: bool,
    /// Signing out
    pub leaving: bool,
}

impl Login {
    pub fn start(provider: Provider) -> Self {
        Self::run(provider, false)
    }

    pub fn sign_out(provider: Provider) -> Self {
        Self::run(provider, true)
    }

    fn run(provider: Provider, leaving: bool) -> Self {
        let (tx, events) = mpsc::channel();
        let (input, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (result, now) = match provider.accounts() {
                Some(a) if leaving => a.sign_out(),
                Some(a) => a.sign_in(&tx, &rx),
                None => (Err("There is nothing to sign in to.".into()), Ok(Some(String::new()))),
            };
            let _ = tx.send(State::Done(result, now));
        });
        Self { events, input, url: None, shown: None, code: String::new(), verifying: false, leaving }
    }
}
