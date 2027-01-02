//! What is printed on the buttons of each kind of controller, in one place. The driver says which kind a pad is; for
//! the four face buttons SDL also knows other kinds.

use psconnector::Button;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    Ps5,
    Ps4,
    Xbox,
    Switch,
    #[default]
    Other,
}

/// The names of one pad's buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Labels {
    kind: Kind,
    /// Bottom, right, left, top, where the driver knows better than the kind
    face: [Option<&'static str>; 4],
}

impl From<Kind> for Labels {
    fn from(kind: Kind) -> Self {
        Self { kind, face: [None; 4] }
    }
}

impl Labels {
    pub(crate) fn with_face(self, face: [Option<&'static str>; 4]) -> Self {
        Self { face, ..self }
    }

    pub(crate) fn has_touchpad(&self) -> bool {
        matches!(self.kind, Kind::Ps5 | Kind::Ps4)
    }

    /// What the button in the place of `b` is called on this pad; None: the same as on the PS5's.
    pub(crate) fn of(&self, b: Button) -> Option<&'static str> {
        let (xbox, switch, other) = match b {
            Button::Cross => ("A", "B", self.face[0].unwrap_or("Bottom button")),
            Button::Circle => ("B", "A", self.face[1].unwrap_or("Right button")),
            Button::Square => ("X", "Y", self.face[2].unwrap_or("Left button")),
            Button::Triangle => ("Y", "X", self.face[3].unwrap_or("Top button")),
            Button::L1 => ("LB", "L", "Left shoulder"),
            Button::R1 => ("RB", "R", "Right shoulder"),
            Button::L2 => ("LT", "ZL", "Left trigger"),
            Button::R2 => ("RT", "ZR", "Right trigger"),
            Button::Options => ("Menu", "Plus", "Start"),
            Button::Share => ("View", "Minus", "Select"),
            Button::Ps => ("Xbox button", "Home", "Home"),
            Button::L3 => ("Left stick press", "Left stick press", "Left stick press"),
            Button::R3 => ("Right stick press", "Right stick press", "Right stick press"),
            Button::Up | Button::Down | Button::Left | Button::Right | Button::Touchpad => return None,
        };
        match self.kind {
            Kind::Ps5 => None,
            Kind::Ps4 => (b == Button::Share).then_some("Share"),
            Kind::Xbox => Some(xbox),
            Kind::Switch => Some(switch),
            Kind::Other => Some(other),
        }
    }

    /// The button beside Select and Start that some pads have.
    pub(crate) fn extra(&self) -> &'static str {
        match self.kind {
            Kind::Xbox => "Share",
            Kind::Switch => "Capture",
            _ => "Extra button",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_is_called_what_is_printed_on_it() {
        let cross = |k: Kind| Labels::from(k).of(Button::Cross);
        assert_eq!([Kind::Xbox, Kind::Switch, Kind::Ps5].map(cross), [Some("A"), Some("B"), None]);
        assert_eq!(Labels::from(Kind::Ps4).of(Button::Share), Some("Share"));
        let other = Labels::default();
        assert_eq!(other.of(Button::Cross), Some("Bottom button"));
        assert_eq!(other.with_face([Some("A"), None, None, None]).of(Button::Cross), Some("A"));
    }
}
