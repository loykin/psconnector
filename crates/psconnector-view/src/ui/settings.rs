//! Settings: choices kept between runs, in one panel that is the same on the start screen and in the viewer
//! (docs/playbooks/ui.md). A list on the left picks a section; each section is one purpose:
//!
//! - Picture (only while streaming): the live picture adjustment and the game presets
//!   (`ui/viewer/picture_panel.rs`), kept for the next session; the panel sits beside the video so the change
//!   can be watched.
//! - Stream: what the console sends (agreed when connecting, so a change while streaming reconnects), with
//!   the common combinations in Quick setup on top.
//! - Display: how this computer scales the picture to the window.
//! - Controller: the connected pad's own settings.
//! - Guide: the guide panel's search site, whether a known game opens its page, and the other names of the game
//!   chosen there (ADR 0004).
//! - Appearance: light or dark, for the whole app.
//! - Folders: where macros, recordings, games and notes are kept (`folders.rs`).
//!
//! What a section offers follows the stream's plan (`Stream::plan`).
//!
//! Measured button to changed frame on a PS5 (M2 Pro, wired): every SDR stream 161-176 ms whatever the
//! resolution or codec, HDR 15-20 ms more, AI upscaling 3-5 ms more.

use std::sync::Mutex;

use eframe::egui;
use psconnector::VideoCodec;

use crate::folders::Folder;
use crate::guide::Guide;
use crate::input::PadOutput;
use crate::input::labels::Labels;
use crate::input::pads::{Control, Pads};
use crate::platform::{desktop, hid};
use crate::quality::Quality;
use crate::ui::theme;
use crate::video::gpu::GpuVideo;
use crate::video::light::Light;
use crate::video::plan::{self, Plan};
use crate::video::upscale::Mode;

/// Width of the settings panel: the section list and the section.
pub(crate) const WIDTH: f32 = 470.0;
const LIST_WIDTH: f32 = 104.0;

/// The sections, one per purpose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Section {
    Picture,
    #[default]
    Stream,
    Display,
    Controller,
    Guide,
    Appearance,
    Folders,
}

impl Section {
    const ALL: [Section; 7] = [
        Section::Picture,
        Section::Stream,
        Section::Display,
        Section::Controller,
        Section::Guide,
        Section::Appearance,
        Section::Folders,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Stream => "Stream",
            Self::Display => "Display",
            Self::Controller => "Controller",
            Self::Picture => "Picture",
            Self::Guide => "Guide",
            Self::Appearance => "Appearance",
            Self::Folders => "Folders",
        }
    }
}

/// What the console is asked to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stream {
    pub(crate) quality: Quality,
    pub(crate) codec: VideoCodec,
}

impl Stream {
    /// The stages this stream goes through.
    pub(crate) fn plan(self) -> Plan {
        plan::plan(self.quality, self.codec)
    }
}

/// The common combinations of stream and AI upscaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Quick {
    Standard,
    Hdr,
    LightNetwork,
}

impl Quick {
    pub(crate) const ALL: [Quick; 3] = [Quick::Standard, Quick::Hdr, Quick::LightNetwork];

    fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Hdr => "HDR",
            Self::LightNetwork => "Light network",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Standard => "1080p, H.264. As fast as any stream.",
            Self::Hdr => "1080p HDR. Brighter highlights; 15-20 ms more delay.",
            Self::LightNetwork => "720p, a third less data. AI upscaling makes it 1080p where the Mac has it.",
        }
    }

    pub(crate) fn stream(self) -> Stream {
        match self {
            Self::Standard => Stream { quality: Quality::Hd1080, codec: VideoCodec::H264 },
            Self::Hdr => Stream { quality: Quality::Hd1080, codec: VideoCodec::H265Hdr },
            Self::LightNetwork => Stream { quality: Quality::Hd720, codec: VideoCodec::H264 },
        }
    }

    /// AI upscaling with this choice (where its stream can take it).
    pub(crate) fn ai(self) -> bool {
        self == Self::LightNetwork && self.stream().plan().decode.ai_upscale
    }

    /// The quick choice these settings are, if any.
    pub(crate) fn of(stream: Stream, ai: bool) -> Option<Quick> {
        Self::ALL.into_iter().find(|q| q.stream() == stream && q.ai() == ai)
    }
}

/// The local controller: its name (None when there is none) and where its own settings are.
pub(crate) struct Pad<'a> {
    pub(crate) name: Option<String>,
    pub(crate) output: &'a dyn PadOutput,
    pub(crate) pads: &'a Pads,
}

