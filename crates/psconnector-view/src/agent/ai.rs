//! What the panel knows of an AI, whichever it is and however it is reached. The panel, the chat's store and the
//! notes work from this alone. An AI says what it has: one without accounts or without anything to install offers
//! neither, and the panel shows nothing of it.
use std::sync::mpsc::{Receiver, Sender};

use super::tools::Tools;
use super::{Question, Stop, login, providers};

pub(crate) trait Ai: Sync {
    /// Names its settings and files. Never changes.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// Looks once at what it is ready for. Blocks, as everything below does.
    fn open(&self, game: &str) -> Result<Opened, String>;
    /// Answers with `model`, or its own choice without one. What the AI says it is doing meanwhile goes to `saying`,
    /// each time in place of the last. After `stop` it returns soon, with everything closed.
    fn ask(
        &self,
        question: &Question,
        model: Option<&str>,
        tools: Option<&mut Tools>,
        stop: &Stop,
        saying: &dyn Fn(&str),
    ) -> Result<Answer, Failure>;
    fn accounts(&self) -> Option<&dyn Accounts> {
        None
    }
    fn installs(&self) -> Option<&dyn Installs> {
        None
    }
    /// Nothing runs that has to end before PsConnector does.
    fn is_idle(&self) -> bool {
        true
    }
}

/// An AI that asks who the player is.
pub(crate) trait Accounts: Sync {
    /// Signs in with a page in the browser, sent to `page`; what the player types here comes from `codes`, and it
    /// is cancelled when that closes. The account there is stays until the new one works.
    fn sign_in(&self, page: &Sender<login::State>, codes: &Receiver<String>) -> (Result<(), String>, Account);
    fn sign_out(&self) -> (Result<(), String>, Account);
}

/// Which sign-in there is afterwards, None when signed out. Err when it could not be read.
pub(crate) type Account = Result<Option<String>, String>;

/// An AI that is downloaded and kept up to date from the panel.
pub(crate) trait Installs: Sync {
    /// Installs the newest version. The version there is afterwards, and whether it is new. `doing` tells the
    /// player what happens.
    fn install(&self, doing: &dyn Fn(String), stop: &Stop) -> Result<(String, bool), String>;
    /// Takes the program and its sign-in off this computer, for good.
    fn remove(&self) -> Result<(), String>;
}

#[derive(Debug)]
pub(crate) struct Opened {
    pub access: Access,
    /// All the player can choose from, by the names the AI gives them. Empty when it cannot tell, or not yet: then it
    /// answers with its own choice.
    pub models: Vec<Model>,
    pub history: History,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Access {
    NotInstalled,
    SignedOut,
    /// Which sign-in it is; empty for an AI without accounts. A session belongs to the one it was started with.
    Ready(String),
}

/// What an AI kept by itself, before a game's chat was kept with its notes.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct History {
    pub id: String,
    pub turns: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Model {
    /// What the AI calls it. A setting keeps it.
    pub id: String,
    pub name: String,
    /// Where the player starts who never chose one: light, so that a plan's allowance lasts
    pub start: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Answer {
    /// To go on with in the next question
    pub session: String,
    pub text: String,
}

/// Why there is no answer.
#[derive(Debug, PartialEq)]
pub(crate) enum Failure {
    SignedOut,
    /// The allowance is used up, in the AI's own words: they say when it ends
    Limit(String),
    /// The model cannot be used, or not with this account
    Model,
    Other(String),
}

impl Failure {
    /// What the player reads, and can do.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::SignedOut => "Signed out. Sign in, then ask again.".into(),
            Self::Limit(why) | Self::Other(why) => why.clone(),
            Self::Model => "This model cannot be used now. Choose another one below.".into(),
        }
    }
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self::Other(why)
    }
}

impl From<&str> for Failure {
    fn from(why: &str) -> Self {
        Self::Other(why.into())
    }
}

/// One of the AIs there are.
#[derive(Clone, Copy)]
pub(crate) struct Provider(&'static dyn Ai);

impl Provider {
    pub(crate) const fn new(ai: &'static dyn Ai) -> Self {
        Self(ai)
    }

    /// All of them, in the order the player sees.
    pub(crate) fn all() -> Vec<Self> {
        providers::ALL.to_vec()
    }

    fn model_key(self) -> String {
        format!("ai_model_{}", self.id())
    }

    /// The model the player chose among `models`, else the one to start with. None leaves it to the AI.
    pub(crate) fn chosen(self, models: &[Model]) -> Option<usize> {
        let chosen = if cfg!(test) { None } else { psconnector_protocol::settings::get(&self.model_key()) };
        let id = chosen.as_ref().and_then(|v| v.as_str());
        models.iter().position(|m| Some(m.id.as_str()) == id).or_else(|| models.iter().position(|m| m.start))
    }

    pub(crate) fn choose(self, model: &Model) {
        if !cfg!(test) {
            psconnector_protocol::settings::set(&self.model_key(), model.id.as_str().into());
        }
    }
}

impl std::ops::Deref for Provider {
    type Target = dyn Ai;

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl PartialEq for Provider {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}
