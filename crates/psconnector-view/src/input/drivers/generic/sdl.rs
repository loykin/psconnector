//! SDL's gamepad calls, as little of them as the driver needs. SDL reads the pads itself (most through its own code
//! for that kind of pad), and has one layout for all it knows.

use std::ffi::{CStr, CString};

use sdl3_sys::events::*;
use sdl3_sys::gamepad::*;
use sdl3_sys::hints::*;
use sdl3_sys::init::{SDL_INIT_GAMEPAD, SDL_Init};
use sdl3_sys::joystick::*;

use crate::input::labels::{Kind, Labels};

/// A pad that is connected
pub(super) type Id = SDL_JoystickID;

/// A pad as SDL shows it before it is opened.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) vendor: u16,
    pub(super) product: u16,
    pub(super) name: String,
    pub(super) labels: Labels,
}

/// What SDL says of a pad once it is open.
pub(super) struct Opened {
    /// How many axes a pad has that SDL has no layout for
    pub(super) raw_axes: Option<usize>,
    pub(super) buttons: Vec<SDL_GamepadButton>,
    pub(super) cable: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Input {
    Button(SDL_GamepadButton, bool),
    Axis(SDL_GamepadAxis, i16),
    /// The same of a pad SDL has no layout for, by number
    RawButton(u8, bool),
    RawAxis(u8, i16),
    Hat(u8),
}

pub(super) enum Event {
    Connected(Found),
    Disconnected,
    Input(Input),
}

/// SDL, started. Stays on the thread that started it, as SDL wants it.
pub(super) struct Sdl {
    looked: bool,
    _here: std::marker::PhantomData<*const ()>,
}

impl Sdl {
    /// Starts SDL for gamepads only. It leaves the pads with the ids in `others` alone: it neither opens nor writes to
    /// them.
    pub(super) fn start(others: &[(u16, u16)]) -> Result<Self, String> {
        let others: Vec<String> = others.iter().map(|(v, p)| format!("{v:#06x}/{p:#06x}")).collect();
        let others = CString::new(others.join(",")).unwrap_or_default();
        let hints: [(*const _, &CStr); 8] = [
            // else it takes the signals that end the program
            (SDL_HINT_NO_SIGNAL_HANDLERS, c"1"),
            // the game goes on while another window is in front
            (SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, c"1"),
            (SDL_HINT_GAMECONTROLLER_IGNORE_DEVICES, &others),
            (SDL_HINT_HIDAPI_IGNORE_DEVICES, &others),
            // macOS's own controller support needs the main thread, and hides the Xbox pads on a cable from SDL
            (SDL_HINT_JOYSTICK_MFI, c"0"),
            (SDL_HINT_JOYSTICK_HIDAPI_XBOX, c"1"),
            // only some computers have libusb: what works must not depend on it
            (SDL_HINT_HIDAPI_LIBUSB, c"0"),
            // it cannot start this one without libusb (see `switch2`)
            (SDL_HINT_JOYSTICK_HIDAPI_SWITCH2, c"0"),
        ];
        // SAFETY: the strings end in a zero and live through the calls
        unsafe {
            for (name, value) in hints {
                SDL_SetHint(name, value.as_ptr());
            }
            if SDL_Init(SDL_INIT_GAMEPAD) {
                Ok(Self { looked: false, _here: Default::default() })
            } else {
                Err(error())
            }
        }
    }

    /// Goes up with every device that comes or goes.
    pub(super) fn devices_changed(&self) -> u32 {
        // SAFETY: SDL is started
        unsafe { sdl3_sys::hidapi::SDL_hid_device_change_count() }
    }

    /// Has SDL look for pads again, which takes 10 to 30 ms. It does so by itself when the system tells it of a new device, but only once: a pad
    /// on Bluetooth that is not ready at that moment would never be found.
    pub(super) fn look_again(&mut self) {
        // a hint that changes makes it list the devices again, and try again those it could not open; to SDL both
        // words mean the same
        self.looked = !self.looked;
        let yes = if self.looked { c"true" } else { c"1" };
        // SAFETY: both strings end in a zero
        unsafe { SDL_SetHint(SDL_HINT_JOYSTICK_HIDAPI_COMBINE_JOY_CONS, yes.as_ptr()) };
    }

