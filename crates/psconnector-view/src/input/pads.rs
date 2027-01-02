//! Where every controller's input comes together: drivers say what was pressed in terms all pads share
//! ([`Change`]), and here the player's own choice of buttons is applied once, whatever the pad, before it goes to
//! the PS5 and the recorder.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use psconnector::{Button, Client};
use serde_json::{Value, json};

use super::labels::Labels;

/// Something to press on a controller.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Control {
    /// One every pad has, by what it is on a PS5 controller in the same place
    Button(ByPlace),
    /// One only some pads have (a paddle), or that has no known name, as the system calls it
    Other(String),
}

/// A [`Button`] in the order of `Button::ALL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByPlace(pub(crate) Button);

impl ByPlace {
    fn place(self) -> usize {
        Button::ALL.iter().position(|b| *b == self.0).unwrap_or(Button::ALL.len())
    }
}

impl PartialOrd for ByPlace {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for ByPlace {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.place().cmp(&o.place())
    }
}

impl From<Button> for Control {
    fn from(b: Button) -> Self {
        Self::Button(ByPlace(b))
    }
}

impl Control {
    pub(crate) fn key(&self) -> &str {
        match self {
            Self::Button(b) => b.0.name(),
            Self::Other(name) => name,
        }
    }

    fn of_key(key: &str) -> Self {
        Button::parse(key).map_or_else(|| Self::Other(key.to_owned()), Into::into)
    }

    /// What it is on the PS5 until the player says otherwise.
    pub(crate) fn usual(&self) -> Option<Button> {
        match self {
            Self::Button(b) => Some(b.0),
            Self::Other(_) => None,
        }
    }
}

/// What a driver reports.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Change {
    Button(Control, bool),
    /// How far L2 or R2 is pulled, 0 to 1. A pad that reports this does not report them as buttons too.
    Trigger {
        right: bool,
        value: f32,
    },
    /// y points down
    Stick {
        right: bool,
        x: f32,
        y: f32,
    },
}

/// Where the input goes.
pub(crate) trait Sink: Send + Sync {
    fn button(&self, b: Button, down: bool);
    /// How far a trigger is pulled
    fn trigger(&self, right: bool, value: f32);
    /// A trigger went down or up, which `trigger` has sent already
    fn trigger_button(&self, b: Button, down: bool);
    fn stick(&self, right: bool, x: f32, y: f32);
}

/// The PS5 of the current connection, and the recorder.
pub(crate) struct Console {
    pub(crate) client: Arc<dyn Fn() -> Option<Arc<Client>> + Send + Sync>,
    pub(crate) recorder: Arc<crate::macros::record::Recorder>,
}

impl Sink for Console {
    fn button(&self, b: Button, down: bool) {
        if let Some(c) = (self.client)() {
            if down { c.press(b) } else { c.release(b) }
        }
        self.recorder.button(b, down);
    }

    fn trigger(&self, right: bool, value: f32) {
        if let Some(c) = (self.client)() {
            c.trigger(right, value);
        }
    }

    fn trigger_button(&self, b: Button, down: bool) {
        self.recorder.button(b, down);
    }

    fn stick(&self, right: bool, x: f32, y: f32) {
        if let Some(c) = (self.client)() {
            c.stick(right, x, y);
        }
        self.recorder.stick(right, x, y);
    }
}

/// A trigger counts as pressed from here, and as released below the second.
const PULLED: (f32, f32) = (0.75, 0.65);
/// Looking for a button ends when the window has not asked for this long.
const LOOKING: Duration = Duration::from_millis(500);
/// A pad on Bluetooth can take this long from when the system names it until it can be opened.
const NEW_DEVICE: Duration = Duration::from_secs(10);
const KEY: &str = "controller_buttons";
/// The pad chosen to play with
const CHOSEN: &str = "controller";

/// The player's own choices of one pad: None does nothing on the PS5.
type Choices = BTreeMap<Control, Option<Button>>;

