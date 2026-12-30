//! Where the program's output goes. As a window program (`windows_subsystem`) it gets no console from Windows,
//! so it opens without one; what it prints goes to the terminal it was started from, else to a file.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::IntoRawHandle as _;
use std::path::Path;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(process: u32) -> i32;
    fn GetStdHandle(which: u32) -> *mut c_void;
    fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
}

const PARENT_PROCESS: u32 = u32::MAX;
const OUTPUT: u32 = -11i32 as u32;
const ERROR: u32 = -12i32 as u32;

const LOG: &str = "psconnector-view.log";
const PREVIOUS_LOG: &str = "psconnector-view.prev.log";

fn connected(which: u32) -> bool {
    // SAFETY: only asks for a handle
    let handle = unsafe { GetStdHandle(which) };
    !handle.is_null() && handle as isize != -1
}

/// Leaves output that already goes somewhere (a pipe or a file) as it is.
pub(crate) fn connect_output() {
    if connected(OUTPUT) || connected(ERROR) {
        return;
    }
    // SAFETY: takes no pointers; fails when the program was not started from a terminal
    if unsafe { AttachConsole(PARENT_PROCESS) } != 0 && connected(ERROR) {
        return;
    }
    if let Ok(file) = new_log(&psconnector_protocol::settings::dir()) {
        let handle = file.into_raw_handle();
        // SAFETY: the handle is open and stays open until the program ends
        unsafe {
            SetStdHandle(OUTPUT, handle);
            SetStdHandle(ERROR, handle);
        }
    }
}

/// An empty log, with the run before kept beside it.
fn new_log(folder: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(folder)?;
    let log = folder.join(LOG);
    let _ = std::fs::rename(&log, folder.join(PREVIOUS_LOG));
    File::create(log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn the_log_of_the_run_before_is_kept() {
        let folder = std::env::temp_dir().join(format!("psconnector-log-{}", std::process::id()));
        for run in ["first", "second", "third"] {
            new_log(&folder).unwrap().write_all(run.as_bytes()).unwrap();
        }
        assert_eq!(std::fs::read_to_string(folder.join(LOG)).unwrap(), "third");
        assert_eq!(std::fs::read_to_string(folder.join(PREVIOUS_LOG)).unwrap(), "second");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
