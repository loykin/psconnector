//! How AI Chat looks: plain views over data, drawn by the panel and by the component gallery alike, so the
//! gallery's images are the app's own drawing. What a click does is returned, never done here.

use eframe::egui::{self, Ui};

use super::notebook::{MarkdownView, done_of};
use crate::guide::notes::tasks;
use crate::ui::theme::{self, icon};

/// What the AI did on the way to an answer, shown where it happened.
pub(crate) enum Step {
    /// Looked at the PS5 screen
    Screen,
    /// Used the controller
    Played,
    /// Read a note of the game
    Read(String),
    /// Wrote a note: its name, and its Markdown as it is now
    Wrote(String, String),
    /// Changed a setting: its name, and what it was and is
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    Set(String),
    /// Looked at how a macro works
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    ReadMacro(String),
    SavedMacro(String),
    /// Recorded the screen and what was pressed
    Watched,
    /// For macros
    Installed(String),
    /// Tried a macro against a recording, and whether it did the same
    Tested(String, bool),
    /// Started a macro
    Ran(String),
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    StoppedMacro(String),
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    DeletedMacro(String),
}

/// A question and its answer. The conversation is the game's: `by` says which AI gave this answer.
pub(crate) struct Turn {
    pub(crate) question: String,
    pub(crate) by: &'static str,
    pub(crate) steps: Vec<Step>,
    /// The notes it changed that can be given back what they had
    pub(crate) undo: Vec<String>,
    /// It changed settings, which can be given back
    pub(crate) undo_settings: bool,
    /// The macros it changed that can be given back what they had
    pub(crate) undo_macros: Vec<String>,
    pub(crate) state: Answer,
    pub(crate) view: MarkdownView,
}

pub(crate) enum Answer {
    /// What the AI says it is doing, empty until it does
    Working(String),
    Done(String),
    /// Why there is none, in words the player can act on
    Failed(String),
    /// By the player
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    Stopped,
}

/// What can be done now; a button that would do nothing is not drawn.
#[derive(Clone, Copy)]
pub(crate) struct Can<'a> {
    pub(crate) save: bool,
    pub(crate) retry: bool,
    pub(crate) stop: bool,
    /// The AI asked next: a question that failed can be asked of another one
    pub(crate) ai: &'static str,
    /// Others to use now that this one's allowance is used up
    pub(crate) others: &'a [&'static str],
}

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    OpenNote(String),
    SaveAnswer(usize),
    TryAgain,
    Stop,
    Ask(&'static str),
    Send,
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    New,
    /// The list of the game's chats, or back to the one now
    Chats(bool),
    OpenChat(u64),
    /// Asks first; None is the chat now
    DeleteChat(Option<u64>, String),
    ToggleScreen,
    ToggleController,
    Choose(&'static str),
    /// The model of this AI, by its place in the list
    Model(usize),
    RemovePage,
    SignIn,
    CreateAccount,
    OpenBrowser,
    SendCode,
    CancelSignIn,
    /// Sign in with another account; the one there is stays until that worked
    SwitchAccount,
    SignOut,
    /// Give a note back what it had before the AI changed it for this question
    Undo(usize, String),
    UndoSettings(usize),
    UndoMacro(usize, String),
    /// The answer to the card
    Approve(bool),
    /// Shows or hides what would run
    ViewScript,
    /// Download the AI's program, or a newer one
    Install,
    CancelInstall,
}

/// Something the AI may do only with the player's yes.
pub(crate) struct Asks<'a> {
    pub(crate) title: &'a str,
    pub(crate) about: &'a str,
    /// What the yes is called, and whether something is lost by it
    pub(crate) yes: &'a str,
    pub(crate) deletes: bool,
    /// What runs, and whether it is shown
    pub(crate) script: Option<&'a str>,
    pub(crate) viewing: bool,
}

