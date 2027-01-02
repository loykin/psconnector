//! AI Chat of the current game. The conversation is the game's and lives on its [`Shelf`]; this draws it and
//! asks. Page text stays in this panel until Send.
use crate::macros::keep::Kept;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::chat_view::{self, Action, Answer, Asks, Can, ChatRow, Composer, Needs, SignIn, Step, Turn};
use super::{Duration, Instant, Receiver, channel, egui, site, theme};
use crate::agent::card::{Card, Wants};
use crate::agent::tools::{May, Tools};
use crate::agent::{
    Access, Failure, Model, Opened, Provider, Question, Stop,
    install::{Event, Job},
    login::{Login, State},
};
use crate::guide::docs::{Docs, plain_name};
use crate::guide::shelf::{self, Did, Reply, Shelf};

/// A setting's value as the player reads it.
fn shown(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(on) => if *on { "on" } else { "off" }.into(),
        v => v.to_string(),
    }
}

pub(super) struct Chat {
    shelf: Option<Arc<Shelf>>,
    pub(super) title: String,
    question: String,
    focus: bool,
    reading: Option<(String, Instant, Receiver<String>)>,
    excerpt: Option<(String, String)>,
    pub session: std::sync::Weak<crate::session::Shared>,
    /// The AI decides when to look at the PS5 screen, unless the player turned that off
    screen_off: bool,
    /// It may use the controller once the player lets it, in this game and until PsConnector closes. An answer under
    /// way looks at this too
    controller: Arc<AtomicBool>,
    /// The AIs to choose from, and the one that answers
    ais: Vec<Provider>,
    provider: Provider,
    /// The conversation as drawn, each with its number, and the shelf's revision it shows
    turns: Vec<(u64, Turn)>,
    shown: Option<u64>,
    /// One for each of `ais`, in their order
    accounts: Vec<Account>,
    /// The AI asked, and why it gave no answer
    pending: Option<(Provider, Receiver<Option<Failure>>)>,
    composing: bool,
    error: Option<String>,
    /// What an update came to
    notice: Option<String>,
    open_note: Option<String>,
    /// The list of the game's chats is shown
    listing: bool,
    /// The chat asked about before it is deleted, and its title
    deleting: Option<(Option<u64>, String)>,
    /// The AI asked about before it is removed
    removing: Option<Provider>,
    /// The card whose script is shown
    viewing: Option<Arc<Card>>,
    /// Settings being given back, on a thread of their own: they need the guide, which is held while this draws
    undoing: Option<Receiver<Result<(), String>>>,
    /// The macros folder of a test
    #[cfg(test)]
    kept: Option<Kept>,
}

/// What is known of an AI.
#[derive(Default)]
struct Account {
    loading: Option<Receiver<Result<Opened, String>>>,
    loaded: bool,
    missing: bool,
    signed_out: bool,
    /// The player wants to sign in once its program is there
    signs_in: bool,
    /// Installing or updating it, also while the player looks at another AI
    job: Option<Job>,
    /// Signing in or out, in the same way
    login: Option<Login>,
    /// Which sign-in it has
    id: String,
    /// All its models, and the one that answers; without one the AI chooses
    models: Vec<Model>,
    model: Option<usize>,
    /// Its allowance was used up at the last question
    limited: bool,
    /// Why it could not be read
    failed: Option<String>,
}

/// What went wrong with an AI, with its name where the player looks at another one.
fn of(ai: Provider, chosen: Provider, why: String) -> String {
    if ai == chosen { why } else { format!("{}: {why}", ai.name()) }
}

impl Default for Chat {
    fn default() -> Self {
        Self::with(Provider::all())
    }
}

impl Chat {
    fn with(ais: Vec<Provider>) -> Self {
        Self {
            shelf: None,
            title: String::new(),
            question: String::new(),
            focus: false,
            reading: None,
            excerpt: None,
            session: Default::default(),
            screen_off: false,
            controller: Default::default(),
            accounts: ais.iter().map(|_| Account::default()).collect(),
            provider: ais[0],
            ais,
            turns: Vec::new(),
            shown: None,
            pending: None,
            composing: false,
            error: None,
            notice: None,
            open_note: None,
            listing: false,
            deleting: None,
            removing: None,
            viewing: None,
            undoing: None,
            #[cfg(test)]
            kept: None,
        }
    }

