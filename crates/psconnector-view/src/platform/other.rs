//! Other systems (Linux and other Unixes).

use std::path::{Path, PathBuf};

use psconnector::Button;

pub(super) use super::unix::{catch_interrupt, interrupt, interrupted, shell_command, wait_for_quit_signal};

pub(super) fn trash_dir(_home: &Path) -> Option<PathBuf> {
    None
}

pub(super) const UI_FONT: &str = "/usr/share/fonts/truetype/nanum/NanumGothic.ttf";

pub(super) fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("xdg-open").arg(url).spawn().map(drop)
}

pub(super) fn share_hid_devices(_api: &mut hidapi::HidApi) {}

pub(super) fn unnamed_button(_raw: u32) -> Option<Button> {
    None
}
