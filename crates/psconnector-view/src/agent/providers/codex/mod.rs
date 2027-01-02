//! OpenAI's Codex CLI.
mod release;

use pocketbox::Output;
use serde_json::Value;

use crate::agent::ai::{Answer, Failure, Model};
use crate::agent::cli::{LoginPage, Program, Release, bridge, last_error, sorted};
use crate::agent::tools::{TOOL_TAKES, TOOLS};

pub(in crate::agent) struct Codex;

/// Codex forgets the account it has as soon as a sign-in starts. So the new one signs in beside it, and takes
/// its place once that worked.
const LOGIN: &str = r#"
    home="${CODEX_HOME:-$HOME/.codex}"
    new="$HOME/.psconnector/codex-login"
    rm -rf "$new"
    mkdir -p "$new" "$home"
    CODEX_HOME="$new" codex login --device-auth
    test -s "$new/auth.json"
    codex logout || true
    mv "$new/auth.json" "$home/auth.json"
    rm -rf "$new"
"#;

impl Program for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn name(&self) -> &'static str {
        "Codex"
    }

    fn program(&self) -> &'static str {
        "codex"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["openai.com", "chatgpt.com"]
    }

    fn sign_up(&self) -> &'static str {
        "https://chatgpt.com/"
    }

    fn status(&self) -> &'static [&'static str] {
        &["codex", "login", "status"]
    }

    fn signed_in(&self, out: &Output) -> Option<bool> {
        if out.code == 0 {
            return Some(true);
        }
        (out.text() + &out.errors()).contains("Not logged in").then_some(false)
    }

    fn login(&self) -> &'static [&'static str] {
        &["sh", "-ec", LOGIN]
    }

    fn login_page(&self, printed: &str) -> Option<LoginPage> {
        let mut words = printed.split_whitespace();
        let url = words.find(|w| w.starts_with("https://auth.openai.com/"))?.to_owned();
        let part = |p: &str| p.len() >= 4 && p.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        let code = words.find(|w| w.split_once('-').is_some_and(|(a, b)| part(a) && part(b)))?;
        Some(LoginPage { url, code: Some(code.to_owned()) })
    }

    fn logout(&self) -> &'static [&'static str] {
        &["codex", "logout"]
    }

    fn list_models(&self) -> Option<&'static [&'static str]> {
        // without the network it prints those it was built with, which may not be the account's
        Some(&["codex", "debug", "models"])
    }

    fn models(&self, printed: &str) -> Vec<Model> {
        #[derive(serde::Deserialize)]
        struct Catalog {
            models: Vec<Listed>,
        }
        #[derive(serde::Deserialize)]
        struct Listed {
            slug: String,
            display_name: String,
            visibility: String,
        }
        let listed = serde_json::from_str::<Catalog>(printed).map(|c| c.models).unwrap_or_default();
        let listed = listed.into_iter().filter(|m| m.visibility == "list");
        let mut models: Vec<_> = listed.map(|m| Model { id: m.slug, name: m.display_name, start: false }).collect();
        // the newest are first; Luna is what OpenAI calls its light ones, and has by far the most questions in a plan
        let light = models.iter().position(|m| m.id.ends_with("-luna"));
        if let Some(m) = light.and_then(|at| models.get_mut(at)) {
            m.start = true;
        }
        models
    }

    fn turn(&self, model: Option<&str>, session: Option<&str>, with_tools: bool) -> Vec<String> {
        let mut args: Vec<String> = [
            "codex",
            "--no-daemon",
            "exec",
            "--json",
            "--ignore-user-config",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--web-search",
            "disabled",
            "--disable",
            "shell_tool",
            // it would fetch the account's plugins, from a host the guest does not reach, and wait for that at its end
            "-c",
            "features.plugins=false",
        ]
        .map(Into::into)
        .into();
        if let Some(model) = model {
            args.extend(["--model".into(), model.into()]);
        }
        if with_tools {
            args.extend(["-c".into(), tools()]);
        }
        if let Some(id) = session {
            args.extend(["resume".into(), id.into()]);
        }
        args.push("-".into());
        args
    }

    fn answer(&self, printed: &str) -> Option<Answer> {
        let events = || printed.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        events().find(|v| v["type"] == "turn.completed")?;
        let id = events().find(|v| v["type"] == "thread.started")?["thread_id"].as_str()?.to_owned();
        let said = |v: Value| {
            let message = v["type"] == "item.completed" && v["item"]["type"] == "agent_message";
            let text = message.then(|| v["item"]["text"].as_str()).flatten()?.trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        Some(Answer { session: id, text: events().filter_map(said).next_back()? })
    }

    fn saying(&self, printed: &str) -> Option<String> {
        printed.lines().rev().find_map(|line| {
            let v = serde_json::from_str::<Value>(line).ok()?;
            let item = &v["item"];
            let said = item["type"] == "agent_message" && item["phase"] == "commentary";
            said.then(|| item["text"].as_str()).flatten().map(str::trim).filter(|t| !t.is_empty()).map(Into::into)
        })
    }

    fn failure(&self, printed: &str) -> Failure {
        sorted(
            &last_error(printed),
            &["usage limit", "rate limit", "quota"],
            &["401", "unauthorized", "log in", "login", "sign in", "refresh token"],
            &["model is not supported", "model does not exist", "model_not_found", "requires a newer version"],
        )
    }

    fn release(&self) -> &'static dyn Release {
        &Codex
    }
}