    pub(super) fn bind(&mut self, shelf: Option<Arc<Shelf>>) {
        let same = match (&self.shelf, &shelf) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.controller.store(false, Ordering::Release);
            // a download or a sign-in goes on whatever game is looked at
            let mut new = Self::with(std::mem::take(&mut self.ais));
            for (new, old) in new.accounts.iter_mut().zip(&mut self.accounts) {
                (new.job, new.login, new.signs_in) = (old.job.take(), old.login.take(), old.signs_in);
            }
            *self = Self {
                provider: self.provider,
                session: self.session.clone(),
                screen_off: self.screen_off,
                shelf,
                ..new
            };
        }
    }

    fn at(&self, ai: Provider) -> usize {
        self.ais.iter().position(|p| *p == ai).expect("an AI of this panel")
    }

    fn account(&mut self) -> &mut Account {
        let at = self.at(self.provider);
        &mut self.accounts[at]
    }

    fn its(&self) -> &Account {
        &self.accounts[self.at(self.provider)]
    }

    fn named(&self, name: &str) -> Option<Provider> {
        self.ais.iter().copied().find(|p| p.name() == name)
    }

    pub(super) fn attach(&mut self, url: String, rx: Option<Receiver<String>>) {
        self.focus = true;
        self.excerpt = None;
        self.reading = rx.map(|r| (url, Instant::now(), r));
        self.error = self.reading.is_none().then(|| "Cannot read this page.".into());
    }

    fn poll(&mut self) {
        use std::sync::mpsc::TryRecvError::Empty;
        if let Some((url, start, rx)) = &self.reading {
            match rx.try_recv() {
                Err(Empty) if start.elapsed() < Duration::from_secs(5) => {}
                result => {
                    self.excerpt = result.ok().and_then(|raw| parse(url, &raw));
                    self.error =
                        self.excerpt.is_none().then(|| "No text attached. Reopen the guide and try again.".into());
                    self.reading = None;
                }
            }
        }
        if let Some(Ok(done)) = self.undoing.as_ref().map(|rx| rx.try_recv()) {
            self.error = done.err();
            self.undoing = None;
        }
        if let Some((provider, rx)) = &self.pending {
            match rx.try_recv() {
                Err(Empty) => {}
                result => {
                    let at = self.at(*provider);
                    let a = &mut self.accounts[at];
                    let failure = result.ok().flatten();
                    a.limited = matches!(failure, Some(Failure::Limit(_)));
                    match failure {
                        Some(Failure::SignedOut) => a.signed_out = true,
                        // what it can use changed: it is asked again
                        Some(Failure::Model) => *a = Account::default(),
                        _ => {}
                    }
                    self.pending = None;
                    self.focus = true;
                }
            }
        }
        self.follow();
    }

    fn kept(&self) -> Kept {
        #[cfg(test)]
        if let Some(kept) = &self.kept {
            return kept.clone();
        }
        Kept::now()
    }

    /// Takes over what changed on the shelf: an answer, or a note ticked or renamed since.
    fn follow(&mut self) {
        let Some(shelf) = &self.shelf else { return };
        let now = shelf.revision();
        if self.shown == Some(now) {
            return;
        }
        self.shown = Some(now);
        let (docs, kept) = (Docs::on(shelf.clone()), self.kept());
        let mut old = std::mem::take(&mut self.turns);
        for said in shelf.talk().turns {
            let drawn = old.iter().position(|(n, _)| *n == said.n).map(|i| old.swap_remove(i).1.view);
            let steps = said.did.into_iter().filter_map(|did| match did {
                Did::Screen => Some(Step::Screen),
                Did::Played => Some(Step::Played),
                Did::Read(name) => Some(Step::Read(name)),
                // a note deleted since has nothing to open
                Did::ReadMacro(name) => Some(Step::ReadMacro(name)),
                Did::SavedMacro(name) => Some(Step::SavedMacro(name)),
                Did::Watched => Some(Step::Watched),
                Did::Installed(what) => Some(Step::Installed(what)),
                Did::Tested(name, passed) => Some(Step::Tested(name, passed)),
                Did::Ran(name) => Some(Step::Ran(name)),
                Did::StoppedMacro(name) => Some(Step::StoppedMacro(name)),
                Did::DeletedMacro(name) => Some(Step::DeletedMacro(name)),
                Did::Wrote(name) => docs.read(&name).ok().map(|body| Step::Wrote(name, body)),
            });
            let set = said
                .settings
                .iter()
                .map(|c| Step::Set(format!("{}: {} → {}", c.name, shown(&c.before), shown(&c.after))));
            let turn = Turn {
                question: said.question,
                by: self.ais.iter().find(|p| p.name() == said.by).map_or("AI", |p| p.name()),
                steps: steps.chain(set).collect(),
                undo_settings: !said.settings.is_empty(),
                undo: shelf.undoable(said.n),
                undo_macros: said.macros.iter().filter(|m| kept.undoable(m)).map(|m| m.name.clone()).collect(),
                state: match said.reply {
                    Reply::Working => Answer::Working(shelf.saying()),
                    Reply::Done(text) => Answer::Done(text),
                    Reply::Failed(why) => Answer::Failed(why),
                    Reply::Stopped => Answer::Stopped,
                },
                view: drawn.unwrap_or_default(),
            };
            self.turns.push((said.n, turn));
        }
    }

    fn busy(&self) -> bool {
        self.turns.iter().any(|(_, t)| matches!(t.state, Answer::Working(_)))
    }

    /// The question moves from the input to the chat at once; the answer follows.
    fn submit(&mut self) {
        let Some(shelf) = &self.shelf else { return };
        let question = self.question.trim().to_owned();
        // what the AI missed is read before its own question joins the chat
        let thread = shelf.talk().thread(self.provider.name(), &self.its().id);
        match shelf.ask(self.provider.name(), &question) {
            Ok((n, stop)) => {
                self.question.clear();
                self.send(n, question, thread, stop);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn ask_again(&mut self) {
        let Some(shelf) = &self.shelf else { return };
        let thread = shelf.talk().thread(self.provider.name(), &self.its().id);
        match shelf.ask_again(self.provider.name()) {
            Ok((n, question, stop)) => self.send(n, question, thread, stop),
            Err(e) => self.error = Some(e),
        }
    }

    fn can_send(&self) -> bool {
        self.ready() && !self.busy() && !self.question.trim().is_empty()
    }

    /// Whether the chosen AI can take a question at all.
    fn ready(&self) -> bool {
        let a = self.its();
        self.shelf.as_ref().is_some_and(|s| s.state() == shelf::State::Ready)
            && a.login.is_none()
            && a.loading.is_none()
            && a.failed.is_none()
            && a.job.is_none()
            && !a.missing
            && !a.signed_out
            && self.reading.is_none()
    }

    /// Asks question `n` of the chat. The answer goes to the shelf, also when the player is at another game.
    fn send(&mut self, n: u64, text: String, (session, missed): (Option<String>, Vec<shelf::Said>), stop: Stop) {
        let Some(shelf) = self.shelf.clone() else { return };
        let earlier = missed.into_iter().filter_map(|t| match t.reply {
            Reply::Done(answer) => Some([t.by, t.question, answer]),
            _ => None,
        });
        let question = Question {
            game: self.title.clone(),
            session,
            earlier: earlier.collect(),
            text,
            excerpt: self.excerpt.as_ref().map(|(_, s)| s.clone()),
        };
        let may = May { screen: !self.screen_off, controller: self.controller.clone() };
        let mut tools = Tools::new(self.session.clone(), shelf.clone(), n, stop.clone(), may);
        let provider = self.provider;
        let a = self.its();
        let account = a.id.clone();
        let model = a.model.map(|at| a.models[at].id.clone());
        let (tx, rx) = channel();
        self.error = None;
        self.notice = None;
        self.pending = Some((provider, rx));
        std::thread::spawn(move || {
            let ask =
                || provider.ask(&question, model.as_deref(), Some(&mut tools), &stop, &|now| shelf.says(&stop, now));
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask))
                .unwrap_or_else(|_| Err("The agent stopped unexpectedly.".into()));
            let (answer, failure) = match answer {
                Ok(a) => (Ok(shelf::Answered { session: a.session, account, text: a.text }), None),
                Err(e) => (Err(e.words()), Some(e)),
            };
            shelf.answered(n, provider.name(), &stop, answer);
            let _ = tx.send(failure.filter(|_| !stop.is_set()));
        });
        self.follow();
    }

    /// The chat's part of the panel's ⋯ menu.
    pub(super) fn menu(&mut self, ui: &mut egui::Ui) {
        let idle = !self.busy();
        let any = self.shelf.as_ref().is_some_and(|s| !s.chats().is_empty());
        for (text, can, action) in
            [("New chat", !self.turns.is_empty(), Action::New), ("All chats", any, Action::Chats(true))]
        {
            if theme::menu_item(ui, idle && can, text).clicked() {
                self.act(action);
                ui.close();
            }
        }
        ui.separator();
    }

    /// The note the player opened from the chat, once.
    pub(super) fn take_open_note(&mut self) -> Option<String> {
        self.open_note.take()
    }

    /// Asks the chosen AI once what it is ready for, and for a session from before chats were kept with the
    /// game.
    fn restore(&mut self, ui: &mut egui::Ui) {
        let Some(shelf) = self.shelf.clone().filter(|s| s.state() == shelf::State::Ready) else { return };
        let provider = self.provider;
        let a = self.account();
        if !a.loaded && a.loading.is_none() && a.job.is_none() && a.login.is_none() {
            let (tx, rx) = channel();
            let game = shelf.game().to_owned();
            a.loading = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(provider.open(&game));
            });
        }
        if let Some(rx) = &a.loading {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(100)),
                result => {
                    a.loading = None;
                    a.loaded = true;
                    match result.unwrap_or(Err("Chat history unavailable.".into())) {
                        Ok(Opened { access, models, history }) => {
                            a.missing = access == Access::NotInstalled;
                            a.signed_out = access == Access::SignedOut;
                            a.id = if let Access::Ready(id) = access { id } else { String::new() };
                            a.model = provider.chosen(&models);
                            a.models = models;
                            if !history.id.is_empty() {
                                shelf.adopt(provider.name(), history.id, history.turns);
                                self.follow();
                            }
                        }
                        Err(e) => a.failed = Some(e),
                    }
                }
            }
        }
    }

    fn switch(&mut self, provider: Provider) {
        if provider == self.provider {
            return;
        }
        self.provider = provider;
        self.error = None;
        self.notice = None;
    }

    /// Follows the installations under way.
    fn poll_jobs(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError::{Disconnected, Empty};
        for (provider, a) in self.ais.iter().zip(&mut self.accounts) {
            let Some(job) = &mut a.job else { continue };
            ctx.request_repaint_after(Duration::from_millis(250));
            let result = loop {
                match job.events.try_recv() {
                    Ok(Event::Doing(text)) => job.doing = text,
                    Ok(Event::Done(result)) => break Some(result),
                    Ok(Event::Removed(result)) => {
                        *a = Account::default();
                        self.error = result.err().map(|e| of(*provider, self.provider, e));
                        break None;
                    }
                    Err(Disconnected) => break Some(Err("The installation stopped. Try again.".into())),
                    Err(Empty) => break None,
                }
            };
            let Some(result) = result else { continue };
            // the disk is looked at again: a new one has no account, an updated one has the one it had
            let signs_in = a.signs_in && result.is_ok();
            *a = Account::default();
            let name = provider.name();
            match result {
                // no page opens by itself once the player looks at another AI
                Ok(_) if signs_in && *provider == self.provider => {
                    (a.loaded, a.signed_out) = (true, true);
                    a.login = Some(Login::start(*provider));
                }
                Ok((version, true)) => self.notice = Some(format!("{name} {version} is installed.")),
                Ok((version, false)) => self.notice = Some(format!("{name} {version} is the newest version.")),
                Err(e) => self.error = Some(of(*provider, self.provider, e)),
            }
        }
    }

    /// Follows the sign-ins under way.
    fn poll_logins(&mut self, ctx: &egui::Context) {
        for (provider, a) in self.ais.iter().zip(&mut self.accounts) {
            let Some(login) = &mut a.login else { continue };
            ctx.request_repaint_after(Duration::from_millis(120));
            let result = match login.events.try_recv() {
                Ok(State::Browser(url, code)) => {
                    let _ = crate::platform::desktop::open_url(&url);
                    login.url = Some(url);
                    login.shown = code;
                    continue;
                }
                Ok(State::Done(result, account)) => {
                    if let Ok(account) = account {
                        a.signed_out = account.is_none();
                        a.id = account.unwrap_or_default();
                        // another account may have other models
                        a.loaded &= a.signed_out || result.is_err();
                    }
                    result
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("The sign-in stopped.".into()),
                Err(std::sync::mpsc::TryRecvError::Empty) => continue,
            };
            a.login = None;
            self.focus |= result.is_ok() && *provider == self.provider;
            self.error = result.err().map(|e| of(*provider, self.provider, e));
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, open: &mut Option<(String, f32)>) {
        if self.undoing.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        self.poll();
        self.poll_jobs(ui.ctx());
        self.restore(ui);
        self.poll_logins(ui.ctx());
        let state = self.shelf.as_ref().map(|s| s.state());
        if self.busy() || self.reading.is_some() || state == Some(shelf::State::Opening) {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        self.ask_delete(ui);
        self.ask_remove(ui);
        if self.listing && state == Some(shelf::State::Ready) {
            if let Some(action) = chat_view::chats(ui, &self.rows()) {
                self.act(action);
                ui.ctx().request_repaint();
            }
            return;
        }
        let mut action = None;
        egui::Panel::bottom("chat_composer").resizable(false).show_separator_line(false).frame(egui::Frame::NONE).show(
            ui,
            |ui| {
                ui.add_space(theme::size::GAP);
                if let Some(error) = self.error.as_deref() {
                    theme::banner(ui, None, error);
                    ui.add_space(theme::size::GAP_SMALL);
                }
                if let Some(notice) = self.notice.as_deref() {
                    ui.label(theme::caption(ui, notice));
                    ui.add_space(theme::size::GAP_SMALL);
                }
                if let Some(why) = self.shelf.as_ref().and_then(|s| s.unsaved()) {
                    theme::banner(ui, Some("Not saved"), &why);
                    if theme::toggle_button(ui, theme::icon::RELOAD, "Save again", false).clicked()
                        && let Some(shelf) = &self.shelf
                    {
                        shelf.retry();
                    }
                    ui.add_space(theme::size::GAP_SMALL);
                }
                // the conversation stays in view when only this AI's disk does not open
                if !self.turns.is_empty()
                    && let Some(why) = self.account().failed.clone()
                {
                    action = chat_view::unavailable(ui, &why);
                    ui.add_space(theme::size::GAP_SMALL);
                }
                action = self.card(ui).or(action.take());
                action = self.bottom(ui).or(action.take());
            },
        );
        let busy = self.busy();
        let ai = self.provider.name();
        let a = self.its();
        let above = match state {
            None => {
                ui.label(theme::caption(ui, "This build has no AI Chat."));
                None
            }
            Some(shelf::State::Failed(why)) => chat_view::unavailable(ui, &why),
            Some(shelf::State::Opening) => {
                ui.label(theme::caption(ui, "Opening chat…"));
                None
            }
            Some(shelf::State::Ready) if self.turns.is_empty() => {
                if let Some(why) = &a.failed {
                    chat_view::unavailable(ui, why)
                } else if a.loading.is_some() {
                    ui.label(theme::caption(ui, "Opening chat…"));
                    None
                } else if a.signed_out || a.missing || a.job.is_some() {
                    None
                } else {
                    chat_view::start(ui, &self.rows())
                }
            }
            Some(shelf::State::Ready) => {
                let others: Vec<_> = self.ais.iter().map(|p| p.name()).collect();
                let others = if self.its().limited { &others[..] } else { &[] };
                let can = Can { save: !busy, retry: !busy && self.ready(), stop: busy, ai, others };
                let mut action = None;
                let game = self.shelf.as_ref().map(|s| s.game().to_owned());
                theme::chat_scroll(ui, ("answers", game), |ui| {
                    let turns = self.turns.iter_mut().map(|(_, t)| t);
                    action = chat_view::conversation(ui, turns, can, open);
                });
                action
            }
        };
        if let Some(action) = action.or(above) {
            self.act(action);
            ui.ctx().request_repaint();
        }
    }

    /// The game's chats as rows.
    fn rows(&self) -> Vec<ChatRow> {
        let now = super::now_secs();
        let row = |c: shelf::Listed| {
            let mut detail = format!("{} question{}", c.questions, if c.questions == 1 { "" } else { "s" });
            if c.at > 0 {
                detail = format!("{} · {detail}", super::ago(now.saturating_sub(c.at)));
            }
            ChatRow { id: c.id, title: c.title, detail }
        };
        self.shelf.iter().flat_map(|s| s.chats()).map(row).collect()
    }

    /// The question before a chat is deleted.
    fn ask_delete(&mut self, ui: &egui::Ui) {
        let Some((id, title)) = &self.deleting else { return };
        let short: String = title.chars().take(60).collect();
        let short = if short.len() < title.len() { format!("{short}…") } else { short };
        let about = "Its questions and answers cannot be brought back. Notes made from it stay.";
        if let Some(yes) = theme::confirm(ui.ctx(), &format!("Delete “{short}”?"), about, "Delete") {
            if let Some(shelf) = self.shelf.as_ref().filter(|_| yes) {
                shelf.delete_chat(*id);
            }
            self.deleting = None;
        }
    }

    /// The question before an AI is removed.
    fn ask_remove(&mut self, ui: &egui::Ui) {
        let Some(provider) = self.removing else { return };
        let about = "Its program and its sign-in are deleted from this computer. Chats and notes stay.";
        if let Some(yes) = theme::confirm(ui.ctx(), &format!("Remove {}?", provider.name()), about, "Remove") {
            if yes {
                (self.error, self.notice) = (None, None);
                let at = self.at(provider);
                self.accounts[at].job = Some(Job::remove(provider));
            }
            self.removing = None;
        }
    }

    /// What the AI waits for the player to approve.
    fn card(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let Some(card) = self.shelf.as_ref().and_then(|s| s.card()) else {
            self.viewing = None;
            return None;
        };
        let deletes = matches!(card.wants, Wants::Delete);
        let action = chat_view::asks(
            ui,
            &Asks {
                title: &card.title(),
                about: &card.about(),
                yes: if deletes { "Delete" } else { "Run" },
                deletes,
                script: card.runs.as_deref(),
                viewing: self.viewing.as_ref().is_some_and(|v| Arc::ptr_eq(v, &card)),
            },
        );
        ui.add_space(theme::size::GAP_SMALL);
        // answered here, for the card that was drawn
        match action {
            Some(Action::Approve(yes)) => {
                card.answer(yes);
                if let Some(shelf) = &self.shelf {
                    shelf.take_card(&card);
                }
                None
            }
            Some(Action::ViewScript) => {
                self.viewing =
                    if self.viewing.take().is_some_and(|v| Arc::ptr_eq(&v, &card)) { None } else { Some(card) };
                None
            }
            other => other,
        }
    }

    /// The composer, or signing in.
    fn bottom(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let ai = self.provider.name();
        let ais: Vec<_> = self.ais.iter().map(|p| p.name()).collect();
        let at = self.at(self.provider);
        let mut above = None;
        // the input stays below it, and with it the way to another AI
        if let Some(login) = &mut self.accounts[at].login {
            let state = match (login.verifying, &login.url) {
                _ if login.leaving => SignIn::Leaving,
                (true, _) => SignIn::Checking,
                _ if login.shown.is_some() => SignIn::Enter(login.shown.as_deref().unwrap_or_default()),
                (false, Some(_)) => SignIn::Code(&mut login.code),
                (false, None) => SignIn::Starting,
            };
            above = chat_view::sign_in(ui, ai, state);
            ui.add_space(theme::size::GAP_SMALL);
        }
        let id = ui.make_persistent_id("ask_ai");
        let focused = ui.memory(|m| m.has_focus(id));
        let enter = focused && ui.input(|i| submit_key(&mut self.composing, &i.events));
        if !focused {
            self.composing = false;
        }
        let (ready, busy) = (self.ready(), self.busy());
        let page = match &self.excerpt {
            Some((name, _)) => Some(name.as_str()),
            None => self.reading.is_some().then_some("Reading page…"),
        };
        let a = &self.accounts[at];
        let models: Vec<_> = a.models.iter().map(|m| m.name.as_str()).collect();
        let composer = Composer {
            text: &mut self.question,
            page,
            ai,
            ais: &ais,
            models: &models,
            model: a.model,
            accounts: self.provider.accounts().is_some(),
            installs: self.provider.installs().is_some(),
            needs: match a {
                Account { missing: true, .. } => Some(Needs::Program),
                Account { signed_out: true, .. } => Some(Needs::SigningIn),
                _ => None,
            },
            installing: a.job.as_ref().map(|job| job.doing.as_str()),
            signing_in: a.login.is_some(),
            screen: !self.screen_off,
            controller: self.controller.load(Ordering::Acquire),
            busy,
            ready,
        };
        let (action, input) = chat_view::composer(ui, composer, id);
        if std::mem::take(&mut self.focus) {
            input.request_focus();
        }
        above.or(action).or((enter && self.can_send()).then_some(Action::Send))
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Send => {
                if self.can_send() {
                    self.submit();
                }
            }
            Action::Ask(question) => {
                let draft = std::mem::replace(&mut self.question, question.into());
                if self.can_send() {
                    self.submit();
                    self.question = draft;
                }
            }
            Action::TryAgain if self.shelf.as_ref().is_some_and(|s| s.state() != shelf::State::Ready) => {
                if let Some(shelf) = &self.shelf {
                    shelf.retry();
                }
            }
            Action::TryAgain if self.account().failed.is_some() => *self.account() = Account::default(),
            Action::TryAgain => self.ask_again(),
            Action::Stop => {
                if let Some(shelf) = &self.shelf {
                    shelf.stop();
                }
                self.focus = true;
            }
            Action::Chats(on) => {
                self.listing = on;
                self.focus = !on;
            }
            Action::DeleteChat(id, title) => self.deleting = Some((id, title)),
            Action::New | Action::OpenChat(_) => {
                if let Some(shelf) = &self.shelf {
                    if let Action::OpenChat(id) = action { shelf.open_chat(id) } else { shelf.new_chat() }
                }
                self.listing = false;
                self.error = None;
                self.excerpt = None;
                self.reading = None;
                self.focus = true;
            }
            Action::Choose(ai) => {
                self.switch(self.named(ai).unwrap_or(self.provider));
            }
            Action::Model(at) => {
                let provider = self.provider;
                let a = self.account();
                if let Some(model) = a.models.get(at) {
                    provider.choose(model);
                    a.model = Some(at);
                }
            }
            Action::ToggleScreen => {
                self.screen_off = !self.screen_off;
                // nothing is pressed without seeing what it does
                self.controller.fetch_and(!self.screen_off, Ordering::AcqRel);
            }
            Action::ToggleController => {
                let on = !self.controller.fetch_xor(true, Ordering::AcqRel);
                self.screen_off &= !on;
            }
            Action::RemovePage => {
                self.excerpt = None;
                self.reading = None;
            }
            Action::SaveAnswer(i) => {
                if let (Some(shelf), Some((n, Turn { state: Answer::Done(text), .. }))) =
                    (&self.shelf, self.turns.get(i))
                {
                    let docs = Docs::on(shelf.clone());
                    let name = docs.free_name(&plain_name(text));
                    match docs.create(&name, text) {
                        Ok(()) => shelf.did(*n, Did::Wrote(name)),
                        Err(e) => self.error = Some(e),
                    }
                }
            }
            Action::Undo(i, name) => {
                if let (Some(shelf), Some((n, _))) = (&self.shelf, self.turns.get(i)) {
                    self.error = shelf.undo(*n, &name).err();
                }
            }
            Action::UndoMacro(i, name) => {
                if let (Some(shelf), Some((n, _))) = (self.shelf.clone(), self.turns.get(i)) {
                    let saved = shelf.talk().turns.into_iter().find(|t| t.n == *n).map(|t| t.macros);
                    let saved = saved.unwrap_or_default().into_iter().find(|m| m.name == name);
                    self.error = saved.and_then(|m| self.kept().undo(&m).err());
                    // one that changed since has nothing left to undo
                    shelf.macro_undone(*n, &name);
                    if let Some(sh) = self.session.upgrade() {
                        sh.runner.lock().unwrap().reload();
                    }
                }
            }
            Action::UndoSettings(i) => {
                if let (Some(shelf), Some((n, _))) = (self.shelf.clone(), self.turns.get(i)) {
                    let (n, session, (tx, rx)) = (*n, self.session.clone(), channel());
                    let changes = shelf.talk().turns.into_iter().find(|t| t.n == n).map(|t| t.settings);
                    self.undoing = Some(rx);
                    std::thread::spawn(move || {
                        let sh = session.upgrade().ok_or_else(|| "The session ended.".to_owned());
                        let done = sh.and_then(|sh| crate::options::undo(&sh, &changes.unwrap_or_default()));
                        if done.is_ok() {
                            shelf.settings_undone(n);
                        }
                        let _ = tx.send(done);
                    });
                }
            }
            Action::Install => {
                (self.error, self.notice) = (None, None);
                self.account().job = Some(Job::start(self.provider));
            }
            // its thread takes away what it had; the disk is looked at again
            Action::CancelInstall => *self.account() = Account::default(),
            Action::Remove => self.removing = Some(self.provider),
            Action::OpenNote(name) => self.open_note = Some(name),
            Action::SignIn if self.its().missing => {
                self.act(Action::Install);
                self.account().signs_in = true;
            }
            Action::SignIn | Action::SwitchAccount => {
                self.error = None;
                self.account().login = Some(Login::start(self.provider));
            }
            Action::SignOut => {
                self.error = None;
                self.account().login = Some(Login::sign_out(self.provider));
            }
            Action::OpenBrowser => {
                if let Some(url) = self.its().login.as_ref().and_then(|l| l.url.as_deref()) {
                    let _ = crate::platform::desktop::open_url(url);
                }
            }
            Action::SendCode => {
                if let Some(login) = &mut self.account().login {
                    login.verifying = login.input.send(std::mem::take(&mut login.code)).is_ok();
                }
            }
            Action::CancelSignIn => self.account().login = None,
            // answered where the card is drawn
            Action::Approve(_) | Action::ViewScript => {}
        }
    }
}

fn hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7A3}')
}

