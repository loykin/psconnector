//! The system's folder dialog (macOS, Windows). It never blocks the window: the video goes on behind it.

use std::path::{Path, PathBuf};

pub(crate) const FOLDER_DIALOG: bool = true;

/// Asks for a folder, starting at `from`. `done` gets the choice on another thread (nothing when cancelled).
/// Call it on the main thread.
pub(crate) fn choose_folder(from: &Path, done: impl FnOnce(PathBuf) + Send + 'static) {
    let mut dialog = rfd::AsyncFileDialog::new().set_can_create_directories(true);
    if from.is_dir() {
        dialog = dialog.set_directory(from);
    }
    let choice = dialog.pick_folder();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else { return };
        if let Some(folder) = rt.block_on(choice) {
            done(folder.path().to_path_buf());
        }
    });
}
