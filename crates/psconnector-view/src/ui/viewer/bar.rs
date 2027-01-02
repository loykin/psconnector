//! The bar above the video: the stream's state and the macro widget; Picture, sound, Settings and ⋯.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;

use crate::input::Battery;
use crate::macros::record;
use crate::macros::{After, Plan, Runner, hms, options};
use crate::platform::desktop;
use crate::ui::theme;
use crate::ui::theme::icon;

use super::{RecSave, Viewer};

/// Characters beside Run of what was chosen for the macro; the rest is in the tooltip
const SUMMARY: usize = 40;
/// Width of a list to choose from
const LIST: f32 = 180.0;
/// Height in the menu for the macro's own options
const OWN_OPTIONS: f32 = 320.0;

impl Viewer {
    /// The bar (docs/playbooks/ui.md): on the left what is used while playing (the Guide toggle above the
    /// panel it opens, and one macro widget whose contents follow its state); on the right the stream's state,
    /// then the tools: sound, Settings and a ⋯ menu of session actions.
    pub(crate) fn bar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let runner = self.runner.clone();
        let mut r = runner.lock().unwrap();
        let r = &mut *r;
        ui.horizontal(|ui| {
            ui.set_min_height(theme::size::CONTROL);
            // right, drawn first so it keeps its place: the tools (sound · Settings · ⋯) and the status
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.more_menu(ui, r);
                let open = self.side == super::Side::Settings;
                let settings =
                    theme::icon_toggle(ui, icon::GEAR, "Settings: picture, stream, display, controller, guide", open);
                if settings.clicked() {
                    self.toggle_side(super::Side::Settings);
                }
                if self.shared.sound {
                    let muted = self.shared.muted.load(Ordering::Relaxed);
                    let glyph = if muted { icon::SPEAKER_OFF } else { icon::SPEAKER };
                    if theme::icon_button(ui, glyph, if muted { "Unmute the PS5 sound" } else { "Mute the PS5 sound" })
                        .clicked()
                    {
                        self.shared.muted.store(!muted, Ordering::Relaxed);
                        psconnector_protocol::settings::set(crate::sound::MUTED_KEY, (!muted).into());
                    }
                }
                self.status(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // left: what is used while playing; the Guide (its panel opens on this side), then the macros
                    if theme::toggle_button(ui, icon::BOOK, "Guide", self.guide_open)
                        .on_hover_text("A game guide left of the stream, notes, and the pages read per game")
                        .clicked()
                    {
                        self.guide_open = !self.guide_open;
                    }
                    theme::vsep(ui);
                    if self.shared.recorder.recording() {
                        self.recording_widget(ui);
                    } else if self.rec_save.is_some() {
                        self.save_widget(ui, r);
                    } else if macro_widget(ui, r, self.shared.pads.shown().is_some()) {
                        self.shared.recorder.start();
                    }
                    // once a drag has ended, not at every step of it
                    if r.plan_edited && !ui.input(|i| i.pointer.any_down()) {
                        r.keep_plan();
                    }
                });
            });
        });
    }

    /// The controller, its battery and the stream's size and frame rate, left of the tools: numbers that change
    /// width move nothing there. Narrow windows cut it short, then leave it out.
    fn status(&mut self, ui: &mut egui::Ui) {
        const CONTROLS: f32 = 520.0;
        let room = ui.available_width() - CONTROLS;
        if room < 60.0 {
            return;
        }
        let pad = self.shared.pads.shown();
        let battery = pad.as_deref().and_then(|name| self.shared.pad_out.battery(name));
        let mut info = format!("{}  {}", icon::GAMEPAD, pad.as_deref().unwrap_or("no controller"));
        let blocked = self.shared.pads.blocked();
        if let Some(b) = &blocked {
            info += &format!(" · {b} blocked");
        }
        if let Some(b) = battery {
            info += &format!("  {} {}", battery_icon(b), battery_level(b));
        }
        let all = self.shared.pads.all();
        if all.len() > 1 {
            info += &format!(" +{}", all.len() - 1);
        }
        let mut longest = info.clone();
        if let Some(f) = &self.shown {
            info += &format!(" · {}p{}", f.height, self.fps.fps);
            longest += &format!(" · {}p60", f.height);
        }
        let mut tip = match &self.shown {
            Some(f) => format!("{}×{} at {} frames per second", f.width, f.height, self.fps.fps),
            None => "no picture yet".into(),
        };
        if let Some(b) = battery {
            let charging = if b.charging { ", charging" } else { "" };
            tip += &format!("\nController battery: {}{charging}", battery_level(b));
        }
        if all.len() > 1 {
            tip += &format!("\nControllers: {}. Click to choose one.", all.join(", "));
        }
        if let Some(b) = &blocked {
            tip += &format!("\n{b} needs a permission. Click to see which.");
        }
        let clicked = ui
            .scope(|ui| {
                ui.set_max_width(room);
                let label = theme::steady_label(ui, &info, &longest, theme::size::CAPTION).on_hover_text(tip);
                label.interact(egui::Sense::click()).clicked()
            })
            .inner;
        if clicked {
            self.settings_section = crate::ui::settings::Section::Controller;
            self.side = super::Side::Settings;
        }
        theme::vsep(ui);
    }

    /// While recording: time, checkpoints, a Checkpoint button (or C) and Stop.
    fn recording_widget(&mut self, ui: &mut egui::Ui) {
        let (secs, checkpoints, inputs) = self.shared.recorder.progress().unwrap_or_default();
        let info = format!(
            "{} · {checkpoints} checkpoint{} · {inputs} inputs",
            hms(Duration::from_secs_f64(secs)),
            if checkpoints == 1 { "" } else { "s" }
        );
        let (mark, stop) = recording_strip(ui, &info);
        if mark && let Some(f) = self.shared.client().frame() {
            self.shared.recorder.checkpoint(&f);
        }
        if stop {
            self.stop_recording();
        }
    }

    pub(crate) fn stop_recording(&mut self) {
        if let Some(take) = self.shared.recorder.stop() {
            let name = format!("Recording {}", chrono::Local::now().format("%m-%d %H:%M"));
            self.rec_save = Some(RecSave { take, name, error: None });
        }
    }

    /// After recording: name it, Save or Discard (how often it repeats is set in the macro options).
    fn save_widget(&mut self, ui: &mut egui::Ui, r: &mut Runner) {
        let Some(s) = self.rec_save.as_mut() else { return };
        let summary = format!(
            "{} · {} checkpoints · {} inputs",
            hms(Duration::from_secs_f64(s.take.duration())),
            s.take.checkpoints(),
            s.take.inputs()
        );
        let line = s.error.clone().unwrap_or(summary);
        let (save, discard) = save_row(ui, &mut s.name, &line);
        if discard {
            self.rec_save = None;
        } else if save {
            let folder = r.sources.iter().find(|p| !p.is_file()).cloned();
            let result = match folder {
                Some(dir) => record::save(&s.take, &dir, &s.name).map_err(|e| format!("{e:#}")),
                None => Err("no macro folder to save into".to_string()),
            };
            match result {
                Ok(dir) => {
                    log::info!("recording saved to {}", dir.display());
                    let name = s.name.trim().to_string();
                    r.reload();
                    if let Ok(i) = r.find(&name) {
                        r.select(i);
                    }
                    self.rec_save = None;
                }
                Err(e) => s.error = Some(e),
            }
        }
    }

    /// Actions on the session (no settings: those are in Settings).
    fn more_menu(&self, ui: &mut egui::Ui, r: &mut Runner) {
        theme::icon_menu(ui, icon::MORE, "More", |ui| {
            ui.set_min_width(200.0);
            if theme::menu_item(ui, true, &format!("{}  Full screen", icon::FULLSCREEN))
                .on_hover_text("⌃⌘F or F11, or double-click the picture; Esc leaves it")
                .clicked()
            {
                super::set_fullscreen(ui.ctx(), true);
                ui.close();
            }
            if theme::menu_item(ui, true, &format!("{}  Reload macro list", icon::RELOAD)).clicked() {
                r.reload();
                ui.close();
            }
            ui.separator();
            if theme::menu_item(ui, true, &format!("{}  Disconnect", icon::DISCONNECT))
                .on_hover_text("Close the connection and go back to the start screen")
                .clicked()
            {
                self.shared.leave.store(true, Ordering::SeqCst);
            }
            if theme::menu_item_danger(ui, &format!("{}  Rest mode", icon::POWER))
                .on_hover_text("Put the PS5 into rest mode (this also disconnects)")
                .clicked()
            {
                r.stop();
                self.shared.client().standby();
                self.shared.leave.store(true, Ordering::SeqCst);
            }
        });
    }
}