/// How the stream group is drawn.
pub(crate) struct StreamState {
    pub(crate) current: Stream,
    /// false while a connection or reconnection is under way
    pub(crate) enabled: bool,
    /// streaming now: a change reconnects
    pub(crate) live: bool,
}

/// The settings panel. Returns whether it was closed and a new stream when one was picked; display and
/// controller changes are applied here. `picture` draws the Picture section, which only the viewer has,
/// as it has the `game` of the guide panel.
pub(crate) fn panel(
    ui: &mut egui::Ui,
    section: &mut Section,
    stream: &StreamState,
    gpu: Option<&GpuVideo>,
    pad: Pad,
    game: Option<&Mutex<Guide>>,
    mut picture: Option<&mut dyn FnMut(&mut egui::Ui)>,
) -> (bool, Option<Stream>) {
    if picture.is_none() && *section == Section::Picture {
        *section = Section::default();
    }
    let mut picked = None;
    let closed = theme::side_panel(ui, "settings", WIDTH, "Settings", None, |ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_WIDTH);
                for s in Section::ALL.into_iter().filter(|s| *s != Section::Picture || picture.is_some()) {
                    if theme::nav_item(ui, *section == s, s.label(), LIST_WIDTH).clicked() {
                        *section = s;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| match section {
                Section::Picture => {
                    if let Some(draw) = picture.as_mut() {
                        draw(ui);
                    }
                }
                Section::Stream => picked = stream_section(ui, stream, gpu, VideoCodec::available),
                Section::Display => match gpu {
                    Some(g) => display(ui, g, stream.current),
                    None => {
                        ui.label(theme::muted(ui, "This window draws without the GPU path; nothing to set."));
                    }
                },
                Section::Controller => controller(ui, &pad),
                Section::Guide => {
                    guide(ui);
                    ui.add_space(12.0);
                    match game {
                        Some(g) => other_names(ui, &mut g.lock().unwrap()),
                        None => {
                            ui.label(theme::caption(ui, "While streaming, a game's other names are here too."));
                        }
                    }
                }
                Section::Appearance => appearance(ui),
                Section::Folders => folders(ui),
            });
        });
    });
    // a stream the AI upscaler cannot take turns it off, whichever section is shown
    if let Some(g) = gpu {
        fit_ai(g, picked.unwrap_or(stream.current));
    }
    (closed, picked)
}

/// Turns AI upscaling off for a stream it does not work on (Light network turns it on again).
pub(crate) fn fit_ai(gpu: &GpuVideo, stream: Stream) {
    let mut u = gpu.upscale();
    if u.ai && !stream.plan().decode.ai_upscale {
        u.ai = false;
        gpu.set_upscale(u, true);
    }
}

/// The connected pad's own settings (none for most pads).
fn controller(ui: &mut egui::Ui, pad: &Pad) {
    if let (Some(blocked), Some(permission)) = (pad.pads.blocked(), hid::KEYBOARD_PERMISSION) {
        ui.label(format!("{}  {blocked} is blocked", theme::icon::GAMEPAD));
        ui.label(theme::muted(ui, format!("{}.", permission.advice)));
        ui.add_space(4.0);
        if theme::secondary(ui, true, permission.button).clicked() {
            let _ = desktop::open_url(permission.page);
        }
        ui.add_space(12.0);
    }
    let Some(name) = &pad.name else {
        ui.label(theme::muted(ui, "No controller connected."));
        ui.label(theme::caption(ui, "Connect one by USB or Bluetooth; its settings show here."));
        return;
    };
    let (pads, pad) = (pad.pads, pad.output);
    theme::section_label(ui, "Connected");
    which_pad(ui, pads, name);
    ui.add_space(12.0);
    for setting in &pad.settings() {
        theme::section_label(ui, setting.label);
        let mut value = setting.value;
        let choices: Vec<_> = setting.choices.iter().map(|c| (c.value, c.label)).collect();
        if theme::segmented(ui, &mut value, &choices) {
            pad.set_setting(setting.id, value);
        }
        if let Some(c) = setting.choices.iter().find(|c| c.value == value) {
            ui.label(theme::caption(ui, c.hint));
        }
        ui.add_space(12.0);
    }
    buttons(ui, pads, name);
}