fn submit_key(composing: &mut bool, events: &[egui::Event]) -> bool {
    let mut enter = false;
    let mut ime = *composing;
    for event in events {
        match event {
            egui::Event::Ime(egui::ImeEvent::Preedit { text: s, .. }) => {
                *composing = !s.is_empty();
                ime |= *composing;
            }
            egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                *composing = false;
                // Enter ends a Korean syllable and sends; in other input methods it only picks the candidate
                ime = !text.chars().all(hangul);
            }

            egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers, .. }
                if modifiers.is_none() =>
            {
                enter = true
            }
            _ => {}
        }
    }
    enter && !ime
}

fn parse(expected: &str, raw: &str) -> Option<(String, String)> {
    let (url, text): (String, String) = serde_json::from_str(raw).ok()?;
    (url == expected && !text.trim().is_empty() && text.chars().count() <= 12000).then(|| (site(&url).to_owned(), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Accounts, Installs};
    use std::sync::atomic::AtomicU8;
    use std::sync::mpsc::Sender;

    fn codex() -> Provider {
        Chat::default().named("Codex").unwrap()
    }

    fn claude() -> Provider {
        Chat::default().named("Claude").unwrap()
    }

    /// A chat of a game kept in memory, both AIs signed in.
    fn chat() -> Chat {
        let mut chat = Chat::default();
        chat.bind(Some(Shelf::in_memory("PanelTest")));
        chat.accounts.iter_mut().for_each(|a| a.loaded = true);
        chat
    }

    /// An answered question, as an AI left it.
    fn said(chat: &Chat, by: Provider, question: &str, answer: Result<&str, &str>) -> u64 {
        let shelf = chat.shelf.as_ref().unwrap();
        let (n, stop) = shelf.ask(by.name(), question).unwrap();
        shelf.answered(
            n,
            by.name(),
            &stop,
            answer
                .map(|a| shelf::Answered { session: "id".into(), account: String::new(), text: a.into() })
                .map_err(Into::into),
        );
        n
    }

    fn panel(chat: Chat) -> egui_kittest::Harness<'static, Chat> {
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(360., 620.))
            .with_theme(egui::Theme::Dark)
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, c: &mut Chat| {
                    // as the guide panel draws it: on its surface, with its padding
                    let frame = egui::Frame::new()
                        .fill(theme::tokens(ui).surface)
                        .inner_margin(egui::Margin::same(theme::size::PANEL_PAD));
                    frame.show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        c.show(ui, &mut None);
                    });
                },
                chat,
            )
    }

    #[test]
    fn the_ai_may_look_at_the_screen_until_the_player_turns_it_off() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        h.run_steps(3);
        assert!(!h.state().screen_off);
        h.get_by_label("PS5 screen access").click();
        h.run_steps(3);
        assert!(h.state().screen_off);
        // the choice is the player's: another AI or another game does not turn it back on
        h.state_mut().switch(claude());
        h.state_mut().bind(Some(Shelf::in_memory("Other")));
        assert!(h.state().screen_off);
    }

    #[test]
    fn the_ai_may_use_the_controller_only_when_let_in_this_game_and_seeing_it() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        h.run_steps(3);
        let on = |c: &Chat| (c.controller.load(Ordering::Acquire), !c.screen_off);
        let mut click = |name: &str| {
            h.get_by_label(name).click();
            h.run_steps(3);
            on(h.state())
        };
        assert_eq!(click("PS5 screen access"), (false, false));
        assert_eq!(click("Controller access"), (true, true));
        assert_eq!(click("PS5 screen access"), (false, false));
        assert_eq!(click("Controller access"), (true, true));
        h.state_mut().switch(claude());
        assert!(on(h.state()).0);
        // an answer under way for the game before loses it as well
        let before = h.state().controller.clone();
        h.state_mut().bind(Some(Shelf::in_memory("Other")));
        assert!(!on(h.state()).0 && !before.load(Ordering::Acquire));
    }

    #[test]
    fn one_enter_sends_korean_but_only_picks_a_japanese_candidate() {
        use egui::{Event, ImeEvent};
        let enter = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let commit = |s: &str| Event::Ime(ImeEvent::Commit(s.into()));
        assert!(submit_key(&mut true, &[commit("녕"), enter.clone()]));
        assert!(!submit_key(&mut true, &[commit("今日"), enter.clone()]));
        assert!(!submit_key(&mut true, std::slice::from_ref(&enter)));
        assert!(submit_key(&mut false, &[enter]));
    }

    #[test]
    fn a_failed_question_stays_and_can_be_asked_of_the_other_ai() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        let shelf = h.state().shelf.clone().unwrap();
        let (n, stop) = shelf.ask("Codex", "안녕").unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("안녕").is_some());
        assert!(h.query_by_label("is answering…").is_some());
        assert!(h.query_by_label_contains("Try again").is_none());
        shelf.says(&stop, "화면을 확인할게요.");
        h.run_steps(3);
        assert!(h.query_by_label("화면을 확인할게요.").is_some());
        shelf.answered(n, "Codex", &stop, Err("You've hit your weekly limit".into()));
        h.run_steps(3);
        assert!(h.query_by_label("안녕").is_some());
        assert!(h.query_by_label_contains("Try again").is_some());
        assert!(h.query_by_label("화면을 확인할게요.").is_none());
        h.state_mut().switch(claude());
        h.run_steps(3);
        assert!(h.query_by_label("안녕").is_some(), "the chat is the game's, not the AI's");
        assert!(h.query_by_label_contains("Ask Claude").is_some());
        assert!(h.state().question.is_empty());
    }

    #[test]
    fn an_answer_can_be_stopped_and_the_question_asked_again() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        let (_, stop) = h.state().shelf.clone().unwrap().ask("Codex", "Where?").unwrap();
        // also after another game was looked at meanwhile
        let shelf = h.state().shelf.clone();
        h.state_mut().bind(Some(Shelf::in_memory("Other")));
        h.run_steps(2);
        h.state_mut().bind(shelf);
        h.state_mut().accounts.iter_mut().for_each(|a| a.loaded = true);
        h.run_steps(3);
        h.get_by_label_contains("Stop").click();
        h.run_steps(3);
        assert!(stop.is_set());
        assert!(h.query_by_label("is answering…").is_none());
        assert!(h.query_by_label("Stopped").is_some());
        assert!(h.query_by_label_contains("Try again").is_some());
        assert!(!h.state().busy());
    }

    #[test]
    fn a_note_the_ai_wrote_opens_in_notes() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        let docs = Docs::on(h.state().shelf.clone().unwrap());
        docs.write("Plan", "- [ ] Go").unwrap();
        let n = said(h.state(), codex(), "Plan?", Ok("Saved."));
        let shelf = h.state().shelf.clone().unwrap();
        shelf.did(n, Did::Screen);
        shelf.did(n, Did::Wrote("Plan".into()));
        h.run_steps(4);
        assert!(h.query_by_label_contains("Looked at the PS5 screen").is_some());
        // ticked and renamed in Notes since: the card follows
        docs.tick("Plan", 0, Some(true)).unwrap();
        docs.rename("Plan", "Route").unwrap();
        h.run_steps(3);
        h.get_by_label("Route, 1 / 1").click();
        h.run_steps(3);
        assert_eq!(h.state_mut().take_open_note().as_deref(), Some("Route"));
        assert_eq!(h.state_mut().take_open_note(), None);
        docs.delete_for_test("Route");
        h.run_steps(3);
        assert!(h.query_by_label("Route, 1 / 1").is_none());
    }

    #[test]
    fn an_answer_saved_is_a_note_of_the_game() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        said(h.state(), codex(), "What next?", Ok("# A route\n- [ ] Find the gate"));
        h.run_steps(4);
        h.get_by_label_contains("Save to Notes").click();
        h.run_steps(4);
        assert!(h.query_by_label("A route, 0 / 1").is_some());
        assert_eq!(Docs::on(h.state().shelf.clone().unwrap()).list(), ["A route"]);
    }

    #[test]
    #[ignore = "uses a disposable signed-in Codex disk"]
    fn enter_sends_korean() {
        use egui_kittest::kittest::Queryable;
        assert!(std::env::var_os("PSCONNECTOR_CODEX_DISK").is_some(), "not on the player's disk");
        let mut chat = Chat::default();
        chat.bind(Some(Shelf::in_memory("PanelTest")));
        let mut h = panel(chat);
        h.run_steps(4);
        while h.state().accounts[0].loading.is_some() {
            std::thread::sleep(Duration::from_millis(100));
            h.run_steps(2);
        }
        // Live responses can include emoji beyond the UI fonts. Match the viewer's runtime fallback.
        h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
        h.state_mut().act(Action::New);
        h.run_steps(3);
        let role = egui::accesskit::Role::MultilineTextInput;
        h.get_by_role(role).click();
        h.run_steps(3);
        h.get_by_role(role).type_text("안녕");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().turns.last().unwrap().1.question, "안녕");
        assert!(h.state().question.is_empty());
        assert!(h.state().pending.is_some());
        let start = Instant::now();
        while h.state().pending.is_some() && start.elapsed() < Duration::from_secs(150) {
            std::thread::sleep(Duration::from_millis(100));
            h.run_steps(2);
        }
        assert!(matches!(h.state().turns[0].1.state, Answer::Done(_)));
        assert_eq!(h.state().turns.len(), 1);
        assert!(h.state().question.is_empty());
    }

    #[test]
    fn the_player_can_remove_page_text_before_sending() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut chat = chat();
        let (tx, rx) = channel();
        chat.attach("https://example.org/guide".into(), Some(rx));
        tx.send(r#"["https://example.org/guide","Walkthrough"]"#.into()).unwrap();
        let mut h = Harness::builder()
            .with_size(egui::vec2(375., 540.))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(|ui, c: &mut Chat| c.show(ui, &mut None), chat);
        h.run_steps(4);
        assert!(h.get_by_label("Send").rect().top() > 430.);
        h.get_by_label("Remove page").click();
        h.run_steps(4);
        assert!(h.state().excerpt.is_none());
        h.get_by_label_contains("Codex ").click();
        h.run_steps(3);
        h.get_by_label("Claude").click();
        h.run_steps(3);
        assert_eq!(h.state().provider, claude());
        h.get_by_role(egui::accesskit::Role::MultilineTextInput).click();
        h.run_steps(2);
        h.get_by_role(egui::accesskit::Role::MultilineTextInput).type_text("안녕");
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().question, "안녕\n");
        assert!(h.state().pending.is_none());
        h.state_mut().shelf = None;
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().question, "안녕\n");
    }

    #[test]
    fn signed_out_claude_has_a_visible_way_back() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        said(h.state(), codex(), "Where next?", Ok("North"));
        let c = h.state_mut();
        c.switch(claude());
        c.account().signed_out = true;
        h.run_steps(4);
        assert!(h.query_by_label("Sign in").is_some() && !h.state().ready());
        h.get_by_label_contains("Claude ").click();
        h.run_steps(3);
        assert!(h.query_by_label("Update Claude").is_none(), "only choosing is done here");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Codex").click();
        h.run_steps(3);
        assert_eq!(h.state().provider, codex());
        assert!(h.query_by_label("Sign in").is_none() && h.state().ready(), "only Claude is signed out");
        assert_eq!(h.state().turns.len(), 1);
    }

    #[test]
    fn an_account_is_changed_from_the_ai_menu() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        said(h.state(), codex(), "Where next?", Ok("North"));
        h.run_steps(3);
        h.get_by_label("Manage Codex").click();
        h.run_steps(3);
        assert!(h.query_by_label("Switch Codex account…").is_some());
        assert!(h.query_by_label("Sign out of Codex").is_some());
        // as a sign-in under way, without a guest
        let (tx, events) = channel();
        let (input, _rx) = channel();
        let login = |events, input, leaving| Login {
            events,
            input,
            url: None,
            shown: None,
            code: String::new(),
            verifying: false,
            leaving,
        };
        h.state_mut().account().login = Some(login(events, input, false));
        h.state_mut().account().login.as_mut().unwrap().shown = Some("AB12-CDE34".into());
        h.run_steps(3);
        assert!(h.query_by_label("AB12-CDE34").is_some());
        assert!(h.query_by_label("Continue").is_none(), "there is nothing to type here");
        // cancelled: the account from before is still there
        tx.send(State::Done(Err("Login cancelled.".into()), Ok(Some("1".into())))).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("Send").is_some());
        assert_eq!(h.state_mut().account().id, "1");
        let (tx, events) = channel();
        let (input, _rx) = channel();
        h.state_mut().account().login = Some(login(events, input, true));
        h.run_steps(3);
        assert!(h.query_by_label("Signing out…").is_some());
        tx.send(State::Done(Ok(()), Ok(None))).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("Sign in").is_some());
        assert!(h.query_by_label("Where next?").is_some(), "the chat stays");
    }

    #[test]
    fn an_ai_is_installed_and_updated_from_the_panel() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        said(h.state(), codex(), "Where next?", Ok("North"));
        h.state_mut().account().missing = true;
        h.run_steps(3);
        assert!(h.query_by_label("Sign in").is_some() && !h.state().ready(), "it installs too");
        let (job, tx) = Job::synthetic();
        h.state_mut().account().job = Some(job);
        tx.send(Event::Doing("Downloading Codex 1.2.3… 40 MB".into())).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Downloading Codex 1.2.3… 40 MB").is_some());
        assert!(h.query_by_label("Sign in").is_none(), "it is under way");
        // another AI answers meanwhile, and another game does not end the download
        h.state_mut().switch(claude());
        let shelf = h.state().shelf.clone();
        h.state_mut().bind(Some(Shelf::in_memory("Other")));
        h.state_mut().bind(shelf);
        h.state_mut().accounts.iter_mut().for_each(|a| a.loaded = true);
        h.run_steps(3);
        assert!(h.state().ready() && h.query_by_label("Cancel").is_none());
        h.state_mut().switch(codex());
        h.run_steps(3);
        assert!(h.query_by_label("Cancel").is_some());
        assert!(!h.state().ready());
        tx.send(Event::Done(Err("The download stopped.".into()))).unwrap();
        h.state_mut().poll_jobs(&egui::Context::default());
        h.state_mut().account().loaded = true;
        h.run_steps(3);
        assert!(h.query_by_label("The download stopped.").is_some());
        h.get_by_label("Manage Codex").click();
        h.run_steps(3);
        assert!(h.query_by_label("Update Codex").is_some());
        // removing asks first
        h.get_by_label("Remove Codex…").click();
        h.run_steps(3);
        assert!(h.query_by_label("Remove Codex?").is_some() && h.state().its().job.is_none());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(h.state().removing.is_none() && h.state().its().job.is_none());
    }

    #[test]
    fn signing_in_follows_the_download_it_needed() {
        let ctx = egui::Context::default();
        let done = || Event::Done(Ok(("1.2.3".into(), true)));
        let mut c = chat();
        let downloaded = |c: &mut Chat| {
            let (job, tx) = Job::synthetic();
            (c.account().job, c.account().signs_in) = (Some(job), true);
            tx
        };
        let tx = downloaded(&mut c);
        tx.send(Event::Done(Err("The download stopped.".into()))).unwrap();
        c.poll_jobs(&ctx);
        assert!(c.its().login.is_none() && c.error.is_some());
        // the player looks at another AI by then
        let tx = downloaded(&mut c);
        c.switch(claude());
        tx.send(done()).unwrap();
        c.poll_jobs(&ctx);
        c.switch(codex());
        assert!(c.its().login.is_none());
        let tx = downloaded(&mut c);
        tx.send(done()).unwrap();
        c.poll_jobs(&ctx);
        assert!(c.its().login.is_some() && c.its().signed_out);
    }

    #[test]
    fn a_change_by_the_ai_is_undone_until_the_note_changes_again() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        let shelf = h.state().shelf.clone().unwrap();
        let docs = Docs::on(shelf.clone());
        docs.write("Plan", "after").unwrap();
        let n = said(h.state(), codex(), "Change it", Ok("Done."));
        shelf.changed(n, "Plan", "before", "after");
        shelf.did(n, Did::Wrote("Plan".into()));
        h.run_steps(3);
        h.get_by_label_contains("Undo changes to Plan").click();
        h.run_steps(3);
        assert_eq!(docs.read("Plan").unwrap(), "before");
        assert!(h.query_by_label_contains("Undo changes").is_none());
        shelf.changed(n, "Plan", "older", "before");
        h.run_steps(3);
        assert!(h.query_by_label_contains("Undo changes").is_some());
        docs.write("Plan", "the player's").unwrap();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Undo changes").is_none());
        assert!(shelf.undo(n, "Plan").is_err());
        assert_eq!(docs.read("Plan").unwrap(), "the player's");
    }

    #[test]
    fn a_macro_changed_by_the_ai_is_given_back_from_the_chat() {
        use crate::macros::keep::Draft;
        use egui_kittest::kittest::Queryable;
        let root = std::env::temp_dir().join(format!("psconnector-chat-macro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let kept = Kept::at(&root);
        let save = |script| {
            kept.save(&Draft {
                name: "Lap",
                about: None,
                script,
                needs: None,
                limit_min: None,
                options: None,
                files: Vec::new(),
            })
            .unwrap()
        };
        let mut h = panel(chat());
        h.state_mut().kept = Some(kept.clone());
        let shelf = h.state().shelf.clone().unwrap();
        let n = said(h.state(), codex(), "Make it", Ok("Done."));
        shelf.macro_saved(n, save("one"));
        shelf.did(n, Did::SavedMacro("Lap".into()));
        h.run_steps(3);
        assert!(h.query_by_label_contains("Saved the macro Lap").is_some());
        assert!(h.query_by_label_contains("Undo changes").is_none(), "a new one is deleted from the bar");
        let n = said(h.state(), codex(), "Change it", Ok("Done."));
        shelf.macro_saved(n, save("two"));
        shelf.macro_saved(n, save("three"));
        h.run_steps(3);
        h.get_by_label_contains("Undo changes to the macro Lap").click();
        h.run_steps(3);
        assert_eq!(kept.read("Lap", Some("main.py")).unwrap(), "one");
        assert!(h.query_by_label_contains("Undo changes").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_card_waits_for_the_player_and_goes_with_stop() {
        use crate::macros::{Plan, macro_def};
        use egui_kittest::kittest::Queryable;
        let mut h = panel(chat());
        let shelf = h.state().shelf.clone().unwrap();
        let (n, _) = shelf.ask("Codex", "Try it").unwrap();
        let of = || macro_def(&serde_json::json!({"cmd": "farm.py", "by": "ai"}), Some("Lap"), None).unwrap();
        let put = |wants: Wants| {
            let card = Arc::new(Card::new(wants, of(), Some("print('lap')".into())));
            assert!(shelf.put_card(n, &card));
            card
        };
        let card = put(Wants::Run(Plan::default()));
        h.run_steps(3);
        assert!(h.query_by_label("Run Lap?").is_some() && h.query_by_label_contains("No time limit").is_some());
        assert!(h.query_by_label("print('lap')").is_none());
        h.get_by_label("View script").click();
        h.run_steps(3);
        assert!(h.query_by_label("print('lap')").is_some());
        // the next card starts closed, whatever the last one showed
        h.get_by_label("Run").click();
        h.run_steps(3);
        assert!(h.query_by_label("Run Lap?").is_none() && shelf.card().is_none());
        assert_eq!(card.answered(), Some(true));
        let card = put(Wants::Delete);
        h.run_steps(3);
        assert!(h.query_by_label("Delete Lap?").is_some() && h.query_by_label("Hide script").is_none());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert_eq!(card.answered(), Some(false));
        let card = put(Wants::Delete);
        h.run_steps(3);
        h.get_by_label_contains("Stop").click();
        h.run_steps(3);
        assert!(h.query_by_label("Delete Lap?").is_none() && card.answered().is_none());
        assert!(!shelf.put_card(n, &card), "nobody waits any more");
    }

    #[test]
    fn earlier_chats_are_opened_and_deleted() {
        use egui_kittest::kittest::Queryable;
        let c = chat();
        said(&c, codex(), "Where?", Ok("North."));
        let mut h = panel(c);
        h.run_steps(3);
        h.state_mut().act(Action::New);
        h.run_steps(3);
        assert!(h.state().turns.is_empty());
        h.get_by_label_contains("Where?").click();
        h.run_steps(3);
        assert_eq!(h.state().turns[0].1.question, "Where?");
        h.state_mut().act(Action::New);
        said(h.state(), codex(), "How do I beat the boss of the old harbour?", Ok("Fire."));
        h.state_mut().act(Action::Chats(true));
        h.run_steps(3);
        assert!(h.query_by_label("Send").is_none(), "only the chats while choosing");
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT") {
            h.render().unwrap().save(to.replace(".png", "-chats.png")).unwrap();
        }
        // the chat now is above, so the last bin is the earlier one's
        h.get_all_by_label(theme::icon::TRASH).last().unwrap().click();
        h.run_steps(3);
        h.get_by_label("Delete").click();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Where?").is_none());
        h.get_by_label_contains("How do I beat").click();
        h.run_steps(3);
        assert_eq!(h.state().turns.len(), 1);
        assert!(h.query_by_label("Send").is_some());
    }

    fn model(id: &str, start: bool) -> Model {
        Model { id: id.into(), name: id.to_uppercase(), start }
    }

    #[test]
    fn the_player_chooses_among_all_models_by_name() {
        use egui_kittest::kittest::Queryable;
        let mut c = chat();
        let models = vec![model("strong", false), model("light", true), model("old", false)];
        c.account().model = codex().chosen(&models);
        c.account().models = models;
        let mut h = panel(c);
        h.run_steps(3);
        h.get_by_label_contains("LIGHT").click();
        h.run_steps(3);
        assert!(h.query_by_label("OLD").is_some());
        h.get_by_label("STRONG").click();
        h.run_steps(3);
        assert_eq!(h.state_mut().account().model, Some(0));
        // an AI that names no models answers with its own choice, and there is nothing to choose
        h.state_mut().switch(claude());
        h.run_steps(3);
        assert!(h.query_by_label_contains("STRONG").is_none());
        assert!(h.state().ready());
    }

    /// An AI that is no command line program: no disk, no account, nothing to install.
    struct Local;

    impl crate::agent::Ai for Local {
        fn id(&self) -> &'static str {
            "local"
        }

        fn name(&self) -> &'static str {
            "Local"
        }

        fn open(&self, _game: &str) -> Result<Opened, String> {
            let models = vec![model("small", true), model("large", false)];
            Ok(Opened { access: Access::Ready(String::new()), models, history: Default::default() })
        }

        fn ask(
            &self,
            question: &Question,
            model: Option<&str>,
            tools: Option<&mut Tools>,
            _stop: &Stop,
            _saying: &dyn Fn(&str),
        ) -> Result<crate::agent::Answer, Failure> {
            match question.text.as_str() {
                "limit" => return Err(Failure::Limit("Come back at 8.".into())),
                "model" => return Err(Failure::Model),
                _ => {}
            }
            let request = serde_json::json!({"id": 1, "method": "tools/call", "params": {"name": "guide_docs"}});
            assert!(tools.unwrap().respond(request).is_some());
            let text = format!("{} with {} after {}", question.text, model.unwrap(), question.earlier.len());
            Ok(crate::agent::Answer { session: "s".into(), text })
        }
    }

    /// An AI with all there can be: a program to download and an account. What it has: nothing, the program, both.
    struct Third {
        has: AtomicU8,
        page_done: AtomicBool,
    }

    impl crate::agent::Ai for Third {
        fn id(&self) -> &'static str {
            "third"
        }

        fn name(&self) -> &'static str {
            "Third"
        }

        fn open(&self, _game: &str) -> Result<Opened, String> {
            let access = match self.has.load(Ordering::SeqCst) {
                0 => Access::NotInstalled,
                1 => Access::SignedOut,
                _ => Access::Ready("me".into()),
            };
            Ok(Opened { access, models: vec![model("only", true)], history: Default::default() })
        }

        fn ask(
            &self,
            question: &Question,
            _model: Option<&str>,
            _tools: Option<&mut Tools>,
            _stop: &Stop,
            _saying: &dyn Fn(&str),
        ) -> Result<crate::agent::Answer, Failure> {
            Ok(crate::agent::Answer { session: "s".into(), text: format!("Third says {}", question.text) })
        }

        fn accounts(&self) -> Option<&dyn Accounts> {
            Some(self)
        }

        fn installs(&self) -> Option<&dyn Installs> {
            Some(self)
        }
    }

    impl Accounts for Third {
        fn sign_in(
            &self,
            _: &Sender<State>,
            _: &Receiver<String>,
        ) -> (Result<(), String>, Result<Option<String>, String>) {
            assert_eq!(self.has.load(Ordering::SeqCst), 1, "its program is there first");
            while !self.page_done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.has.store(2, Ordering::SeqCst);
            (Ok(()), Ok(Some("me".into())))
        }

        fn sign_out(&self) -> (Result<(), String>, Result<Option<String>, String>) {
            self.has.store(1, Ordering::SeqCst);
            (Ok(()), Ok(None))
        }
    }

    impl Installs for Third {
        fn install(&self, _doing: &dyn Fn(String), _stop: &Stop) -> Result<(String, bool), String> {
            self.has.store(1, Ordering::SeqCst);
            Ok(("1.0".into(), true))
        }

        fn remove(&self) -> Result<(), String> {
            self.has.store(0, Ordering::SeqCst);
            Ok(())
        }
    }

    /// From nothing to an answer and back, by the buttons the others have.
    #[test]
    fn a_third_ai_needs_no_change_here() {
        use egui_kittest::kittest::Queryable;
        static THIRD: Third = Third { has: AtomicU8::new(0), page_done: AtomicBool::new(false) };
        type Panel = egui_kittest::Harness<'static, Chat>;
        let third = Provider::new(&THIRD);
        let mut c = Chat::with(vec![codex(), third]);
        c.bind(Some(Shelf::in_memory("PanelTest")));
        c.accounts[0].loaded = true;
        let mut h = panel(c);
        let until = |h: &mut Panel, done: &dyn Fn(&Panel) -> bool| {
            let start = Instant::now();
            while !done(h) {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
                h.run_steps(1);
            }
            h.run_steps(3);
        };
        let choose = |h: &mut Panel, from: &str, to: &str| {
            h.get_by_label_contains(&format!("{from} ")).click();
            h.run_steps(3);
            h.get_by_role_and_label(egui::accesskit::Role::Button, to).click();
            h.run_steps(3);
        };
        let manage = |h: &mut Panel, item: &str| {
            h.get_by_label("Manage Third").click();
            h.run_steps(3);
            h.get_by_label(item).click();
            h.run_steps(3);
        };
        h.run_steps(3);
        choose(&mut h, "Codex", "Third");
        until(&mut h, &|h| h.query_by_label("Sign in").is_some());
        assert!(h.query_by_label("Manage Third").is_none(), "there is nothing to manage yet");
        h.get_by_label("Sign in").click();
        until(&mut h, &|h| h.query_by_label("Sign in to Third").is_some());
        // another one answers meanwhile, and the sign-in goes on
        choose(&mut h, "Third", "Codex");
        assert!(h.state().ready() && h.query_by_label("Sign in to Third").is_none());
        THIRD.page_done.store(true, Ordering::SeqCst);
        until(&mut h, &|h| h.state().accounts[1].login.is_none());
        choose(&mut h, "Codex", "Third");
        until(&mut h, &|h| h.state().its().loaded && h.state().ready());
        h.state_mut().question = "hello".into();
        h.state_mut().act(Action::Send);
        until(&mut h, &|h| h.query_by_label_contains("Third says hello").is_some());
        manage(&mut h, "Sign out of Third");
        until(&mut h, &|h| h.query_by_label("Sign in").is_some());
        manage(&mut h, "Remove Third…");
        h.get_by_label("Remove").click();
        until(&mut h, &|h| h.state().its().missing);
        assert_eq!(THIRD.has.load(Ordering::SeqCst), 0);
        assert!(h.query_by_label("Sign in").is_some());
        assert!(h.query_by_label_contains("Third says hello").is_some(), "the chat stays");
    }

    #[test]
    fn an_ai_of_another_kind_needs_no_change_here() {
        use egui_kittest::kittest::Queryable;
        static LOCAL: Local = Local;
        let mut c = Chat::with(vec![Provider::new(&LOCAL), codex()]);
        c.bind(Some(Shelf::in_memory("PanelTest")));
        c.accounts[1].loaded = true;
        said(&c, codex(), "Before?", Ok("Yes."));
        let mut h = panel(c);
        let until = |h: &mut egui_kittest::Harness<'static, Chat>, done: &dyn Fn(&Chat) -> bool| {
            let start = Instant::now();
            while !done(h.state()) {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
                h.run_steps(1);
            }
            h.run_steps(3);
        };
        until(&mut h, &|c| c.its().loaded);
        let ask = |h: &mut egui_kittest::Harness<'static, Chat>, text: &str| {
            h.state_mut().question = text.into();
            h.state_mut().act(Action::Send);
            until(h, &|c| c.pending.is_none() && !c.busy());
        };
        ask(&mut h, "Hello");
        let last = |c: &Chat| match &c.turns.last().unwrap().1.state {
            Answer::Done(text) | Answer::Failed(text) => text.clone(),
            _ => panic!(),
        };
        assert_eq!(last(h.state()), "Hello with small after 1");
        // its menu has only what it has
        h.get_by_label_contains("Local ").click();
        h.run_steps(3);
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Codex").is_some());
        assert!(h.query_by_label("Manage Local").is_none(), "it has nothing to manage");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        // each kind of failure offers what helps
        ask(&mut h, "model");
        assert!(last(h.state()).contains("Choose another"));
        until(&mut h, &|c| c.its().loaded);
        ask(&mut h, "limit");
        assert_eq!(last(h.state()), "Come back at 8.");
        h.get_by_label("Use Codex").click();
        h.run_steps(3);
        assert_eq!(h.state().provider, codex());
        assert!(h.query_by_label_contains("Ask Codex").is_some());
    }

    #[test]
    fn only_the_requested_page_in_the_same_game_can_attach() {
        let mut chat = chat();
        let (tx, rx) = channel();
        chat.attach("https://example.org/old".into(), Some(rx));
        let (new, next) = channel();
        chat.attach("https://example.org/new".into(), Some(next));
        assert!(tx.send("late".into()).is_err());
        new.send(r#"["https://example.org/new","Guide text"]"#.into()).unwrap();
        chat.poll();
        assert_eq!(chat.excerpt.as_ref().unwrap().1, "Guide text");
        assert!(chat.pending.is_none());
        assert!(parse("https://example.org/new", r#"["https://example.org/other","wrong"]"#).is_none());
        chat.bind(Some(Shelf::in_memory("B")));
        assert!(chat.excerpt.is_none());
    }
}
