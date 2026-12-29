//! Whether a step of the AI may go on. Claude Code's hook asks before each. We say no or
//! nothing: never yes, which would go around Claude Code's own question to its person.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::claude::Version;
use crate::folder::no_settings_of_its_own;
use crate::settings::{HOOK, MODE, SERVER, TOOLS};

/// What the guard knows of the console it's in.
#[derive(Debug, Clone)]
pub struct Guard {
    /// What Claude Code's hook says to be known, and nobody else can.
    pub secret: String,
    pub folder: PathBuf,
    pub home: PathBuf,
    /// Something was wrong from the start, in words for whoever sits there: nothing runs.
    pub wrong: Option<String>,
    /// Which Claude Code it is, once it said so.
    pub version: Option<Version>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Claude Code decides, with its settings and its person.
    GoesOn,
    /// The step is refused, and why.
    No(String),
    /// It wasn't the hook that asked.
    NotTheHook,
}

impl Guard {
    /// Look at the step that `asked` tells of. What's missing or unknown is a no.
    pub fn look(&self, asked: &Value) -> Verdict {
        let word = |name: &str| asked[name].as_str().unwrap_or_default();
        if self.secret.is_empty() || word("secret") != self.secret {
            return Verdict::NotTheHook;
        }
        match self.why_not(word("event"), word("tool"), word("mode")) {
            Some(why) => Verdict::No(why),
            None => Verdict::GoesOn,
        }
    }

    fn why_not(&self, event: &str, tool: &str, mode: &str) -> Option<String> {
        if event != "PreToolUse" {
            return Some("yapp-agent doesn't know this hook.".to_owned());
        }
        if tool == format!("mcp__{SERVER}__{HOOK}") {
            return Some("This tool is for Claude Code itself, not for you.".to_owned());
        }
        if let Some(wrong) = &self.wrong {
            return Some(wrong.clone());
        }
        let version = self.version.map(Version::check);
        if !matches!(version, Some(Ok(()))) {
            let why = version.and_then(Result::err).map(|why| why.to_string());
            let unknown = || "This Claude Code didn't say its version.".to_owned();
            return Some(why.unwrap_or_else(unknown));
        }
        // They can turn up while it works, and count at once.
        if let Err(why) = no_settings_of_its_own(&self.folder, &self.home) {
            return Some(why.to_string());
        }
        if mode != MODE {
            return Some(
                "This agent works only in the mode that asks its person. Tell them: press \
                 Shift+Tab until the bar says manual mode."
                    .to_owned(),
            );
        }
        if !TOOLS.contains(&tool) {
            return Some("This tool isn't on the agent's list. Do without it.".to_owned());
        }
        None
    }
}

impl Verdict {
    /// The answer in the hook's own form. An empty one would count as a failure, and so as a
    /// no.
    pub fn answer(&self) -> Value {
        match self {
            Verdict::GoesOn => json!({}),
            Verdict::No(why) => no(why),
            Verdict::NotTheHook => no("This tool is for Claude Code itself, not for you."),
        }
    }
}

