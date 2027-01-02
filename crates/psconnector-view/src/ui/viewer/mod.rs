//! The streaming window: video, the bar, the guide on the left and the settings (with Picture) on the right;
//! the video takes what is left between them.

pub(crate) mod bar;
pub(crate) mod guide_panel;
pub(crate) mod picture_panel;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use psconnector::Frame;

use crate::macros::{Runner, record};
use crate::platform::display::FrameWaits;
use crate::session::QUIT;
use crate::session::Shared;
use crate::ui::theme;
use crate::video::{gpu, picture};

pub(crate) struct Viewer {
    pub(crate) shared: Arc<Shared>,
    /// WGPU shader path; the texture is retained as a fallback for non-WGPU backends.
    pub(crate) gpu_video: Option<gpu::GpuVideo>,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) shown: Option<Arc<Frame>>,
    pub(crate) runner: Arc<Mutex<Runner>>,
    pub(crate) fps: FpsMeter,
    /// Picture adjustment: tables for the version in use and the settings window
    pub(crate) lut: Option<(u64, picture::Lut)>,
    /// The panel on the right of the video
    pub(crate) side: Side,
    /// The guide panel on the left of the video, open or not whatever the right side shows
    pub(crate) guide_open: bool,
    pub(crate) settings_section: crate::ui::settings::Section,
    pub(crate) preset_name: String,
    /// The picture was changed in the panel and is not in the settings file yet
    pub(crate) picture_edited: bool,
    /// Time spent turning frames into the window texture, logged every 10 s
    pub(crate) upload: (u32, Duration, Option<Instant>),
    /// Time from the decoder finishing a frame to this window drawing it, ms (since the last report)
    pub(crate) draw_delay: Vec<f32>,
    /// Video frames drawn so far (tags them for the present-time measurement)
    pub(crate) drawn_seq: u64,
    /// A finished recording waiting for a name (Save / Discard in the bar)
    pub(crate) rec_save: Option<RecSave>,
    /// When the mouse last moved or clicked (full screen hides a still pointer)
    pub(crate) pointer_moved: Instant,
    /// Since when full screen hides the pointer, while it does
    pub(crate) pointer_hidden: Option<Instant>,
    /// The folder changes (`folders::changes`) this viewer has taken up
    pub(crate) folders_seen: u64,
    /// The guide panel's tabs, fields and web view
    pub(crate) guide: guide_panel::SharedPanel,
}

/// The panel on the right of the video, beside it and never over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    None,
    Settings,
}

impl Viewer {
    /// Opens `side`, or closes it if it is open.
    pub(crate) fn toggle_side(&mut self, side: Side) {
        self.side = if self.side == side { Side::None } else { side };
    }

    /// Reads macros and games again after a folder was changed, once no macro runs or waits.
    fn follow_folders(&mut self) {
        let changes = crate::folders::changes();
        if self.folders_seen == changes {
            return;
        }
        let mut runner = self.runner.lock().unwrap();
        if runner.running.is_some() || runner.scheduled.is_some() {
            return;
        }
        runner.reload();
        self.shared.guide.lock().unwrap().follow_folder();
        self.folders_seen = changes;
    }

    /// The settings panel (`ui::settings`), the same as on the start screen.
    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        let busy = self.shared.reconnecting.lock().unwrap().as_deref().is_some_and(|n| n.starts_with("reconnecting"));
        let stream = crate::ui::settings::StreamState {
            current: crate::ui::settings::Stream {
                quality: *self.shared.quality.lock().unwrap(),
                codec: *self.shared.video_codec.lock().unwrap(),
            },
            enabled: !busy,
            live: true,
        };
        let shared = self.shared.clone();
        let gpu = self.gpu_video.clone();
        let mut section = self.settings_section;
        let mut picture = |ui: &mut egui::Ui| self.picture_section(ui);
        let (closed, picked) = crate::ui::settings::panel(
            ui,
            &mut section,
            &stream,
            gpu.as_ref(),
            crate::ui::settings::Pad { name: shared.pads.shown(), output: &*shared.pad_out, pads: &shared.pads },
            Some(&shared.guide),
            Some(&mut picture),
        );
        self.settings_section = section;
        if let Some(s) = picked {
            let _ = self.shared.reconnect(s.quality, s.codec);
        }
        if closed {
            self.side = Side::None;
        }
    }
}

