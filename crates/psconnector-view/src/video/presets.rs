//! Named picture presets: a picture adjustment plus the source range, saved per game in the settings file
//! (`picture_presets`), and the picture used last (`picture_last`). Only "Original" is built in.

use psconnector::VideoRange;
use psconnector_protocol::settings;
use serde_json::{Value, json};

use crate::guide::profiles::Profile;
use crate::video::picture::Picture;

const KEY: &str = "picture_presets";
const LAST_KEY: &str = "picture_last";
pub(crate) const ORIGINAL: &str = "Original";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preset {
    pub(crate) name: String,
    pub(crate) picture: Picture,
    /// `None` for old presets saved before the range was part of them: they keep the current range
    pub(crate) range: Option<VideoRange>,
}

impl Preset {
    /// Whether choosing this preset would change nothing.
    pub(crate) fn matches(&self, picture: &Picture, range: VideoRange) -> bool {
        self.picture == *picture && self.range.is_none_or(|r| r == range)
    }
}

pub(crate) fn builtin() -> Vec<Preset> {
    vec![Preset { name: ORIGINAL.into(), picture: Picture::default(), range: Some(VideoRange::Auto) }]
}

/// Saved presets from the settings file.
pub(crate) fn saved() -> Vec<Preset> {
    let Some(Value::Object(all)) = settings::get(KEY) else { return Vec::new() };
    all.iter()
        .map(|(name, v)| {
            let (picture, range) = from_json(v);
            Preset { name: name.clone(), picture, range }
        })
        .collect()
}

fn from_json(v: &Value) -> (Picture, Option<VideoRange>) {
    // Old presets stored picture fields directly. New presets also carry source range.
    let values = v.get("picture").unwrap_or(v);
    let range = v.get("video_range").and_then(Value::as_str).and_then(VideoRange::parse);
    (Picture::default().merged(values), range)
}

fn to_json(picture: Picture, range: VideoRange) -> Value {
    json!({"picture": picture.to_json(), "video_range": range.name()})
}

/// Where the picture in use comes from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Base {
    /// The preset chosen or saved last; the picture may have been changed since
    pub(crate) preset: Option<String>,
    /// The game it was set for (a profile's id)
    pub(crate) game: Option<String>,
}

/// The picture and range set in the panel last time; untouched before the first change.
pub(crate) fn last() -> (Picture, VideoRange, Base) {
    let Some(v) = settings::get(LAST_KEY) else { return Default::default() };
    let (picture, range) = from_json(&v);
    let text = |k: &str| v[k].as_str().map(str::to_string);
    (picture, range.unwrap_or_default(), Base { preset: text("preset"), game: text("game") })
}

pub(crate) fn keep_last(picture: Picture, range: VideoRange, base: &Base) {
    let mut v = to_json(picture, range);
    v["preset"] = base.preset.clone().into();
    v["game"] = base.game.clone().into();
    settings::set(LAST_KEY, v);
}

/// What the panel calls the picture in use.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shown {
    /// A preset as it is saved
    Preset(String),
    /// A saved preset that was changed since it was chosen
    Edited(String),
    Custom,
}

impl Shown {
    pub(crate) fn of(presets: &[Preset], base: &Base, picture: &Picture, range: VideoRange) -> Self {
        let chosen = presets.iter().find(|p| Some(&p.name) == base.preset.as_ref());
        // two presets may hold the same picture: the chosen one goes first
        if let Some(p) = chosen.into_iter().chain(presets).find(|p| p.matches(picture, range)) {
            return Self::Preset(p.name.clone());
        }
        match chosen {
            Some(p) if p.name != ORIGINAL => Self::Edited(p.name.clone()),
            _ => Self::Custom,
        }
    }

    /// The preset it is or was, if any.
    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Self::Preset(n) | Self::Edited(n) => Some(n),
            Self::Custom => None,
        }
    }
}

