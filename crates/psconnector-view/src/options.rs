//! The settings as a list that programs can read and change: the command port's `settings`, the MCP server's tools
//! and the AI in the panel all work from it. A new setting of the settings panel gets its line here.
//!
//! Changes are kept for the next start, as those made in the panel are.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui::ThemePreference;
use psconnector::{VideoCodec, VideoRange};
use psconnector_protocol::settings;
use serde_json::{Map, Value, json};

use crate::folders::Folder;
use crate::quality::Quality;
use crate::session::Shared;
use crate::ui::settings::{Stream, fit_ai};
use crate::ui::theme;
use crate::video::presets;
use crate::video::upscale::Mode;

/// What a setting can be.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Choice(Vec<String>),
    Number(f32, f32),
    Switch,
    /// A folder that is there; empty for the default one
    Folder,
    /// A web address
    Address,
    Names,
}

pub(crate) struct Item {
    pub(crate) name: String,
    about: String,
    pub(crate) value: Value,
    kind: Kind,
    /// Why it cannot be changed now
    unavailable: Option<String>,
    /// Changing it interrupts the picture for a few seconds
    pub(crate) reconnects: bool,
    /// The AI in the panel may change it. It reads web pages, so it gets nothing that says where files or
    /// searches come from.
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    pub(crate) chat: bool,
}

impl Item {
    fn new(name: impl Into<String>, about: impl Into<String>, value: impl Into<Value>, kind: Kind) -> Self {
        let chat = !matches!(kind, Kind::Folder | Kind::Address);
        let (name, about, value) = (name.into(), about.into(), value.into());
        Self { name, about, value, kind, unavailable: None, reconnects: false, chat }
    }

    fn unless(mut self, why: Option<&str>) -> Self {
        self.unavailable = why.map(Into::into);
        self
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut v = json!({"name": self.name, "about": self.about, "value": self.value});
        match &self.kind {
            Kind::Choice(all) => v["choices"] = json!(all),
            Kind::Number(min, max) => (v["min"], v["max"]) = (number(*min), number(*max)),
            Kind::Switch => v["choices"] = json!([true, false]),
            Kind::Folder => v["type"] = "folder path, empty for the default".into(),
            Kind::Address => v["type"] = "web address".into(),
            Kind::Names => v["type"] = "list of names".into(),
        }
        if let Some(why) = &self.unavailable {
            v["unavailable"] = why.clone().into();
        }
        if self.reconnects {
            v["reconnects"] = true.into();
        }
        v
    }

    /// `value` as this setting keeps it.
    fn check(&self, value: &Value) -> Result<Value, String> {
        let name = &self.name;
        if let Some(why) = &self.unavailable {
            return Err(format!("{name} cannot be changed now: {why}"));
        }
        match &self.kind {
            Kind::Choice(all) => value
                .as_str()
                .and_then(|v| all.iter().find(|c| c.eq_ignore_ascii_case(v)))
                .map(|c| c.clone().into())
                .ok_or_else(|| format!("{name} must be one of: {}", all.join(", "))),
            Kind::Number(min, max) => value
                .as_f64()
                .filter(|v| (f64::from(*min)..=f64::from(*max)).contains(v))
                .map(|v| number(v as f32))
                .ok_or_else(|| format!("{name} must be a number from {min} to {max}")),
            Kind::Switch => value.as_bool().map(Into::into).ok_or_else(|| format!("{name} must be true or false")),
            Kind::Folder => value
                .as_str()
                .map(str::trim)
                .filter(|p| p.is_empty() || (std::path::Path::new(p).is_absolute() && std::path::Path::new(p).is_dir()))
                .map(Into::into)
                .ok_or_else(|| format!("{name} must be the full path of a folder that is there, or empty")),
            Kind::Address => value
                .as_str()
                .map(str::trim)
                .filter(|a| crate::guide::web_address(a).is_some())
                .map(Into::into)
                .ok_or_else(|| format!("{name} must be an http or https address")),
            Kind::Names => value
                .as_array()
                .and_then(|a| a.iter().map(|n| Some(n.as_str()?.trim()).filter(|n| !n.is_empty())).collect())
                .map(|names: Vec<&str>| json!(names))
                .ok_or_else(|| format!("{name} must be a list of names")),
        }
    }
}

/// A setting that was changed.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Change {
    pub(crate) name: String,
    pub(crate) before: Value,
    pub(crate) after: Value,
}

/// Without the digits an `f32` has no say in
fn number(v: f32) -> Value {
    json!((f64::from(v) * 1000.0).round() / 1000.0)
}

fn names<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Kind {
    Kind::Choice(all.iter().map(|v| name(*v).to_owned()).collect())
}

fn look_name(look: ThemePreference) -> &'static str {
    match look {
        ThemePreference::System => "system",
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
    }
}