fn battery_icon(b: Battery) -> &'static str {
    match b.percent {
        _ if b.charging => icon::BATTERY_CHARGING,
        0..10 => icon::BATTERY_EMPTY,
        10..40 => icon::BATTERY_LOW,
        40..70 => icon::BATTERY_MEDIUM,
        70..100 => icon::BATTERY_HIGH,
        _ => icon::BATTERY_FULL,
    }
}

/// The pad reports steps of ten, so the lowest is "under 10%", not empty.
fn battery_level(b: Battery) -> String {
    if b.percent < 10 { "under 10%".into() } else { format!("{}%", b.percent) }
}

/// One widget for macros, like an IDE's run widget: what it shows depends on whether a macro is running,
/// scheduled or idle, so the three never compete for space. Returns true when Record was pressed.
pub(crate) fn macro_widget(ui: &mut egui::Ui, r: &mut Runner, has_pad: bool) -> bool {
    let t = theme::tokens(ui);
    let names: Vec<String> = match &r.macros {
        Ok(list) => list.iter().map(|m| m.name.clone()).collect(),
        Err(_) => Vec::new(),
    };
    if let Some(run) = &r.running {
        let mut times = hms(run.started.elapsed());
        if let Some(d) = run.deadline {
            times += &format!(" · {} left", hms(d.saturating_duration_since(Instant::now())));
        }
        if run.plan.after == After::Standby {
            times += " · then rest";
        }
        if run.stop_sent.is_some() {
            times += " · stopping";
        } else if run.wind_down.is_some() {
            times += " · finishing";
        }
        let name = run.name.clone();
        let last = r.log.lock().unwrap().back().cloned().unwrap_or_default();
        if running_strip(ui, &name, &times, &last) {
            r.stop();
        }
        return false;
    }
    if let Some(sc) = &r.scheduled {
        let name = names.get(sc.index).cloned().unwrap_or_default();
        let wait = sc.at.duration_since(SystemTime::now()).unwrap_or_default();
        let label = format!("{name} · {}", sc.label);
        if scheduled_strip(ui, &label, &format!("in {}", hms(wait))) {
            r.cancel_schedule();
        }
        return false;
    }
    let chosen = r.chosen.lock().unwrap().take();
    if let Some(dir) = chosen {
        r.add(dir);
    }
    if r.adding.is_some() {
        adding_row(ui, r);
        return false;
    }
    let has = !names.is_empty();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        theme::joined_start(ui, |ui| {
            let mut selected = r.selected;
            let shown = names.get(selected).map_or("no macros", |n| n.as_str());
            let combo = theme::select(ui, "macro", shown, LIST, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if theme::menu_choice(ui, selected == i, n).clicked() {
                        selected = i;
                    }
                }
                if desktop::FOLDER_DIALOG {
                    if has {
                        ui.separator();
                    }
                    let add = theme::menu_item(ui, true, &format!("{}  Add macro…", icon::PLUS))
                        .on_hover_text("Choose a macro's folder. It stays where it is.");
                    if add.clicked() {
                        let (to, ctx) = (r.chosen.clone(), ui.ctx().clone());
                        desktop::choose_folder(&crate::cli::home(), move |dir| {
                            *to.lock().unwrap() = Some(dir);
                            ctx.request_repaint();
                        });
                        ui.close();
                    }
                }
            });
            if let Err(e) = &r.macros {
                combo.on_hover_text(e.clone());
            }
            if selected != r.selected {
                r.choose(selected);
            }
        });
        if theme::end_button(ui, icon::PLAY, t.accent, has).on_hover_text("Run the macro now").clicked() {
            r.start();
        }
    });
    let chosen = r.macros.as_ref().ok().and_then(|l| l.get(r.selected));
    let recording = chosen.is_some_and(|m| m.recording.is_some());
    let deletable = match chosen {
        _ if recording => Some("recording"),
        Some(m) if m.by_ai => Some("macro"),
        _ => None,
    };
    let (name, own) = chosen.map(|m| (m.name.clone(), m.options.clone())).unwrap_or_default();
    // what is chosen, or all there is to choose while nothing was changed
    let chosen = options::line(&own, &r.plan.values, r.plan.values == options::defaults(&own));
    let short: String = chosen.chars().take(SUMMARY).collect();
    let short = if short == chosen { short } else { format!("{}…", short.trim_end()) };
    // what the macro asks for has a button of its own, there only with a macro that asks: the other menu is the same
    // for every macro
    if !own.is_empty() {
        let r = &mut *r;
        theme::text_menu(ui, &short, &chosen, |ui| {
            let before = r.plan.values.clone();
            egui::ScrollArea::vertical().max_height(OWN_OPTIONS).show(ui, |ui| {
                option_rows(ui, &own, &mut r.plan.values);
            });
            r.plan_edited |= r.plan.values != before;
        })
        .on_hover_text(format!("What {name} lets you choose\n{chosen}"));
    }
    let menu = |ui: &mut egui::Ui| {
        ui.set_min_width(280.0);
        let before = r.plan.clone();
        theme::section_label(ui, "Macro options");
        egui::Grid::new("macro_options").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
            if recording {
                ui.label("Repeat");
                theme::number(ui, &mut r.plan.repeat, 0..=100_000, 0.2, |n| match n {
                    0 => "until stopped".into(),
                    n => format!("{n} times"),
                })
                .on_hover_text("How many times the recording plays. Drag or type; 0 = until you stop it");
                ui.end_row();
            }
            ui.label("Stop after");
            theme::number(ui, &mut r.plan.limit_min, 0..=24 * 60, 1.0, |n| match n {
                0 => "never".into(),
                n => format!("{n} minutes"),
            })
            .on_hover_text(
                "A time limit in minutes. Drag or type; 0 = never. When it is reached, a macro that checks \
                 ps.should_stop() (recordings do, after each lap) gets 2 minutes to finish; others are stopped \
                 right away.",
            );
            ui.end_row();
            ui.label("When done");
            theme::segmented(ui, &mut r.plan.after, &[(After::Nothing, "Nothing"), (After::Standby, "Rest mode")]);
            ui.end_row();
            ui.label("Start at");
            ui.horizontal(|ui| {
                ui.add(theme::field(&mut r.at_text, theme::size::CONTROL).hint_text("HH:MM").desired_width(64.0))
                    .on_hover_text("HH:MM (today, or tomorrow if already past) or +MINUTES");
                let can = has && !r.at_text.trim().is_empty();
                if theme::compact_ghost(ui, can, &format!("{}  Schedule", icon::CLOCK)).clicked() {
                    r.schedule_selected();
                    ui.close();
                }
            });
            ui.end_row();
        });
        r.plan_edited |= r.plan != before;
        ui.separator();
        ui.label(theme::caption(ui, run_summary(&r.plan, recording)));
        if r.selected_added().is_some() {
            ui.separator();
            let remove = theme::menu_item(ui, true, &format!("{}  Remove from the list", icon::CLOSE));
            if remove.on_hover_text("Its folder and files stay where they are").clicked() {
                r.remove_selected();
                ui.close();
            }
        } else if let Some(what) = deletable {
            delete_macro(ui, r, what);
        }
        let last = match &r.macros {
            Err(e) => e.clone(),
            Ok(_) => r.last_exit.clone().map(|e| format!("Last run: {e}")).unwrap_or_default(),
        };
        if !last.is_empty() {
            ui.separator();
            ui.label(theme::caption(ui, last));
        }
    };
    let about = "Repeat, time limit, what to do afterwards, start time";
    theme::icon_menu(ui, icon::SLIDERS, about, menu);
    // the settings that change what ▶ does stay visible without opening the menu
    let mut summary = Vec::new();
    if recording {
        summary.push(if r.plan.repeat == 0 { "∞".to_string() } else { format!("{}×", r.plan.repeat) });
    }
    if r.plan.limit_min > 0 {
        summary.push(format!("{} min", r.plan.limit_min));
    }
    if r.plan.after == After::Standby {
        summary.push("then rest".into());
    }
    if !summary.is_empty() {
        ui.label(theme::caption(ui, summary.join(" · "))).on_hover_text(run_summary(&r.plan, recording));
    }
    theme::vsep(ui);
    let rec = theme::compact_ghost(ui, has_pad, &format!("{}  Record", icon::RECORD))
        .on_hover_text(
            "Record what you do with the controller as a new macro. Mark checkpoints while recording (C) \
             where the replay should wait for the screen.",
        )
        .on_disabled_hover_text("Connect a controller to this computer to record");
    rec.clicked()
}

