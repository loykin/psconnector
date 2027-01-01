//! Small per-user settings in `~/.psconnector/settings.json` (`%USERPROFILE%` on Windows):
//! the last console address and picture quality. psconnector-view writes it; psconnector-mcp reads it too.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;

/// The settings folder (`~/.psconnector`), where the window also keeps per-game files (`games/`).
pub fn dir() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join(".psconnector")
}

fn path() -> PathBuf {
    dir().join("settings.json")
}

/// Held while the file is read and written again: the window, the command port and an AI change settings at once.
static CHANGING: Mutex<()> = Mutex::new(());

fn read_from(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

pub fn get(key: &str) -> Option<Value> {
    read_from(&path()).get(key).cloned().filter(|v| !v.is_null())
}

/// Sets one setting, keeping the others.
pub fn set(key: &str, value: Value) {
    change(&path(), key, Some(value));
}

/// Removes one legacy or no-longer-global setting, keeping all other keys.
pub fn remove(key: &str) {
    change(&path(), key, None);
}

fn change(path: &Path, key: &str, value: Option<Value>) {
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_from(path);
    let Some(object) = all.as_object_mut() else { return };
    match value {
        Some(value) => drop(object.insert(key.into(), value)),
        None => {
            if object.remove(key).is_none() {
                return;
            }
        }
    }
    if let Err(e) = write(path, &format!("{all:#}\n")) {
        log::warn!("cannot save {}: {e}", path.display());
    }
}

/// Writes a file that is always whole: the old one until the new one is complete.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    // a link to a file kept elsewhere stays a link
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("json.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, &path)
}

/// Address of the console connected to last time.
pub fn last_host() -> Option<String> {
    get("host").and_then(|v| v.as_str().map(str::to_string))
}

pub fn save_host(host: &str) {
    set("host", host.into());
}

/// Unique id (DDP host-id) of the console connected to last time: its address may change (DHCP), the id
/// does not, so the start screen finds it again by this.
pub fn last_host_id() -> Option<String> {
    get("host_id").and_then(|v| v.as_str().map(str::to_string))
}

pub fn save_host_id(host_id: &str) {
    set("host_id", host_id.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_made_at_once_are_all_kept() {
        let dir = std::env::temp_dir().join(format!("psconnector-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.json");
        std::thread::scope(|s| {
            for thread in 0..4 {
                let file = &file;
                s.spawn(move || (0..25).for_each(|i| change(file, &format!("{thread}.{i}"), Some(i.into()))));
            }
        });
        assert_eq!(read_from(&file).as_object().unwrap().len(), 100);
        change(&file, "0.0", None);
        assert_eq!(read_from(&file).as_object().unwrap().len(), 99);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