struct Held {
    pad: String,
    control: Control,
    /// What it pressed on the PS5: a choice changed meanwhile does not leave that one held
    target: Option<Button>,
}

#[derive(Default)]
struct State {
    /// Names of the pads there are, in the order they came; two of a kind have the same
    connected: Vec<String>,
    labels: BTreeMap<String, Labels>,
    /// When the system last said that a device came or went
    devices_changed: Option<Instant>,
    /// One the system does not let the app read until the user allows it
    blocked: Option<String>,
    /// What the player should know of a pad, by its name
    advice: BTreeMap<String, &'static str>,
    /// The one to play with, if the player wants only that; the others do nothing while it is there
    chosen: Option<String>,
    last_used: Option<String>,
    choices: BTreeMap<String, Choices>,
    held: Vec<Held>,
    /// Buttons without a place on a PS5 controller that were pressed, per pad
    others: BTreeMap<String, BTreeSet<Control>>,
    looking: Option<Instant>,
    found: Option<(String, Control)>,
}

pub(crate) struct Pads {
    sink: Box<dyn Sink>,
    state: Mutex<State>,
    save: fn(&str, Value),
}

impl Pads {
    /// With the choices kept in the settings.
    pub(crate) fn new(sink: impl Sink + 'static) -> Self {
        use psconnector_protocol::settings;
        let pads = Self::with(sink, &settings::get(KEY).unwrap_or_default(), settings::set);
        pads.state.lock().unwrap().chosen = settings::get(CHOSEN).and_then(|v| v.as_str().map(Into::into));
        pads
    }

    pub(crate) fn with(sink: impl Sink + 'static, saved: &Value, save: fn(&str, Value)) -> Self {
        let state = State { choices: read(saved), ..State::default() };
        Self { sink: Box::new(sink), state: Mutex::new(state), save }
    }

    /// Input of the pad the window calls `pad`.
    pub(crate) fn apply(&self, pad: &str, changes: impl IntoIterator<Item = Change>) {
        let plays = self.plays(pad);
        for change in changes {
            match change {
                // letting go always counts: it may have been pressed before another pad was chosen
                ref c if !plays && !matches!(c, Change::Button(_, false)) => {}
                Change::Button(control, down) => self.press(pad, control, down, false),
                Change::Trigger { right, value } => self.trigger(pad, right, value),
                Change::Stick { right, x, y } => self.sink.stick(right, x, y),
            }
        }
    }

    pub(crate) fn connected(&self, pad: &str, labels: impl Into<Labels>) {
        let others = {
            let mut s = self.state.lock().unwrap();
            s.connected.push(pad.to_owned());
            s.labels.insert(pad.to_owned(), labels.into());
            s.only().is_some_and(|only| only == pad).then(|| s.connected.clone())
        };
        // the chosen one is back: the others stop
        for other in others.iter().flatten().filter(|p| *p != pad) {
            self.let_go(other);
        }
    }

    /// The pad has these beside what every pad has: they can be chosen for before they are pressed.
    pub(crate) fn has(&self, pad: &str, extra: impl IntoIterator<Item = Control>) {
        self.state.lock().unwrap().others.entry(pad.to_owned()).or_default().extend(extra);
    }

    /// What the player should know of this pad; the window shows it above its buttons.
    pub(crate) fn advise(&self, pad: &str, advice: &'static str) {
        self.state.lock().unwrap().advice.insert(pad.to_owned(), advice);
    }

    /// The system says that a device came or went.
    pub(crate) fn devices_changed(&self) {
        self.state.lock().unwrap().devices_changed = Some(Instant::now());
    }

    /// Whether there can be a pad that is not connected yet. Listing the devices is work, and not for while one is
    /// played with and nothing was plugged in.
    pub(crate) fn may_be_new(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.connected.is_empty() || s.devices_changed.is_some_and(|t| t.elapsed() < NEW_DEVICE)
    }