const LOOKS: [ThemePreference; 3] = [ThemePreference::System, ThemePreference::Light, ThemePreference::Dark];
const CODECS: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::H265, VideoCodec::H265Hdr];
const RANGES: [VideoRange; 3] = [VideoRange::Auto, VideoRange::Limited, VideoRange::Full];

fn stream(sh: &Shared) -> Stream {
    let quality = *sh.quality.lock().unwrap();
    Stream { quality, codec: *sh.video_codec.lock().unwrap() }
}

/// Every setting as it is now.
pub(crate) fn all(sh: &Shared) -> Vec<Item> {
    with(sh, stream(sh))
}

/// Every setting, with what could be changed if the console sent `stream`.
fn with(sh: &Shared, stream: Stream) -> Vec<Item> {
    let plan = stream.plan();
    let hdr = (!plan.adjust).then_some("HDR is shown as the console sends it");
    let picture = *sh.picture.lock().unwrap();
    let range = *sh.video_range.lock().unwrap();
    let all_presets = presets::all();
    let shown = presets::Shown::of(&all_presets, &sh.picture_base.lock().unwrap(), &picture, range);
    let preset = match &shown {
        presets::Shown::Preset(name) => name.clone().into(),
        _ => Value::Null,
    };
    let mut out = vec![
        Item::new(
            "picture.preset",
            "The saved picture in use, null when it was changed since",
            preset,
            Kind::Choice(all_presets.into_iter().map(|p| p.name).collect()),
        )
        .unless(hdr),
        Item::new("picture.range", "Colour range of the stream", range.name(), names(&RANGES, VideoRange::name))
            .unless(hdr),
    ];
    for (name, value, (min, max), about) in [
        ("brightness", picture.brightness, (-0.5, 0.5), "Overall exposure, 0 unchanged"),
        ("shadows", picture.shadows, (0.0, 1.0), "Lifts dark areas, 0 unchanged"),
        ("highlights", picture.highlights, (0.0, 1.0), "Pulls bright areas down, 0 unchanged"),
        ("contrast", picture.contrast, (-0.5, 0.5), "0 unchanged"),
        ("saturation", picture.saturation, (0.0, 1.5), "1 unchanged"),
        ("warmth", picture.warmth, (-1.0, 1.0), "Above 0 less blue, below 0 more blue"),
        ("shadow_tint", picture.shadow_tint, (0.0, 1.0), "Takes the colour cast out of dark areas, 0 unchanged"),
    ] {
        out.push(Item::new(format!("picture.{name}"), about, number(value), Kind::Number(min, max)).unless(hdr));
    }

    let qualities = [Quality::Low, Quality::Hd720, Quality::Hd1080];
    let codecs: Vec<_> = CODECS.into_iter().filter(|c| c.available()).collect();
    for mut item in [
        Item::new(
            "stream.quality",
            "The size of the picture the console sends; low is for macros",
            stream.quality.name(),
            names(&qualities, Quality::name),
        ),
        Item::new(
            "stream.codec",
            "How the console sends it; h265-hdr is HDR",
            stream.codec.name(),
            names(&codecs, VideoCodec::name),
        ),
    ] {
        item.reconnects = true;
        out.push(item);
    }

    if let Some(gpu) = sh.gpu.get() {
        let u = gpu.upscale();
        if psconnector::super_resolution_available() {
            let why = (!plan.decode.ai_upscale).then_some("only 720p SDR streams can be made 1080p");
            out.push(
                Item::new("display.ai_upscaling", "Makes 720p streams 1080p on this computer", u.ai, Kind::Switch)
                    .unless(why),
            );
        }
        out.push(Item::new(
            "display.scaling",
            "How the picture is scaled to the window",
            u.mode.id(),
            names(gpu.modes(), Mode::id),
        ));
        out.push(Item::new(
            "display.sharpness",
            "For scaling methods that sharpen",
            number(u.sharpness),
            Kind::Number(0.0, 1.0),
        ));
    }

    for s in sh.pad_out.settings() {
        let hints: Vec<_> = s.choices.iter().map(|c| format!("{}: {}", c.value, c.hint)).collect();
        out.push(Item::new(
            format!("controller.{}", s.id),
            format!("{}. {}", s.label, hints.join(" ")),
            s.value,
            Kind::Choice(s.choices.iter().map(|c| c.value.to_owned()).collect()),
        ));
    }

    let muted = sh.muted.load(Ordering::Relaxed);
    out.push(
        Item::new("sound.muted", "The PS5's sound on this computer", muted, Kind::Switch)
            .unless((!sh.sound).then_some("no sound is played")),
    );

    let other = sh.guide.lock().unwrap().profile().map(|p| p.other_names.clone());
    out.push(
        Item::new(
            "guide.other_names",
            "Names that also mean the game chosen in the guide panel",
            json!(other.clone().unwrap_or_default()),
            Kind::Names,
        )
        .unless(other.is_none().then_some("no game is chosen in the guide panel")),
    );
    out.push(Item::new(
        "guide.open_last_page",
        "Choosing a game opens its last page at once",
        crate::guide::open_on_game(),
        Kind::Switch,
    ));
    out.push(Item::new(
        "guide.search_site",
        "The search words are added to its end",
        crate::guide::search_site(),
        Kind::Address,
    ));

    out.push(Item::new("appearance.theme", "The whole app's", look_name(look(sh)), names(&LOOKS, look_name)));
    for folder in Folder::ALL {
        let (name, about) = match folder {
            Folder::Macros => ("folders.macros", "Where macros are read from and recordings are saved"),
            Folder::Games => ("folders.games", "Where the guide's games are kept; files in the old folder stay there"),
        };
        out.push(Item::new(name, about, folder.path().to_string_lossy(), Kind::Folder));
    }
    out
}

