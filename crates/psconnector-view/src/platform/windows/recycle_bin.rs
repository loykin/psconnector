//! The Recycle Bin.

use std::ffi::c_void;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

/// `SHFILEOPSTRUCTW`, as it is laid out on 64-bit Windows.
#[repr(C)]
struct Operation {
    window: isize,
    function: u32,
    from: *const u16,
    to: *const u16,
    flags: u16,
    aborted: i32,
    name_mappings: *mut c_void,
    progress_title: *const u16,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHFileOperationW(operation: *mut Operation) -> i32;
}

const DELETE: u32 = 3;
const SILENT: u16 = 0x0004;
const NO_CONFIRMATION: u16 = 0x0010;
const ALLOW_UNDO: u16 = 0x0040;
const NO_ERROR_WINDOW: u16 = 0x0400;
/// Where the bin cannot take it (a network drive, too large), Windows asks before it deletes for good
const ASK_BEFORE_LOSING: u16 = 0x4000;

/// Moves a file or folder to the Recycle Bin.
pub(crate) fn move_to_trash(path: &Path) -> Result<()> {
    // a relative path would not go to the bin
    let path = std::path::absolute(path)?;
    // the call reports a missing path only in some cases
    path.symlink_metadata()?;
    // a list of paths: each ends with a zero, the list with one more
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut operation = Operation {
        window: 0,
        function: DELETE,
        from: from.as_ptr(),
        to: std::ptr::null(),
        flags: SILENT | NO_CONFIRMATION | ALLOW_UNDO | NO_ERROR_WINDOW | ASK_BEFORE_LOSING,
        aborted: 0,
        name_mappings: std::ptr::null_mut(),
        progress_title: std::ptr::null(),
    };
    // SAFETY: the structure is the one the call takes, and `from` outlives it
    match unsafe { SHFileOperationW(&mut operation) } {
        0 if operation.aborted == 0 => Ok(()),
        0 => Err(Error::new(ErrorKind::Interrupted, "cancelled")),
        // the call has numbers of its own, not the system's
        code => Err(Error::other(format!("the Recycle Bin did not take it (code {code:#x})"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SHQUERYRBINFO`
    #[repr(C)]
    struct Bin {
        size: u32,
        bytes: i64,
        items: i64,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHQueryRecycleBinW(root: *const u16, bin: *mut Bin) -> i32;
    }

    /// How many things are in the bins of all drives.
    fn items() -> i64 {
        let mut bin = Bin { size: size_of::<Bin>() as u32, bytes: 0, items: 0 };
        // SAFETY: null means every drive, and the structure says its size
        assert_eq!(unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut bin) }, 0);
        bin.items
    }

    /// A folder and a file leave their place and are in the real Recycle Bin.
    #[test]
    fn deleted_things_are_in_the_recycle_bin() {
        // a window with a question would wait for ever where nobody sees it
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let dir = std::env::temp_dir().join(format!("psconnector-bin-{}", std::process::id()));
            let (folder, file) = (dir.join("녹화 1"), dir.join("Note.md"));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("inputs.csv"), "x").unwrap();
            std::fs::write(&file, "x").unwrap();
            let before = items();
            move_to_trash(&folder).unwrap();
            move_to_trash(&file).unwrap();
            assert!(!folder.exists() && !file.exists());
            assert_eq!(items(), before + 2);
            assert!(move_to_trash(&file).is_err(), "nothing there any more");
            std::fs::remove_dir_all(&dir).unwrap();
            done.send(()).unwrap();
        });
        wait.recv_timeout(std::time::Duration::from_secs(60)).expect("moved without a question");
    }
}
