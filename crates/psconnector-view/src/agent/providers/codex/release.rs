//! Where OpenAI publishes the Codex CLI.
use serde_json::Value;

use super::Codex;
use crate::agent::cli::{File, Release, Version, digest};

impl Release for Codex {
    fn latest(&self) -> &'static str {
        "https://api.github.com/repos/openai/codex/releases/latest"
    }

    fn read(&self, page: &str) -> Option<Version> {
        let v: Value = serde_json::from_str(page).ok()?;
        let number = v["tag_name"].as_str()?.strip_prefix("rust-v")?.to_owned();
        let file = |archive: &str, member: &'static str, name: &'static str| {
            let found = v["assets"].as_array()?.iter().find(|a| a["name"] == archive)?;
            let url = found["browser_download_url"].as_str()?.to_owned();
            Some(File { url, digest: digest(found["digest"].as_str()?)?, member, name })
        };
        let files = vec![
            file("codex-aarch64-unknown-linux-musl.tar.gz", "codex-aarch64-unknown-linux-musl", "codex")?,
            // it starts this one beside it
            file(
                "codex-code-mode-host-aarch64-unknown-linux-musl.tar.gz",
                "codex-code-mode-host-aarch64-unknown-linux-musl",
                "codex-code-mode-host",
            )?,
        ];
        Some(Version { number, files })
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["github.com", "githubusercontent.com"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::cli::Digest;

    #[test]
    fn a_release_needs_both_programs_and_their_digests() {
        let asset = |name: &str, digest: &str| {
            format!(
                r#"{{"name":"{name}.tar.gz","digest":"{digest}","browser_download_url":"https://github.com/{name}"}}"#
            )
        };
        let sum = format!("sha256:{}", "a".repeat(64));
        let one = asset("codex-aarch64-unknown-linux-musl", &sum);
        let page = |assets: &str| format!(r#"{{"tag_name":"rust-v0.180.0","assets":[{assets}]}}"#);
        assert_eq!(Codex.read(&page(&one)), None);
        let two = asset("codex-code-mode-host-aarch64-unknown-linux-musl", &sum);
        let v = Codex.read(&page(&format!("{one},{two}"))).unwrap();
        assert_eq!((v.number.as_str(), v.files.len()), ("0.180.0", 2));
        assert_eq!(v.files[0].digest, Digest::Sha256("a".repeat(64)));
        let bad = asset("codex-code-mode-host-aarch64-unknown-linux-musl", "none");
        assert_eq!(Codex.read(&page(&format!("{one},{bad}"))), None);
    }
}