    /// The next thing that happened, if anything did.
    pub(super) fn next(&self) -> Option<(Id, Event)> {
        let mut e = SDL_Event::default();
        // SAFETY: `e` is one event; the fields read are those of its type
        unsafe {
            while SDL_PollEvent(&mut e) {
                match SDL_EventType(e.r#type as _) {
                    SDL_EVENT_JOYSTICK_ADDED => {
                        let id = e.jdevice.which;
                        return Some((id, Event::Connected(found(id))));
                    }
                    SDL_EVENT_JOYSTICK_REMOVED => return Some((e.jdevice.which, Event::Disconnected)),
                    SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP => {
                        let b = e.gbutton;
                        let button = SDL_GamepadButton(b.button.into());
                        return Some((b.which, Event::Input(Input::Button(button, b.down))));
                    }
                    SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                        let a = e.gaxis;
                        return Some((a.which, Event::Input(Input::Axis(SDL_GamepadAxis(a.axis.into()), a.value))));
                    }
                    // these come for every pad; one with a layout is read by the two above
                    SDL_EVENT_JOYSTICK_BUTTON_DOWN | SDL_EVENT_JOYSTICK_BUTTON_UP
                        if !SDL_IsGamepad(e.jbutton.which) =>
                    {
                        let b = e.jbutton;
                        return Some((b.which, Event::Input(Input::RawButton(b.button, b.down))));
                    }
                    SDL_EVENT_JOYSTICK_AXIS_MOTION if !SDL_IsGamepad(e.jaxis.which) => {
                        let a = e.jaxis;
                        return Some((a.which, Event::Input(Input::RawAxis(a.axis, a.value))));
                    }
                    SDL_EVENT_JOYSTICK_HAT_MOTION if !SDL_IsGamepad(e.jhat.which) => {
                        return Some((e.jhat.which, Event::Input(Input::Hat(e.jhat.value))));
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// From now on what is pressed on the pad comes as events.
    pub(super) fn open(&self, id: Id) -> Result<Opened, String> {
        // SAFETY: a pad that is gone gives null, which is checked
        unsafe {
            if SDL_IsGamepad(id) {
                let pad = SDL_OpenGamepad(id);
                if pad.is_null() {
                    return Err(error());
                }
                let all = (0..SDL_GAMEPAD_BUTTON_COUNT.0).map(SDL_GamepadButton);
                return Ok(Opened {
                    raw_axes: None,
                    buttons: all.filter(|b| SDL_GamepadHasButton(pad, *b)).collect(),
                    cable: SDL_GetGamepadConnectionState(pad) == SDL_JOYSTICK_CONNECTION_WIRED,
                });
            }
            let pad = SDL_OpenJoystick(id);
            if pad.is_null() {
                return Err(error());
            }
            let axes = SDL_GetNumJoystickAxes(pad).max(0) as usize;
            Ok(Opened { raw_axes: Some(axes), buttons: Vec::new(), cable: false })
        }
    }

    pub(super) fn close(&self, id: Id) {
        // SAFETY: closes only what `open` opened
        unsafe {
            let pad = SDL_GetGamepadFromID(id);
            if !pad.is_null() {
                return SDL_CloseGamepad(pad);
            }
            let pad = SDL_GetJoystickFromID(id);
            if !pad.is_null() {
                SDL_CloseJoystick(pad);
            }
        }
    }
}

unsafe fn found(id: Id) -> Found {
    unsafe {
        let name = if SDL_IsGamepad(id) { SDL_GetGamepadNameForID(id) } else { SDL_GetJoystickNameForID(id) };
        let name = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
        let labels = labels(SDL_GetGamepadTypeForID(id));
        Found { vendor: SDL_GetJoystickVendorForID(id), product: SDL_GetJoystickProductForID(id), name, labels }
    }
}

/// The names of the buttons of a kind of pad, as far as SDL knows them.
fn labels(kind: SDL_GamepadType) -> Labels {
    let ours = match kind {
        SDL_GAMEPAD_TYPE_PS5 => Kind::Ps5,
        SDL_GAMEPAD_TYPE_PS4 => Kind::Ps4,
        SDL_GAMEPAD_TYPE_XBOX360 | SDL_GAMEPAD_TYPE_XBOXONE => Kind::Xbox,
        SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR => Kind::Switch,
        _ => Kind::Other,
    };
    let places = [SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_EAST, SDL_GAMEPAD_BUTTON_WEST, SDL_GAMEPAD_BUTTON_NORTH];
    Labels::from(ours).with_face(places.map(|b| {
        // SAFETY: looks the two numbers up in a table
        Some(match unsafe { SDL_GetGamepadButtonLabelForType(kind, b) } {
            SDL_GAMEPAD_BUTTON_LABEL_A => "A",
            SDL_GAMEPAD_BUTTON_LABEL_B => "B",
            SDL_GAMEPAD_BUTTON_LABEL_X => "X",
            SDL_GAMEPAD_BUTTON_LABEL_Y => "Y",
            SDL_GAMEPAD_BUTTON_LABEL_CROSS => "Cross",
            SDL_GAMEPAD_BUTTON_LABEL_CIRCLE => "Circle",
            SDL_GAMEPAD_BUTTON_LABEL_SQUARE => "Square",
            SDL_GAMEPAD_BUTTON_LABEL_TRIANGLE => "Triangle",
            _ => return None,
        })
    }))
}

fn error() -> String {
    // SAFETY: always a string that ends in a zero
    unsafe { CStr::from_ptr(sdl3_sys::error::SDL_GetError()) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Says what SDL makes of the pads that are connected now, and what is pressed for a few seconds.
    #[test]
    #[ignore = "needs a controller"]
    fn connected_pads() {
        use std::time::{Duration, Instant};
        let mut sdl = Sdl::start(&crate::input::drivers::dualsense::IDS).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        println!("keyboards too: {:04x?}", super::super::keyboards());
        let (mut looked, mut slowest) = (Instant::now(), Duration::ZERO);
        while Instant::now() < until {
            let started = Instant::now();
            let look = looked.elapsed() > super::super::LOOK_WITHOUT_PAD;
            if look {
                sdl.look_again();
                looked = started;
            }
            while let Some((id, event)) = sdl.next() {
                match event {
                    Event::Connected(found) => {
                        println!(
                            "{}: {found:?}, axes without a layout, buttons, cable: {:?}",
                            id.0,
                            sdl.open(id).map(|o| (o.raw_axes, o.buttons.len(), o.cable))
                        )
                    }
                    Event::Disconnected => println!("{}: gone", id.0),
                    Event::Input(Input::Button(b, down)) => println!("{}: button {} {down}", id.0, b.0),
                    Event::Input(Input::RawButton(b, down)) => println!("{}: number {b} {down}", id.0),
                    Event::Input(_) => {}
                }
            }
            if look {
                println!("looking again took {:?}", started.elapsed());
            } else if until - started < Duration::from_secs(8) {
                slowest = slowest.max(started.elapsed());
            }
            std::thread::sleep(super::super::EVERY);
        }
        println!("slowest otherwise: {slowest:?}");
    }
}
