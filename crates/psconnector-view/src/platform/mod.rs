//! Everything that differs between operating systems, behind one interface. This is the only place (with
//! the library's `video::hw`) that checks which system it is built for; the rest of the app calls these.
//!
//! `macos/`, `windows/` and `other.rs` each implement the same items; `unix.rs` is what macOS and other
//! Unixes share. A system gets an implementation by having its module here.

#[cfg(not(target_os = "macos"))]
mod fallback;
pub(crate) mod features;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod folder_dialog;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod other;
#[cfg(unix)]
mod unix;
// the sign-in window and the guide view, for the systems with a web view
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod web_view;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use other as imp;
#[cfg(target_os = "windows")]
use windows as imp;

/// Something the system lets a program do only after the user allowed it.
#[allow(dead_code)] // made only by a system that asks
pub(crate) struct Permission {
    /// What may be wrong and what to do about it, a sentence without its full stop
    pub(crate) advice: &'static str,
    /// The button that opens `page`
    pub(crate) button: &'static str,
    /// The page of the system's settings (for `desktop::open_url`)
    pub(crate) page: &'static str,
}

/// Signals and child processes.
pub(crate) mod process {
    /// Gives a program started from the desktop what a terminal would: the PATH of the login shell (so macros find
    /// python3, uv etc.) and a file for its log. Call it before there are other threads.
    pub(crate) fn from_desktop() {
        super::imp::from_desktop()
    }

    use std::process::{Child, Command};

    /// Called first: gives the program's output a place where the system leaves it without one (the terminal it was
    /// started from, else a log file in the settings folder).
    pub(crate) fn connect_output() {
        super::imp::connect_output()
    }

    /// Waits for Ctrl+C (and SIGTERM where there is one).
    pub(crate) async fn wait_for_quit_signal() {
        super::imp::wait_for_quit_signal().await
    }

    /// From now on Ctrl+C (and SIGTERM) only set [`interrupted`] instead of ending the program, where the
    /// system allows it; elsewhere they end it as usual.
    pub(crate) fn catch_interrupt() {
        super::imp::catch_interrupt()
    }

    /// A caught Ctrl+C / SIGTERM came.
    pub(crate) fn interrupted() -> bool {
        super::imp::interrupted()
    }

    /// Runs a command line through the system shell.
    pub(crate) fn shell_command(line: &str) -> Command {
        super::imp::shell_command(line)
    }

    /// Asks a child process to clean up and exit (SIGINT, so a Python macro gets KeyboardInterrupt), or
    /// ends it where that cannot be asked.
    pub(crate) fn interrupt(child: &mut Child) {
        super::imp::interrupt(child)
    }
}

/// Files and folders.
pub(crate) mod files {
    use std::path::Path;

    /// What the system calls the place deleted things can be taken back from (None: it has none).
    pub(crate) const TRASH: Option<&str> = super::imp::TRASH;

    /// What becomes of a deleted file, for the question before it.
    pub(crate) fn deleted_goes() -> String {
        TRASH.map_or_else(|| "This cannot be undone.".into(), |trash| format!("It goes to the {trash}."))
    }

    /// Deletes a file or folder of the player's: into the trash, or for good on a system without one. When the
    /// trash does not take it, it stays where it is.
    pub(crate) fn delete(path: &Path) -> std::io::Result<()> {
        if TRASH.is_some() {
            super::imp::move_to_trash(path)
        } else if path.symlink_metadata()?.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        }
    }
}

/// The desktop around the window.
pub(crate) mod desktop {
    /// A system font with Korean glyphs, for the window's text.
    pub(crate) const UI_FONT: &str = super::imp::UI_FONT;

    /// Opens a web page in the default browser.
    pub(crate) fn open_url(url: &str) -> std::io::Result<()> {
        super::imp::open_url(url)
    }

    /// Whether the system has a folder dialog, and asking for a folder with it.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) use super::folder_dialog::{FOLDER_DIALOG, choose_folder};
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub(crate) use super::imp::{FOLDER_DIALOG, choose_folder};
}

/// Reaching the console over the network.
pub(crate) mod network {
    use super::Permission;