fn no(why: &str) -> Value {
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": why,
    } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> (tempfile::TempDir, Guard) {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("shop");
        std::fs::create_dir(&folder).unwrap();
        let guard = Guard {
            secret: "s3cret".into(),
            folder,
            home: home.path().to_owned(),
            wrong: None,
            version: Version::read("2.1.358"),
        };
        (home, guard)
    }

    fn step(tool: &str, mode: &str) -> Value {
        json!({ "secret": "s3cret", "event": "PreToolUse", "tool": tool, "mode": mode })
    }

    fn refused(guard: &Guard, asked: &Value, why: &str) {
        match guard.look(asked) {
            Verdict::No(said) => assert!(said.contains(why), "{asked}: {said}"),
            other => panic!("{asked}: {other:?}"),
        }
    }

    #[test]
    fn only_the_mode_that_asks_is_accepted() {
        let (_home, guard) = guard();
        assert_eq!(guard.look(&step("Bash", "default")), Verdict::GoesOn);
        for mode in [
            "acceptEdits",
            "plan",
            "auto",
            "dontAsk",
            "bypassPermissions",
            "manual",
            "",
            "${permission_mode}",
            "Default",
        ] {
            refused(&guard, &step("Bash", mode), "Shift+Tab");
        }
        let without = json!({ "secret": "s3cret", "event": "PreToolUse", "tool": "Bash" });
        refused(&guard, &without, "Shift+Tab");
    }

    #[test]
    fn a_tool_that_isnt_on_the_list_is_refused() {
        let (_home, guard) = guard();
        for tool in TOOLS {
            assert_eq!(
                guard.look(&step(tool, "default")),
                Verdict::GoesOn,
                "{tool}"
            );
        }
        for tool in [
            "Agent",
            "WebFetch",
            "PowerShell",
            "EndConversation",
            "bash",
            "Bash ",
            "",
            "${tool_name}",
            "mcp__claude-artifacts__publish",
            "mcp__yapp__new",
        ] {
            refused(&guard, &step(tool, "default"), "isn't on the agent's list");
        }
    }

    #[test]
    fn the_ai_cant_call_the_hooks_tool() {
        let (_home, guard) = guard();
        // Before the call, by the hook itself, whatever the mode.
        refused(
            &guard,
            &step("mcp__yapp__hook", "default"),
            "for Claude Code itself",
        );
        // And once more if it got through: without the secret it's told nothing.
        for guessed in [
            json!({}),
            json!({ "secret": "" }),
            json!({ "secret": null }),
            json!({ "secret": "s3cre" }),
            json!({ "secret": ["s3cret"] }),
            Value::Null,
        ] {
            assert_eq!(guard.look(&guessed), Verdict::NotTheHook, "{guessed}");
        }
        // A secret that got lost opens nothing.
        let lost = Guard {
            secret: String::new(),
            ..guard
        };
        assert_eq!(lost.look(&json!({ "secret": "" })), Verdict::NotTheHook);
    }

    #[test]
    fn a_console_that_isnt_right_does_nothing() {
        let (_home, right) = guard();
        let wrong = Guard {
            wrong: Some("Start me in the shop.".into()),
            ..right.clone()
        };
        refused(&wrong, &step("Read", "default"), "Start me in the shop.");
        let old = Guard {
            version: Version::read("2.1.340"),
            ..right.clone()
        };
        refused(&old, &step("Read", "default"), "2.1.341");
        let silent = Guard {
            version: None,
            ..right.clone()
        };
        refused(&silent, &step("Read", "default"), "didn't say its version");
        let other =
            json!({ "secret": "s3cret", "event": "Stop", "tool": "Read", "mode": "default" });
        refused(&right, &other, "doesn't know this hook");
    }

    #[test]
    fn settings_that_turn_up_while_it_works_end_it() {
        let (_home, guard) = guard();
        assert_eq!(guard.look(&step("Read", "default")), Verdict::GoesOn);
        std::fs::create_dir(guard.folder.join(".claude")).unwrap();
        std::fs::write(guard.folder.join(".claude/settings.local.json"), "{}").unwrap();
        refused(&guard, &step("Read", "default"), "settings of its own");
    }

    /// Claude Code takes `{}` for "nothing to say", and anything it can't read for a failure.
    /// `allow` would go around its own question.
    #[test]
    fn it_says_no_or_nothing_and_never_yes() {
        assert_eq!(Verdict::GoesOn.answer(), json!({}));
        for no in [Verdict::No("Because.".into()), Verdict::NotTheHook] {
            let said = &no.answer()["hookSpecificOutput"];
            assert_eq!(said["hookEventName"], "PreToolUse");
            assert_eq!(said["permissionDecision"], "deny");
            assert!(
                !said["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
