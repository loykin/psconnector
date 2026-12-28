//! The Trash.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;

/// Moves a file or folder to the Trash.
pub(crate) fn move_to_trash(path: &Path) -> Result<()> {
    let home = std::env::home_dir().ok_or_else(|| Error::new(ErrorKind::NotFound, "no home folder"))?;
    move_into(&home.join(".Trash"), path)
}

/// Moves it into `trash`, with a number after its name where that name is taken.
fn move_into(trash: &Path, path: &Path) -> Result<()> {
    let part = |p: Option<&std::ffi::OsStr>| p.map(|p| p.to_string_lossy().into_owned());
    let stem = part(path.file_stem()).ok_or(ErrorKind::InvalidInput)?;
    let extension = part(path.extension()).map(|e| format!(".{e}")).unwrap_or_default();
    let mut to = trash.join(format!("{stem}{extension}"));
    let mut n = 2;
    while to.symlink_metadata().is_ok() {
        to = trash.join(format!("{stem} {n}{extension}"));
        n += 1;
    }
    std::fs::rename(path, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("psconnector-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trash = dir.join("trash");
        std::fs::create_dir_all(&trash).unwrap();
        for _ in 0..2 {
            std::fs::create_dir(dir.join("Run")).unwrap();
            std::fs::write(dir.join("Note.md"), "x").unwrap();
            move_into(&trash, &dir.join("Run")).unwrap();
            move_into(&trash, &dir.join("Note.md")).unwrap();
        }
        assert!(!dir.join("Run").exists() && !dir.join("Note.md").exists());
        for name in ["Run", "Run 2", "Note.md", "Note 2.md"] {
            assert!(trash.join(name).exists(), "{name}");
        }
        std::fs::write(dir.join("Note.md"), "x").unwrap();
        assert!(move_into(&dir.join("none"), &dir.join("Note.md")).is_err());
        assert!(dir.join("Note.md").exists(), "kept when it cannot be moved");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