/// The pad, or which of several to play with.
fn which_pad(ui: &mut egui::Ui, pads: &Pads, name: &str) {
    const ANY: &str = "Any of them";
    let all = pads.all();
    if all.len() < 2 {
        ui.label(format!("{}  {name}", theme::icon::GAMEPAD));
        return;
    }
    let only = pads.only();
    for (pad, label) in std::iter::once((None, ANY)).chain(all.iter().map(|p| (Some(p), p.as_str()))) {
        let text = if pad.is_some() { format!("{}  {label}", theme::icon::GAMEPAD) } else { label.into() };
        if theme::nav_item(ui, pad == only.as_ref(), &text, ui.available_width()).clicked() {
            pads.play_with(pad.map(String::as_str));
        }
    }
    let about = match only {
        Some(_) => "Only this one plays. If it is disconnected, the others do until it is back.".into(),
        None => format!("All of them play. Below are the settings of the one used last: {name}."),
    };
    ui.label(theme::caption(ui, about));
}

/// What each button of the pad is on the PS5.
fn buttons(ui: &mut egui::Ui, pads: &Pads, pad: &str) {
    let (looking, last) = (egui::Id::unique("find_button"), egui::Id::unique("found_button"));
    ui.horizontal(|ui| {
        theme::section_label(ui, "Buttons");
        if pads.changed(pad) {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::link(ui, "Reset all").clicked() {
                    pads.reset(pad);
                }
            });
        }
    });
    let mut find = ui.data(|d| d.get_temp::<bool>(looking)).unwrap_or(false);
    let mut scroll = false;
    if find && let Some((found_on, control)) = pads.found() {
        find = false;
        // one pressed on another pad shows that pad from the next frame on
        scroll = true;
        ui.data_mut(|d| d.insert_temp(last, (found_on, control)));
    }
    let text = if find { "Press it on the controller…" } else { "Find a button" };
    let about = "Press a button to see which one it is here. That press is not sent to the PS5.";
    if theme::toggle_button(ui, theme::icon::SEARCH, text, find).on_hover_text(about).clicked() {
        find = !find;
    }
    if find {
        pads.look();
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    ui.data_mut(|d| d.insert_temp(looking, find));
    let found = ui.data(|d| d.get_temp::<(String, Control)>(last)).filter(|(on, _)| on == pad).map(|(_, c)| c);
    if let Some(advice) = pads.advice(pad) {
        ui.label(theme::caption(ui, advice));
    }
    ui.add_space(4.0);
    let labels = pads.labels(pad);
    for control in pads.controls(pad) {
        let target = pads.target(pad, &control);
        let name = control_name(&labels, &control);
        let row = ui.horizontal(|ui| {
            let t = theme::tokens(ui);
            let color = if found.as_ref() == Some(&control) { t.accent_text } else { t.text };
            let space = egui::vec2(ui.available_width() - CHOICE, theme::size::CONTROL);
            ui.allocate_ui_with_layout(space, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(space.x - ui.spacing().item_spacing.x);
                ui.colored_label(color, &name);
            });
            theme::select(ui, &name, &target.map_or(NOTHING.into(), target_name), CHOICE, |ui| {
                for b in psconnector::Button::ALL.into_iter().map(Some).chain([None]) {
                    if theme::menu_choice(ui, b == target, &b.map_or(NOTHING.into(), target_name)).clicked() {
                        pads.choose(pad, &control, b);
                    }
                }
            });
        });
        if scroll && found.as_ref() == Some(&control) {
            row.response.scroll_to_me(Some(egui::Align::Center));
        }
    }
    ui.add_space(4.0);
    ui.label(theme::caption(ui, "A button that is not in the list is added when it is pressed."));
}

/// Width of the list of PS5 buttons
const CHOICE: f32 = 130.0;
const NOTHING: &str = "Nothing";

/// The PS5's button, with its picture if it has one.
fn target_name(b: psconnector::Button) -> String {
    use psconnector::Button as B;
    use theme::icon;
    let (icon, name) = match b {
        B::Up => (icon::DPAD_UP, "D-pad up"),
        B::Down => (icon::DPAD_DOWN, "D-pad down"),
        B::Left => (icon::DPAD_LEFT, "D-pad left"),
        B::Right => (icon::DPAD_RIGHT, "D-pad right"),
        B::L1 => return "L1".into(),
        B::R1 => return "R1".into(),
        B::L2 => return "L2".into(),
        B::R2 => return "R2".into(),
        B::Cross => (icon::CROSS, "Cross"),
        B::Circle => (icon::CIRCLE, "Circle"),
        B::Square => (icon::SQUARE, "Square"),
        B::Triangle => (icon::TRIANGLE, "Triangle"),
        B::Options => (icon::LIST, "Options"),
        B::Share => (icon::SHARE, "Create"),
        B::Ps => (icon::GAMEPAD, "PS"),
        B::L3 => (icon::STICK, "L3"),
        B::R3 => (icon::STICK, "R3"),
        B::Touchpad => (icon::TOUCHPAD, "Touchpad"),
    };
    format!("{icon}  {name}")
}

