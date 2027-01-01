//! The guide beside the stream (ADR 0004): which game is played and where, the guide pages read per game,
//! notes, and when each game was played. The game is the player's choice (in the panel, or by a picture
//! preset); an AI only suggests one, which the player confirms. Shared by the panel (`ui/viewer/guide_panel.rs`) and the command port, which lets AI clients
//! read and add to it. Works for any game: everything per game is data in its profile.

pub(crate) mod bookmarks;
pub(crate) mod context;
pub(crate) mod docs;
pub(crate) mod memory;
pub(crate) mod notes;
pub(crate) mod profiles;
#[cfg(feature = "ai-chat")]
pub(crate) mod shelf;

use std::collections::HashSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use psconnector_protocol::settings;
use serde_json::{Value, json};

pub(crate) use context::{Context, Fact, Offer, Source};
pub(crate) use notes::web_address;
pub(crate) use profiles::Profiles;

/// Where searches go unless the settings say otherwise: the words are added to the end.
pub(crate) const DEFAULT_SEARCH_SITE: &str = "https://www.google.com/search?q=";
const SEARCH_SITE_KEY: &str = "guide_search_site";
const OPEN_ON_GAME_KEY: &str = "guide_open_on_game";

/// The search site from the settings.
pub(crate) fn search_site() -> String {
    settings::get(SEARCH_SITE_KEY)
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| web_address(s).is_some())
        .unwrap_or_else(|| DEFAULT_SEARCH_SITE.into())
}

pub(crate) fn set_search_site(site: &str) {
    settings::set(SEARCH_SITE_KEY, site.trim().into());
}

/// Whether choosing a game opens its last page at once, instead of its start page (off unless turned on).
pub(crate) fn open_on_game() -> bool {
    settings::get(OPEN_ON_GAME_KEY).and_then(|v| v.as_bool()) == Some(true)
}

pub(crate) fn set_open_on_game(on: bool) {
    settings::set(OPEN_ON_GAME_KEY, on.into());
}

const WIDTH_KEY: &str = "guide_width";

/// The guide panel's width the player left it at, if any.
pub(crate) fn panel_width() -> Option<f32> {
    settings::get(WIDTH_KEY).and_then(|v| v.as_f64()).map(|w| w as f32).filter(|w| w.is_finite() && *w > 0.0)
}

pub(crate) fn set_panel_width(width: f32) {
    settings::set(WIDTH_KEY, (width.round() as f64).into());
}

const WINDOW_KEY: &str = "guide_window";

/// Where the guide's own window was left: `[x, y, width, height]` in points.
pub(crate) fn window_rect() -> Option<[f32; 4]> {
    let v: Vec<f32> =
        settings::get(WINDOW_KEY)?.as_array()?.iter().filter_map(|n| n.as_f64()).map(|n| n as f32).collect();
    let r: [f32; 4] = v.try_into().ok()?;
    (r.iter().all(|n| n.is_finite()) && r[2] > 0.0 && r[3] > 0.0).then_some(r)
}

pub(crate) fn set_window_rect(r: [f32; 4]) {
    settings::set(WINDOW_KEY, r.iter().map(|n| f64::from(n.round())).collect::<Vec<_>>().into());
}

/// Unix seconds now.
pub(crate) fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `site` followed by the words, percent-encoded.
pub(crate) fn search_address(site: &str, words: &str) -> String {
    let mut out = site.to_string();
    for (i, word) in words.split_whitespace().enumerate() {
        if i > 0 {
            out.push('+');
        }
        for b in word.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
    }
    out
}

/// A page the panel is asked to show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Open {
    pub(crate) url: String,
    /// Scroll to this far down (0..1) once loaded: a remembered page
    pub(crate) scroll: f32,
    /// Show the panel if no other side panel is open (and not in full screen)
    pub(crate) reveal: bool,
}