    /// What a program needs before it may reach other devices on the network; None where nothing is needed.
    pub(crate) const PERMISSION: Option<&Permission> = super::imp::NETWORK_PERMISSION;

    /// The system's error number for "no route to host".
    #[cfg(test)]
    pub(crate) const NO_ROUTE: i32 = super::imp::UNREACHABLE[1];

    /// Whether an error's text says that the network or the host cannot be reached.
    pub(crate) fn unreachable(error: &str) -> bool {
        super::imp::UNREACHABLE.iter().any(|code| error.contains(&format!("os error {code})")))
            || error.contains("Network is unreachable")
    }
}

/// HID devices, which game controllers are.
pub(crate) mod hid {
    /// Held while HID devices are listed or opened: hidapi keeps one list for the whole program.
    pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static LISTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LISTING.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens HID devices without taking them away from other programs.
    pub(crate) fn share_devices(api: &mut hidapi::HidApi) {
        super::imp::share_hid_devices(api)
    }

    /// What a program needs before it may read a controller that is a keyboard too (an Xbox Elite on Bluetooth, for its
    /// paddles); None where nothing is needed.
    pub(crate) const KEYBOARD_PERMISSION: Option<&super::Permission> = super::imp::KEYBOARD_PERMISSION;

    /// Whether the paddles of an Xbox Elite on a cable reach a program.
    pub(crate) const XBOX_PADDLES_ON_CABLE: bool = super::imp::XBOX_PADDLES_ON_CABLE;

    /// What the player has to do for the paddles of an Xbox Elite to be buttons of their own.
    pub(crate) const XBOX_PADDLE_ADVICE: Option<&str> = super::imp::XBOX_PADDLE_ADVICE;

    /// Reads the paddles of an Xbox Elite on Bluetooth where SDL does not get them, until it is dropped. `next` says
    /// which of paddles 1 to 4 are down; nothing comes from a pad that does not send them.
    pub(crate) use super::imp::PaddleReader;

    pub(crate) fn may_read_keyboards() -> bool {
        super::imp::may_read_keyboards()
    }

    /// Has the system ask the user. It asks once; later this does nothing.
    pub(crate) fn ask_to_read_keyboards() {
        super::imp::ask_to_read_keyboards()
    }
}

/// Controllers that take commands on a USB interface beside their HID one.
pub(crate) mod usb_pad {
    /// Sends each command to that interface of the pad and returns the replies (empty where there was none). None
    /// where the system or another program does not let us.
    pub(crate) fn exchange(vendor: u16, product: u16, interface: u8, commands: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
        super::imp::usb_pad_exchange(vendor, product, interface, commands)
    }
}

/// The display the window is on, and how frames reach it.
pub(crate) mod display {
    use std::time::Duration;

    /// The most any display could show above SDR white (1.0: no HDR).
    pub(crate) fn potential_headroom() -> f32 {
        super::imp::potential_headroom()
    }

    /// How far above SDR white the window's display can show right now (1.0: none). Main thread only.
    pub(crate) fn current_headroom() -> f32 {
        super::imp::current_headroom()
    }

    /// The pixels the window's screen has, where the system may draw the window with more (None: it does not, or
    /// cannot tell).
    pub(crate) fn panel_pixels() -> Option<(u32, u32)> {
        super::imp::panel_pixels()
    }

    /// Called once before the window opens: whatever the system needs to show frames early and evenly, and to
    /// measure when they reach the screen if PSCONNECTOR_MEASURE_PRESENT=1 asks for it.
    pub(crate) fn prepare() {
        super::imp::prepare_display(std::env::var("PSCONNECTOR_MEASURE_PRESENT").as_deref() == Ok("1"))
    }

    /// Tells whether the window is in full screen (before the frame that follows the change is painted).
    pub(crate) fn set_fullscreen(on: bool) {
        super::imp::set_fullscreen(on)
    }

    /// Hides the pointer until it moves, wherever the system last saw it. egui hides it only once the pointer
    /// has moved inside the window, and going into full screen counts as leaving it.
    pub(crate) fn hide_pointer_until_moved() {
        super::imp::hide_pointer_until_moved()
    }