fn look(sh: &Shared) -> ThemePreference {
    sh.ctx.get().map_or_else(theme::look, |ctx| ctx.options(|o| o.theme_preference))
}

/// The values of `changes` as they are kept, by name. Nothing is changed when one of them cannot be.
fn checked(items: &[Item], changes: &Map<String, Value>) -> Result<Vec<(String, Value)>, String> {
    changes
        .iter()
        .map(|(name, value)| {
            let item = items.iter().find(|i| i.name == *name);
            let item = item.ok_or_else(|| format!("there is no setting {name}; settings lists them"))?;
            Ok((name.clone(), item.check(value)?))
        })
        .collect()
}

/// Changes settings, and says what is different now. A new stream comes a few seconds later.
pub(crate) fn set(sh: &Arc<Shared>, changes: &Map<String, Value>) -> Result<Vec<Change>, String> {
    let now = stream(sh);
    let mut want = now;
    if let Some(q) = changes.get("stream.quality").and_then(Value::as_str).and_then(Quality::parse) {
        want.quality = q;
    }
    if let Some(c) = changes.get("stream.codec").and_then(Value::as_str).and_then(VideoCodec::parse) {
        want.codec = c;
    }
    let before = all(sh);
    let mut values = checked(&with(sh, want), changes)?;
    // those that may still be refused go first, and a preset before the values that change it
    let rank = |name: &str| match name {
        "guide.other_names" => 0,
        n if n.starts_with("stream.") => 1,
        "picture.preset" => 2,
        _ => 3,
    };
    values.sort_by_key(|(name, _)| rank(name));
    for (name, value) in &values {
        apply(sh, name, value, want)?;
    }
    if values.iter().any(|(name, _)| name.starts_with("picture.")) {
        sh.keep_picture();
    }
    if let Some(ctx) = sh.ctx.get() {
        ctx.request_repaint();
    }
    Ok(different(&before, &with(sh, want)))
}

/// What differs between two lists. A preset is told by the values it changed.
fn different(before: &[Item], after: &[Item]) -> Vec<Change> {
    let changed = after.iter().filter(|a| a.name != "picture.preset").filter_map(|a| {
        let b = before.iter().find(|b| b.name == a.name)?;
        (a.value != b.value).then(|| Change { name: a.name.clone(), before: b.value.clone(), after: a.value.clone() })
    });
    changed.collect()
}

#[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
/// Gives `changes` the values they had, those that are still as they were left.
pub(crate) fn undo(sh: &Arc<Shared>, changes: &[Change]) -> Result<(), String> {
    let now = all(sh);
    let still = |c: &&Change| now.iter().any(|i| i.name == c.name && i.value == c.after);
    let back: Map<_, _> = changes.iter().filter(still).map(|c| (c.name.clone(), c.before.clone())).collect();
    if back.is_empty() {
        return Err("The settings changed since. They stay as they are.".into());
    }
    set(sh, &back).map(|_| ())
}