/// The guide's state, one per session (`Shared::guide`).
pub(crate) struct Guide {
    pub(crate) profiles: Profiles,
    pub(crate) context: Context,
    /// The page to open next (the last request wins)
    pub(crate) open: Option<Open>,
    /// The page the guide view shows: address and title
    pub(crate) page: Option<(String, String)>,
    /// A document an AI wrote that the Notes tab has not shown yet, and its name
    pub(crate) unread: bool,
    pub(crate) unread_doc: Option<String>,
    /// Whether this computer has a web view for the Guide tab (else pages go to the default browser)
    pub(crate) has_view: bool,
    /// A game an AI suggested, shown while no game is chosen
    pub(crate) suggestion: Option<Fact>,
    /// Names dismissed this session (lower case): not suggested again
    dismissed: HashSet<String>,
    /// The player picked another game in the panel (not by a preset), and the picture has not followed yet
    picked: bool,
    /// The game chosen now and when that play started (Unix seconds)
    play: Option<(String, u64)>,
}

/// What suggesting a game did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Suggest {
    /// Shown in the panel (as the known game's name, when it matched one)
    Shown(String),
    /// The player has chosen a game already
    Chosen(String),
    /// The player dismissed this name this session
    Dismissed,
}

impl Guide {
    pub(crate) fn new(profiles: Profiles, has_view: bool) -> Self {
        Self {
            profiles,
            context: Context::default(),
            open: None,
            page: None,
            unread: false,
            unread_doc: None,
            has_view,
            suggestion: None,
            dismissed: HashSet::new(),
            picked: false,
            play: None,
        }
    }

    /// Records how long the current play has lasted so far, so a crash loses at most the time since.
    pub(crate) fn keep_play(&mut self) {
        if let Some((name, start)) = self.play.clone()
            && let Some(p) = self.profiles.find_mut(&name)
        {
            p.end_play(start, now_secs());
            let p = p.clone();
            self.profiles.save(&p);
        }
    }

    /// The session ends (disconnect or quit): so does the play of its game. The program may exit without
    /// dropping the guide, so this is called, not left to Drop.
    /// Reads the games again when their folder was changed: the list of games shows, of the new folder.
    pub(crate) fn follow_folder(&mut self) {
        if self.profiles.dir() != crate::folders::Folder::Games.path() {
            self.end_session();
            *self = Self::new(Profiles::load(), self.has_view);
        }
    }

    pub(crate) fn end_session(&mut self) {
        self.end_play();
    }

    /// Ends the play of the game chosen until now, recording how long it lasted.
    fn end_play(&mut self) {
        if let Some((name, start)) = self.play.take()
            && let Some(p) = self.profiles.find_mut(&name)
        {
            p.end_play(start, now_secs());
            let p = p.clone();
            self.profiles.save(&p);
        }
    }