    /// A pad went away.
    pub(crate) fn gone(&self, pad: &str) {
        self.let_go(pad);
        let mut s = self.state.lock().unwrap();
        if let Some(i) = s.connected.iter().position(|p| p == pad) {
            s.connected.remove(i);
        }
    }

    /// Whether what this pad does goes to the PS5.
    pub(crate) fn plays(&self, pad: &str) -> bool {
        self.state.lock().unwrap().only().is_none_or(|only| only == pad)
    }

    /// Releases everything the pad holds.
    fn let_go(&self, pad: &str) {
        let held: Vec<Control> =
            self.state.lock().unwrap().held.iter().filter(|h| h.pad == pad).map(|h| h.control.clone()).collect();
        for right in [false, true] {
            self.trigger(pad, right, 0.0);
            self.sink.stick(right, 0.0, 0.0);
        }
        for control in held {
            self.press(pad, control, false, false);
        }
    }

    fn press(&self, pad: &str, control: Control, down: bool, analog: bool) {
        let mut s = self.state.lock().unwrap();
        let at = s.held.iter().position(|h| h.pad == pad && h.control == control);
        let target = match (down, at) {
            (true, None) => {
                if matches!(control, Control::Other(_)) {
                    s.others.entry(pad.to_owned()).or_default().insert(control.clone());
                }
                // the press that was looked for is for the window alone
                let looked_for = s.looking.take().is_some_and(|t| t.elapsed() < LOOKING);
                let target = if looked_for { None } else { s.target(pad, &control) };
                if looked_for {
                    s.found = Some((pad.to_owned(), control.clone()));
                }
                let other_holds = s.held.iter().any(|h| h.target == target);
                s.held.push(Held { pad: pad.to_owned(), control, target });
                if s.last_used.as_deref() != Some(pad) {
                    s.last_used = Some(pad.to_owned());
                }
                target.filter(|_| !other_holds)
            }
            (false, Some(i)) => {
                let target = s.held.remove(i).target;
                target.filter(|_| !s.held.iter().any(|h| h.target == target))
            }
            _ => None,
        };
        // sent with the state locked, so that two pads' presses and releases keep their order
        if let Some(b) = target {
            if analog && matches!(b, Button::L2 | Button::R2) {
                self.sink.trigger_button(b, down);
            } else {
                self.sink.button(b, down);
            }
        }
    }

    fn trigger(&self, pad: &str, right: bool, value: f32) {
        let control: Control = if right { Button::R2 } else { Button::L2 }.into();
        let (held, target) = {
            let s = self.state.lock().unwrap();
            match s.held.iter().find(|h| h.pad == pad && h.control == control) {
                Some(h) => (true, h.target),
                None if s.looking.is_some_and(|t| t.elapsed() < LOOKING) => (false, None),
                None => (false, s.target(pad, &control)),
            }
        };
        if let Some(b @ (Button::L2 | Button::R2)) = target {
            self.sink.trigger(b == Button::R2, value);
        }
        if !held && value >= PULLED.0 {
            self.press(pad, control, true, true);
        } else if held && value <= PULLED.1 {
            self.press(pad, control, false, true);
        }
    }

    // ---- for the settings ----

    /// The pad the window shows: the one chosen, else the one used last. None without a pad.
    pub(crate) fn shown(&self) -> Option<String> {
        let s = self.state.lock().unwrap();
        let used = s.last_used.as_ref().filter(|p| s.connected.contains(p));
        s.only().or(used).or(s.connected.first()).cloned()
    }

    /// The pads there are, each name once.
    pub(crate) fn all(&self) -> Vec<String> {
        let mut all = self.state.lock().unwrap().connected.clone();
        let mut seen = BTreeSet::new();
        all.retain(|p| seen.insert(p.clone()));
        all
    }

    /// The pad chosen to play with, if it is there.
    pub(crate) fn only(&self) -> Option<String> {
        self.state.lock().unwrap().only().cloned()
    }

