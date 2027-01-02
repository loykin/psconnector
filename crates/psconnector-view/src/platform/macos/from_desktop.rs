//! What Finder does not give a program it starts.

use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;

pub(in super::super) fn from_desktop() {
    // SAFETY: only asks; 1 is launchd, which starts what Finder opens
    let by_launchd = unsafe { libc::getppid() } == 1;
    let in_app = std::env::current_exe().is_ok_and(|exe| exe.parent().is_some_and(|p| p.ends_with("Contents/MacOS")));
    if !(by_launchd && in_app) {
        return;
    }
    let shell = Command::new("/bin/zsh").args(["-lc", "print -r -- $PATH"]).output();
    if let Some(path) = shell.ok().filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok()) {
        // what the user's own start files print comes before it
        if let Some(path) = path.lines().last().filter(|p| !p.is_empty()) {
            // SAFETY: the program has no other threads yet
            unsafe { std::env::set_var("PATH", path) };
        }
    }
    if let Some(home) = std::env::home_dir() {
        log_to(&home.join("Library/Logs"));
    }
}

/// Everything the program prints goes to a file in `folder`; the run before keeps its own.
fn log_to(folder: &Path) {
    let log = folder.join("psconnector-view.log");
    let _ = fs::create_dir_all(folder);
    let _ = fs::rename(&log, folder.join("psconnector-view.prev.log"));
    if let Ok(file) = File::create(&log) {
        for output in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            // SAFETY: both are open; the copy outlives `file`
            unsafe { libc::dup2(file.as_raw_fd(), output) };
        }
    }
}
