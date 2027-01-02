//! The component gallery: every token and component of `ui::theme`, and every state of the bar's macro
//! widget, on one screen, without a PS5 (`psconnector-view --gallery`). The snapshot test below renders the
//! same screen to `design/screens/` so a change in the look shows up as an image diff.

mod ai_chat;

use std::time::Duration;

use eframe::egui;

use crate::macros::{Adding, After, MacroDef, Plan, Runner, hms, options};
use crate::ui::theme::{self, Tone, icon};
use crate::ui::viewer::bar;
use crate::ui::viewer::picture_panel::preset_row;
use crate::video::presets::Shown;

/// Example data for the components; nothing here is real.
pub(crate) struct Gallery {
    runner: Runner,
    /// Its macro has options of its own
    optional: Runner,
    /// A folder that is not a macro yet was chosen in this one
    adding: Runner,
    address: String,
    recording_name: String,
    codec: u8,
    after: After,
    picture_open: bool,
    slider: f32,
    minutes: u32,
    checked: bool,
    note: String,
    draft: String,
    /// Which page shows: the components, or AI Chat in each of its states
    page: Page,
    chat: ai_chat::Screens,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Page {
    Components,
    AiChat,
}

impl Gallery {
    pub(crate) fn new() -> Self {
        let options = serde_json::json!([
            {"key": "apples", "label": "Apples", "max": 99, "default": 10},
            {"key": "pears", "label": "Pears", "max": 99},
            {"key": "basket", "label": "Basket", "choices": ["Small", "Large"]},
            {"key": "careful", "label": "Careful", "default": true},
        ]);
        let options = options::read(&options).expect("an example");
        let example = |name: &str, recording: bool| MacroDef {
            name: name.into(),
            dir: None,
            cmd: "python3 -u main.py".into(),
            cwd: None,
            env: Vec::new(),
            recording: recording.then(|| "recording.json".into()),
            script: None,
            by_ai: false,
            options: if recording { Vec::new() } else { options.clone() },
            plan: Plan {
                limit_min: 30,
                values: if recording { Default::default() } else { options::defaults(&options) },
                ..Plan::default()
            },
        };
        let runner =
            Runner::new(Ok(vec![example("Example recording", true), example("Example macro", false)]), Vec::new(), 0);
        let mut optional = Runner::new(Ok(vec![example("Example macro", false)]), Vec::new(), 0);
        optional.select(0);
        let mut adding = Runner::new(Ok(Vec::new()), Vec::new(), 0);
        adding.adding = Some(Adding { dir: "my-farm".into(), cmd: Some(String::new()), error: None });
        Self {
            runner,
            optional,
            adding,
            address: "192.0.2.10".into(),
            recording_name: "Recording 11-17 20:15".into(),
            codec: 0,
            after: After::Nothing,
            picture_open: true,
            slider: 0.0,
            minutes: 30,
            checked: true,
            draft: String::new(),
            page: Page::Components,
            chat: ai_chat::Screens::new(),
            note: "- [x] Upgrade the sword\n- [ ] Buy potions".into(),
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) {
        let t = theme::tokens(ui);
        let bar = egui::Frame::new().fill(t.surface).inner_margin(egui::Margin::symmetric(8, 6));
        egui::Panel::top("gallery_bar").frame(bar).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(theme::size::CONTROL);
                ui.label(egui::RichText::new("Component gallery").strong().size(theme::size::TITLE));
                theme::vsep(ui);
                theme::segmented(ui, &mut self.page, &[(Page::Components, "Components"), (Page::AiChat, "AI Chat")]);
                theme::vsep(ui);
                let mut pref = ui.ctx().options(|o| o.theme_preference);
                let before = pref;
                theme::segmented(
                    ui,
                    &mut pref,
                    &[
                        (egui::ThemePreference::System, "System"),
                        (egui::ThemePreference::Light, "Light"),
                        (egui::ThemePreference::Dark, "Dark"),
                    ],
                );
                if pref != before {
                    ui.ctx().set_theme(pref);
                }
                ui.label(theme::caption(ui, "design/tokens.json · ui/theme.rs"));
            });
        });
        if self.page == Page::AiChat {
            self.chat.ui(ui);
            return;
        }
        theme::left_panel_fixed(
            ui,
            "gallery_left_panel",
            280.0,
            |ui| {
                theme::level_title(ui, Some("All games"), "Example game", true, 108.0);
            },
            |ui| {
                ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
                theme::icon_button(ui, icon::DETACH, "Detach");
                theme::icon_toggle(ui, icon::WIDEN, "Widen", true);
            },
            |ui| {
                ui.horizontal(|ui| {
                    theme::chip_menu(ui, "Old harbour", |ui| {
                        ui.label("A menu");
                    });
                });
                theme::section_label(ui, "Choices");
                theme::list(ui, |ui| {
                    let row = theme::Row {
                        glyph: icon::GAMEPAD,
                        name: "Another game",
                        detail: "2 h ago",
                        ..Default::default()
                    };
                    theme::list_row_two(ui, row, |ui| {
                        theme::icon_button(ui, icon::PENCIL, "Rename");
                        theme::icon_button(ui, icon::TRASH, "Delete");
                    });
                    let row = theme::Row {
                        glyph: icon::PAGE,
                        name: "Example page",
                        detail: "example.org · 2 h ago",
                        right: "40%",
                        selected: true,
                    };
                    theme::list_row(ui, row, |ui| {
                        theme::icon_button(ui, icon::CLOSE, "Remove");
                    });
                    theme::choice_row(ui, theme::Row { glyph: icon::PLUS, name: "Other…", ..Default::default() });
                });
                theme::section_label(ui, "Sections");
                let width = ui.available_width();
                theme::nav_item(ui, true, "Stream", width);
                theme::nav_item(ui, false, "Display", width);
                theme::section_label(ui, "Note");
                theme::progress(ui, 1, 2);
                ui.add(theme::text_area(&mut self.note, 80.0));
                theme::section_label(ui, "Chat");
                theme::chat_question(ui, "Where next?");
                theme::chat_speaker(ui, "Codex");
                ui.label("Take the north gate.");
                ui.horizontal(|ui| {
                    theme::chip(ui, icon::FLAG, "Where next?");
                    theme::chip(ui, icon::TASKS, "Make a checklist");
                });
                theme::chat_composer(ui, |ui| {
                    ui.add(theme::chat_input(&mut self.draft, "Ask about the game"));
                    ui.horizontal(|ui| {
                        theme::chip_menu(ui, &format!("Codex  {}", icon::CARET_DOWN), |ui| {
                            theme::menu_choice(ui, true, "Codex");
                            theme::menu_choice(ui, false, "Claude");
                        });
                        theme::icon_toggle(ui, icon::EYE, "PS5 screen access", true);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::icon_primary(ui, true, icon::ARROW_UP, "Send");
                            theme::icon_primary(ui, false, icon::ARROW_UP, "Send");
                        });
                    });
                });
                theme::section_label(ui, "Scrolls in the gutter");
                theme::panel_scroll(ui, "gallery_scroll", Some(120.0), |ui| {
                    for i in 1..=6 {
                        ui.horizontal(|ui| {
                            ui.label(format!("Row {i}"));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                theme::icon_button(ui, icon::CLOSE, "Remove");
                            });
                        });
                    }
                });
            },
        );
        if self.picture_open {
            let closed = theme::side_panel(
                ui,
                "gallery_side_panel",
                320.0,
                "Side panel",
                Some("Fixed title; the content scrolls with its bar in the panel's own gutter."),
                |ui| {
                    theme::section_label(ui, "Preset");
                    for shown in [Shown::Preset("Example game".into()), Shown::Edited("Example game".into())] {
                        ui.push_id(format!("{shown:?}"), |ui| {
                            preset_row(ui, &crate::video::presets::builtin(), &shown, &mut String::new())
                        });
                    }
                    theme::section_label(ui, "Adjust");
                    for name in ["Brightness", "Shadows", "Highlights", "Contrast", "Saturation", "Warmth"] {
                        theme::slider(ui, name, &mut self.slider, -1.0..=1.0, true);
                    }
                },
            );
            if closed {
                self.picture_open = false;
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                self.colours(ui);
                section(ui, "Type", |ui| {
                    ui.label(egui::RichText::new("Heading 20").size(theme::size::HEADING).strong());
                    ui.label(egui::RichText::new("Title 15").size(theme::size::TITLE).strong());
                    ui.label("Body 13: almost all text, labels, buttons, menus");
                    ui.label(theme::caption(ui, "Caption 12: secondary lines in muted"));
                    theme::section_label(ui, "Label 11: section labels");
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {} {} {} {} {} {} {}",
                            icon::PLAY,
                            icon::STOP,
                            icon::SLIDERS,
                            icon::MORE,
                            icon::SPEAKER,
                            icon::PICTURE,
                            icon::RECORD,
                            icon::FLAG
                        ))
                        .size(theme::size::ICON),
                    );
                });
                section(ui, "Buttons", |ui| {
                    ui.horizontal(|ui| {
                        theme::primary(ui, true, "Connect");
                        theme::secondary(ui, true, "Search again");
                        theme::ghost(ui, true, "Cancel");
                        theme::destructive(ui, true, "Delete");
                        theme::primary(ui, false, "Disabled");
                    });
                    ui.horizontal(|ui| {
                        theme::icon_button(ui, icon::SPEAKER, "Mute");
                        theme::icon_button(ui, icon::MORE, "More");
                        theme::icon_button(ui, icon::SLIDERS, "Options");
                        theme::icon_toggle(ui, icon::STAR, "Keep", false);
                        theme::icon_toggle(ui, icon::STAR, "Keep", true);
                        theme::icon_menu(ui, icon::MORE, "Menu", |ui| {
                            ui.label("A menu");
                        });
                        theme::vsep(ui);
                        theme::toggle_button(ui, icon::PICTURE, "Picture", false);
                        if theme::toggle_button(ui, icon::PICTURE, "Picture", self.picture_open).clicked() {
                            self.picture_open = !self.picture_open;
                        }
                    });
                });
                section(ui, "Controls", |ui| {
                    ui.horizontal(|ui| {
                        let chosen = if self.codec == 0 { "One" } else { "Another" };
                        theme::select(ui, "gallery_select", chosen, 140.0, |ui| {
                            for (i, name) in [(0, "One"), (1, "Another")] {
                                if theme::menu_choice(ui, self.codec == i, name).clicked() {
                                    self.codec = i;
                                }
                            }
                        });
                        theme::text_menu(ui, "Apples 10", "Apples 10", |ui| {
                            ui.label("A menu");
                        });
                        theme::compact_menu(ui, "Save", 72.0, |ui| {
                            theme::menu_item(ui, true, "A row");
                            theme::menu_item(ui, false, "A row that is off");
                            theme::menu_item_danger(ui, "A row that ends something");
                        });
                        theme::compact(ui, true, "Compact", 0.0);
                        theme::compact_ghost(ui, true, "Compact ghost");
                        theme::link(ui, "Link");
                    });
                    ui.horizontal(|ui| {
                        theme::number(ui, &mut self.minutes, 0..=90, 1.0, |n| format!("{n} minutes"));
                        let mut n = self.minutes.into();
                        if theme::stepper(ui, "Minutes", &mut n, 0, 90) {
                            self.minutes = n as u32;
                        }
                        theme::checkbox(ui, true, &mut self.checked, "A setting");
                        theme::checkbox(ui, false, &mut false, "One that is off here");
                    });
                });
                section(ui, "Inputs", |ui| {
                    ui.horizontal(|ui| {
                        theme::segmented(ui, &mut self.codec, &[(0, "H.264"), (1, "H.265"), (2, "HDR")]);
                        theme::segmented(
                            ui,
                            &mut self.after,
                            &[(After::Nothing, "Nothing"), (After::Standby, "Rest mode")],
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.add(theme::field(&mut self.address, theme::size::FORM).desired_width(200.0));
                        theme::primary(ui, true, "Connect");
                    });
                });
                section(ui, "Status", |ui| {
                    ui.horizontal(|ui| {
                        theme::badge(ui, "On", Tone::Success);
                        theme::badge(ui, "Rest", Tone::Neutral);
                    });
                    theme::banner(
                        ui,
                        Some("Cannot reach the PS5"),
                        "Network is unreachable: a VPN may be routing the PS5's network. Turn it off and try again.",
                    );
                });
                section(ui, "Card", |ui| {
                    theme::card(ui, "PS5", Some("A group on the start screen"), |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Living room");
                            theme::badge(ui, "On", Tone::Success);
                        });
                    });
                });
                section(ui, "Macro widget", |ui| {
                    let state = |ui: &mut egui::Ui, name: &str| {
                        ui.label(theme::caption(ui, name));
                    };
                    state(ui, "Idle: combo with Run, options, summary, Record");
                    ui.horizontal(|ui| {
                        bar::macro_widget(ui, &mut self.runner, true);
                    });
                    state(ui, "A macro with options of its own: their button, and what it opens");
                    ui.push_id("optional", |ui| {
                        ui.horizontal(|ui| bar::macro_widget(ui, &mut self.optional, true));
                        let of = self.optional.macros.iter().flatten().next().map(|m| m.options.clone());
                        bar::option_rows(ui, &of.unwrap_or_default(), &mut self.optional.plan.values);
                    });
                    state(ui, "Adding a folder that has no macro.json");
                    ui.horizontal(|ui| {
                        bar::adding_row(ui, &mut self.adding);
                    });
                    state(ui, "Running");
                    ui.horizontal(|ui| {
                        bar::running_strip(
                            ui,
                            "Example macro",
                            "00:01:28 · 28:32 left",
                            "step 3 of 8 · waiting for the menu",
                        );
                    });
                    state(ui, "Scheduled");
                    ui.horizontal(|ui| {
                        bar::scheduled_strip(ui, "Example macro · at 23:00", "in 01:12:00");
                    });
                    state(ui, "Recording");
                    ui.horizontal(|ui| {
                        bar::recording_strip(
                            ui,
                            &format!("{} · 2 checkpoints · 34 inputs", hms(Duration::from_secs(12))),
                        );
                    });
                    state(ui, "Saving a recording");
                    ui.horizontal(|ui| {
                        bar::save_row(ui, &mut self.recording_name, "0:12 · 2 checkpoints · 34 inputs");
                    });
                    state(ui, "Deleting a recording (second step)");
                    bar::delete_confirm(ui, "Example recording");
                });
            });
        });
    }

    fn colours(&self, ui: &mut egui::Ui) {
        section(ui, "Colour", |ui| {
            let t = theme::tokens(ui);
            egui::Grid::new("gallery_colours").num_columns(6).spacing([12.0, 8.0]).show(ui, |ui| {
                for (i, (name, c)) in t.named().into_iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, theme::size::RADIUS, c);
                        ui.painter().rect_stroke(
                            rect,
                            theme::size::RADIUS,
                            egui::Stroke::new(1.0, t.border),
                            egui::StrokeKind::Inside,
                        );
                        ui.label(theme::caption(ui, name));
                    });
                    if i % 6 == 5 {
                        ui.end_row();
                    }
                }
            });
        });
    }
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    theme::section_label(ui, title);
    body(ui);
}

