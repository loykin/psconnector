//! Controllers through Apple's GameController framework. An Xbox pad on a cable tells HID nothing but bytes without
//! a meaning, which only Apple's driver and this framework know; gilrs, which reads HID, finds no buttons on it.
//!
//! The framework is loaded when there is such a pad and not before, so that nothing changes for the others.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};

use block2::RcBlock;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, rc::Retained};
use objc2_foundation::{NSArray, NSDictionary, NSString};
use psconnector::Button;

use crate::input::pads::{Change, Control};

type Changed = Arc<dyn Fn(Change) + Send + Sync>;

/// The pads to read, by the name the system gives them.
static WANTED: Mutex<BTreeMap<String, Changed>> = Mutex::new(BTreeMap::new());

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_queue_create(label: *const c_char, kind: *const c_void) -> *mut AnyObject;
}

/// The framework's name of a button and what it is on a PS5 controller in the same place.
const BUTTONS: [(&str, Button); 15] = [
    ("Button A", Button::Cross),
    ("Button B", Button::Circle),
    ("Button X", Button::Square),
    ("Button Y", Button::Triangle),
    ("Left Shoulder", Button::L1),
    ("Right Shoulder", Button::R1),
    ("Left Thumbstick Button", Button::L3),
    ("Right Thumbstick Button", Button::R3),
    ("Button Menu", Button::Options),
    ("Button Options", Button::Share),
    ("Button Home", Button::Ps),
    ("Direction Pad Up", Button::Up),
    ("Direction Pad Down", Button::Down),
    ("Direction Pad Left", Button::Left),
    ("Direction Pad Right", Button::Right),
];
const TRIGGERS: [&str; 2] = ["Left Trigger", "Right Trigger"];
const STICKS: [&str; 2] = ["Left Thumbstick", "Right Thumbstick"];

/// The button the framework calls `name`; None for what is a trigger or part of a stick.
fn control(name: &str) -> Option<Control> {
    if let Some((_, b)) = BUTTONS.iter().find(|(n, _)| *n == name) {
        return Some((*b).into());
    }
    let elsewhere = TRIGGERS.contains(&name) || STICKS.iter().any(|s| name.starts_with(s));
    (!elsewhere).then(|| Control::Other(name.to_owned()))
}

pub(crate) fn read_system_pad(name: &str, changed: impl Fn(Change) + Send + Sync + 'static) -> bool {
    static LOADED: OnceLock<bool> = OnceLock::new();
    const PATH: &CStr = c"/System/Library/Frameworks/GameController.framework/GameController";
    // SAFETY: loads a framework of the system
    if !*LOADED.get_or_init(|| !unsafe { libc::dlopen(PATH.as_ptr(), libc::RTLD_LAZY) }.is_null()) {
        return false;
    }
    WANTED.lock().unwrap().insert(name.to_owned(), Arc::new(changed));
    // SAFETY: the main queue, which the window's event loop runs, and a function without context
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, null_mut(), on_main) };
    true
}

/// Watches for controllers (once) and takes those already there.
extern "C" fn on_main(_: *mut c_void) {
    static WATCHING: OnceLock<()> = OnceLock::new();
    let (Some(pads), Some(center)) = (AnyClass::get(c"GCController"), AnyClass::get(c"NSNotificationCenter")) else {
        return;
    };
    // SAFETY: documented calls of the framework and AppKit, on the main thread. The observer is kept for good.
    unsafe {
        WATCHING.get_or_init(|| {
            // as gilrs does: the game goes on while another window is in front
            let _: () = msg_send![pads, setShouldMonitorBackgroundEvents: true];
            let center: *mut AnyObject = msg_send![center, defaultCenter];
            let added = RcBlock::new(|note: *mut AnyObject| {
                let pad: *mut AnyObject = msg_send![note, object];
                attach(pad);
            });
            let name = NSString::from_str("GCControllerDidConnectNotification");
            let none: *mut AnyObject = null_mut();
            let kept: Option<Retained<AnyObject>> =
                msg_send![center, addObserverForName: &*name, object: none, queue: none, usingBlock: &*added];
            std::mem::forget(kept);
        });
        let there: Retained<NSArray<AnyObject>> = msg_send![pads, controllers];
        for pad in there.iter() {
            attach(Retained::as_ptr(&pad).cast_mut());
        }
    }
}