/// The macro's own options, one in a row.
pub(crate) fn option_rows(ui: &mut egui::Ui, own: &[options::Opt], values: &mut options::Values) {
    egui::Grid::new("own_options").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
        for o in own {
            let Some(value) = values.get_mut(&o.key) else { continue };
            ui.label(&o.label);
            match &o.kind {
                options::Kind::Number { min, max } => {
                    let mut n = value.as_i64().unwrap_or(*min);
                    if theme::stepper(ui, &o.label, &mut n, *min, *max) {
                        *value = n.into();
                    }
                }
                options::Kind::Switch => {
                    let mut on = value.as_bool().unwrap_or_default();
                    if theme::segmented(ui, &mut on, &[(false, "Off"), (true, "On")]) {
                        *value = on.into();
                    }
                }
                options::Kind::Choice(all) => {
                    let mut i = all.iter().position(|c| value == c).unwrap_or_default();
                    let choices: Vec<_> = all.iter().enumerate().map(|(i, c)| (i, c.as_str())).collect();
                    let before = i;
                    if all.len() <= 4 && all.iter().map(|c| c.chars().count()).sum::<usize>() <= 24 {
                        theme::segmented(ui, &mut i, &choices);
                    } else {
                        theme::select(ui, &o.key, &all[i], LIST, |ui| {
                            for (n, c) in choices {
                                if theme::menu_choice(ui, i == n, c).clicked() {
                                    i = n;
                                }
                            }
                        });
                    }
                    if i != before {
                        *value = all[i].clone().into();
                    }
                }
            }
            ui.end_row();
        }
    });
}

