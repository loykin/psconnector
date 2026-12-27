//! The Picture section of the settings panel, shown only while streaming: a tool used while watching the game
//! (game presets, colour range and the adjustment sliders), kept for the next session. The panel sits beside the
//! video, so the change can be watched while sliding.

use eframe::egui;
use psconnector::VideoRange;

use crate::ui::theme::icon;
use crate::ui::{settings, theme};
use crate::video::presets::{Preset, Shown};
use crate::video::{picture, presets};

use super::Viewer;

impl Viewer {
    /// The picture controls (the settings panel's Picture section).
    pub(crate) fn picture_section(&mut self, ui: &mut egui::Ui) {
        let t = theme::tokens(ui);
        let mut p = *self.shared.picture.lock().unwrap();
        let before = p;
        let mut chosen = false;
        let range_before = *self.shared.video_range.lock().unwrap();
        let plan = settings::Stream {
            quality: *self.shared.quality.lock().unwrap(),
            codec: *self.shared.video_codec.lock().unwrap(),
        }
        .plan();
        let description = if plan.adjust {
            "Kept for the next session. Macros and screenshots get the original."
        } else {
            "Not used with this stream: HDR is shown as the console sends it."
        };
        ui.label(theme::caption(ui, description));
        ui.add_space(8.0);
        ui.scope(|ui| {
            // HDR10 goes past the adjustment (`video::plan`)
            ui.add_enabled_ui(plan.adjust, |ui| {
                let current_range = *self.shared.video_range.lock().unwrap();
                let presets = presets::all();
                let shown = Shown::of(&presets, &self.shared.picture_base.lock().unwrap(), &p, current_range);
                theme::section_label(ui, "Preset");
                match preset_row(ui, &presets, &shown, &mut self.preset_name) {
                    Some(PresetAction::Choose(preset)) => {
                        // presets are named per game: the guide takes the name as the game
                        if preset.name != presets::ORIGINAL {
                            self.shared.guide.lock().unwrap().set_game(&preset.name, crate::guide::Source::Preset, 1.0);
                        }
                        self.shared.use_preset(&preset);
                        p = preset.picture;
                        chosen = true;
                    }
                    Some(PresetAction::Save(name)) => {
                        presets::save(&name, p, current_range);
                        self.shared.picture_base.lock().unwrap().preset = Some(name);
                        chosen = true;
                    }
                    Some(PresetAction::Delete(name)) => {
                        presets::delete(&name);
                    }
                    None => {}
                }
                ui.add_space(12.0);

                theme::section_label(ui, "Colour range");
                let mut range = current_range;
                if theme::segmented(
                    ui,
                    &mut range,
                    &[(VideoRange::Auto, "Auto"), (VideoRange::Limited, "Limited"), (VideoRange::Full, "Full")],
                ) {
                    self.shared.set_video_range(range);
                }
                ui.label(theme::caption(ui, "Auto follows the stream; pick one if blacks look grey or crushed."));
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    theme::section_label(ui, "Adjust");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let reset = egui::Button::new(
                            egui::RichText::new("Reset all").size(theme::size::CAPTION).color(t.accent_text),
                        )
                        .frame(false);
                        if ui.add(reset).clicked() {
                            p = picture::Picture::default();
                            self.shared.set_video_range(VideoRange::Auto);
                            self.shared.picture_base.lock().unwrap().preset = Some(presets::ORIGINAL.into());
                        }
                    });
                });
                let sliders: [(&str, &mut f32, std::ops::RangeInclusive<f32>, &str); 7] = [
                    ("Brightness", &mut p.brightness, -0.5..=0.5, "Overall exposure"),
                    ("Shadows", &mut p.shadows, 0.0..=1.0, "Lift dark areas"),
                    ("Highlights", &mut p.highlights, 0.0..=1.0, "Pull bright areas down"),
                    ("Contrast", &mut p.contrast, -0.5..=0.5, ""),
                    ("Saturation", &mut p.saturation, 0.0..=1.5, ""),
                    ("Warmth", &mut p.warmth, -1.0..=1.0, "Less blue (right) or more blue (left)"),
                    ("Shadow tint", &mut p.shadow_tint, 0.0..=1.0, "Take the colour cast out of dark areas"),
                ];
                for (name, value, range, hint) in sliders {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.label(name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(format!("{:+.2}", *value)).color(t.muted).monospace());
                        });
                    });
                    ui.spacing_mut().slider_width = ui.available_width();
                    let r = ui.add(egui::Slider::new(value, range).show_value(false));
                    if !hint.is_empty() {
                        r.on_hover_text(hint);
                    }
                }
            });
        });
        if p != before {
            self.shared.set_picture(p);
        }
        let range = *self.shared.video_range.lock().unwrap();
        self.picture_edited |= chosen || p != before || range != range_before;
        // once a drag has ended, not at every step of it
        if self.picture_edited && !ui.input(|i| i.pointer.any_down()) {
            self.shared.keep_picture();
            self.picture_edited = false;
        }
    }
}

