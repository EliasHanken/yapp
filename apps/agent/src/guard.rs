//! Whether a step of the AI may go on. Claude Code's hook asks before each. We say no or
//! nothing: never yes, which would go around Claude Code's own question to its person.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::claude::Version;
use crate::folder::no_settings_of_its_own;
use crate::settings::{HOOK, MODE, OURS, TOOLS, ours};

/// What the guard knows of the console it's in.
#[derive(Debug, Clone)]
pub struct Guard {
    /// What Claude Code's hook says to be known, and nobody else can.
    pub secret: String,
    /// By its real path.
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

/// What the hook tells of a step.
struct Step<'a> {
    event: &'a str,
    tool: &'a str,
    mode: &'a str,
    /// The folder the console is in.
    cwd: &'a str,
}

impl Guard {
    /// Look at the step that `asked` tells of. What's missing or unknown is a no.
    pub fn look(&self, asked: &Value) -> Verdict {
        let word = |name: &str| asked[name].as_str().unwrap_or_default();
        if self.secret.is_empty() || word("secret") != self.secret {
            return Verdict::NotTheHook;
        }
        let step = Step {
            event: word("event"),
            tool: word("tool"),
            mode: word("mode"),
            cwd: word("cwd"),
        };
        match self.why_not(&step) {
            Some(why) => Verdict::No(why),
            None => Verdict::GoesOn,
        }
    }

    /// Why this console does nothing at all, if that's so.
    pub fn wrong_from_the_start(&self) -> Option<String> {
        if let Some(wrong) = &self.wrong {
            return Some(wrong.clone());
        }
        match self.version.map(Version::check) {
            Some(Ok(())) => None,
            Some(Err(why)) => Some(why.to_string()),
            None => Some("This Claude Code didn't say its version.".to_owned()),
        }
    }

    /// Whether an order may go in now: settings can have turned up since.
    pub fn is_right(&self) -> bool {
        self.wrong_from_the_start().is_none()
            && no_settings_of_its_own(&self.folder, &self.home).is_ok()
    }

    /// Whether `asked` is of the step to our own `tool`.
    pub fn is_step_to(&self, asked: &Value, tool: &str) -> bool {
        asked["tool"] == ours(tool)
    }

    fn why_not(&self, step: &Step<'_>) -> Option<String> {
        let Step {
            event,
            tool,
            mode,
            cwd,
        } = *step;
        if event != "PreToolUse" {
            return Some("yapp-agent doesn't know this hook.".to_owned());
        }
        if tool == ours(HOOK) {
            return Some("This tool is for Claude Code itself, not for you.".to_owned());
        }
        if let Some(why) = self.wrong_from_the_start() {
            return Some(why);
        }
        // The person can move the console, and it takes the settings from there.
        let cwd = Path::new(cwd);
        let real = cwd.is_absolute().then(|| cwd.canonicalize().ok()).flatten();
        let Some(cwd) = real.filter(|cwd| cwd.starts_with(&self.folder)) else {
            return Some(format!(
                "This agent works in {}, and the console is somewhere else. Tell your person: \
                 close it and start it again.",
                self.folder.display()
            ));
        };
        // They can turn up while it works, and count at once.
        if let Err(why) = no_settings_of_its_own(&cwd, &self.home) {
            return Some(why.to_string());
        }
        if mode != MODE {
            return Some(
                "This agent works only in the mode that asks its person. Tell them: press \
                 Shift+Tab until the bar says manual mode."
                    .to_owned(),
            );
        }
        if !TOOLS.contains(&tool) && !OURS.iter().any(|name| tool == ours(name)) {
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
        let path = home.path().canonicalize().unwrap();
        let folder = path.join("shop");
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::create_dir(path.join("shop-2")).unwrap();
        let guard = Guard {
            secret: "s3cret".into(),
            folder,
            home: path,
            wrong: None,
            version: Version::read("2.1.358"),
        };
        (home, guard)
    }

    fn step(guard: &Guard, tool: &str, mode: &str) -> Value {
        json!({ "secret": "s3cret", "event": "PreToolUse", "tool": tool, "mode": mode,
            "cwd": guard.folder })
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
        assert_eq!(
            guard.look(&step(&guard, "Bash", "default")),
            Verdict::GoesOn
        );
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
            refused(&guard, &step(&guard, "Bash", mode), "Shift+Tab");
        }
        let mut without = step(&guard, "Bash", "default");
        without.as_object_mut().unwrap().remove("mode");
        refused(&guard, &without, "Shift+Tab");
    }