pub(crate) struct RecSave {
    pub(crate) take: record::Take,
    pub(crate) name: String,
    pub(crate) error: Option<String>,
}

/// Frames shown per second, over the last second.
#[derive(Default)]
pub(crate) struct FpsMeter {
    pub(crate) since: Option<Instant>,
    pub(crate) count: u32,
    pub(crate) fps: u32,
}

impl FpsMeter {
    pub(crate) fn frame(&mut self) {
        self.count += 1;
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(1) {
            self.fps = self.count;
            self.count = 0;
            self.since = Some(Instant::now());
        }
    }
}

impl Viewer {
    pub(crate) fn new(shared: Arc<Shared>, gpu_video: Option<gpu::GpuVideo>, runner: Arc<Mutex<Runner>>) -> Self {
        if let Some(gpu) = &gpu_video {
            let _ = shared.gpu.set(gpu.clone());
        }
        Self {
            shared,
            gpu_video,
            texture: None,
            shown: None,
            runner,
            fps: FpsMeter::default(),
            lut: None,
            side: Side::None,
            guide_open: false,
            folders_seen: crate::folders::changes(),
            settings_section: crate::ui::settings::Section::Picture,
            preset_name: String::new(),
            picture_edited: false,
            upload: (0, Duration::ZERO, None),
            draw_delay: Vec::new(),
            drawn_seq: 0,
            rec_save: None,
            pointer_moved: Instant::now(),
            pointer_hidden: None,
            guide: Default::default(),
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.follow_folders();
        // from the guide's ⋯ menu, also when the guide has a window of its own
        if std::mem::take(&mut self.guide.lock().unwrap().open_settings) {
            self.side = Side::Settings;
            self.settings_section = crate::ui::settings::Section::Guide;
        }
        let ctx = ui.ctx().clone();
        let quit = QUIT.load(Ordering::SeqCst);
        let typing = ctx.egui_wants_keyboard_input();
        if self.shared.recorder.recording()
            && !typing
            && ctx.input(|i| i.key_pressed(egui::Key::C) && !i.modifiers.any())
            && let Some(f) = self.shared.client().frame()
        {
            self.shared.recorder.checkpoint(&f);
        }
        if quit || (!typing && ctx.input(|i| i.key_pressed(egui::Key::Q) && !i.modifiers.any())) {
            self.runner.lock().unwrap().shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // full screen: ⌃⌘F or F11 (Esc leaves it); the window's own full-screen button works the same, as the
        // bar follows the window's state
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let toggle = !typing
            && ctx.input(|i| {
                i.key_pressed(egui::Key::F11)
                    || (i.key_pressed(egui::Key::F) && i.modifiers.mac_cmd && i.modifiers.ctrl)
            });
        // Escape answers an open question first
        let asked = ctx.memory(|m| m.top_modal_layer().is_some());
        let leave = fullscreen && !typing && !asked && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if toggle || leave {
            set_fullscreen(&ctx, !fullscreen);
        }
        if ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()) {
            self.pointer_moved = Instant::now();
        }
        let idle = self.pointer_moved.elapsed();

        let t = theme::tokens(ui);
        if !fullscreen {
            let bar = egui::Frame::new().fill(t.surface).inner_margin(egui::Margin::symmetric(8, 6));
            egui::Panel::top("bar").frame(bar).show(ui, |ui| self.bar(ui));
        }
        self.guide_reveal(fullscreen);
        if self.side == Side::Settings {
            self.settings_panel(ui);
        }
        // not in full screen, where the video takes the whole screen; in its own window, whatever the main one does
        let detached = self.guide_detached();
        if self.guide_open && detached {
            self.guide_window(&ctx);
        } else if self.guide_open && !fullscreen {
            self.guide_panel(ui);
        }
        self.guide_follow(&ctx, frame, fullscreen);
        self.shared.follow_game();

        let latest = self.shared.client().frame();
        let version = self.shared.picture_version.load(Ordering::SeqCst);
        let picture_changed = self.lut.as_ref().is_none_or(|(v, _)| *v != version);
        if picture_changed {
            let p = *self.shared.picture.lock().unwrap();
            self.lut = Some((version, picture::Lut::new(&p)));
        }
        let neutral = self.shared.picture.lock().unwrap().is_neutral();
        if let Some(f) = latest
            && (picture_changed || !self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(s, &f)))
        {
            let new_frame = !self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(s, &f));
            let age = f.decoded_at.elapsed();
            let delay_ms = age.as_secs_f32() * 1000.0;
            let t0 = Instant::now();
            if let Some(gpu) = &self.gpu_video {
                let (_, lut) = self.lut.as_ref().expect("lut");
                let stream = crate::ui::settings::Stream {
                    quality: *self.shared.quality.lock().unwrap(),
                    codec: *self.shared.video_codec.lock().unwrap(),
                };
                gpu.submit(f.clone(), lut, version, stream.plan());
            } else {
                let img = if neutral {
                    egui::ColorImage::from_rgb([f.width, f.height], f.rgb())
                } else {
                    let (_, lut) = self.lut.as_ref().expect("lut");
                    egui::ColorImage::new([f.width, f.height], lut.apply_color32(f.rgb()))
                };
                match &mut self.texture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => self.texture = Some(ctx.load_texture("ps5", img, egui::TextureOptions::LINEAR)),
                }
            }
            self.shown = Some(f);
            if new_frame {
                self.fps.frame();
                self.draw_delay.push(delay_ms);
                self.drawn_seq += 1;
                crate::platform::display::frame_drawn(self.drawn_seq, age);
            }
            let (n, total, since) = &mut self.upload;
            *n += 1;
            *total += t0.elapsed();
            let since = *since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(10) {
                if let Some(gpu) = &self.gpu_video {
                    let (prepared, ms) = gpu.take_prepare_stats();
                    log::info!(
                        "window: {} frames shown in 10 s, {} GPU uploads ({:.2} ms CPU each; picture adjustment on GPU){}",
                        *n,
                        prepared,
                        ms,
                        if crate::video::hdr::enabled() {
                            format!("; HDR headroom {:.2}", crate::video::hdr::headroom())
                        } else {
                            String::new()
                        },
                    );
                } else {
                    log::info!(
                        "window: {} frames shown in 10 s, {:.1} ms each to adjust and upload",
                        *n,
                        total.as_secs_f64() * 1000.0 / f64::from((*n).max(1))
                    );
                }
                if !self.draw_delay.is_empty() {
                    let d = &mut self.draw_delay;
                    d.sort_by(f32::total_cmp);
                    let at = |p: usize| d[(d.len() * p / 100).min(d.len() - 1)];
                    log::info!(
                        "window: decoded to drawn p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms (then up to {} frame(s) queued for the display)",
                        at(50),
                        at(95),
                        d[d.len() - 1],
                        crate::app::frame_latency()
                    );
                    d.clear();
                }
                let mut shown = crate::platform::display::take_present_times();
                if !shown.is_empty() {
                    let middle = |wait: fn(&FrameWaits) -> f32| {
                        let mut all: Vec<f32> = shown.iter().map(wait).collect();
                        all.sort_by(f32::total_cmp);
                        all[all.len() / 2]
                    };
                    log::info!(
                        "window: of that, p50 each: until the window draws {:.1}, for a drawable {:.1}, to send the \
                         commands {:.1}, until the GPU is done {:.1}, until the display shows it {:.1} ms",
                        middle(|w| w.window),
                        middle(|w| w.drawable),
                        middle(|w| w.commands),
                        middle(|w| w.gpu),
                        middle(|w| w.display)
                    );
                    shown.sort_by(|a, b| a.total().total_cmp(&b.total()));
                    let at = |p: usize| shown[(shown.len() * p / 100).min(shown.len() - 1)].total();
                    log::info!(
                        "window: decoded to on screen p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms ({} frames)",
                        at(50),
                        at(95),
                        at(100),
                        shown.len()
                    );
                }
                self.upload = (0, Duration::ZERO, Some(Instant::now()));
            }
        }
        // draw into the remaining area at 16:9; a double click goes in or out of full screen
        let area = ui.available_rect_before_wrap();
        let video = ui.interact(area, ui.scope_id().with("video"), egui::Sense::click());
        if video.double_clicked() {
            set_fullscreen(&ctx, !fullscreen);
        }
        let hide_pointer = hides_pointer(idle, fullscreen, video.contains_pointer());
        if ctx.input(|i| i.pointer.any_pressed()) {
            // presses on the guide's page do not come here: the keyboard goes back to the window from it
            self.guide_release_keyboard();
        }
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, egui::Color32::BLACK);
        let size = if area.width() / area.height() > 16.0 / 9.0 {
            egui::vec2(area.height() * 16.0 / 9.0, area.height())
        } else {
            egui::vec2(area.width(), area.width() * 9.0 / 16.0)
        };
        let rect = egui::Rect::from_center_size(area.center(), size);
        if let Some(gpu) = &self.gpu_video
            && self.shown.is_some()
        {
            if crate::video::hdr::enabled() {
                gpu.set_headroom(crate::video::hdr::headroom());
                gpu.set_panel(crate::platform::display::panel_pixels());
            }
            painter.add(gpu.paint_callback(rect));
        } else if let Some(t) = &self.texture {
            painter.image(
                t.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        let mut text = self.shared.osd.lock().unwrap().clone();
        let note = self.shared.reconnecting.lock().unwrap().clone();
        if let Some(note) = note {
            text = format!("{note}\n{text}");
        } else if !self.shared.client().is_ready() {
            text = format!("disconnected: {:?}\n{text}", self.shared.client().phase());
        }
        if !text.is_empty() {
            let font = egui::FontId::proportional(20.0);
            let galley = painter.layout_no_wrap(text, font, egui::Color32::from_rgb(255, 220, 120));
            let pos = rect.min + egui::vec2(12.0, 10.0);
            painter.rect_filled(
                egui::Rect::from_min_size(pos, galley.size()).expand(6.0),
                4.0,
                egui::Color32::from_black_alpha(200),
            );
            painter.galley(pos, galley, egui::Color32::WHITE);
        }
        // last, so no widget sets the pointer back for this frame
        if hide_pointer {
            ctx.set_cursor_icon(egui::CursorIcon::None);
            // egui's own hiding does not reach a pointer that has not moved since the change to full screen. Only
            // while that change may last: this hides the pointer on every display, also one it is moved to later.
            let since = *self.pointer_hidden.get_or_insert_with(Instant::now);
            if fullscreen && since.elapsed() < FULLSCREEN_CHANGE && ctx.input(|i| i.focused) {
                crate::platform::display::hide_pointer_until_moved();
            }
        } else {
            self.pointer_hidden = None;
        }
        // Frames wake the window immediately; this slower tick is for OSD, connection state and controls.
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// A pointer left still this long over the game is hidden until it moves.
const POINTER_HIDE_AFTER: Duration = Duration::from_secs(2);

/// In a window only over the video itself: a pointer on the bar, a panel or an open menu is in use.
fn hides_pointer(idle: Duration, fullscreen: bool, over_video: bool) -> bool {
    idle >= POINTER_HIDE_AFTER && (fullscreen || over_video)
}

/// Longer than the system takes to change to full screen.
const FULLSCREEN_CHANGE: Duration = Duration::from_secs(2);

/// Puts the window in or out of full screen.
pub(crate) fn set_fullscreen(ctx: &egui::Context, on: bool) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_pointer_hides_over_the_game_but_not_over_the_controls() {
        let (moving, still) = (Duration::from_millis(500), POINTER_HIDE_AFTER);
        assert!(hides_pointer(still, false, true), "a window, over the video");
        assert!(!hides_pointer(still, false, false), "a window, over the bar or a panel");
        assert!(hides_pointer(still, true, false), "full screen");
        assert!(!hides_pointer(moving, true, true));
    }
}
