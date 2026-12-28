//! What the guide's page needs from macOS: the editing shortcuts, and the browser it presents itself as.
//!
//! macOS sends ⌘A, ⌘C, ⌘V, ⌘X and ⌘Z to a web page through the app's Edit menu. The app has none (its own text
//! fields read the keys themselves), and wry's view passes every ⌘ key on. So the view answers these here, while
//! it has the keyboard.

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;
use wry::WebViewExtMacOS as _;

type KeyEquivalent = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Bool;

static ORIGINAL: OnceLock<Imp> = OnceLock::new();

/// The page's view, for the handlers it calls.
pub(crate) type PageView = *mut AnyObject;

/// Makes the editing shortcuts reach the page: wraps the view's `performKeyEquivalent:` (once, for its class).
pub(crate) fn prepare(view: &wry::WebView) -> PageView {
    let view = Retained::as_ptr(&view.webview()).cast::<AnyObject>().cast_mut();
    // SAFETY: the view is alive; the replacement has the method's signature and calls the original
    unsafe {
        let class: *const AnyClass = msg_send![view, class];
        if ORIGINAL.get().is_none()
            && let Some(method) = (*class).instance_method(sel!(performKeyEquivalent:))
        {
            let _ = ORIGINAL.set(method.implementation());
            let hook: KeyEquivalent = key_equivalent;
            method.set_implementation(std::mem::transmute::<KeyEquivalent, Imp>(hook));
        }
    }
    view
}

/// Sets the browser the view says it is. Called while the page asks to go to another one, it already applies to
/// that one.
///
/// # Safety
/// `view` is alive, and this is the main thread.
pub(crate) unsafe fn set_user_agent(view: PageView, agent: &str) {
    let agent = NSString::from_str(agent);
    // SAFETY: as the caller promises
    unsafe {
        let now: Option<Retained<NSString>> = msg_send![view, customUserAgent];
        if now.as_deref() != Some(&*agent) {
            let _: () = msg_send![view, setCustomUserAgent: &*agent];
        }
    }
}

/// The edit a key means with ⌘. `typed` is what the key gives in the current layout; one that has no Latin letters
/// goes by the key's place.
fn edit(typed: &str, code: u16, shift: bool) -> Option<Sel> {
    let key = match typed.chars().next() {
        Some(c) if c.is_ascii() => c.to_ascii_lowercase(),
        _ => match code {
            0 => 'a',
            6 => 'z',
            7 => 'x',
            8 => 'c',
            9 => 'v',
            _ => return None,
        },
    };
    Some(match (key, shift) {
        ('a', false) => sel!(selectAll:),
        ('c', false) => sel!(copy:),
        ('v', false) => sel!(paste:),
        ('x', false) => sel!(cut:),
        ('z', false) => sel!(undo:),
        ('z', true) => sel!(redo:),
        _ => return None,
    })
}

unsafe extern "C-unwind" fn key_equivalent(view: *mut AnyObject, cmd: Sel, event: *mut AnyObject) -> Bool {
    const SHIFT: usize = 1 << 17;
    const CONTROL: usize = 1 << 18;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;
    // SAFETY: AppKit calls this with the view and a key event; the original has this signature
    unsafe {
        let modifiers: usize = msg_send![event, modifierFlags];
        let window: *mut AnyObject = msg_send![view, window];
        // AppKit asks every view in the window, whichever has the keyboard
        let focused: *mut AnyObject = if window.is_null() { window } else { msg_send![window, firstResponder] };
        if focused == view && modifiers & (COMMAND | CONTROL | OPTION) == COMMAND {
            let typed: Option<Retained<NSString>> = msg_send![event, characters];
            let code: u16 = msg_send![event, keyCode];
            let typed = typed.map(|t| t.to_string()).unwrap_or_default();
            if let Some(action) = edit(&typed, code, modifiers & SHIFT != 0) {
                let none: *mut AnyObject = std::ptr::null_mut();
                let done: Bool = msg_send![view, tryToPerform: action, with: none];
                if done.as_bool() {
                    return Bool::YES;
                }
            }
        }
        let original: KeyEquivalent = std::mem::transmute(*ORIGINAL.get().expect("installed"));
        original(view, cmd, event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keys_work_in_any_layout() {
        assert_eq!(edit("a", 0, false), Some(sel!(selectAll:)));
        assert_eq!(edit("ㅁ", 0, false), Some(sel!(selectAll:)));
        assert_eq!(edit("Z", 6, true), Some(sel!(redo:)));
        // AZERTY: the letter counts, not its place
        assert_eq!(edit("q", 0, false), None);
        assert_eq!(edit("a", 12, false), Some(sel!(selectAll:)));
        assert_eq!(edit("r", 15, false), None);
    }
}