    /// Plays with this pad alone, or with any of them.
    pub(crate) fn play_with(&self, pad: Option<&str>) {
        self.state.lock().unwrap().chosen = pad.map(Into::into);
        (self.save)(CHOSEN, json!(pad));
        // what the others hold would stay down
        for other in self.all().iter().filter(|p| pad.is_some_and(|pad| *p != pad)) {
            self.let_go(other);
        }
    }

    /// What can be chosen for on this pad: what every pad has, what else it says it has, and what was pressed on it or chosen for.
    pub(crate) fn controls(&self, pad: &str) -> Vec<Control> {
        let s = self.state.lock().unwrap();
        let touchpad = s.labels.get(pad).is_some_and(Labels::has_touchpad);
        let usual = Button::ALL.into_iter().filter(|b| touchpad || *b != Button::Touchpad).map(Control::from);
        let chosen = s.choices.get(pad).into_iter().flat_map(|c| c.keys().cloned());
        let others = s.others.get(pad).into_iter().flatten().cloned();
        usual.chain(chosen).chain(others).collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// The pad the system keeps from the app, if there is one.
    pub(crate) fn blocked(&self) -> Option<String> {
        self.state.lock().unwrap().blocked.clone()
    }

    pub(crate) fn advice(&self, pad: &str) -> Option<&'static str> {
        self.state.lock().unwrap().advice.get(pad).copied()
    }

    pub(crate) fn set_blocked(&self, pad: Option<String>) {
        self.state.lock().unwrap().blocked = pad;
    }

    /// What the pad's buttons are called.
    pub(crate) fn labels(&self, pad: &str) -> Labels {
        self.state.lock().unwrap().labels.get(pad).copied().unwrap_or_default()
    }

    /// What `control` is on the PS5.
    pub(crate) fn target(&self, pad: &str, control: &Control) -> Option<Button> {
        self.state.lock().unwrap().target(pad, control)
    }

    /// Whether anything of this pad is not as usual.
    pub(crate) fn changed(&self, pad: &str) -> bool {
        self.state.lock().unwrap().choices.contains_key(pad)
    }

    pub(crate) fn choose(&self, pad: &str, control: &Control, target: Option<Button>) {
        let mut s = self.state.lock().unwrap();
        let choices = s.choices.entry(pad.to_owned()).or_default();
        if target == control.usual() {
            choices.remove(control);
        } else {
            choices.insert(control.clone(), target);
        }
        if choices.is_empty() {
            s.choices.remove(pad);
        }
        (self.save)(KEY, written(&s.choices));
    }

    pub(crate) fn reset(&self, pad: &str) {
        let mut s = self.state.lock().unwrap();
        s.choices.remove(pad);
        (self.save)(KEY, written(&s.choices));
    }

    /// The next button pressed is found instead of sent. To be called again while it is wanted.
    pub(crate) fn look(&self) {
        let mut s = self.state.lock().unwrap();
        s.looking = Some(Instant::now());
        s.found = None;
    }

    /// The button found since [`look`](Self::look), once.
    pub(crate) fn found(&self) -> Option<(String, Control)> {
        self.state.lock().unwrap().found.take()
    }
}

impl State {
    fn only(&self) -> Option<&String> {
        self.chosen.as_ref().filter(|c| self.connected.contains(c))
    }

    fn target(&self, pad: &str, control: &Control) -> Option<Button> {
        self.choices.get(pad).and_then(|c| c.get(control)).copied().unwrap_or_else(|| control.usual())
    }
}

/// `{"Xbox Elite": {"cross": "circle", "Paddle 1": "touchpad", "ps": null}}`
fn read(v: &Value) -> BTreeMap<String, Choices> {
    let pads = v.as_object().into_iter().flatten();
    pads.filter_map(|(pad, choices)| {
        let choices: Choices = choices
            .as_object()?
            .iter()
            .filter_map(|(k, v)| {
                let target = if v.is_null() { None } else { Some(Button::parse(v.as_str()?)?) };
                Some((Control::of_key(k), target))
            })
            .collect();
        (!choices.is_empty()).then(|| (pad.clone(), choices))
    })
    .collect()
}