/// Where signing in is.
#[cfg_attr(not(feature = "ai-chat"), allow(dead_code))] // the gallery alone shows only some
pub(crate) enum SignIn<'a> {
    Out,
    Starting,
    /// The browser is open; it may show a code to paste here
    Code(&'a mut String),
    /// The browser is open and asks for this code
    Enter(&'a str),
    Checking,
    Leaving,
}

/// Where installing an AI is.
#[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
pub(crate) enum Install<'a> {
    Missing,
    /// What it does now
    Working(&'a str),
}

pub(crate) struct Composer<'a> {
    pub(crate) text: &'a mut String,
    /// The guide page that goes with the next question
    pub(crate) page: Option<&'a str>,
    pub(crate) ai: &'static str,
    /// All there are to choose from
    pub(crate) ais: &'a [&'static str],
    /// All models of this AI by name, and the one that answers. None when the AI chooses
    pub(crate) models: &'a [&'a str],
    pub(crate) model: Option<usize>,
    /// Whether it has accounts, and a program to update
    pub(crate) accounts: bool,
    pub(crate) installs: bool,
    pub(crate) screen: bool,
    /// The AI may press buttons in the game
    pub(crate) controller: bool,
    pub(crate) busy: bool,
    /// Nothing but the answer under way or an empty input keeps a question from being sent
    pub(crate) ready: bool,
}

/// The input grows to this height, then scrolls
const MAX_INPUT: f32 = 76.0;

fn again(asked: &str, ai: &str) -> String {
    if asked == ai { "Try again".into() } else { format!("Ask {ai}") }
}

/// The game's conversation.
pub(crate) fn conversation<'a>(
    ui: &mut Ui,
    turns: impl ExactSizeIterator<Item = &'a mut Turn>,
    can: Can<'_>,
    open: &mut Option<(String, f32)>,
) -> Option<Action> {
    let mut action = None;
    let last = turns.len().saturating_sub(1);
    for (i, turn) in turns.enumerate() {
        if i > 0 {
            ui.add_space(theme::size::GAP);
        }
        theme::chat_question(ui, &turn.question);
        ui.add_space(theme::size::GAP_SMALL);
        ui.horizontal(|ui| {
            theme::chat_speaker(ui, turn.by);
            if matches!(turn.state, Answer::Working(_)) {
                ui.label(theme::caption(ui, "is answering…"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if can.stop && theme::toggle_button(ui, icon::STOP, "Stop", false).clicked() {
                        action = Some(Action::Stop);
                    }
                });
            }
        });
        for step in &turn.steps {
            match step {
                Step::Screen => theme::chat_step(ui, icon::EYE, "Looked at the PS5 screen"),
                Step::Played => theme::chat_step(ui, icon::GAME_CONTROLLER, "Used the controller"),
                Step::Read(name) => theme::chat_step(ui, icon::NOTE, &format!("Read {name}")),
                Step::Wrote(name, _) if matches!(turn.state, Answer::Failed(_) | Answer::Stopped) => {
                    theme::chat_step(ui, icon::NOTE, &format!("Saved {name}"))
                }
                Step::Wrote(..) => {}
                Step::ReadMacro(name) => theme::chat_step(ui, icon::CODE, &format!("Read the macro {name}")),
                Step::SavedMacro(name) => theme::chat_step(ui, icon::CODE, &format!("Saved the macro {name}")),
                Step::Watched => theme::chat_step(ui, icon::RECORD, "Recorded the screen and the controller"),
                Step::Installed(what) => theme::chat_step(ui, icon::SAVE, &format!("Installed {what} for macros")),
                Step::Tested(name, passed) => {
                    let how = if *passed { "passed" } else { "not right yet" };
                    theme::chat_step(ui, icon::CHECK, &format!("Tested the macro {name}: {how}"))
                }
                Step::Ran(name) => theme::chat_step(ui, icon::GAME_CONTROLLER, &format!("Started the macro {name}")),
                Step::StoppedMacro(name) => theme::chat_step(ui, icon::STOP, &format!("Stopped the macro {name}")),
                Step::DeletedMacro(name) => theme::chat_step(ui, icon::TRASH, &format!("Deleted the macro {name}")),
                Step::Set(what) => theme::chat_step(ui, icon::SLIDERS, what),
            }
        }
        match &turn.state {
            Answer::Working(now) if now.is_empty() => {}
            Answer::Working(now) => {
                ui.add_space(theme::size::GAP_SMALL);
                ui.label(theme::caption(ui, now));
            }
            Answer::Done(text) => {
                ui.add_space(theme::size::GAP_SMALL);
                // the document's text size stays inside the document
                ui.scope(|ui| turn.view.render(ui, text, false, open));
                let mut wrote = false;
                for step in &turn.steps {
                    if let Step::Wrote(name, body) = step {
                        wrote = true;
                        let done = tasks(body).fold((0, 0), |(d, n), (_, on)| (d + usize::from(on), n + 1));
                        let row = theme::Row { glyph: icon::NOTE, name, right: &done_of(done), ..Default::default() };
                        if theme::item_card(ui, |ui| theme::choice_row(ui, row))
                            .on_hover_text("Open in Notes")
                            .clicked()
                        {
                            action = Some(Action::OpenNote(name.clone()));
                        }
                    }
                }
                if !wrote && can.save && theme::toggle_button(ui, icon::SAVE, "Save to Notes", false).clicked() {
                    action = Some(Action::SaveAnswer(i));
                }
            }
            Answer::Failed(_) | Answer::Stopped => {
                match &turn.state {
                    Answer::Failed(why) => theme::banner(ui, None, why),
                    _ => drop(ui.label(theme::caption(ui, "Stopped"))),
                }
                if can.retry && i == last {
                    ui.horizontal_wrapped(|ui| {
                        if theme::toggle_button(ui, icon::RELOAD, &again(turn.by, can.ai), false).clicked() {
                            action = Some(Action::TryAgain);
                        }
                        action = use_other(ui, can.ai, can.others).or(action.take());
                    });
                }
            }
        }
        if turn.undo_settings
            && !matches!(turn.state, Answer::Working(_))
            && theme::toggle_button(ui, icon::UNDO, "Undo changes to settings", false).clicked()
        {
            action = Some(Action::UndoSettings(i));
        }
        for name in turn.undo.iter().filter(|_| !matches!(turn.state, Answer::Working(_))) {
            if theme::toggle_button(ui, icon::UNDO, &format!("Undo changes to {name}"), false).clicked() {
                action = Some(Action::Undo(i, name.clone()));
            }
        }
        for name in turn.undo_macros.iter().filter(|_| !matches!(turn.state, Answer::Working(_))) {
            let label = format!("Undo changes to the macro {name}");
            if theme::toggle_button(ui, icon::UNDO, &label, false).clicked() {
                action = Some(Action::UndoMacro(i, name.clone()));
            }
        }
    }
    action
}

