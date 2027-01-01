//! AI Chat in each of its states, side by side: the guide panel's own views with example data.

use eframe::egui::{self, Ui};

use crate::ui::theme::{self, icon};
use crate::ui::viewer::guide_panel::chat_view::{self, Answer, Can, ChatRow, Composer, Install, SignIn, Step, Turn};

/// As the panel gets them from the app
const AIS: [&str; 2] = ["Codex", "Claude"];
/// One panel, as wide as the guide opens
const PANEL: egui::Vec2 = egui::vec2(400.0, 720.0);
const SPACE: f32 = 16.0;
#[cfg(test)]
pub(super) const SIZE: egui::Vec2 = egui::vec2(4.0 * PANEL.x + 7.0 * SPACE, 3.0 * PANEL.y + 240.0);

const PLAN: &str =
    "# Before leaving town\n- [x] Check the guild board\n- [ ] Restock in town\n- [ ] Save before leaving";

struct Screen {
    /// What the picture shows, for whoever judges it
    title: &'static str,
    tab: usize,
    turns: Vec<Turn>,
    page: Option<&'static str>,
    ai: &'static str,
    bottom: Bottom,
    text: String,
}

/// What is under the conversation
enum Bottom {
    Composer,
    SignIn,
    Code(String),
    Enter,
    Leaving,
    Missing,
    Installing,
    Unavailable,
}

pub(crate) struct Screens(Vec<Screen>);

fn turn(question: &str, by: &'static str, steps: Vec<Step>, state: Answer) -> Turn {
    Turn {
        question: question.into(),
        by,
        steps,
        undo: Vec::new(),
        undo_settings: false,
        state,
        view: Default::default(),
    }
}

impl Screens {
    pub(crate) fn new() -> Self {
        let screen = |title| Screen {
            title,
            tab: 2,
            turns: Vec::new(),
            page: None,
            ai: "Codex",
            bottom: Bottom::Composer,
            text: String::new(),
        };
        let route = || {
            turn(
                "Where do I go from here? I just left the guild and don't know what's next",
                "Codex",
                vec![Step::Screen],
                Answer::Done("Head for the **north gate**.\n\n1. Turn left outside the guild\n2. Cross the bridge to the forest path".into()),
            )
        };
        let checklist = || {
            turn(
                "Make a checklist of what to do before I leave",
                "Codex",
                vec![Step::Read("Quests".into()), Step::Wrote("Before leaving town".into(), PLAN.into())],
                Answer::Done("I saved the checklist in your notes.".into()),
            )
        };
        Self(vec![
            screen("1. A game with no chat yet"),
            Screen { turns: vec![route(), checklist()], ..screen("2. An answer, and a note it wrote") },
            Screen { tab: 1, ..screen("3. The same note among the game's Notes") },
            Screen {
                turns: vec![
                    checklist(),
                    turn(
                        "Which of my items can I sell?",
                        "Claude",
                        vec![Step::Screen, Step::Played],
                        Answer::Working("I see the first page. Let me scroll down for the rest of the list.".into()),
                    ),
                ],
                ai: "Claude",
                text: "And which gear?".into(),
                ..screen("4. Another AI goes on with the same chat, using the controller")
            },
            Screen {
                turns: vec![
                    turn("What is this boss weak to?", "Claude", vec![Step::Screen], Answer::Stopped),
                    turn(
                        "Is there a shop nearby?",
                        "Codex",
                        vec![],
                        Answer::Failed("You've hit your weekly limit · resets Jan 2, 5pm (Asia/Seoul)".into()),
                    ),
                ],
                page: Some("example.org"),
                ..screen("5. A stopped answer, then a usage limit; a guide page attached")
            },
            Screen {
                turns: vec![route()],
                ai: "Claude",
                bottom: Bottom::SignIn,
                ..screen("6. An AI not signed in yet")
            },
            Screen {
                turns: vec![route()],
                ai: "Claude",
                bottom: Bottom::Code(String::new()),
                ..screen("7. Signing in: the browser is open")
            },
            Screen { bottom: Bottom::Unavailable, ..screen("8. The chat cannot be read") },
            Screen {
                turns: vec![route()],
                bottom: Bottom::Enter,
                ..screen("9. Another account: a code to enter in the browser")
            },
            Screen { turns: vec![route()], bottom: Bottom::Leaving, ..screen("10. Signing out: the chat stays") },
            Screen {
                turns: vec![route()],
                ai: "Claude",
                bottom: Bottom::Missing,
                ..screen("11. An AI not installed yet")
            },
            Screen {
                turns: vec![Turn {
                    undo: vec!["Before leaving town".into()],
                    ..turn(
                        "I restocked, check it off",
                        "Codex",
                        vec![Step::Wrote("Before leaving town".into(), PLAN.replace("[ ] Restock", "[x] Restock"))],
                        Answer::Done("Restocking is checked off.".into()),
                    )
                }],
                ai: "Claude",
                bottom: Bottom::Installing,
                ..screen("12. A change to a note can be undone; an AI being installed")
            },
        ])
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let columns = (((ui.available_width() - SPACE) / (PANEL.x + SPACE)) as usize).max(1);
                ui.spacing_mut().item_spacing = egui::vec2(SPACE, SPACE);
                for (row, screens) in self.0.chunks_mut(columns).enumerate() {
                    ui.horizontal_top(|ui| {
                        for (i, s) in screens.iter_mut().enumerate() {
                            ui.push_id((row, i), |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing = egui::Vec2::splat(theme::size::GAP);
                                    ui.label(theme::caption(ui, s.title));
                                    panel(ui, s);
                                });
                            });
                        }
                    });
                }
            });
        });
    }
}

