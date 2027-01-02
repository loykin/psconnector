//! What each system has, and what it lacks: the one list of the differences between them. A feature added to
//! the interface gets a line here with an answer for every system, so nothing is left out in silence.
//! `docs/reference/systems.md` is written from it.

/// Whether a system has a feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Has {
    Yes,
    /// The system does it itself, or has no such thing (why)
    NotNeeded(&'static str),
    /// To be made (what happens instead)
    Missing(&'static str),
}

pub(crate) struct Feature {
    pub(crate) name: &'static str,
    pub(crate) macos: Has,
    pub(crate) windows: Has,
}

use Has::{Missing, NotNeeded, Yes};

const fn feature(name: &'static str, macos: Has, windows: Has) -> Feature {
    Feature { name, macos, windows }
}

pub(crate) const FEATURES: &[Feature] = &[
    feature("Hardware video decoding", Yes, Yes),
    feature("AI upscaling while decoding", Yes, Missing("the window's upscalers only")),
    feature("Priority for the decode thread", Yes, Missing("the system's default priority")),
    feature("Frames drawn without a copy", Yes, Yes),
    feature("HDR on the display", Yes, Yes),
    feature("The system's own window upscaler", Yes, Missing("FSR only")),
    feature("Even frames in full screen", Yes, NotNeeded("the wait is in how macOS shows Metal frames")),
    feature("Measuring when frames reach the screen", Yes, Missing("measured up to the drawing")),
    feature("Pointer hidden when full screen starts", Yes, Missing("not tried: it may stay until it moves")),
    feature("Text recognition for macros and MCP", Yes, Missing("reading text fails with a message")),
    feature("Guide page inside the window", Yes, Yes),
    feature("Editing shortcuts in the guide page", Yes, NotNeeded("WebView2 handles them")),
    feature("Google's page for a computer", Yes, Yes),
    feature(
        "Korean typing after a page or a layout change",
        Yes,
        NotNeeded("the cause is in how macOS connects input"),
    ),
    feature("Sign-in window", Yes, Yes),
    feature("Folder dialog", Yes, Yes),
    feature("Advice on the network permission", Yes, NotNeeded("there is no such permission")),
    feature("Permission to read a controller that is a keyboard too", Yes, NotNeeded("there is no such permission")),
    feature("Xbox Elite paddles over Bluetooth", Yes, Yes),
    feature("Deleted recordings and notes go to the trash", Yes, Yes),
    feature("Log file when started without a terminal", Yes, Yes),
    feature("Stopping a macro lets it clean up", Yes, Missing("the macro is ended at once")),
    feature("Switch 2 Pro Controller on a cable", Yes, Yes),
    feature("Touchpad click on a pad without a driver", Yes, Missing("made, but not tried on a pad yet")),
];

/// This system's column; None for a system the list does not cover (Linux).
fn here(f: &Feature) -> Option<Has> {
    if cfg!(target_os = "macos") {
        Some(f.macos)
    } else if cfg!(target_os = "windows") {
        Some(f.windows)
    } else {
        None
    }
}

/// Logs what this system does not have yet, once at the start.
pub(crate) fn log_missing() {
    for f in FEATURES {
        if let Some(Missing(instead)) = here(f) {
            log::info!("not on this system yet: {} ({instead})", f.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(has: Has) -> String {
        match has {
            Yes => "yes".into(),
            NotNeeded(why) => format!("not needed: {why}"),
            Missing(instead) => format!("**missing**: {instead}"),
        }
    }

    /// The document is this list. `UPDATE_SYSTEMS=1 cargo test -p psconnector-view features` rewrites it.
    #[test]
    fn the_document_lists_the_same_features() {
        let mut text = String::from(
            "# What each system has\n\n\
             Written from `platform/features.rs`; don't edit it here. \"Not needed\" is settled; \"missing\" is work\n\
             to do, with what happens until then. Rules: [platform playbook](../playbooks/platform.md).\n\n\
             | Feature | macOS | Windows |\n|---|---|---|\n",
        );
        for f in FEATURES {
            text += &format!("| {} | {} | {} |\n", f.name, cell(f.macos), cell(f.windows));
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/systems.md");
        if std::env::var_os("UPDATE_SYSTEMS").is_some() {
            std::fs::write(&path, &text).unwrap();
        }
        // a Windows checkout may turn the line endings into CRLF
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            on_disk == text,
            "docs/reference/systems.md is out of date: run UPDATE_SYSTEMS=1 cargo test -p psconnector-view features"
        );
    }

    /// The list says what the code has, where the code can be asked.
    #[test]
    fn the_list_agrees_with_the_code() {
        use crate::platform::{desktop, files, gpu_upscale, guide_view, hid, network};
        let facts = [
            ("The system's own window upscaler", !gpu_upscale::UPSCALERS.is_empty()),
            ("Guide page inside the window", guide_view::AVAILABLE),
            ("Deleted recordings and notes go to the trash", files::TRASH.is_some()),
            ("Folder dialog", desktop::FOLDER_DIALOG),
            ("Advice on the network permission", network::PERMISSION.is_some()),
            ("Permission to read a controller that is a keyboard too", hid::KEYBOARD_PERMISSION.is_some()),
        ];
        for (name, has) in facts {
            let f = FEATURES.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no feature {name}"));
            if let Some(listed) = here(f) {
                assert_eq!(listed == Yes, has, "{name}");
            }
        }
    }
}