/// Before the first question: what it can do, as questions to start from, and the chats before.
pub(crate) fn start(ui: &mut Ui, earlier: &[ChatRow]) -> Option<Action> {
    let mut action = None;
    theme::section_label(ui, "Ask while you play");
    theme::list(ui, |ui| {
        for (glyph, question) in [
            (icon::FLAG, "Where should I go next?"),
            (icon::TASKS, "Make a checklist for this area"),
            (icon::GAMEPAD, "How do I beat this boss?"),
        ] {
            if theme::choice_row(ui, theme::Row { glyph, name: question, ..Default::default() }).clicked() {
                action = Some(Action::Ask(question));
            }
        }
    });
    if !earlier.is_empty() {
        ui.add_space(theme::size::GAP);
        theme::section_label(ui, "Earlier chats");
        action = chat_rows(ui, &earlier[..earlier.len().min(EARLIER)]).or(action.take());
        if earlier.len() > EARLIER && theme::ghost(ui, true, &format!("All {} chats", earlier.len())).clicked() {
            action = Some(Action::Chats(true));
        }
    }
    action
}

/// Earlier chats shown before the first question
const EARLIER: usize = 3;

/// A chat of the game as a row: its first question, how long it is and when it was.
pub(crate) struct ChatRow {
    /// None is the chat now
    pub(crate) id: Option<u64>,
    pub(crate) title: String,
    pub(crate) detail: String,
}

/// All chats of the game, in place of the conversation.
#[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
pub(crate) fn chats(ui: &mut Ui, rows: &[ChatRow]) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        if theme::level_title(ui, Some("Back to the chat"), "Chats", false, 110.0).is_some() {
            action = Some(Action::Chats(false));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::toggle_button(ui, icon::PLUS, "New chat", false).clicked() {
                action = Some(Action::New);
            }
        });
    });
    ui.add_space(theme::size::GAP);
    if rows.is_empty() {
        ui.label(theme::caption(ui, "No chats yet. Those you start for this game are kept here."));
    }
    theme::chat_scroll(ui, "chats", |ui| action = chat_rows(ui, rows).or(action.take()));
    action
}

fn chat_rows(ui: &mut Ui, rows: &[ChatRow]) -> Option<Action> {
    let mut action = None;
    theme::list(ui, |ui| {
        for c in rows {
            let row = theme::Row {
                glyph: icon::CHAT,
                name: &c.title,
                detail: &c.detail,
                selected: c.id.is_none(),
                ..Default::default()
            };
            let mut delete = false;
            let opened =
                theme::list_row(ui, row, |ui| delete = theme::icon_button(ui, icon::TRASH, "Delete").clicked());
            if delete {
                action = Some(Action::DeleteChat(c.id, c.title.clone()));
            } else if opened.clicked() {
                action = Some(c.id.map_or(Action::Chats(false), Action::OpenChat));
            }
        }
    });
    action
}