/// `psconnector-view --gallery`
pub(crate) fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: {
            let v = egui::ViewportBuilder::default()
                .with_title("PsConnector · component gallery")
                .with_inner_size([1100.0, 820.0]);
            match crate::app::app_icon() {
                Some(icon) => v.with_icon(icon),
                None => v,
            }
        },
        ..Default::default()
    };
    eframe::run_native(
        "psconnector-gallery",
        options,
        Box::new(|cc| {
            crate::app::setup_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App(Gallery::new())))
        }),
    )
    .map_err(|e| anyhow::anyhow!("window error: {e}"))
}

struct App(Gallery);

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.ui(ui);
        crate::platform::text_input::follow(ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, SnapshotOptions};

    use super::*;

    fn harness(dark: bool, page: Page) -> Harness<'static, Gallery> {
        let size = match page {
            Page::Components => egui::vec2(1380.0, 1780.0),
            Page::AiChat => ai_chat::SIZE,
        };
        Harness::builder()
            .with_size(size)
            .with_accessibility_check(false)
            .with_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light })
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(|ui, g: &mut Gallery| g.ui(ui), Gallery { page, ..Gallery::new() })
    }

    /// Every component and state lays out without a PS5 or a GPU, in both themes.
    #[test]
    fn gallery_lays_out() {
        for dark in [false, true] {
            harness(dark, Page::Components).run();
            harness(dark, Page::AiChat).run();
        }
    }

    /// The gallery as an image in `design/screens/`, compared with the saved one. It renders with the GPU,
    /// so it is not part of the normal run:
    /// `cargo test -p psconnector-view gallery -- --ignored` compares,
    /// `UPDATE_SNAPSHOTS=1 cargo test -p psconnector-view gallery -- --ignored` saves new images.
    fn snapshot(dark: bool, page: Page, name: &str) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design/screens");
        let mut h = harness(dark, page);
        h.run();
        h.snapshot_options(name, &SnapshotOptions::new().output_path(dir));
    }

    #[test]
    #[ignore = "renders with the GPU; run with --ignored"]
    fn gallery_snapshot_light() {
        snapshot(false, Page::Components, "gallery-light");
    }

    #[test]
    #[ignore = "renders with the GPU; run with --ignored"]
    fn gallery_snapshot_dark() {
        snapshot(true, Page::Components, "gallery-dark");
    }

    #[test]
    #[ignore = "renders with the GPU; run with --ignored"]
    fn gallery_ai_chat_light() {
        snapshot(false, Page::AiChat, "ai-chat-light");
    }

    #[test]
    #[ignore = "renders with the GPU; run with --ignored"]
    fn gallery_ai_chat_dark() {
        snapshot(true, Page::AiChat, "ai-chat-dark");
    }
}
