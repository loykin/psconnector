//! Everything that differs between operating systems, behind one interface. This is the only place (with
//! the library's `video::hw`) that checks which system it is built for; the rest of the app calls these.
//!
//! `macos/`, `windows/` and `other.rs` each implement the same items; `unix.rs` is what macOS and other
//! Unixes share. A system gets an implementation by having its module here.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod other;
#[cfg(unix)]
mod unix;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use other as imp;
#[cfg(target_os = "windows")]
use windows as imp;

/// Signals and child processes.
pub(crate) mod process {
    use std::process::{Child, Command};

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
    use std::path::PathBuf;

    /// Where deleted things go to be recoverable (None: they are deleted).
    pub(crate) fn trash_dir(home: &std::path::Path) -> Option<PathBuf> {
        super::imp::trash_dir(home)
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
}

/// Game controllers as the system presents them.
pub(crate) mod hid {
    use psconnector::Button;

    /// Opens HID devices so the system's game controller support (gilrs) can read them too.
    pub(crate) fn share_devices(api: &mut hidapi::HidApi) {
        super::imp::share_hid_devices(api)
    }

    /// PS5 buttons for pad buttons gilrs leaves unnamed, by the raw code the system gives them.
    pub(crate) fn unnamed_button(raw: u32) -> Option<Button> {
        super::imp::unnamed_button(raw)
    }
}