    #[test]
    fn a_tool_that_isnt_on_the_list_is_refused() {
        let (_home, guard) = guard();
        let own = OURS.map(ours);
        for tool in TOOLS.into_iter().chain(own.iter().map(String::as_str)) {
            assert_eq!(
                guard.look(&step(&guard, tool, "default")),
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
            refused(
                &guard,
                &step(&guard, tool, "default"),
                "isn't on the agent's list",
            );
        }
    }

    #[test]
    fn the_ai_cant_call_the_hooks_tool() {
        let (_home, guard) = guard();
        // Before the call, by the hook itself, whatever the mode.
        refused(
            &guard,
            &step(&guard, "mcp__yapp__hook", "default"),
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
        refused(
            &wrong,
            &step(&wrong, "Read", "default"),
            "Start me in the shop.",
        );
        let old = Guard {
            version: Version::read("2.1.340"),
            ..right.clone()
        };
        refused(&old, &step(&old, "Read", "default"), "2.1.341");
        let silent = Guard {
            version: None,
            ..right.clone()
        };
        refused(
            &silent,
            &step(&silent, "Read", "default"),
            "didn't say its version",
        );
        let mut other = step(&right, "Read", "default");
        other["event"] = "Stop".into();
        refused(&right, &other, "doesn't know this hook");
    }

    #[test]
    fn settings_that_turn_up_while_it_works_end_it() {
        let (_home, guard) = guard();
        assert_eq!(
            guard.look(&step(&guard, "Read", "default")),
            Verdict::GoesOn
        );
        std::fs::create_dir(guard.folder.join(".claude")).unwrap();
        std::fs::write(guard.folder.join(".claude/settings.local.json"), "{}").unwrap();
        refused(
            &guard,
            &step(&guard, "Read", "default"),
            "settings of its own",
        );
    }

    /// They bring hooks along as well.
    #[test]
    fn a_plugin_that_turns_up_while_it_works_ends_it() {
        let (_home, guard) = guard();
        // Claude Code itself makes this one, and nothing in it counts.
        std::fs::create_dir_all(guard.folder.join(".claude/.cc-writes")).unwrap();
        assert_eq!(
            guard.look(&step(&guard, "Read", "default")),
            Verdict::GoesOn
        );
        let skill = guard.folder.join(".claude/skills/x/.claude-plugin");
        std::fs::create_dir_all(&skill).unwrap();
        let skills = Path::new(".claude").join("skills");
        let skills = skills.to_str().unwrap();
        refused(&guard, &step(&guard, "Read", "default"), skills);
    }

    /// `/cd` takes the console somewhere else, with the settings that are there.
    #[test]
    fn a_console_that_left_its_folder_does_nothing() {
        let (_home, guard) = guard();
        let at = |cwd: Value| {
            let mut asked = step(&guard, "Read", "default");
            asked["cwd"] = cwd;
            asked
        };
        let within = json!(guard.folder.join("src"));
        assert_eq!(guard.look(&at(within)), Verdict::GoesOn);
        for elsewhere in [
            json!(guard.home),
            json!(guard.home.join("shop-2")),
            json!(guard.folder.join("..")),
            json!(guard.folder.join("gone")),
            json!("/"),
            json!("."),
            json!(""),
            json!("${cwd}"),
            Value::Null,
        ] {
            refused(&guard, &at(elsewhere), "This agent works in");
        }
        // Settings of a folder further down count once it's in there.
        std::fs::create_dir(guard.folder.join("src/.claude")).unwrap();
        std::fs::write(guard.folder.join("src/.claude/settings.json"), "{}").unwrap();
        let within = json!(guard.folder.join("src"));
        refused(&guard, &at(within), "settings of its own");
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