fn apply(sh: &Arc<Shared>, name: &str, value: &Value, want: Stream) -> Result<(), String> {
    let text = value.as_str().unwrap_or_default();
    let on = value.as_bool() == Some(true);
    match name {
        "guide.other_names" => {
            let wanted: Vec<_> = value.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            sh.guide.lock().unwrap().set_other_names(&wanted)?;
        }
        "stream.quality" | "stream.codec" => {
            // both at once, for one interruption
            if stream(sh) != want && !reconnecting(sh) {
                sh.reconnect(want.quality, want.codec)?;
                if let Some(gpu) = sh.gpu.get() {
                    fit_ai(gpu, want);
                }
            }
        }
        "picture.preset" => {
            if let Some(preset) = presets::all().into_iter().find(|p| p.name == text) {
                sh.use_preset(&preset);
            }
        }
        "picture.range" => sh.set_video_range(VideoRange::parse(text).unwrap_or_default()),
        "display.ai_upscaling" | "display.scaling" | "display.sharpness" => {
            let Some(gpu) = sh.gpu.get() else { return Ok(()) };
            let mut u = gpu.upscale();
            match name {
                "display.ai_upscaling" => u.ai = on,
                "display.scaling" => u.mode = Mode::parse(text).unwrap_or(u.mode),
                _ => u.sharpness = value.as_f64().map_or(u.sharpness, |v| v as f32),
            }
            gpu.set_upscale(u, true);
        }
        "sound.muted" => {
            sh.muted.store(on, Ordering::Relaxed);
            settings::set(crate::sound::MUTED_KEY, on.into());
        }
        "guide.open_last_page" => crate::guide::set_open_on_game(on),
        "guide.search_site" => crate::guide::set_search_site(text),
        "appearance.theme" => {
            if let (Some(ctx), Some(look)) = (sh.ctx.get(), LOOKS.into_iter().find(|l| look_name(*l) == text)) {
                theme::choose_look(ctx, look);
            }
        }
        "folders.macros" => set_folder(Folder::Macros, text),
        "folders.games" => set_folder(Folder::Games, text),
        _ => {
            if let Some(id) = name.strip_prefix("controller.") {
                sh.pad_out.set_setting(id, text);
            } else if let Some(key) = name.strip_prefix("picture.") {
                let p = sh.picture.lock().unwrap().merged(&json!({key: value}));
                sh.set_picture(p);
            }
        }
    }
    Ok(())
}

fn reconnecting(sh: &Shared) -> bool {
    sh.reconnecting.lock().unwrap().as_deref().is_some_and(|n| n.starts_with("reconnecting"))
}

fn set_folder(folder: Folder, path: &str) {
    folder.set((!path.is_empty()).then(|| std::path::Path::new(path)));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn items() -> Vec<Item> {
        let mut quality = Item::new("stream.quality", "", "1080p", Kind::Choice(vec!["720p".into(), "1080p".into()]));
        quality.reconnects = true;
        vec![
            Item::new("picture.shadows", "", number(0.1), Kind::Number(0.0, 1.0)),
            Item::new("picture.preset", "", "Original", Kind::Choice(vec!["Original".into(), "Game A".into()])),
            Item::new("sound.muted", "", false, Kind::Switch).unless(Some("no sound is played")),
            Item::new("folders.macros", "", "/", Kind::Folder),
            Item::new("guide.search_site", "", "https://s.test/?q=", Kind::Address),
            Item::new("guide.other_names", "", json!([]), Kind::Names),
            quality,
        ]
    }

    #[test]
    fn a_value_a_setting_cannot_have_is_refused_with_what_it_can() {
        let check = |v: Value| checked(&items(), v.as_object().unwrap());
        let refused = |v: Value| check(v).unwrap_err();
        assert_eq!(check(json!({"picture.shadows": 0.5})).unwrap(), [("picture.shadows".into(), json!(0.5))]);
        assert_eq!(check(json!({"picture.preset": "game a"})).unwrap()[0].1, "Game A");
        assert!(check(json!({"folders.macros": ""})).is_ok());
        assert_eq!(refused(json!({"picture.shadows": 2})), "picture.shadows must be a number from 0 to 1");
        assert!(refused(json!({"picture.preset": "x"})).ends_with("one of: Original, Game A"));
        assert!(refused(json!({"sound.muted": true})).ends_with("no sound is played"));
        for path in ["macros", "/not/there/at/all"] {
            assert!(refused(json!({"folders.macros": path})).contains("full path"));
        }
        assert!(refused(json!({"guide.search_site": "file:///etc"})).contains("http"));
        assert!(refused(json!({"guide.other_names": ["a", ""]})).contains("list of names"));
        // one that cannot be changed stops all of them
        assert!(refused(json!({"picture.shadows": 0.5, "nothing": 1})).contains("no setting nothing"));
    }

    #[test]
    fn a_preset_is_told_by_the_values_it_changed() {
        let mut after = items();
        after[0].value = number(0.6);
        after[1].value = "Game A".into();
        let change = Change { name: "picture.shadows".into(), before: json!(0.1), after: json!(0.6) };
        assert_eq!(different(&items(), &after), [change]);
    }

    #[test]
    fn the_ai_in_the_panel_does_not_say_where_files_and_searches_come_from() {
        let kept: Vec<_> = items().into_iter().filter(|i| !i.chat).map(|i| i.name).collect();
        assert_eq!(kept, ["folders.macros", "guide.search_site"]);
    }

    #[test]
    fn numbers_are_as_they_were_written() {
        assert_eq!(number(0.3), json!(0.3));
        assert_eq!(items()[0].to_json()["max"], json!(1.0));
    }
}
