//! What an AI may do only with the player's yes, each time (ADR 0007): the card in the chat, and its answer. What the
//! card says comes from the macro as it is on the disk, never from the AI.
use std::sync::Mutex;

use crate::macros::{After, GRACE, MacroDef, Plan, options};
use crate::platform::files;

pub(crate) enum Wants {
    Run(Plan),
    Delete,
}

pub(crate) struct Card {
    pub(crate) wants: Wants,
    pub(crate) of: MacroDef,
    /// What runs, to read before the answer: the script, or the command of one of the player's own
    pub(crate) runs: Option<String>,
    /// The first answer counts
    answer: Mutex<Option<bool>>,
}

impl Card {
    pub(crate) fn new(wants: Wants, of: MacroDef, runs: Option<String>) -> Self {
        Self { wants, of, runs, answer: Mutex::new(None) }
    }

    pub(crate) fn answer(&self, yes: bool) {
        self.lock().get_or_insert(yes);
    }

    pub(crate) fn answered(&self) -> Option<bool> {
        *self.lock()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<bool>> {
        self.answer.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn title(&self) -> String {
        match self.wants {
            Wants::Run(_) => format!("Run {}?", self.of.name),
            Wants::Delete => format!("Delete {}?", self.of.name),
        }
    }

    /// Whose it is, how long it may run and what comes after that.
    pub(crate) fn about(&self) -> String {
        let Wants::Run(plan) = &self.wants else {
            return format!("The whole macro with its pictures and what it kept. {}", files::deleted_goes());
        };
        let mut says = vec![match (self.of.by_ai, &self.of.script, &self.of.recording) {
            (true, ..) => "Written by an AI.".to_owned(),
            (_, None, None) => "Your own macro. It runs as a program on this computer.".into(),
            _ => "Your own macro.".into(),
        }];
        let chosen = options::line(&self.of.options, &plan.values, true);
        if !chosen.is_empty() {
            says.push(format!("Options: {chosen}."));
        }
        let plays = self.of.recording.is_some();
        if plays && plan.repeat > 0 {
            says.push(format!("Plays {}×.", plan.repeat));
        }
        says.push(match (plan.limit_min, plays) {
            (0, true) if plan.repeat > 0 => String::new(),
            (0, true) => "No time limit: it plays until you stop it in the bar.".into(),
            (0, false) => "No time limit: it runs until it ends or you stop it in the bar.".into(),
            (min, _) => format!("Runs for up to {min} min, then has {} min to finish.", GRACE.as_secs() / 60),
        });
        if plan.after == After::Standby {
            says.push("Then the PS5 goes to rest mode.".into());
        }
        says.retain(|s| !s.is_empty());
        says.join(" ")
    }
}
