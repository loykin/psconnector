//! Where Anthropic publishes Claude Code.
use serde_json::Value;

use super::Claude;
use crate::agent::cli::{File, Release, Version, digest};

impl Release for Claude {
    fn latest(&self) -> &'static str {
        "https://registry.npmjs.org/@anthropic-ai/claude-code-linux-arm64-musl/latest"
    }

    fn read(&self, page: &str) -> Option<Version> {
        let v: Value = serde_json::from_str(page).ok()?;
        let url = v["dist"]["tarball"].as_str()?.to_owned();
        let digest = digest(v["dist"]["integrity"].as_str()?)?;
        let file = File { url, digest, member: "package/claude", name: "claude" };
        Some(Version { number: v["version"].as_str()?.to_owned(), files: vec![file] })
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["registry.npmjs.org", "alpinelinux.org"]
    }

    fn packages(&self) -> &'static [&'static str] {
        &["libstdc++", "libgcc"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_release_is_read_from_npm() {
        let integrity = format!("sha512-{}==", "A".repeat(86));
        let page = json!({"version": "2.1.358", "dist": {"tarball": "https://registry.npmjs.org/c.tgz", "integrity": integrity}});
        assert_eq!(Claude.read(&page.to_string()).unwrap().number, "2.1.358");
        let page = json!({"version": "2.1.358", "dist": {"tarball": "https://registry.npmjs.org/c.tgz"}});
        assert_eq!(Claude.read(&page.to_string()), None);
    }
}