/// What is printed on the pad; on one nobody knows, where the button is.
fn control_name(labels: &Labels, control: &Control) -> String {
    match control {
        Control::Button(b) => labels.of(b.0).map_or_else(|| target_name(b.0), Into::into),
        Control::Other(name) => name.clone(),
    }
}

/// The guide panel: where searches go, and whether choosing a game opens its last page.
fn guide(ui: &mut egui::Ui) {
    theme::section_label(ui, "When you choose a game");
    let mut open = crate::guide::open_on_game();
    if theme::checkbox(ui, true, &mut open, "Open its last page at once").changed() {
        crate::guide::set_open_on_game(open);
    }
    ui.label(theme::caption(ui, "Off: its start page shows first. Nothing else is loaded until you search or click."));
    ui.add_space(12.0);
    theme::section_label(ui, "Search site");
    let id = ui.scope_id().with("guide_search_site");
    let mut site = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(crate::guide::search_site);
    let r = ui.add(theme::field(&mut site, theme::size::CONTROL).desired_width(f32::INFINITY));
    if r.lost_focus() {
        if crate::guide::web_address(&site).is_some() {
            crate::guide::set_search_site(&site);
        }
        ui.data_mut(|d| d.remove::<String>(id));
    } else if r.changed() || r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, site));
    }
    ui.label(theme::caption(
        ui,
        format!(
            "The search words are added to the end of this address. Default: {}",
            crate::guide::DEFAULT_SEARCH_SITE
        ),
    ));
}

/// The names that also find the game chosen in the guide panel.
fn other_names(ui: &mut egui::Ui, g: &mut Guide) {
    theme::section_label(ui, "Other names for this game");
    let Some((game, names)) = g.profile().map(|p| (p.name.clone(), p.other_names.clone())) else {
        ui.label(theme::caption(ui, "Choose a game in the guide panel first."));
        return;
    };
    ui.label(theme::caption(ui, format!("Suggestions and presets with these names mean {game}.")));
    for name in &names {
        ui.horizontal(|ui| {
            ui.label(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, theme::icon::CLOSE, "Remove this name").clicked() {
                    g.remove_other_name(name);
                }
            });
        });
    }
    let id = ui.scope_id().with(("other_name", &game));
    let (mut name, mut error) = ui.data_mut(|d| d.get_temp::<(String, String)>(id)).unwrap_or_default();
    ui.horizontal(|ui| {
        const ADD: f32 = 64.0;
        let r = ui.add(
            theme::field(&mut name, theme::size::CONTROL)
                .hint_text("e.g. its name in another language")
                .desired_width(ui.available_width() - ADD),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ready = !name.trim().is_empty();
        if (theme::secondary(ui, ready, "Add").clicked() || enter) && ready {
            match g.add_other_name(&name) {
                Ok(()) => {
                    name.clear();
                    error.clear();
                }
                Err(e) => error = e,
            }
        }
    });
    if !error.is_empty() {
        ui.label(theme::caption(ui, &error));
    }
    ui.data_mut(|d| d.insert_temp(id, (name, error)));
}

fn appearance(ui: &mut egui::Ui) {
    use egui::ThemePreference::{Dark, Light, System};
    theme::section_label(ui, "Theme");
    let mut look = ui.ctx().options(|o| o.theme_preference);
    if theme::segmented(ui, &mut look, &[(System, "System"), (Light, "Light"), (Dark, "Dark")]) {
        theme::choose_look(ui.ctx(), look);
    }
    ui.label(theme::caption(ui, "For the whole app. System follows this computer."));
}

/// Where the player's files are. A path can be typed or chosen; the change applies at once.
fn folders(ui: &mut egui::Ui) {
    for folder in Folder::ALL {
        ui.push_id(folder, |ui| folder_setting(ui, folder));
        ui.add_space(16.0);
    }
    theme::section_label(ui, "Settings and sign-in");
    let dir = psconnector_protocol::settings::dir();
    ui.label(dir.display().to_string());
    if theme::secondary(ui, dir.is_dir(), "Show").clicked() {
        show_folder(&dir);
    }
}