    /// An AI's suggestion of the game: shown in the panel until the player uses or dismisses it, and only
    /// while no game is chosen. It never sets the game.
    pub(crate) fn suggest_game(&mut self, name: &str, confidence: f32) -> Result<Suggest, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("no game name".into());
        }
        if let Some(game) = self.context.game_name() {
            return Ok(Suggest::Chosen(game.to_string()));
        }
        let canonical = self.profiles.find(name).map(|p| p.name.clone()).unwrap_or_else(|| name.to_string());
        if self.dismissed.contains(&canonical.to_lowercase()) || self.dismissed.contains(&name.to_lowercase()) {
            return Ok(Suggest::Dismissed);
        }
        self.suggestion = Some(Fact::new(&canonical, Source::Ai, confidence, Instant::now()));
        Ok(Suggest::Shown(canonical))
    }

    /// The player takes the suggestion as their choice.
    pub(crate) fn use_suggestion(&mut self) {
        if let Some(s) = self.suggestion.take() {
            self.set_game(&s.value, Source::Player, 1.0);
        }
    }

    /// The player says no: the name is not suggested again this session.
    pub(crate) fn dismiss_suggestion(&mut self) {
        if let Some(s) = self.suggestion.take() {
            self.dismissed.insert(s.value.to_lowercase());
        }
    }

    /// The current game's profile, to change and save, or why there is none.
    fn chosen_mut(&mut self) -> Result<&mut profiles::Profile, String> {
        self.profile_mut().ok_or_else(|| "no game is chosen in the guide panel".to_string())
    }

    /// Changes the current game's bookmarks and saves them.
    pub(crate) fn edit_bookmarks<R>(&mut self, f: impl FnOnce(&mut bookmarks::Bookmarks) -> R) -> Result<R, String> {
        let p = self.chosen_mut()?;
        let r = f(&mut p.bookmarks);
        self.save_profile();
        Ok(r)
    }

    /// Keeps a page for the current game: `url`, or the page shown when it is empty.
    pub(crate) fn bookmark_add(&mut self, url: &str, title: &str) -> Result<String, String> {
        let (url, title) = if url.trim().is_empty() {
            let (u, t) = self.page.clone().ok_or("no page is shown")?;
            (u, if title.trim().is_empty() { t } else { title.to_string() })
        } else {
            (web_address(url).ok_or_else(|| format!("not a web address: {url}"))?.to_string(), title.to_string())
        };
        self.edit_bookmarks(|b| b.add(&url, &title))?;
        Ok(url)
    }

    /// The current game's bookmarks, as `guide_bookmarks` reports them.
    pub(crate) fn bookmarks_json(&self) -> Result<Value, String> {
        Ok(self.profile().ok_or("no game is chosen in the guide panel")?.bookmarks.to_json())
    }

    /// Gives the current game another name, which then finds it too.
    pub(crate) fn add_other_name(&mut self, other: &str) -> Result<(), String> {
        let game = self.context.game_name().ok_or("no game is chosen")?.to_string();
        self.profiles.add_other_name(&game, other)
    }

    /// Makes `names` the current game's other names; none changes when one is another game's.
    pub(crate) fn set_other_names(&mut self, names: &[&str]) -> Result<(), String> {
        let game = self.profile().ok_or("no game is chosen")?;
        let (id, old) = (game.id.clone(), game.other_names.clone());
        if let Some((n, g)) = names.iter().find_map(|n| Some((n, self.profiles.find(n).filter(|g| g.id != id)?))) {
            return Err(format!("\"{n}\" is already {}", g.name));
        }
        for gone in old.iter().filter(|o| !names.contains(&o.as_str())) {
            self.remove_other_name(gone);
        }
        names.iter().try_for_each(|n| self.add_other_name(n))
    }

    pub(crate) fn remove_other_name(&mut self, other: &str) {
        if let Some(p) = self.profile_mut() {
            p.other_names.retain(|n| n != other);
            self.save_profile();
        }
    }

    /// The current game's profile.
    pub(crate) fn profile(&self) -> Option<&profiles::Profile> {
        self.profiles.find(self.context.game_name()?)
    }

    fn profile_mut(&mut self) -> Option<&mut profiles::Profile> {
        let name = self.context.game_name()?.to_string();
        self.profiles.find_mut(&name)
    }

    fn save_profile(&self) {
        if let Some(p) = self.profile() {
            self.profiles.save(p);
        }
    }

    /// The player's choice of game (in the panel, or by a preset). A name that matches a known game's name
    /// or other names is that game; a new name makes a profile. A game that becomes chosen starts a play
    /// and shows its start page (or, when the settings say so, its last page).
    pub(crate) fn set_game(&mut self, name: &str, source: Source, confidence: f32) -> Offer {
        let name = name.trim();
        // a known game is called by its first name, whichever name it was given by
        let canonical = self.profiles.find(name).map(|p| p.name.clone()).unwrap_or_else(|| name.to_string());
        let r = self.context.set_game(Fact::new(&canonical, source, confidence, Instant::now()));
        if r == Offer::Changed {
            self.end_play();
            self.suggestion = None;
            self.picked = source == Source::Player;
            let now = now_secs();
            let p = self.profiles.named(&canonical);
            p.start_play(now);
            let p = p.clone();
            self.profiles.save(&p);
            self.play = Some((canonical.clone(), now));
            // the page shown belongs to the game before
            self.page = None;
            if open_on_game() {
                self.open_last_page();
            }
        }
        r
    }

    /// The game the player picked in the panel since the last call.
    pub(crate) fn take_picked(&mut self) -> Option<profiles::Profile> {
        std::mem::take(&mut self.picked).then(|| self.profile().cloned()).flatten()
    }

    /// Opens the current game's last page where it was left, if it has one.
    fn open_last_page(&mut self) {
        // a page opened by itself needs the panel's web view; without one nothing opens unasked
        if !self.has_view {
            return;
        }
        if let Some(page) = self.profile().and_then(|p| p.memory.last()) {
            self.open = Some(Open { url: page.url.clone(), scroll: page.scroll, reveal: true });
        }
    }

    pub(crate) fn set_place(&mut self, place: &str, source: Source, confidence: f32) -> Offer {
        self.context.set_place(Fact::new(place, source, confidence, Instant::now()))
    }

    /// The player says the place is not known any more.
    pub(crate) fn clear_place(&mut self) {
        self.context.place = None;
    }

    /// Asks the panel to show `url` (a web address only). Where there is no web view it opens in the
    /// default browser.
    pub(crate) fn open_url(&mut self, url: &str, scroll: f32) -> Result<(), String> {
        let url = web_address(url).ok_or_else(|| format!("not a web address: {url}"))?.to_string();
        if self.has_view {
            self.open = Some(Open { url, scroll, reveal: true });
            Ok(())
        } else {
            crate::platform::desktop::open_url(&url).map_err(|e| e.to_string())
        }
    }

    /// The search for `words`, with the game's name in front unless the words already have it.
    pub(crate) fn search(&mut self, words: &str) -> Result<String, String> {
        let words = words.trim();
        let query = match self.context.game_name() {
            Some(game) if !words.to_lowercase().contains(&game.to_lowercase()) => format!("{game} {words}"),
            _ => words.to_string(),
        };
        if query.trim().is_empty() {
            return Err("nothing to search for".into());
        }
        let url = search_address(&search_site(), &query);
        self.open_url(&url, 0.0)?;
        Ok(url)
    }

    /// The guide view finished loading a page.
    pub(crate) fn page_loaded(&mut self, url: &str, title: &str) {
        self.page = Some((url.to_string(), title.to_string()));
        // search results are not guide pages
        if url.starts_with(&search_site()) {
            return;
        }
        if let Some(p) = self.profile_mut() {
            p.memory.visit(url, Some(title), now_secs());
            self.save_profile();
        }
    }

    pub(crate) fn page_title(&mut self, title: &str) {
        let Some((url, t)) = &mut self.page else { return };
        *t = title.to_string();
        let url = url.clone();
        if let Some(p) = self.profile_mut() {
            p.memory.set_title(&url, title);
            self.save_profile();
        }
    }

    /// How far down a page was read, when the view leaves it.
    pub(crate) fn page_scroll(&mut self, url: &str, scroll: f32) {
        if let Some(p) = self.profile_mut() {
            p.memory.set_scroll(url, scroll);
            self.save_profile();
        }
    }

    pub(crate) fn forget_page(&mut self, url: &str) {
        if let Some(p) = self.profile_mut() {
            p.memory.forget(url);
            self.save_profile();
        }
    }

    /// Forgets a game: its profile, pages, bookmarks and documents. When it is the current one, none is
    /// chosen any more.
    pub(crate) fn forget_game(&mut self, name: &str) {
        if self.context.game_name() == Some(name) {
            self.play = None;
            self.context = Context::default();
            self.page = None;
        }
        self.profiles.forget(name);
    }

    /// Changes a game's name, whether or not it is the current one.
    pub(crate) fn rename_game(&mut self, name: &str, new: &str) -> Result<(), String> {
        self.profiles.rename(name, new)?;
        let new = new.trim();
        if let Some(game) = self.context.game.as_mut().filter(|f| f.value == name) {
            game.value = new.to_string();
        }
        if let Some((playing, _)) = self.play.as_mut().filter(|(n, _)| n == name) {
            *playing = new.to_string();
        }
        Ok(())
    }

    /// The current game's documents.
    pub(crate) fn docs(&self) -> Result<docs::Docs, String> {
        let p = self.profile().ok_or("no game is chosen in the guide panel")?;
        Ok(self.profiles.docs(p))
    }

    /// What the current game has on the notes disk, its chat with it.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn shelf(&self) -> Option<std::sync::Arc<shelf::Shelf>> {
        self.profiles.shelf(self.profile()?)
    }

    /// An AI wrote a document: the Notes tab is marked, and shows it when opened.
    pub(crate) fn written_by_ai(&mut self, name: &str) {
        self.unread = true;
        self.unread_doc = Some(name.to_string());
    }

    /// What `guide_context` reports: what the panel shows.
    pub(crate) fn context_json(&self) -> Value {
        let fact = |f: &Option<Fact>| match f {
            Some(f) => json!({
                "value": f.value, "source": f.source.name(), "confidence": f.confidence,
                "age_s": f.age().as_secs(),
            }),
            None => Value::Null,
        };
        json!({
            "game": fact(&self.context.game),
            // the game is only ever the player's choice (directly or by a picture preset)
            "chosen_by_player": self.context.game.is_some(),
            "suggestion": fact(&self.suggestion),
            "place": fact(&self.context.place),
            "page": self.page.as_ref().map(|(url, title)| json!({"url": url, "title": title})),
            "recent": self.profile().map(|p| p.memory.to_json()).unwrap_or_else(|| json!([])),
            "bookmarks": self.profile().map(|p| p.bookmarks.to_json()).unwrap_or_else(|| json!([])),
            "documents": self.docs().map(|d| d.list()).unwrap_or_default(),
            "games": self.profiles.recent().iter().map(|g| g.name.clone()).collect::<Vec<_>>(),
            "search_site": search_site(),
            "web_view": self.has_view,
        })
    }
}

