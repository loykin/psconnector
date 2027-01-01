//! Anthropic's Claude Code.
mod release;

use pocketbox::Output;
use serde_json::{Value, json};

use crate::agent::ai::{Answer, Failure, Model};
use crate::agent::cli::{LoginPage, Program, Release, bridge, last_error, sorted};
use crate::agent::tools::TOOLS;

pub(in crate::agent) struct Claude;

impl Program for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn name(&self) -> &'static str {
        "Claude"
    }

    fn program(&self) -> &'static str {
        "claude"
    }

    fn env(&self) -> &'static [(&'static str, &'static str)] {
        // the panel updates it
        &[("DISABLE_AUTOUPDATER", "1")]
    }

    /// It has the zones built in, and names the zone beside a time.
    fn zone(&self) -> String {
        iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into())
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["anthropic.com", "claude.ai", "claude.com"]
    }

    fn sign_up(&self) -> &'static str {
        "https://claude.ai/login"
    }

    fn status(&self) -> &'static [&'static str] {
        &["claude", "auth", "status"]
    }

    fn signed_in(&self, out: &Output) -> Option<bool> {
        serde_json::from_slice::<Value>(&out.stdout).ok()?["loggedIn"].as_bool()
    }

    fn login(&self) -> &'static [&'static str] {
        &["claude", "auth", "login"]
    }

    fn login_page(&self, printed: &str) -> Option<LoginPage> {
        let url = printed.split_whitespace().find(|w| w.starts_with("https://claude.ai/"))?.to_owned();
        Some(LoginPage { url, code: None })
    }

    fn logout(&self) -> &'static [&'static str] {
        &["claude", "auth", "logout"]
    }

    fn models(&self, _printed: &str) -> Vec<Model> {
        // each name is the newest of its kind; the program has no list of single versions
        let model = |id: &str, name: &str| Model { id: id.into(), name: name.into(), start: id == "haiku" };
        vec![model("haiku", "Haiku"), model("sonnet", "Sonnet"), model("opus", "Opus"), model("fable", "Fable")]
    }

    fn turn(&self, model: Option<&str>, session: Option<&str>, with_tools: bool) -> Vec<String> {
        let mut args: Vec<String> = [
            "claude",
            "-p",
            "--output-format",
            // each message as it comes, and the result last
            "stream-json",
            "--verbose",
            "--tools",
            "",
            "--strict-mcp-config",
            "--permission-mode",
            "dontAsk",
        ]
        .map(Into::into)
        .into();
        if let Some(model) = model {
            args.extend(["--model".into(), model.into()]);
        }
        if with_tools {
            let [command, relay @ ..] = bridge::relay();
            let servers = json!({"mcpServers": {"ps5": {"command": command, "args": relay}}});
            args.extend(["--mcp-config".into(), servers.to_string(), "--allowedTools".into()]);
            args.extend(TOOLS.map(|t| format!("mcp__ps5__{t}")));
        }
        if let Some(id) = session {
            args.extend(["--resume".into(), id.into()]);
        }
        args
    }

    fn answer(&self, printed: &str) -> Option<Answer> {
        let mut lines = printed.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let v = lines.find(|v| v["type"] == "result").filter(|v| v["is_error"] == false)?;
        Some(Answer { session: v["session_id"].as_str()?.to_owned(), text: v["result"].as_str()?.trim().to_owned() })
    }

    fn saying(&self, printed: &str) -> Option<String> {
        printed.lines().rev().find_map(|line| {
            let v = serde_json::from_str::<Value>(line).ok().filter(|v| v["type"] == "assistant")?;
            let texts = v["message"]["content"].as_array()?.iter().filter_map(|part| part["text"].as_str());
            texts.map(str::trim).rfind(|t| !t.is_empty()).map(Into::into)
        })
    }

    fn failure(&self, printed: &str) -> Failure {
        sorted(
            &last_error(printed),
            &["usage limit", "rate limit", "weekly limit", "session limit", "hit your limit"],
            &["401", "unauthorized", "not logged in", "/login", "log in", "sign in"],
            &["issue with the selected model", "model not found", "not_found_error"],
        )
    }

    fn release(&self) -> &'static dyn Release {
        &Claude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_result_is_an_answer() {
        let result = |error: bool| {
            json!({"type": "result", "is_error": error, "session_id": "s1", "result": " North \n"}).to_string()
        };
        assert_eq!(Claude.answer(&result(false)), Some(Answer { session: "s1".into(), text: "North".into() }));
        assert_eq!(Claude.answer(&result(true)), None);
        let say = |part: Value| json!({"type": "assistant", "message": {"content": [part]}}).to_string() + "\n";
        let printed = say(json!({"type": "text", "text": "I'm looking."})) + &say(json!({"type": "tool_use"}));
        assert_eq!(Claude.saying(&printed).as_deref(), Some("I'm looking."));
        assert_eq!(Claude.answer(&printed), None);
        assert!(Claude.answer(&(printed + &result(false))).is_some());
        assert_eq!(Claude.answer("Error"), None);
    }

    #[test]
    fn the_page_is_claudes_own() {
        let printed = "If the browser didn't open, visit: https://claude.ai/oauth?code=true\n";
        let page = LoginPage { url: "https://claude.ai/oauth?code=true".into(), code: None };
        assert_eq!(Claude.login_page(printed), Some(page));
        assert_eq!(Claude.login_page("https://example.org/\n"), None);
    }

    #[test]
    fn a_failure_is_known_by_its_words() {
        let failed =
            |why: &str| Claude.failure(&json!({"type": "result", "is_error": true, "result": why}).to_string());
        let limit = "You've hit your weekly limit · resets Jan 2, 8am (UTC)";
        assert_eq!(failed(limit), Failure::Limit(limit.into()));
        assert_eq!(failed("Not logged in · Please run /login"), Failure::SignedOut);
        assert_eq!(failed("There's an issue with the selected model (x). It may not exist"), Failure::Model);
        assert!(matches!(failed("boom"), Failure::Other(_)));
    }
}