/// In place of the conversation when it could not be read.
pub(crate) fn unavailable(ui: &mut Ui, why: &str) -> Option<Action> {
    theme::banner(ui, Some("Cannot open this chat"), why);
    theme::toggle_button(ui, icon::RELOAD, "Try again", false).clicked().then_some(Action::TryAgain)
}

/// The input and what goes with the next question.
pub(crate) fn composer(ui: &mut Ui, c: Composer<'_>, id: egui::Id) -> (Option<Action>, egui::Response) {
    let mut action = None;
    let mut input = None;
    theme::chat_composer(ui, |ui| {
        if let Some(page) = c.page
            && theme::chip_removable(ui, icon::PAGE, page, "Remove page")
        {
            action = Some(Action::RemovePage);
        }
        let hint = if c.page.is_some() { "Ask about this page" } else { "Ask about the game" };
        let shown = egui::ScrollArea::vertical()
            .id_salt("chat_input")
            .max_height(MAX_INPUT)
            .show(ui, |ui| ui.add(theme::chat_input(c.text, hint).id(id)));
        input = Some(shown.inner.on_hover_text("Enter to send · Shift+Enter for a new line"));
        let ready = c.ready && !c.busy && !c.text.trim().is_empty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
            // the answer under way belongs to this AI and this chat
            ui.add_enabled_ui(!c.busy, |ui| {
                theme::chip_menu(ui, &format!("{}  {}", c.ai, icon::CARET_DOWN), |ui| {
                    for &ai in c.ais {
                        if theme::menu_choice(ui, ai == c.ai, ai).clicked() {
                            action = Some(Action::Choose(ai));
                            ui.close();
                        }
                    }
                    if c.installs || c.accounts {
                        ui.separator();
                    }
                    for (has, text, chosen) in [
                        (c.installs, format!("Update {}", c.ai), Action::Install),
                        (c.accounts, format!("Switch {} account…", c.ai), Action::SwitchAccount),
                        (c.accounts, format!("Sign out of {}", c.ai), Action::SignOut),
                    ] {
                        if !has {
                            continue;
                        }
                        if ui.add_enabled(c.ready, egui::Button::new(text)).clicked() {
                            action = Some(chosen);
                            ui.close();
                        }
                    }
                });
            });
            if !c.models.is_empty() {
                ui.add_enabled_ui(!c.busy, |ui| {
                    let name = c.model.and_then(|at| c.models.get(at)).copied().unwrap_or("Model");
                    let r = theme::chip_menu(ui, &format!("{name}  {}", icon::CARET_DOWN), |ui| {
                        for (i, model) in c.models.iter().enumerate() {
                            if theme::menu_choice(ui, Some(i) == c.model, model).clicked() {
                                action = Some(Action::Model(i));
                                ui.close();
                            }
                        }
                    });
                    r.on_hover_text("The model that answers");
                });
            }
            let tip = if c.screen { "The AI may look at the PS5 screen" } else { "The AI cannot see the PS5 screen" };
            let r = theme::icon_toggle(ui, icon::EYE, tip, c.screen);
            if theme::named(r, "PS5 screen access").clicked() {
                action = Some(Action::ToggleScreen);
            }
            let tip = if c.controller {
                "The AI may press buttons in the game. Use your own controller to take over"
            } else {
                "The AI cannot press buttons in the game"
            };
            let r = theme::icon_toggle_strong(ui, icon::GAME_CONTROLLER, tip, c.controller);
            if theme::named(r, "Controller access").clicked() {
                action = Some(Action::ToggleController);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_primary(ui, ready, icon::ARROW_UP, "Send").clicked() {
                    action = Some(Action::Send);
                }
            });
        });
    });
    (action, input.expect("the composer draws its input"))
}

/// Asks the player, over the composer: it is in view wherever the conversation is scrolled to.
pub(crate) fn asks(ui: &mut Ui, a: &Asks<'_>) -> Option<Action> {
    let mut action = None;
    theme::card(ui, a.title, Some(a.about), |ui| {
        if let Some(script) = a.script.filter(|_| a.viewing) {
            theme::code_view(ui, "script", script);
            ui.add_space(theme::size::GAP_SMALL);
        }
        ui.horizontal_wrapped(|ui| {
            let yes = if a.deletes { theme::destructive(ui, true, a.yes) } else { theme::primary(ui, true, a.yes) };
            if yes.clicked() {
                action = Some(Action::Approve(true));
            }
            let view = if a.viewing { "Hide script" } else { "View script" };
            if a.script.is_some() && theme::ghost(ui, true, view).clicked() {
                action = Some(Action::ViewScript);
            }
            if theme::ghost(ui, true, "Cancel").clicked() {
                action = Some(Action::Approve(false));
            }
        });
    });
    action
}