/// A chosen folder without a macro in it: the command to run there, or why it cannot be added.
pub(crate) fn adding_row(ui: &mut egui::Ui, r: &mut Runner) {
    let Some(a) = &mut r.adding else { return };
    let (mut add, mut cancel) = (false, false);
    let folder = a.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let has_command = a.cmd.is_some();
    ui.horizontal(|ui| {
        if let Some(cmd) = &mut a.cmd {
            ui.label(theme::caption(ui, format!("Command to run in {folder}")));
            let field = ui
                .add(theme::field(cmd, theme::size::CONTROL).hint_text("python3 -u main.py").desired_width(220.0))
                .on_hover_text("This folder has no macro.json yet: one with this command is saved in it.");
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            add = theme::primary(ui, !cmd.trim().is_empty(), "Add").clicked() || enter;
        }
        cancel = theme::ghost(ui, true, if has_command { "Cancel" } else { "Close" }).clicked();
        if let Some(e) = &a.error {
            let text = egui::RichText::new(format!("Not added: {e}")).color(theme::tokens(ui).danger_text);
            ui.add(egui::Label::new(text).truncate()).on_hover_text(e);
        }
    });
    if cancel {
        r.adding = None;
    } else if add {
        r.finish_adding();
    }
}

/// Delete for a recording or a macro by an AI, with a second click to confirm.
fn delete_macro(ui: &mut egui::Ui, r: &mut Runner, what: &str) {
    let id = ui.scope_id().with("delete_macro_confirm");
    let name = r.macros.as_ref().ok().and_then(|l| l.get(r.selected)).map(|m| m.name.clone()).unwrap_or_default();
    // the confirmation belongs to one macro: picking another one cancels it
    let confirming = ui.data(|d| d.get_temp::<String>(id)).is_some_and(|n| n == name);
    ui.separator();
    if !confirming {
        // the menu stays for the question
        if theme::menu_item_danger(ui, &format!("{}  Delete {what}", icon::TRASH)).clicked() {
            ui.data_mut(|d| d.insert_temp(id, name));
        }
        return;
    }
    let (delete, cancel) = delete_confirm(ui, &name);
    if delete {
        ui.data_mut(|d| d.remove::<String>(id));
        match r.delete_selected() {
            Ok(msg) => r.last_exit = Some(msg),
            Err(e) => r.last_exit = Some(format!("Not deleted: {e}")),
        }
    }
    if cancel {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

// ---- the macro widget's states as plain views (also drawn by the component gallery) ----

/// A macro running: dot, name, times and Stop; then the macro's last log line. True when Stop was pressed.
pub(crate) fn running_strip(ui: &mut egui::Ui, name: &str, times: &str, last_line: &str) -> bool {
    let t = theme::tokens(ui);
    let stop = theme::state_strip(ui, t.accent_soft, t.accent, |ui| {
        theme::status_dot(ui, t.success);
        ui.label(name);
        theme::steady_label(ui, times, times, theme::size::BODY);
        theme::end_button(ui, icon::STOP, t.danger, true).on_hover_text("Stop the macro").clicked()
    });
    ui.add_space(6.0);
    ui.add(egui::Label::new(egui::RichText::new(last_line).size(theme::size::CAPTION).color(t.faint)).truncate());
    stop
}

/// A run waiting for its start time. True when Cancel was pressed.
pub(crate) fn scheduled_strip(ui: &mut egui::Ui, label: &str, wait: &str) -> bool {
    let t = theme::tokens(ui);
    theme::state_strip(ui, egui::Color32::TRANSPARENT, t.faint, |ui| {
        ui.label(egui::RichText::new(icon::CLOCK).color(t.muted));
        ui.label(label);
        theme::steady_label(ui, wait, wait, theme::size::BODY);
        theme::end_ghost(ui, "Cancel").clicked()
    })
}

/// Recording the pad: time, counts, Checkpoint and Stop. Returns (checkpoint, stop) pressed.
pub(crate) fn recording_strip(ui: &mut egui::Ui, info: &str) -> (bool, bool) {
    let t = theme::tokens(ui);
    theme::state_strip(ui, t.danger_soft, t.danger, |ui| {
        theme::status_dot(ui, t.danger);
        ui.label("Recording");
        // the counts grow by a digit or two
        theme::steady_label(ui, info, &format!("{info}00"), theme::size::BODY);
        let mark = theme::compact_ghost(ui, true, &format!("{}  Checkpoint", icon::FLAG))
            .on_hover_text(
                "Press when the screen shows something the replay should wait for (a menu, the end of a \
                 load, a place). The replay waits here until the screen looks like this again. Key: C",
            )
            .clicked();
        (mark, theme::end_button(ui, icon::STOP, t.danger, true).on_hover_text("Stop recording").clicked())
    })
}

/// Naming a finished recording: name field, Save, Discard and a line under them. Returns (save, discard).
pub(crate) fn save_row(ui: &mut egui::Ui, name: &mut String, line: &str) -> (bool, bool) {
    let t = theme::tokens(ui);
    ui.label(egui::RichText::new(icon::RECORD).color(t.danger));
    let resp = ui.add(theme::field(name, theme::size::CONTROL).desired_width(170.0));
    let mut save = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    save |= theme::primary(ui, true, &format!("{}  Save", icon::SAVE)).clicked();
    let discard = theme::ghost(ui, true, "Discard").clicked();
    ui.label(theme::caption(ui, line));
    (save, discard)
}

/// The second step of deleting a recording. Returns (delete, cancel) pressed.
pub(crate) fn delete_confirm(ui: &mut egui::Ui, name: &str) -> (bool, bool) {
    let where_to = crate::platform::files::deleted_goes();
    ui.label(theme::caption(ui, format!("Delete “{name}”? {where_to}")));
    ui.horizontal(|ui| (theme::destructive(ui, true, "Delete").clicked(), theme::ghost(ui, true, "Cancel").clicked()))
        .inner
}

/// What ▶ will do with these options, in one sentence.
fn run_summary(plan: &Plan, recording: bool) -> String {
    let what = match (recording, plan.repeat) {
        (false, _) => "Runs the macro".to_string(),
        (true, 0) => "Plays the recording over and over".to_string(),
        (true, 1) => "Plays the recording once".to_string(),
        (true, n) => format!("Plays the recording {n} times"),
    };
    let until = match (recording && plan.repeat > 0, plan.limit_min) {
        (_, 0) if recording && plan.repeat == 0 => " until you stop it".to_string(),
        (_, 0) => String::new(),
        (true, m) => format!(", or stops after {m} minutes if that comes first"),
        (false, m) => format!(" for at most {m} minutes"),
    };
    let after = if plan.after == After::Standby { ", then puts the PS5 in rest mode" } else { "" };
    format!("{what}{until}{after}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Changing numbers must not move what follows them on the bar.
    #[test]
    fn numbers_keep_their_width() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h =
            Harness::builder().with_size(egui::vec2(700.0, 60.0)).with_accessibility_check(false).build_ui_state(
                |ui, info: &mut String| {
                    // the fonts are there from the next pass on
                    if ui.ctx().cumulative_pass_nr() == 0 {
                        return crate::app::setup_fonts(ui.ctx());
                    }
                    ui.horizontal(|ui| {
                        theme::steady_label(ui, info, "100% · 1080p60", theme::size::CAPTION);
                        ui.label("after");
                    });
                },
                String::new(),
            );
        let mut at = Vec::new();
        for info in ["100% · 1080p60", "100% · 1080p61", "90% · 1080p59", "90% · 1080p8", "70% · 1080p11"] {
            *h.state_mut() = info.into();
            h.run_steps(2);
            at.push(h.get_by_label("after").rect().min.x);
        }
        assert!(at.iter().all(|x| *x == at[0]), "{at:?}");
    }

    /// Adding a macro is in the list itself, also when the list is empty.
    #[test]
    fn a_macro_is_added_from_the_list() {
        use egui_kittest::{Harness, kittest::Queryable};
        let def = |name: &str| crate::macros::macro_def(&serde_json::json!({ "name": name, "cmd": "x" }), None, None);
        let list = std::env::var("PSCONNECTOR_TEST_SHOT_MACRO").map(|_| vec![def("One").unwrap(), def("Two").unwrap()]);
        let r = Runner::new(list.map_err(|_| "no macros".into()), Vec::new(), 0);
        let mut h =
            Harness::builder().with_size(egui::vec2(700.0, 160.0)).with_accessibility_check(false).build_ui_state(
                |ui, r: &mut Runner| {
                    crate::app::setup_fonts(ui.ctx());
                    theme::apply(ui.ctx());
                    ui.horizontal(|ui| macro_widget(ui, r, true));
                },
                r,
            );
        h.run_steps(3);
        h.get_by_role(egui::accesskit::Role::ComboBox).click();
        h.run_steps(4);
        assert_eq!(h.query_by_label_contains("Add macro").is_some(), desktop::FOLDER_DIALOG);
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_MACRO") {
            h.render().unwrap().save(to).unwrap();
        }
    }

    /// The macro's own options have a button and a menu to themselves, and what is chosen is on the button.
    #[test]
    fn a_macros_own_options_are_set_in_the_menu() {
        use egui_kittest::{Harness, kittest::Queryable};
        let options = serde_json::json!([
            {"key": "earth", "label": "땅", "max": 99}, {"key": "water", "label": "물", "max": 99},
            {"key": "fire", "label": "불", "max": 99}, {"key": "wind", "label": "바람", "max": 99},
            {"key": "king", "label": "왕", "max": 99}, {"key": "then", "label": "실패하면", "choices": ["계속", "멈춤"]},
        ]);
        let def = serde_json::json!({"name": "조불", "cmd": "x", "limit_min": 60, "options": options});
        let r = Runner::new(Ok(vec![crate::macros::macro_def(&def, None, None).unwrap()]), Vec::new(), 0);
        let mut h =
            Harness::builder().with_size(egui::vec2(760.0, 560.0)).with_accessibility_check(false).build_ui_state(
                |ui, r: &mut Runner| {
                    crate::app::setup_fonts(ui.ctx());
                    theme::apply(ui.ctx());
                    ui.horizontal(|ui| macro_widget(ui, r, true));
                },
                r,
            );
        h.run_steps(3);
        // nothing chosen yet: the button says what there is
        h.get_by_label_contains("땅 0 · 물 0").click();
        h.run_steps(4);
        assert!(h.query_by_label("Stop after").is_none(), "only the macro's own");
        for (button, times) in [("땅: ten more", 1), ("물: one more", 5), ("왕: one more", 3), ("왕: one less", 1)]
        {
            for _ in 0..times {
                h.get_by_label(button).click();
                h.run_steps(2);
            }
        }
        h.get_by_label("멈춤").click();
        h.run_steps(3);
        let v = &h.state().plan.values;
        assert_eq!(
            (&v["earth"], &v["water"], &v["king"], &v["then"]),
            (&10.into(), &5.into(), &2.into(), &"멈춤".into())
        );
        assert!(h.query_by_label_contains("땅 10 · 물 5 · 왕 2").is_some());
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_OPTIONS") {
            h.render().unwrap().save(to).unwrap();
        }
        h.get_by_label("땅: back to 0").click();
        h.run_steps(3);
        assert_eq!(h.state().plan.values["earth"], 0);
        // what every macro has is in the other menu
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.get_by_label(icon::SLIDERS).click();
        h.run_steps(4);
        assert!(h.query_by_label("Stop after").is_some() && h.query_by_label("땅: one more").is_none());
        // and a macro that asks for nothing has no button for it
        let plain = serde_json::json!({"name": "plain", "cmd": "x"});
        let plain = crate::macros::macro_def(&plain, None, None).unwrap();
        *h.state_mut() = Runner::new(Ok(vec![plain]), Vec::new(), 0);
        h.run_steps(3);
        assert!(h.query_by_label_contains("물 5").is_none() && h.query_by_label(icon::SLIDERS).is_some());
    }

    /// However the player clicks beside an open menu, it closes; a press that starts in it does not close it.
    #[test]
    fn a_menu_closes_on_any_press_beside_it() {
        use egui_kittest::{Harness, kittest::Queryable};
        let empty = egui::pos2(600.0, 400.0);
        for (what, menu, at, steps, drift, closes) in [
            ("a click", "earth 0", empty, 1, 0.0, true),
            ("a long press", "earth 0", empty, 60, 0.0, true),
            ("a press that moves", "earth 0", empty, 2, 12.0, true),
            ("a long press, common menu", icon::SLIDERS, empty, 60, 0.0, true),
            ("a long press on its button", "earth 0", egui::pos2(260.0, 22.0), 60, 0.0, true),
            ("another window", "earth 0", empty, 0, 0.0, true),
            ("the title bar", "earth 0", empty, 0, 1.0, true),
            ("a number dragged in it out of it", "earth 0", egui::pos2(0.0, 0.0), 2, 400.0, false),
        ] {
            let def = serde_json::json!({"name": "m", "cmd": "x", "options": [{"key": "earth", "max": 99}]});
            let r = Runner::new(Ok(vec![crate::macros::macro_def(&def, None, None).unwrap()]), Vec::new(), 0);
            let mut h =
                Harness::builder().with_size(egui::vec2(760.0, 560.0)).with_accessibility_check(false).build_ui_state(
                    |ui, r: &mut Runner| {
                        crate::app::setup_fonts(ui.ctx());
                        theme::apply(ui.ctx());
                        ui.interact(ui.max_rect(), ui.scope_id().with("video"), egui::Sense::click());
                        ui.horizontal(|ui| macro_widget(ui, r, true));
                    },
                    r,
                );
            h.run_steps(3);
            h.get_by_label(menu).click();
            h.run_steps(4);
            assert!(egui::Popup::is_any_open(&h.ctx), "{what}");
            let at = if closes {
                at
            } else {
                h.get_by_label("earth: one less").rect().left_center() - egui::vec2(20.0, 0.0)
            };
            if steps == 0 && drift > 0.0 {
                theme::pressed_outside(&h.ctx);
            } else if steps == 0 {
                h.event(egui::Event::WindowFocused(false));
            } else {
                let button = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                h.event(egui::Event::PointerMoved(at));
                h.step();
                h.event(button(at, true));
                h.run_steps(steps);
                let to = at + egui::vec2(drift, 0.0);
                h.event(egui::Event::PointerMoved(to));
                h.step();
                h.event(button(to, false));
            }
            h.run_steps(3);
            assert_eq!(egui::Popup::is_any_open(&h.ctx), !closes, "{what}");
        }
    }

    #[test]
    fn run_summary_says_what_play_will_do() {
        let plan = |repeat, limit_min, after| Plan { repeat, limit_min, after, ..Plan::default() };
        assert_eq!(
            run_summary(&plan(0, 0, After::Nothing), true),
            "Plays the recording over and over until you stop it."
        );
        assert_eq!(
            run_summary(&plan(5, 30, After::Standby), true),
            "Plays the recording 5 times, or stops after 30 minutes if that comes first, then puts the PS5 in rest mode."
        );
        assert_eq!(
            run_summary(&plan(0, 45, After::Nothing), true),
            "Plays the recording over and over for at most 45 minutes."
        );
        assert_eq!(run_summary(&plan(0, 0, After::Nothing), false), "Runs the macro.");
    }
}
