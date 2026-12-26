//! The folders the player's own files are in: macros, and the guide panel's games with their notes. Each is
//! chosen in Settings → Folders, or left at its default.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use psconnector_protocol::settings;

/// Folders and list files given with `--macros`: used for this run instead of the setting.
static MACROS_OPTION: OnceLock<Vec<PathBuf>> = OnceLock::new();
static CHANGES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Folder {
    /// One folder per macro; recordings are saved here
    Macros,
    /// A file per game and its notes
    Games,
}

impl Folder {
    pub(crate) const ALL: [Folder; 2] = [Folder::Macros, Folder::Games];

    fn key(self) -> &'static str {
        match self {
            Self::Macros => "macros_folder",
            Self::Games => "games_folder",
        }
    }

    pub(crate) fn default_path(self) -> PathBuf {
        match self {
            Self::Macros => default_macros(std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).as_deref()),
            Self::Games => settings::dir().join("games"),
        }
    }

    /// The folder in the settings, else the default.
    pub(crate) fn path(self) -> PathBuf {
        settings::get(self.key())
            .and_then(|v| v.as_str().map(PathBuf::from))
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.default_path())
    }

    /// Uses `path` from now on (`None`: the default). The files already in the old folder stay there.
    pub(crate) fn set(self, path: Option<&Path>) {
        match path.filter(|p| **p != self.default_path()) {
            Some(p) => settings::set(self.key(), p.to_string_lossy().into_owned().into()),
            None => settings::remove(self.key()),
        }
        log::info!("{} is now {}", self.key(), self.path().display());
        CHANGES.fetch_add(1, Ordering::Release);
    }
}

/// Goes up each time a folder is changed, so what has read from it can read again.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// Keeps what `--macros` gave, if anything.
pub(crate) fn set_macros_option(paths: Vec<PathBuf>) {
    if !paths.is_empty() {
        let _ = MACROS_OPTION.set(paths);
    }
}

pub(crate) fn macros_option() -> Option<&'static [PathBuf]> {
    MACROS_OPTION.get().map(Vec::as_slice)
}

const ADDED_KEY: &str = "macros_added";

/// Macro folders added one by one from the bar; they stay where they are. None with `--macros`, which gives
/// the whole list.
pub(crate) fn added_macros() -> Vec<PathBuf> {
    if macros_option().is_some() {
        return Vec::new();
    }
    let list = settings::get(ADDED_KEY).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    list.iter().filter_map(|v| v.as_str().map(PathBuf::from)).collect()
}

pub(crate) fn set_added_macros(list: &[PathBuf]) {
    settings::set(ADDED_KEY, list.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().into());
}

/// Where macros are read from.
pub(crate) fn macro_sources() -> Vec<PathBuf> {
    macros_option().map_or_else(|| vec![Folder::Macros.path()], <[PathBuf]>::to_vec)
}

/// The `macros` folder next to the program (or next to `X.app`), so the whole folder can be moved or unzipped
/// anywhere as one; for a development build in `target/`, the repository's. Without one, `macros` in the
/// settings folder.
fn default_macros(exe: Option<&Path>) -> PathBuf {
    let own = settings::dir().join("macros");
    let Some(dir) = exe.and_then(Path::parent) else { return own };
    let beside = app_bundle(dir).and_then(Path::parent).unwrap_or(dir).join("macros");
    if beside.is_dir() {
        return beside;
    }
    dir.parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "target"))
        .and_then(Path::parent)
        .map(|repo| repo.join("macros"))
        .filter(|p| p.is_dir())
        .unwrap_or(own)
}

/// The `X.app` folder when `dir` is an app's `X.app/Contents/MacOS`.
fn app_bundle(dir: &Path) -> Option<&Path> {
    let contents = dir.parent().filter(|_| dir.file_name().is_some_and(|n| n == "MacOS"))?;
    let app = contents.parent().filter(|_| contents.file_name().is_some_and(|n| n == "Contents"))?;
    app.extension().is_some_and(|e| e == "app").then_some(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app moved away from its macros must not look for them in a folder that is not there.
    #[test]
    fn the_default_macros_folder_follows_the_program() {
        let root = std::env::temp_dir().join(format!("psconnector-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let own = settings::dir().join("macros");
        let app = root.join("Apps/PsConnector.app/Contents/MacOS/psconnector-view");
        assert_eq!(default_macros(Some(&app)), own);
        std::fs::create_dir_all(root.join("Apps/macros")).unwrap();
        assert_eq!(default_macros(Some(&app)), root.join("Apps/macros"));
        std::fs::create_dir_all(root.join("repo/macros")).unwrap();
        assert_eq!(default_macros(Some(&root.join("repo/target/release/view"))), root.join("repo/macros"));
        assert_eq!(default_macros(None), own);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn app_bundle_is_found_from_its_macos_folder() {
        let dir = Path::new("/Users/me/Apps/PsConnector.app/Contents/MacOS");
        assert_eq!(app_bundle(dir), Some(Path::new("/Users/me/Apps/PsConnector.app")));
        assert_eq!(app_bundle(Path::new("/Users/me/psconnector")), None);
        assert_eq!(app_bundle(Path::new("/Users/me/Other/Contents/MacOS")), None);
    }
}