/// The panel's tools, each allowed without asking.
fn tools() -> String {
    let [command, args @ ..] = bridge::relay();
    let approved = TOOLS.map(|t| format!(r#"{t}={{approval_mode="approve"}}"#)).join(",");
    format!(
        r#"mcp_servers.ps5={{command={command:?},args={args:?},required=true,startup_timeout_sec=40,tool_timeout_sec={TOOL_TAKES},enabled_tools={:?},tools={{{approved}}}}}"#,
        TOOLS
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_the_last_thing_said() {
        let line =
            |text: &str| format!(r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"{text}"}}}}"#);
        let printed =
            format!("noise\n{{\"type\":\"thread.started\",\"thread_id\":\"t1\"}}\n{}\n{}\n", line("one"), line("two"));
        assert_eq!(Codex.answer(&printed), None, "it may go on");
        let printed = printed + "{\"type\":\"turn.completed\"}\n";
        assert_eq!(Codex.answer(&printed), Some(Answer { session: "t1".into(), text: "two".into() }));
        assert_eq!(Codex.answer(&line("one")), None);
    }

    #[test]
    fn what_it_does_is_said_until_it_answers() {
        let line = |phase: &str, text: &str| {
            let item = serde_json::json!({"type": "agent_message", "text": text, "phase": phase});
            serde_json::json!({"type": "item.completed", "item": item}).to_string() + "\n"
        };
        let mut printed = line("commentary", "");
        assert_eq!(Codex.saying(&printed), None);
        printed += &line("commentary", "I'm looking at the screen.");
        printed += &(line("commentary", "") + &line("final_answer", "North"));
        assert_eq!(Codex.saying(&printed).as_deref(), Some("I'm looking at the screen."));
    }

    #[test]
    fn the_code_is_found_after_the_page() {
        let printed =
            "CODEX-CLI\n1. Open\n   https://auth.openai.com/codex/device\n2. Enter this one-time code\n   AB12-CDE34\n";
        let page = LoginPage { url: "https://auth.openai.com/codex/device".into(), code: Some("AB12-CDE34".into()) };
        assert_eq!(Codex.login_page(printed), Some(page));
        assert_eq!(Codex.login_page("1. Open\n   https://auth.openai.com/codex/device\n"), None);
    }

    #[test]
    fn every_model_it_lists_can_be_chosen() {
        let model = |id: &str, seen: &str| format!(r#"{{"slug":"{id}","display_name":"{id}!","visibility":"{seen}"}}"#);
        let list = [("gpt-6-sol", "list"), ("review", "hide"), ("gpt-6-luna", "list"), ("gpt-5-luna", "list")];
        let list = list.map(|(id, seen)| model(id, seen)).join(",");
        let models = Codex.models(&format!(r#"{{"models":[{list}]}}"#));
        assert_eq!(
            models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["gpt-6-sol!", "gpt-6-luna!", "gpt-5-luna!"]
        );
        assert_eq!(models.iter().position(|m| m.start), Some(1));
        assert!(Codex.models("changed").is_empty());
    }

    #[test]
    fn a_failure_is_known_by_its_words() {
        let failed = |why: &str| {
            Codex.failure(&serde_json::json!({"type": "turn.failed", "error": {"message": why}}).to_string())
        };
        assert_eq!(failed("You've hit your usage limit."), Failure::Limit("You've hit your usage limit.".into()));
        assert_eq!(failed("401 Unauthorized"), Failure::SignedOut);
        assert_eq!(failed("The 'x' model is not supported when using Codex with a ChatGPT account."), Failure::Model);
        assert!(matches!(failed("boom"), Failure::Other(_)));
    }
}