/// In place of the composer while the chosen AI has no account signed in; the conversation stays above it.
pub(crate) fn sign_in(ui: &mut Ui, ai: &'static str, ais: &[&'static str], state: SignIn<'_>) -> Option<Action> {
    let mut action = None;
    let about = match state {
        SignIn::Out => "Opens in your browser. This chat stays as it is.",
        SignIn::Starting => "Opening your browser…",
        SignIn::Code(_) => "Finish in your browser. If it shows a code, paste it here.",
        SignIn::Enter(_) => "Enter this code in your browser. Continue there only if you started this here.",
        SignIn::Checking => "Checking the code…",
        SignIn::Leaving => "Signing out…",
    };
    let title = if matches!(state, SignIn::Leaving) { "Sign out of" } else { "Sign in to" };
    theme::card(ui, &format!("{title} {ai}"), Some(about), |ui| {
        let mut browser = false;
        let code = match state {
            SignIn::Leaving => return,
            SignIn::Enter(code) => {
                browser = true;
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(code).monospace().size(theme::size::TITLE));
                    if theme::ghost(ui, true, "Copy").clicked() {
                        ui.ctx().copy_text(code.to_owned());
                    }
                });
                None
            }
            SignIn::Out => {
                ui.horizontal_wrapped(|ui| {
                    if theme::primary(ui, true, "Sign in").clicked() {
                        action = Some(Action::SignIn);
                    }
                    if theme::ghost(ui, true, "Create account").clicked() {
                        action = Some(Action::CreateAccount);
                    }
                    action = use_other(ui, ai, ais).or(action.take());
                });
                return;
            }
            SignIn::Code(code) => Some(code),
            SignIn::Starting | SignIn::Checking => None,
        };
        let typed = code.is_some();
        browser |= typed;
        let mut ready = false;
        if let Some(code) = code {
            let r = ui.add(
                theme::field(code, theme::size::FORM)
                    .desired_width(f32::INFINITY)
                    .password(true)
                    .hint_text("One-time code")
                    .char_limit(2048),
            );
            ready = !code.trim().is_empty();
            if ready && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                action = Some(Action::SendCode);
            }
        }
        ui.horizontal(|ui| {
            if browser {
                if typed && theme::primary(ui, ready, "Continue").clicked() {
                    action = Some(Action::SendCode);
                }
                if theme::ghost(ui, true, "Open browser again").clicked() {
                    action = Some(Action::OpenBrowser);
                }
            }
            if theme::ghost(ui, true, "Cancel").clicked() {
                action = Some(Action::CancelSignIn);
            }
        });
    });
    action
}

/// The way to the other AIs, where this one cannot be asked.
fn use_other(ui: &mut Ui, ai: &str, ais: &[&'static str]) -> Option<Action> {
    let mut action = None;
    for &other in ais.iter().filter(|a| **a != ai) {
        if theme::ghost(ui, true, &format!("Use {other}")).clicked() {
            action = Some(Action::Choose(other));
        }
    }
    action
}

/// In place of the composer while the chosen AI is not installed, or a new version of it is.
pub(crate) fn install(ui: &mut Ui, ai: &'static str, ais: &[&'static str], state: Install<'_>) -> Option<Action> {
    let mut action = None;
    let (title, about) = match state {
        Install::Missing => (
            format!("Install {ai}"),
            "Downloads the newest version from its maker, onto a disk of its own. You sign in after that.",
        ),
        Install::Working(doing) => (format!("Installing {ai}"), doing),
    };
    theme::card(ui, &title, Some(about), |ui| {
        ui.horizontal_wrapped(|ui| match state {
            Install::Missing => {
                if theme::primary(ui, true, "Install").clicked() {
                    action = Some(Action::Install);
                }
                action = use_other(ui, ai, ais).or(action.take());
            }
            Install::Working(_) => {
                if theme::ghost(ui, true, "Cancel").clicked() {
                    action = Some(Action::CancelInstall);
                }
            }
        });
    });
    action
}