impl Drop for Guide {
    /// The session ends: so does the play of its game.
    fn drop(&mut self) {
        self.end_play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ai_suggests_and_the_player_decides() {
        let dir = std::env::temp_dir().join(format!("psconnector-guide-suggest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut ps = Profiles::at(dir.clone());
        ps.named("Like a Dragon: Infinite Wealth");
        ps.add_other_name("Like a Dragon: Infinite Wealth", "용과 같이 8").unwrap();
        let mut g = Guide::new(ps, false);

        assert_eq!(g.suggest_game("Elden Ring", 0.6), Ok(Suggest::Shown("Elden Ring".into())));
        assert!(g.context.game.is_none(), "a suggestion never sets the game");
        g.dismiss_suggestion();
        assert_eq!(g.suggest_game("elden ring", 0.9), Ok(Suggest::Dismissed));
        // another name of a known game points at that game
        assert_eq!(g.suggest_game("용과 같이 8", 0.8), Ok(Suggest::Shown("Like a Dragon: Infinite Wealth".into())));
        g.use_suggestion();
        assert_eq!(
            g.context.game.as_ref().map(|f| (f.value.as_str(), f.source)),
            Some(("Like a Dragon: Infinite Wealth", Source::Player))
        );
        assert!(g.suggestion.is_none());
        assert_eq!(g.suggest_game("Astro Bot", 1.0), Ok(Suggest::Chosen("Like a Dragon: Infinite Wealth".into())));
        assert_eq!(g.profile().unwrap().plays.len(), 1, "choosing the game starts a play");
        assert!(g.add_other_name("LAD8").is_ok());
        g.set_other_names(&["LAD8", "Yakuza 8"]).unwrap();
        assert!(g.profile().unwrap().is_called("yakuza 8"));
        g.set_other_names(&["LAD8"]).unwrap();
        assert_eq!(g.profile().unwrap().other_names, ["LAD8"]);
        assert_eq!(g.profiles.find("lad8").map(|p| p.name.as_str()), Some("Like a Dragon: Infinite Wealth"));
        // the play began 90 s ago; its length is kept while it goes on and when the session ends, even if
        // the program exits without dropping the guide
        let (name, start) = g.play.clone().unwrap();
        let start_early = start - 90;
        g.play = Some((name.clone(), start_early));
        g.profiles.find_mut(&name).unwrap().plays[0].start = start_early;
        g.keep_play();
        let kept = Profiles::at(dir.clone()).recent()[0].plays[0].secs;
        assert!(kept >= 90, "kept {kept} s");
        g.end_session();
        std::mem::forget(g);
        let again = Profiles::at(dir.clone());
        assert_eq!(again.recent()[0].name, "Like a Dragon: Infinite Wealth");
        assert_eq!(again.recent()[0].plays.len(), 1, "the play is kept when the session ends");
        assert!(again.recent()[0].plays[0].secs >= 90, "the play's length is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_addresses_are_encoded() {
        assert_eq!(
            search_address(DEFAULT_SEARCH_SITE, "Elden Ring  boss & map"),
            "https://www.google.com/search?q=Elden+Ring+boss+%26+map"
        );
        assert_eq!(search_address("https://s.test/?q=", "용"), "https://s.test/?q=%EC%9A%A9");
    }
}