    /// The window drew video frame `seq`, decoded `age` ago.
    pub(crate) fn frame_drawn(seq: u64, age: Duration) {
        super::imp::frame_drawn(seq, age)
    }

    /// What one video frame waited for after it was decoded, in ms, in this order.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct FrameWaits {
        pub(crate) window: f32,
        pub(crate) drawable: f32,
        pub(crate) commands: f32,
        pub(crate) gpu: f32,
        pub(crate) display: f32,
    }

    impl FrameWaits {
        /// From decoded to on screen.
        pub(crate) fn total(&self) -> f32 {
            self.window + self.drawable + self.commands + self.gpu + self.display
        }
    }

    /// The frames shown since the last call (empty where the system cannot tell).
    pub(crate) fn take_present_times() -> Vec<FrameWaits> {
        super::imp::take_present_times()
    }
}

/// Decoder buffers drawn as GPU textures without a copy, where the system has a way.
pub(crate) mod video_surface {
    /// Wraps decoder buffers as textures (`new` gives None where the system has no way).
    pub(crate) use super::imp::NativeFrames;

    /// How frames reach the GPU, for the log.
    pub(crate) const KIND: &str = super::imp::NATIVE_FRAMES;

    /// The GPU interface the window must be drawn with for that, where it matters which.
    pub(crate) const BACKEND: Option<eframe::wgpu::Backend> = super::imp::WINDOW_BACKEND;
}

/// The system's own GPU upscalers for a finished picture (macOS: MetalFX spatial), registered with the
/// window's (`video::upscale::Entry`); none where the system has none.
pub(crate) mod gpu_upscale {
    pub(crate) use super::imp::UPSCALERS;
}

/// Mouse presses beside the window's content.
pub(crate) mod outside_press {
    /// Calls `pressed` whenever a button goes down where the window gets no event for it: on its title bar, on the
    /// system's menu bar, in another app. Called once, on the window's thread.
    pub(crate) fn watch(pressed: impl Fn() + Send + Sync + 'static) {
        super::imp::watch_outside_presses(pressed)
    }
}

/// Typing in the window's text fields.
pub(crate) mod text_input {
    /// Keeps the system's input method (Korean, Japanese, Chinese) connected while a text field of the window
    /// shown by `ctx` has the keyboard. Called each frame by every window with text fields.
    pub(crate) fn follow(ctx: &eframe::egui::Context) {
        // the window in front decides; the others have no keyboard to give
        if ctx.input(|i| i.focused) {
            super::imp::set_text_input(ctx.text_edit_focused());
        }
    }
}

/// Text recognition.
pub(crate) mod text {
    /// Recognized lines of text in a PNG image (Err where the system has no text recognition).
    pub(crate) fn read_text(png: &[u8]) -> Result<Vec<String>, String> {
        super::imp::read_text(png)
    }
}

/// The guide panel's page: a system web view inside the main window (ADR 0004).
pub(crate) mod guide_view {
    /// What the view reports; the panel reads these each frame.
    #[derive(Debug)]
    #[allow(dead_code)] // made only by the systems with a web view
    pub(crate) enum Event {
        /// A page started loading (its address)
        Started(String),
        /// A page finished loading (its address)
        Loaded(String),
        /// The page's title
        Title(String),
        /// How far down a page was read when it was left (address, 0..1)
        Scroll(String, f32),
        /// A link asked for a new window: opened in the view instead
        Open(String),
    }

    /// A move in the page's history.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[allow(dead_code)] // used only by the systems with a web view
    pub(crate) enum Nav {
        Back,
        Forward,
        Reload,
    }

    /// `new` gives None where the system has no web view; pages then open in the default browser.
    pub(crate) use super::imp::GuideView;

    /// Whether this system has a web view for the guide.
    pub(crate) const AVAILABLE: bool = super::imp::GUIDE_VIEW;
}

/// The in-app PSN sign-in window.
pub(crate) mod web_login {
    /// Runs the sign-in window (its own process) and exits; where the system has no web view, says so.
    pub(crate) fn run() -> ! {
        super::imp::run_web_login()
    }
}
