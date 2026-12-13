//! Small per-user settings in `~/.psconnector/settings.json` (`%USERPROFILE%` on Windows):
//! the last console address and picture quality. psconnector-view writes it; psconnector-mcp reads it too.

use std::path::PathBuf;

use serde_json::Value;

/// The settings folder (`~/.psconnector`), where the window also keeps per-game files (`games/`).
pub fn dir() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join(".psconnector")
}

fn path() -> PathBuf {
    dir().join("settings.json")
}

fn read() -> Value {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

pub fn get(key: &str) -> Option<Value> {
    read().get(key).cloned().filter(|v| !v.is_null())
}

/// Sets one setting, keeping the others.
pub fn set(key: &str, value: Value) {
    let mut v = read();
    v[key] = value;
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, format!("{v:#}\n")) {
        log::warn!("cannot save {}: {e}", path.display());
    }
}

/// Removes one legacy or no-longer-global setting, keeping all other keys.
pub fn remove(key: &str) {
    let mut value = read();
    if !value.as_object_mut().is_some_and(|object| object.remove(key).is_some()) {
        return;
    }
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, format!("{value:#}\n")) {
        log::warn!("cannot save {}: {e}", path.display());
    }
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