pub(crate) enum PresetAction {
    Choose(Preset),
    /// Save the picture in use under this name
    Save(String),
    Delete(String),
}

/// The preset in use, Save and ⋯. Save writes a changed preset over at once; anything else asks for a name.
pub(crate) fn preset_row(
    ui: &mut egui::Ui,
    presets: &[Preset],
    shown: &Shown,
    name: &mut String,
) -> Option<PresetAction> {
    const SAVE: f32 = 72.0;
    let mut action = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let text = match shown {
            Shown::Preset(n) => n.clone(),
            Shown::Edited(n) => format!("{n} · edited"),
            Shown::Custom => "Custom".into(),
        };
        egui::ComboBox::from_id_salt("picture_preset")
            .selected_text(text)
            .width(ui.available_width() - SAVE - theme::size::CONTROL - 2.0 * gap)
            .truncate()
            .show_ui(ui, |ui| {
                for preset in presets {
                    if theme::menu_choice(ui, shown.name() == Some(&preset.name), &preset.name).clicked() {
                        action = Some(PresetAction::Choose(preset.clone()));
                    }
                }
            });
        let save = egui::Button::new(format!("{}  Save", icon::SAVE)).min_size(egui::vec2(SAVE, theme::size::CONTROL));
        if let Shown::Edited(n) = shown {
            if ui.add(save).on_hover_text(format!("Save the changes to \"{n}\"")).clicked() {
                action = Some(PresetAction::Save(n.clone()));
            }
        } else {
            let config =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            egui::containers::menu::MenuButton::from_button(save).config(config).ui(ui, |ui| {
                save_as(ui, name, &mut action);
            });
        }
        theme::icon_menu(
            ui,
            icon::MORE,
            "Save as a new preset, delete",
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                save_as(ui, name, &mut action);
                if let Some(n) = shown.name().filter(|n| *n != presets::ORIGINAL) {
                    ui.separator();
                    if theme::ghost(ui, true, &format!("{}  Delete \"{n}\"", icon::TRASH)).clicked() {
                        action = Some(PresetAction::Delete(n.to_string()));
                        ui.close();
                    }
                }
            },
        );
    });
    action
}

fn save_as(ui: &mut egui::Ui, name: &mut String, action: &mut Option<PresetAction>) {
    ui.set_min_width(240.0);
    ui.label(theme::caption(ui, "Save the current picture as a preset. With a game's name, it comes with that game."));
    ui.add(theme::field(name, theme::size::CONTROL).hint_text("Preset name").desired_width(f32::INFINITY));
    let new = name.trim();
    let can = !new.is_empty() && !new.eq_ignore_ascii_case(presets::ORIGINAL);
    if theme::primary(ui, can, "Save").clicked() {
        *action = Some(PresetAction::Save(new.to_string()));
        name.clear();
        ui.close();
    }
}