fn written(all: &BTreeMap<String, Choices>) -> Value {
    all.iter()
        .map(|(pad, choices)| {
            let choices: serde_json::Map<_, _> =
                choices.iter().map(|(c, b)| (c.key().to_owned(), json!(b.map(Button::name)))).collect();
            (pad.clone(), Value::Object(choices))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::input::labels::Kind;

    /// Writes down what is sent.
    #[derive(Clone, Default)]
    pub(crate) struct Sent(Arc<Mutex<Vec<String>>>);

    impl Sent {
        pub(crate) fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }

        fn add(&self, s: String) {
            self.0.lock().unwrap().push(s);
        }
    }

    impl Sink for Sent {
        fn button(&self, b: Button, down: bool) {
            self.add(format!("{}{}", if down { '+' } else { '-' }, b.name()));
        }
        fn trigger(&self, right: bool, value: f32) {
            self.add(format!("{} {value}", if right { "r2" } else { "l2" }));
        }
        fn trigger_button(&self, b: Button, down: bool) {
            self.add(format!("recorded {}{}", if down { '+' } else { '-' }, b.name()));
        }
        fn stick(&self, right: bool, x: f32, y: f32) {
            self.add(format!("{} {x} {y}", if right { "right" } else { "left" }));
        }
    }

    pub(crate) fn pads(saved: Value) -> (Pads, Sent) {
        let sent = Sent::default();
        (Pads::with(sent.clone(), &saved, |_, _| {}), sent)
    }

    fn b(b: Button, down: bool) -> [Change; 1] {
        [Change::Button(b.into(), down)]
    }

    #[test]
    fn pads_are_looked_for_without_one_or_after_a_change() {
        let (p, _) = pads(Value::Null);
        assert!(p.may_be_new());
        p.connected("DualSense", Kind::Ps5);
        assert!(!p.may_be_new(), "not while playing");
        p.devices_changed();
        assert!(p.may_be_new());
        p.state.lock().unwrap().devices_changed = Instant::now().checked_sub(NEW_DEVICE);
        assert!(!p.may_be_new());
        p.gone("DualSense");
        assert!(p.may_be_new());
    }

    #[test]
    fn one_of_several_pads_can_be_chosen() {
        let (p, sent) = pads(Value::Null);
        let shown = || p.shown().unwrap_or_default();
        p.connected("Xbox Elite", Kind::Xbox);
        p.connected("Switch 2 Pro", Kind::Switch);
        assert_eq!(shown(), "Xbox Elite");
        p.apply("Switch 2 Pro", b(Button::Cross, true));
        assert_eq!((shown().as_str(), sent.take()), ("Switch 2 Pro", vec!["+cross".to_string()]));
        // choosing another lets go of what this one holds, and it is not heard any more
        p.play_with(Some("Xbox Elite"));
        assert!(sent.take().contains(&"-cross".into()));
        p.apply("Switch 2 Pro", b(Button::Circle, true));
        assert_eq!((shown().as_str(), sent.take()), ("Xbox Elite", vec![]));
        p.apply("Xbox Elite", b(Button::Up, true));
        assert_eq!(sent.take(), ["+up"]);
        // without the chosen one the other plays, until it is back
        p.gone("Xbox Elite");
        sent.take();
        p.apply("Switch 2 Pro", b(Button::Circle, true));
        assert_eq!((shown().as_str(), sent.take()), ("Switch 2 Pro", vec!["+circle".to_string()]));
        p.connected("Xbox Elite", Kind::Xbox);
        assert_eq!(p.only().as_deref(), Some("Xbox Elite"));
        p.play_with(None);
        assert!(p.plays("Switch 2 Pro") && p.plays("Xbox Elite"));
    }

    #[test]
    fn a_choice_holds_for_its_own_pad_only() {
        let (p, sent) = pads(json!({"Xbox": {"cross": "circle", "Paddle 1": "touchpad", "ps": null}}));
        for pad in ["Xbox", "DualSense"] {
            for button in [Button::Cross, Button::Ps] {
                p.apply(pad, b(button, true));
                p.apply(pad, b(button, false));
            }
        }
        p.apply("Xbox", [Change::Button(Control::Other("Paddle 1".into()), true)]);
        assert_eq!(sent.take(), ["+circle", "-circle", "+cross", "-cross", "+ps", "-ps", "+touchpad"]);
    }

    #[test]
    fn a_button_stays_down_until_the_last_one_that_holds_it_is_let_go() {
        let (p, sent) = pads(json!({"Xbox": {"Paddle 1": "cross"}}));
        let paddle = |down| [Change::Button(Control::Other("Paddle 1".into()), down)];
        p.apply("Xbox", b(Button::Cross, true));
        p.apply("Xbox", paddle(true));
        p.apply("Xbox", b(Button::Cross, false));
        assert_eq!(sent.take(), ["+cross"]);
        // changed while held: what was pressed is what is released
        p.choose("Xbox", &Control::Other("Paddle 1".into()), Some(Button::L1));
        p.apply("Xbox", paddle(false));
        assert_eq!(sent.take(), ["-cross"]);
    }

    #[test]
    fn triggers_keep_their_travel_and_can_be_buttons() {
        let (p, sent) = pads(json!({"Xbox": {"r2": "cross", "l1": "l2"}}));
        let pull = |right, value| [Change::Trigger { right, value }];
        for v in [0.5, 1.0, 0.0] {
            p.apply("Xbox", pull(false, v));
        }
        assert_eq!(sent.take(), ["l2 0.5", "l2 1", "recorded +l2", "l2 0", "recorded -l2"]);
        for v in [0.5, 1.0, 0.7, 0.0] {
            p.apply("Xbox", pull(true, v));
        }
        assert_eq!(sent.take(), ["+cross", "-cross"]);
        p.apply("Xbox", b(Button::L1, true));
        assert_eq!(sent.take(), ["+l2"]);
    }

    #[test]
    fn a_button_looked_for_is_found_and_not_sent() {
        let (p, sent) = pads(Value::Null);
        p.look();
        let new = Control::Other("Button 20".into());
        p.apply("Some pad", [Change::Button(new.clone(), true), Change::Button(new.clone(), false)]);
        assert_eq!(p.found(), Some(("Some pad".into(), new.clone())));
        assert!(sent.take().is_empty());
        assert!(p.controls("Some pad").contains(&new), "an unknown button can be chosen for once it was pressed");
        p.apply("Some pad", b(Button::Cross, true));
        assert_eq!(sent.take(), ["+cross"], "only one press is kept back");
    }

    #[test]
    fn a_pad_that_goes_away_lets_go() {
        let (p, sent) = pads(Value::Null);
        p.apply("Xbox", b(Button::Up, true));
        p.apply("Other", b(Button::Down, true));
        p.apply("Xbox", [Change::Trigger { right: true, value: 1.0 }]);
        sent.take();
        p.gone("Xbox");
        let s = sent.take();
        assert!(s.contains(&"-up".into()) && s.contains(&"r2 0".into()) && s.contains(&"left 0 0".into()), "{s:?}");
        assert!(!s.contains(&"-down".into()), "{s:?}");
    }

    #[test]
    fn choices_are_kept_as_they_were_and_the_usual_one_is_no_choice() {
        let saved = json!({"Xbox": {"cross": "circle", "Paddle 1": "touchpad", "ps": null}});
        assert_eq!(written(&read(&saved)), saved);
        let (p, _) = pads(json!({"Xbox": {"cross": "circle", "bad": "no such button"}}));
        p.choose("Xbox", &Button::Cross.into(), Some(Button::Cross));
        assert!(!p.changed("Xbox"));
    }
}
