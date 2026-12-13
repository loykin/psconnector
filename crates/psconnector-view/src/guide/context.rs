//! What is known now: the game and the place, each a [`Fact`] that keeps where it came from. A fact from a
//! stronger source wins over a weaker one; between equals the newer wins (ADR 0004).

use std::time::{Duration, Instant};

/// Where a fact came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// Picked by the player in the panel
    Player,
    /// The picture preset the player chose this session (presets are named per game)
    Preset,
    /// Set by an AI client through the command port
    Ai,
}

impl Source {
    /// Stronger sources win: the player (directly or by a preset) over an AI. Recognizers (later steps) rank
    /// below both.
    fn rank(self) -> u8 {
        match self {
            Self::Player | Self::Preset => 3,
            Self::Ai => 2,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Preset => "preset",
            Self::Ai => "AI",
        }
    }
}

/// One thing believed, with why and since when.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fact {
    pub(crate) value: String,
    pub(crate) source: Source,
    /// 0..1; the player's own word is 1
    pub(crate) confidence: f32,
    pub(crate) at: Instant,
}

impl Fact {
    pub(crate) fn new(value: &str, source: Source, confidence: f32, at: Instant) -> Self {
        Self { value: value.trim().to_string(), source, confidence: confidence.clamp(0.0, 1.0), at }
    }

    pub(crate) fn age(&self) -> Duration {
        self.at.elapsed()
    }
}

/// What offering a fact did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    /// A stronger source holds it
    Refused,
    /// Taken, with the same value as before
    Same,
    /// Taken, and the value changed
    Changed,
}

/// A place a weaker source may replace once the stronger one has not said it for this long: places change
/// as the player moves on, the game does not.
pub(crate) const PLACE_HOLD: Duration = Duration::from_secs(5 * 60);

/// The game and the place.
#[derive(Debug, Default)]
pub(crate) struct Context {
    pub(crate) game: Option<Fact>,
    pub(crate) place: Option<Fact>,
}

fn offer(slot: &mut Option<Fact>, new: Fact, hold: Option<Duration>) -> Offer {
    if new.value.is_empty() {
        return Offer::Refused;
    }
    let wins = match slot {
        None => true,
        Some(cur) => {
            new.source.rank() >= cur.source.rank()
                || hold.is_some_and(|h| new.at.saturating_duration_since(cur.at) >= h)
        }
    };
    if !wins {
        return Offer::Refused;
    }
    let same = slot.as_ref().is_some_and(|cur| cur.value.eq_ignore_ascii_case(&new.value));
    *slot = Some(new);
    if same { Offer::Same } else { Offer::Changed }
}

impl Context {
    /// Offers the game; a new game forgets the place.
    pub(crate) fn set_game(&mut self, fact: Fact) -> Offer {
        let r = offer(&mut self.game, fact, None);
        if r == Offer::Changed {
            self.place = None;
        }
        r
    }

    pub(crate) fn set_place(&mut self, fact: Fact) -> Offer {
        offer(&mut self.place, fact, Some(PLACE_HOLD))
    }

    pub(crate) fn game_name(&self) -> Option<&str> {
        self.game.as_ref().map(|f| f.value.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(v: &str, s: Source, at: Instant) -> Fact {
        Fact::new(v, s, 1.0, at)
    }

    #[test]
    fn the_player_wins_over_an_ai_and_newer_equals_win() {
        let t = Instant::now();
        let mut c = Context::default();
        assert_eq!(c.set_game(fact("Elden Ring", Source::Ai, t)), Offer::Changed);
        assert_eq!(c.set_game(fact("Astro Bot", Source::Player, t)), Offer::Changed);
        assert_eq!(c.set_game(fact("Elden Ring", Source::Ai, t + Duration::from_secs(3600))), Offer::Refused);
        assert_eq!(c.game_name(), Some("Astro Bot"));
        // a preset is the player's choice too: the newer one wins
        assert_eq!(c.set_game(fact("Like a Dragon", Source::Preset, t)), Offer::Changed);
        assert_eq!(c.game.as_ref().unwrap().source, Source::Preset);
        assert_eq!(c.set_game(fact("like a dragon", Source::Player, t)), Offer::Same);
        assert_eq!(c.set_game(fact("  ", Source::Player, t)), Offer::Refused);
    }

    #[test]
    fn a_new_game_forgets_the_place_and_an_old_place_gives_way() {
        let t = Instant::now();
        let mut c = Context::default();
        c.set_game(fact("Game A", Source::Player, t));
        assert_eq!(c.set_place(fact("Harbour", Source::Player, t)), Offer::Changed);
        assert_eq!(c.set_place(fact("Castle", Source::Ai, t + Duration::from_secs(10))), Offer::Refused);
        assert_eq!(c.set_place(fact("Castle", Source::Ai, t + PLACE_HOLD)), Offer::Changed);
        assert_eq!(c.place.as_ref().unwrap().source, Source::Ai);
        c.set_game(fact("Game A", Source::Ai, t));
        assert!(c.place.is_some(), "the same game keeps the place");
        c.set_game(fact("Game B", Source::Player, t));
        assert!(c.place.is_none());
    }
}
