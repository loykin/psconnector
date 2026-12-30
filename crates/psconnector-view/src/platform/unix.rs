//! What macOS and other Unixes share.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn connect_output() {
    // a program keeps the output it was started with; the macOS app sends it to a file (scripts/macos-app.sh)
}

pub(super) async fn wait_for_quit_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(super) fn catch_interrupt() {
    extern "C" fn on_signal(_: libc::c_int) {
        INTERRUPTED.store(true, Ordering::SeqCst);
    }
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
}

pub(super) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

pub(super) fn shell_command(line: &str) -> Command {
    // `exec` replaces the shell with the macro so the stop signal reaches the macro, not the shell
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(format!("exec {line}"));
    cmd
}

pub(super) fn interrupt(child: &mut Child) {
    // SAFETY: only sends a signal to the pid of a child process we spawned
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
}