/// Reads `pad` if it is one of those wanted.
unsafe fn attach(pad: *mut AnyObject) {
    unsafe {
        let name: Option<Retained<NSString>> = msg_send![pad, vendorName];
        let Some(name) = name.map(|n| n.to_string()) else { return };
        let Some(changed) = WANTED.lock().unwrap().get(&name).cloned() else { return };
        let profile: Option<Retained<AnyObject>> = msg_send![pad, physicalInputProfile];
        let Some(profile) = profile else { return };
        let buttons: Retained<NSDictionary<NSString, AnyObject>> = msg_send![&profile, buttons];
        // the Xbox button and the like open something of macOS unless told not to
        const DISABLED: isize = 2;
        for b in buttons.allValues().iter() {
            let _: () = msg_send![&b, setPreferredSystemGestureState: DISABLED];
        }
        log::info!("{name}: read through the system, {} buttons", buttons.allKeys().len());
        // apart from the window's thread, which a slow frame would hold up
        let queue = dispatch_queue_create(c"psconnector.pad".as_ptr(), std::ptr::null());
        let _: () = msg_send![pad, setHandlerQueue: queue];
        let last = Mutex::new(Seen::default());
        let handler = RcBlock::new(move |profile: *mut AnyObject, _element: *mut AnyObject| {
            let now = read(profile);
            let changes = last.lock().unwrap().update(now);
            for change in changes {
                changed(change);
            }
        });
        let _: () = msg_send![&profile, setValueDidChangeHandler: &*handler];
    }
}

/// Everything on the pad at one moment.
#[derive(Default, Clone)]
struct Seen {
    pressed: HashMap<String, bool>,
    triggers: [f32; 2],
    /// y up
    sticks: [(f32, f32); 2],
}

unsafe fn read(profile: *mut AnyObject) -> Seen {
    let mut seen = Seen::default();
    unsafe {
        let buttons: Retained<NSDictionary<NSString, AnyObject>> = msg_send![profile, buttons];
        for name in buttons.allKeys().iter() {
            let Some(b) = buttons.objectForKey(&name) else { continue };
            let name = name.to_string();
            if let Some(i) = TRIGGERS.iter().position(|t| *t == name) {
                seen.triggers[i] = msg_send![&b, value];
            } else {
                let pressed: bool = msg_send![&b, isPressed];
                seen.pressed.insert(name, pressed);
            }
        }
        let sticks: Retained<NSDictionary<NSString, AnyObject>> = msg_send![profile, dpads];
        for (i, name) in STICKS.iter().enumerate() {
            let Some(s) = sticks.objectForKey(&NSString::from_str(name)) else { continue };
            let x: Retained<AnyObject> = msg_send![&s, xAxis];
            let y: Retained<AnyObject> = msg_send![&s, yAxis];
            seen.sticks[i] = (msg_send![&x, value], msg_send![&y, value]);
        }
    }
    seen
}

impl Seen {
    fn update(&mut self, now: Seen) -> Vec<Change> {
        let mut out = Vec::new();
        for (name, &down) in &now.pressed {
            if self.pressed.get(name).copied().unwrap_or(false) != down
                && let Some(c) = control(name)
            {
                out.push(Change::Button(c, down));
            }
        }
        for (i, right) in [false, true].into_iter().enumerate() {
            if self.triggers[i] != now.triggers[i] {
                out.push(Change::Trigger { right, value: now.triggers[i] });
            }
            if self.sticks[i] != now.sticks[i] {
                let (x, y) = now.sticks[i];
                out.push(Change::Stick { right, x, y: -y });
            }
        }
        *self = now;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pads_state_becomes_changes() {
        let mut seen = Seen::default();
        let pressed = |names: &[&str]| names.iter().map(|n| ((*n).to_owned(), true)).collect::<HashMap<_, _>>();
        let now = Seen {
            pressed: pressed(&["Button A", "Paddle 1", "Left Thumbstick Up"]),
            triggers: [0.0, 0.5],
            sticks: [(0.0, 1.0), (0.0, 0.0)],
        };
        let changes = seen.update(now.clone());
        assert_eq!(changes.len(), 4, "a stick is not a button too: {changes:?}");
        assert!(changes.contains(&Change::Button(Button::Cross.into(), true)));
        assert!(changes.contains(&Change::Button(Control::Other("Paddle 1".into()), true)));
        assert!(changes.contains(&Change::Trigger { right: true, value: 0.5 }));
        assert!(changes.contains(&Change::Stick { right: false, x: 0.0, y: -1.0 }), "up is negative on the PS5");
        assert!(seen.update(now).is_empty());
    }
}