/// The guide panel's frame: the game, its tabs, then the tab.
fn panel(ui: &mut Ui, s: &mut Screen) {
    let t = theme::tokens(ui);
    let pad = f32::from(theme::size::PANEL_PAD);
    let (rect, _) = ui.allocate_exact_size(PANEL, egui::Sense::hover());
    ui.painter().rect_filled(rect, theme::size::PANEL_RADIUS, t.surface);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(pad)));
    let ui = &mut ui;
    ui.horizontal(|ui| {
        theme::level_title(ui, Some("All games"), "Trails in the Sky", true, 108.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
            theme::icon_button(ui, icon::CLOSE, "Close");
            theme::icon_button(ui, icon::DETACH, "Detach");
            theme::icon_button(ui, icon::WIDEN, "Widen");
        });
    });
    ui.add_space(theme::size::GAP);
    ui.horizontal(|ui| {
        theme::segmented(ui, &mut s.tab, &[(0, "Guide"), (1, "Notes"), (2, "AI Chat")]);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::icon_button(ui, icon::MORE, "More");
        });
    });
    ui.add_space(theme::size::GAP);
    if s.tab == 1 {
        return notes(ui);
    }
    let busy = s.turns.last().is_some_and(|t| matches!(t.state, Answer::Working(_)));
    egui::Panel::bottom("composer").resizable(false).show_separator_line(false).frame(egui::Frame::NONE).show(
        ui,
        |ui| {
            ui.add_space(theme::size::GAP);
            match &mut s.bottom {
                Bottom::SignIn => {
                    chat_view::sign_in(ui, s.ai, &AIS, SignIn::Out);
                }
                Bottom::Code(code) => {
                    chat_view::sign_in(ui, s.ai, &AIS, SignIn::Code(code));
                }
                Bottom::Enter => {
                    chat_view::sign_in(ui, s.ai, &AIS, SignIn::Enter("AB12-CDE34"));
                }
                Bottom::Leaving => {
                    chat_view::sign_in(ui, s.ai, &AIS, SignIn::Leaving);
                }
                Bottom::Missing => {
                    chat_view::install(ui, s.ai, &AIS, Install::Missing);
                }
                Bottom::Installing => {
                    chat_view::install(ui, s.ai, &AIS, Install::Working("Downloading Claude 2.1.358… 48 MB"));
                }
                bottom => {
                    let id = ui.make_persistent_id("input");
                    let ready = matches!(bottom, Bottom::Composer);
                    let c = Composer {
                        text: &mut s.text,
                        page: s.page,
                        ai: s.ai,
                        ais: &AIS,
                        models: if s.ai == "Codex" { &["GPT-6.2-Sol", "GPT-6-Luna"] } else { &["Sonnet", "Haiku"] },
                        model: Some(1),
                        accounts: true,
                        installs: true,
                        screen: true,
                        controller: s.turns.iter().any(|t| t.steps.iter().any(|step| matches!(step, Step::Played))),
                        busy,
                        ready,
                    };
                    chat_view::composer(ui, c, id);
                }
            }
        },
    );
    if matches!(s.bottom, Bottom::Unavailable) {
        chat_view::unavailable(ui, "Cannot open the agent disk. Close other sessions and retry.");
    } else if s.turns.is_empty() {
        let earlier =
            |id, title: &str, detail: &str| ChatRow { id: Some(id), title: title.into(), detail: detail.into() };
        let earlier = [
            earlier(2, "Where do I find the rare quartz?", "2 h ago · 4 questions"),
            earlier(1, "How do I beat the boss of the tower?", "3 d ago · 1 question"),
        ];
        chat_view::start(ui, &earlier);
    } else {
        theme::chat_scroll(ui, "chat", |ui| {
            chat_view::conversation(
                ui,
                s.turns.iter_mut(),
                Can { save: true, retry: true, stop: true, ai: s.ai, others: &AIS },
                &mut None,
            );
        });
    }
}

/// The notebook's list: a note an AI wrote is one of the game's notes, with the same actions.
fn notes(ui: &mut Ui) {
    let row = egui::vec2(ui.available_width(), theme::size::FORM);
    ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        theme::icon_button(ui, icon::MORE, "More");
        theme::primary(ui, true, &format!("{} New note", icon::PLUS));
        ui.add(
            theme::field(&mut String::new(), theme::size::FORM)
                .hint_text(format!("{}  Search notes", icon::SEARCH))
                .desired_width(ui.available_width()),
        );
    });
    for (label, pinned, rows) in [
        ("Pinned", true, vec![("Quests", "Yesterday", "4 / 9")]),
        (
            "Recent",
            false,
            vec![
                ("Before leaving town", "Just now", "1 / 3"),
                ("Boss tips", "2 h ago", ""),
                ("Play history", "3 days ago", ""),
            ],
        ),
    ] {
        ui.add_space(theme::size::GAP);
        theme::section_label(ui, label);
        theme::list(ui, |ui| {
            for (name, detail, right) in rows {
                let row = theme::Row { glyph: icon::NOTE, name, detail, right, selected: false };
                theme::list_row(ui, row, |ui| {
                    theme::icon_toggle(ui, icon::STAR, "Pin", pinned);
                });
            }
        });
    }
}