fn folder_setting(ui: &mut egui::Ui, folder: Folder) {
    let (label, hint) = match folder {
        Folder::Macros => ("Macros", "Each folder in it is one macro. Recordings are saved here."),
        Folder::Games => ("Games and notes", "Each game's guide pages, bookmarks and notes."),
    };
    theme::section_label(ui, label);
    let path = folder.path();
    let id = ui.scope_id().with("path");
    let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| path.display().to_string());
    let r = ui.add(theme::field(&mut text, theme::size::CONTROL).desired_width(f32::INFINITY));
    let typed = crate::cli::expand(text.trim());
    if r.has_focus() || r.changed() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else if r.lost_focus() {
        if typed == path || typed.is_dir() {
            ui.data_mut(|d| d.remove::<String>(id));
        }
        if typed != path && typed.is_dir() {
            folder.set(Some(&typed));
        }
    }
    ui.horizontal(|ui| {
        if desktop::FOLDER_DIALOG && theme::secondary(ui, true, "Choose…").clicked() {
            ui.data_mut(|d| d.remove::<String>(id));
            let ctx = ui.ctx().clone();
            desktop::choose_folder(&path, move |chosen| {
                folder.set(Some(&chosen));
                ctx.request_repaint();
            });
        }
        if theme::ghost(ui, path.is_dir(), "Show").clicked() {
            show_folder(&path);
        }
        if path != folder.default_path() && theme::ghost(ui, true, "Use default").clicked() {
            ui.data_mut(|d| d.remove::<String>(id));
            folder.set(None);
        }
    });
    if typed != path && !typed.is_dir() {
        ui.colored_label(theme::tokens(ui).danger_text, "There is no such folder.");
    } else if !path.is_dir() {
        ui.label(theme::caption(ui, "Not there yet: it is made when something is saved."));
    }
    ui.label(theme::caption(ui, hint));
    ui.label(theme::caption(ui, "Changing it moves no files."));
    if folder == Folder::Macros && crate::folders::macros_option().is_some() {
        ui.label(theme::caption(ui, "This run uses the folder given with --macros instead."));
    }
}

fn show_folder(path: &std::path::Path) {
    if let Err(e) = desktop::open_url(&path.to_string_lossy()) {
        log::warn!("cannot open {}: {e}", path.display());
    }
}

/// Quick setup and the stream. Returns a new stream when one was picked. A codec the system cannot
/// decode (`can`) cannot be picked.
fn stream_section(
    ui: &mut egui::Ui,
    stream: &StreamState,
    gpu: Option<&GpuVideo>,
    can: fn(VideoCodec) -> bool,
) -> Option<Stream> {
    let (h265, hdr10) = (can(VideoCodec::H265), can(VideoCodec::H265Hdr));
    let mut picked = None;
    let ai = gpu.is_some_and(|g| g.upscale().ai);

    // ---- quick
    theme::section_label(ui, "Quick setup");
    let current = Quick::of(stream.current, ai);
    ui.add_enabled_ui(stream.enabled, |ui| {
        let mut choice = current;
        let options: Vec<_> =
            Quick::ALL.iter().filter(|q| can(q.stream().codec)).map(|q| (Some(*q), q.label())).collect();
        if theme::segmented(ui, &mut choice, &options)
            && let Some(q) = choice
        {
            picked = Some(q.stream());
            if let Some(g) = gpu {
                let mut u = g.upscale();
                u.ai = q.ai();
                g.set_upscale(u, true);
            }
        }
    });
    ui.label(theme::caption(
        ui,
        match current {
            Some(q) => q.hint().to_string(),
            None => "Custom: the settings below are your own.".to_string(),
        },
    ));
    ui.add_space(16.0);

    // ---- stream
    theme::section_label(ui, "Video");
    let mut s = picked.unwrap_or(stream.current);
    ui.add_enabled_ui(stream.enabled, |ui| {
        egui::Grid::new("settings_stream").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Resolution");
            theme::segmented(
                ui,
                &mut s.quality,
                &[(Quality::Low, "360p"), (Quality::Hd720, "720p"), (Quality::Hd1080, "1080p")],
            );
            ui.end_row();
            ui.label("Dynamic range");
            let mut hdr = s.codec == VideoCodec::H265Hdr;
            ui.add_enabled_ui(hdr10, |ui| {
                if theme::segmented(ui, &mut hdr, &[(false, "SDR"), (true, "HDR")]) {
                    s.codec = if hdr { VideoCodec::H265Hdr } else { VideoCodec::H265 };
                }
            });
            ui.end_row();
            ui.label("Codec");
            if hdr {
                ui.label(theme::muted(ui, "H.265 (HDR needs it)"));
            } else {
                ui.add_enabled_ui(h265, |ui| {
                    theme::segmented(ui, &mut s.codec, &[(VideoCodec::H264, "H.264"), (VideoCodec::H265, "H.265")]);
                });
            }
            ui.end_row();
        });
    });
    let fps = s.quality.stream(None).fps;
    let mut notes = vec![format!("{fps} frames per second.")];
    notes.push(
        match s.codec {
            VideoCodec::H264 if !h265 => {
                "H.265 and HDR are not available: PsConnector found no H.265 decoder it can use on this computer."
            }
            VideoCodec::H264 => "H.264: decoded everywhere.",
            VideoCodec::H265 => "H.265: a cleaner picture at the same data rate.",
            VideoCodec::H265Hdr if crate::video::hdr::enabled() => {
                "HDR as the console sends it; picture adjustments and upscaling do not apply."
            }
            VideoCodec::H265Hdr => {
                "This display shows SDR: HDR is fitted to it (turn HDR on for the display to see it)."
            }
        }
        .to_string(),
    );
    if h265 && !hdr10 {
        notes.push(
            "HDR is not available: PsConnector found no 10-bit H.265 decoder it can use on this computer.".into(),
        );
    }
    if stream.live {
        notes.push("Changing these reconnects (a few seconds).".into());
    }
    ui.label(theme::caption(ui, notes.join(" ")));
    if s != stream.current && picked.is_none() {
        picked = Some(s);
    }
    picked
}