/// The preset to change to when the player picks `game`: the one with its name, else Original. None leaves the
/// picture alone: it was set for this game, is its preset (maybe changed since), or was set for no game yet and
/// there is nothing to put in its place.
pub(crate) fn for_game(presets: &[Preset], base: &Base, game: &Profile) -> Option<Preset> {
    if base.game.as_deref() == Some(&game.id) {
        return None;
    }
    let named = presets.iter().find(|p| p.name != ORIGINAL && game.was_called(&p.name));
    if named.is_some_and(|p| Some(&p.name) == base.preset.as_ref()) {
        return None;
    }
    named.or_else(|| presets.iter().find(|p| base.game.is_some() && p.name == ORIGINAL)).cloned()
}

/// Built-in presets first, then saved ones.
pub(crate) fn all() -> Vec<Preset> {
    builtin().into_iter().chain(saved()).collect()
}

pub(crate) fn save(name: &str, picture: Picture, range: VideoRange) {
    let mut all = settings::get(KEY).filter(Value::is_object).unwrap_or_else(|| json!({}));
    all[name] = to_json(picture, range);
    settings::set(KEY, all);
}

/// Removes a saved preset; false if there was none by that name.
pub(crate) fn delete(name: &str) -> bool {
    let Some(mut all) = settings::get(KEY).filter(Value::is_object) else { return false };
    let removed = all.as_object_mut().is_some_and(|o| o.remove(name).is_some());
    if removed {
        settings::set(KEY, all);
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_picture_comes_back_the_same() {
        let picture = Picture { shadows: 0.25, warmth: -0.5, ..Picture::default() };
        let v = to_json(picture, VideoRange::Limited);
        assert_eq!(from_json(&v), (picture, Some(VideoRange::Limited)));
    }

    fn preset(name: &str, shadows: f32) -> Preset {
        let picture = Picture { shadows, ..Picture::default() };
        Preset { name: name.into(), picture, range: Some(VideoRange::Auto) }
    }

    #[test]
    fn a_changed_preset_keeps_its_name_until_it_is_another() {
        let mut all = builtin();
        all.push(preset("Game A", 0.5));
        let base = Base { preset: Some("Game A".into()), game: None };
        let shown = |base: &Base, shadows| Shown::of(&all, base, &preset("", shadows).picture, VideoRange::Auto);
        assert_eq!(shown(&base, 0.5), Shown::Preset("Game A".into()));
        assert_eq!(shown(&base, 0.6), Shown::Edited("Game A".into()));
        assert_eq!(shown(&base, 0.0), Shown::Preset(ORIGINAL.into()));
        assert_eq!(shown(&Base::default(), 0.6), Shown::Custom);
        let original = Base { preset: Some(ORIGINAL.into()), game: None };
        assert_eq!(shown(&original, 0.6), Shown::Custom, "Original cannot be saved over");
    }

    #[test]
    fn a_picked_game_brings_its_preset() {
        let mut all = builtin();
        all.push(preset("Game A", 0.5));
        let (mut a, b) = (Profile::new("Game A"), Profile::new("Game B"));
        let pick = |base: Option<&Profile>, game: &Profile| {
            let base = Base { preset: None, game: base.map(|g| g.id.clone()) };
            for_game(&all, &base, game).map(|p| p.name)
        };
        assert_eq!(pick(None, &a).as_deref(), Some("Game A"));
        assert_eq!(pick(Some(&b), &a).as_deref(), Some("Game A"));
        assert_eq!(pick(Some(&a), &b).as_deref(), Some(ORIGINAL), "not the other game's picture");
        assert_eq!(pick(Some(&a), &a), None, "changes made for this game stay");
        assert_eq!(pick(None, &b), None, "a picture set before any game was picked stays");
        let changed = Base { preset: Some("Game A".into()), game: None };
        assert_eq!(for_game(&all, &changed, &a), None, "its preset, changed before the game was picked, stays");
        a.name = "Renamed".into();
        assert_eq!(pick(None, &a).as_deref(), Some("Game A"));
    }

    #[test]
    fn only_original_is_built_in_and_game_profiles_are_user_settings() {
        let presets = builtin();
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].name, ORIGINAL);
        assert!(presets[0].picture.is_neutral());
        assert_eq!(presets[0].range, Some(VideoRange::Auto));
    }
}