/// How the stream is scaled to the window (one setting for every game, kept between runs).
fn display(ui: &mut egui::Ui, gpu: &GpuVideo, stream: Stream) {
    let mut u = gpu.upscale();
    let before = u;
    let mut save = false;
    let plan = stream.plan();
    if psconnector::super_resolution_available() {
        let applies = plan.decode.ai_upscale;
        theme::section_label(ui, "AI upscaling");
        save |= theme::checkbox(ui, applies, &mut u.ai, "Make 720p streams 1080p").changed();
        let note = match (u.ai, applies) {
            (_, false) => "Only for 720p SDR streams. Pick 720p and SDR under Stream to use it.",
            (true, true) => "In use: Apple's super resolution model makes this 720p stream 1080p. About 3 ms a frame.",
            (false, true) => "Apple's super resolution model would make this 720p stream 1080p. About 3 ms a frame.",
        };
        ui.label(theme::caption(ui, note));
        ui.add_space(8.0);
    }
    // every mode is offered; one that does not scale this stream says so (`Plan::upscales_with`)
    theme::section_label(ui, "Scaling to the window");
    {
        egui::Grid::new("settings_display").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Method");
            let modes: Vec<(Mode, &str)> = gpu.modes().iter().map(|m| (*m, m.label())).collect();
            save |= theme::segmented(ui, &mut u.mode, &modes);
            ui.end_row();
        });
        let hint = if plan.upscales_with(u.mode) {
            u.mode.hint().to_string()
        } else {
            let hdr: Vec<&str> =
                gpu.modes().iter().filter(|m| **m != Mode::OFF && m.takes(Light::Hdr)).map(|m| m.label()).collect();
            let others = if hdr.is_empty() { String::new() } else { format!(" {} scales HDR too.", hdr.join(", ")) };
            format!("{} works on SDR only: this HDR stream gets plain scaling.{others}", u.mode.label())
        };
        ui.label(theme::caption(ui, &hint));
        if u.mode.sharpens() {
            ui.add_space(4.0);
            let r = theme::slider(ui, "Sharpness", &mut u.sharpness, 0.0..=1.0, false);
            // saved once the slider is let go, not on every step of a drag
            save |= r.drag_stopped() || (r.changed() && !r.dragged());
            r.on_hover_text("Strong sharpening also brings out compression noise");
        }
    }
    if u != before || save {
        gpu.set_upscale(u, save);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;
    use crate::input::labels::Kind;

    #[test]
    fn quick_choices_are_recognised_from_the_settings() {
        for q in Quick::ALL {
            assert_eq!(Quick::of(q.stream(), q.ai()), Some(q));
        }
        // Light network uses AI upscaling wherever its stream can take it
        let light = Quick::LightNetwork.stream();
        assert_eq!(Quick::LightNetwork.ai(), light.plan().decode.ai_upscale);
        let h265 = Stream { quality: Quality::Hd1080, codec: VideoCodec::H265 };
        assert_eq!(Quick::of(h265, false), None);
    }

    #[test]
    fn hdr_streams_offer_no_ai_and_upscale_with_metalfx() {
        let hdr = Quick::Hdr.stream().plan();
        assert!(!hdr.decode.ai_upscale);
        for mode in Mode::registered().filter(|m| m.takes(Light::Hdr)) {
            assert!(hdr.upscales_with(mode), "{mode:?}");
        }
        // on an SDR window (tests), HDR is mapped to SDR and scaled like any SDR stream
        let fsr = Mode::parse("fsr").expect("FSR is on every system");
        assert_eq!(hdr.upscales_with(fsr), !crate::video::hdr::enabled());
        assert_eq!(hdr.upscaler(fsr), if crate::video::hdr::enabled() { Mode::OFF } else { fsr });
        assert!(!Stream { quality: Quality::Hd1080, codec: VideoCodec::H264 }.plan().decode.ai_upscale);
    }

    /// Nothing offers a stream the system cannot decode and the connection would refuse.
    #[test]
    fn only_codecs_the_system_decodes_can_be_picked() {
        let all: fn(VideoCodec) -> bool = |_| true;
        let no_hdr: fn(VideoCodec) -> bool = |c| c != VideoCodec::H265Hdr;
        let only_h264: fn(VideoCodec) -> bool = |c| c == VideoCodec::H264;
        for can in [all, no_hdr, only_h264] {
            let app = move |ui: &mut egui::Ui, picked: &mut Option<Stream>| {
                let current = Stream { quality: Quality::Hd1080, codec: VideoCodec::H264 };
                let state = StreamState { current, enabled: true, live: false };
                if let Some(s) = stream_section(ui, &state, None, can) {
                    *picked = Some(s);
                }
            };
            let mut h = Harness::builder().with_size(egui::vec2(WIDTH, 420.0)).build_ui_state(app, None);
            h.run_steps(2);
            // one in Quick setup, one under Dynamic range
            assert_eq!(h.get_all_by_label("HDR").count(), if can(VideoCodec::H265Hdr) { 2 } else { 1 });
            for (label, codec) in [("HDR", VideoCodec::H265Hdr), ("H.265", VideoCodec::H265)] {
                h.get_all_by_label(label).last().unwrap().click();
                h.run_steps(2);
                assert_eq!(h.state_mut().take().map(|s| s.codec), can(codec).then_some(codec), "{label}");
            }
            h.get_by_label("Light network").click();
            h.run_steps(2);
            assert_eq!(h.state_mut().take(), Some(Quick::LightNetwork.stream()));
        }
    }

    /// The theme is the whole app's, and the game's other names are kept with the game.
    #[test]
    fn the_theme_and_a_games_other_names_are_set_here() {
        let root = std::env::temp_dir().join(format!("psconnector-settings-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut guide = Guide::new(crate::guide::Profiles::at(root.clone()), false);
        guide.set_game("Game A", crate::guide::Source::Player, 1.0);
        let mut h = Harness::builder()
            .with_size(egui::vec2(WIDTH, 420.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, g: &mut Guide| {
                    appearance(ui);
                    other_names(ui, g);
                },
                guide,
            );
        h.run_steps(3);
        for (name, dark) in [("Dark", true), ("Light", false)] {
            h.get_by_label(name).click();
            h.run_steps(3);
            assert_eq!(h.ctx.global_style().visuals.dark_mode, dark);
        }
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.run_steps(2);
        h.get_by_role(egui::accesskit::Role::TextInput).type_text("Spiel A");
        h.run_steps(2);
        h.get_by_label("Add").click();
        h.run_steps(3);
        assert_eq!(h.state().profile().unwrap().other_names, ["Spiel A"]);
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT") {
            h.render().unwrap().save(to).unwrap();
        }
        h.get_by_label(theme::icon::CLOSE).click();
        h.run_steps(3);
        assert!(h.state().profile().unwrap().other_names.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Every button of a pad can be another one on the PS5, and an unknown one is found by pressing it.
    #[test]
    fn buttons_are_chosen_and_found_by_pressing() {
        use crate::input::pads::{Change, tests::pads};
        use psconnector::Button;

        let (p, sent) = pads(serde_json::json!({}));
        const ADVICE: &str = "Turn the profiles off.";
        p.connected("Xbox Elite", Kind::Xbox);
        p.advise("Xbox Elite", ADVICE);
        let p = std::rc::Rc::new(p);
        let shown = p.clone();
        let mut h = Harness::builder()
            .with_size(egui::vec2(WIDTH - LIST_WIDTH, 900.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui(move |ui| buttons(ui, &shown, "Xbox Elite"));
        h.run_steps(3);
        assert!(h.query_by_label("Reset all").is_none());
        assert!(h.query_by_label(ADVICE).is_some());
        // the first list is D-pad up's
        h.get_all_by_role(egui::accesskit::Role::ComboBox).next().unwrap().click();
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &target_name(Button::Left)).click();
        h.run_steps(3);
        assert_eq!(p.target("Xbox Elite", &Button::Up.into()), Some(Button::Left));
        h.get_by_label("Reset all").click();
        h.run_steps(3);
        assert_eq!(p.target("Xbox Elite", &Button::Up.into()), Some(Button::Up));

        h.get_by_label_contains("Find a button").click();
        h.run_steps(3);
        let paddle = Control::Other("Paddle 1".into());
        p.apply("Xbox Elite", [Change::Button(paddle.clone(), true), Change::Button(paddle, false)]);
        h.run_steps(3);
        assert!(h.query_by_label("Paddle 1").is_some());
        assert!(h.query_by_label_contains("Find a button").is_some(), "one press ends the search");
        assert!(sent.take().is_empty());
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_BUTTONS") {
            h.render().unwrap().save(to).unwrap();
        }
    }

    /// With more than one pad the player picks the one to play with.
    #[test]
    fn one_of_several_pads_is_picked() {
        let (p, _) = crate::input::pads::tests::pads(serde_json::json!({}));
        p.connected("Xbox Elite", Kind::Xbox);
        p.connected("Switch 2 Pro", Kind::Switch);
        let p = std::rc::Rc::new(p);
        let shown = p.clone();
        let mut h = Harness::builder()
            .with_size(egui::vec2(WIDTH - LIST_WIDTH, 900.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui(move |ui| {
                controller(ui, &Pad { name: shown.shown(), output: &crate::input::NoPad, pads: &shown });
            });
        h.run_steps(3);
        for (row, only) in [("Switch 2 Pro", Some("Switch 2 Pro")), ("Any of them", None)] {
            h.get_by_role_and_label(egui::accesskit::Role::Button, &row_text(row)).click();
            h.run_steps(3);
            assert_eq!(p.only().as_deref(), only);
        }
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_PADS") {
            h.render().unwrap().save(to).unwrap();
        }
    }

    /// A pad the system keeps from the app is named, with what to do.
    #[test]
    fn a_blocked_pad_says_what_to_do() {
        let (p, _) = crate::input::pads::tests::pads(serde_json::json!({}));
        p.set_blocked(Some("Xbox Elite".into()));
        let mut h = Harness::builder()
            .with_size(egui::vec2(WIDTH - LIST_WIDTH, 300.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui(move |ui| {
                controller(ui, &Pad { name: p.shown(), output: &crate::input::NoPad, pads: &p });
            });
        h.run_steps(3);
        let button = hid::KEYBOARD_PERMISSION.map_or("Open System Settings", |p| p.button);
        assert_eq!(h.query_by_label(button).is_some(), hid::KEYBOARD_PERMISSION.is_some());
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_BLOCKED") {
            h.render().unwrap().save(to).unwrap();
        }
    }

    fn row_text(pad: &str) -> String {
        if pad.starts_with("Any") { pad.into() } else { format!("{}  {pad}", theme::icon::GAMEPAD) }
    }

    /// Every folder shows where it is, on the start screen too.
    #[test]
    fn the_folders_show_where_files_are() {
        let mut h =
            Harness::builder().with_size(egui::vec2(WIDTH, 620.0)).with_accessibility_check(false).build_ui(|ui| {
                crate::app::setup_fonts(ui.ctx());
                theme::apply(ui.ctx());
                folders(ui);
            });
        h.run_steps(3);
        for label in ["MACROS", "GAMES AND NOTES", "SETTINGS AND SIGN-IN"] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        assert_eq!(h.get_all_by_label("Show").count(), 3);
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT") {
            h.render().unwrap().save(to).unwrap();
        }
    }
}
