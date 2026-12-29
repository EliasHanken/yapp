//! Whether a step of the AI may go on. Claude Code's hook asks before each. We say no or
//! nothing: never yes, which would go around Claude Code's own question to its person.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::claude::Version;
use crate::folder::{Gits, New, TooLong, gits_below, no_settings_of_its_own};
use crate::settings::{HOOK, MODE, OURS, TOOLS, ours};

/// How long the look for a new `.git` may take. Claude Code waits twice as long for us, and then
/// refuses the step without a word why.
const LOOKS: Duration = Duration::from_secs(5);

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
    /// Each `.git` further down when the console was started, where the sandbox can't keep a
    /// command from making another ([`crate::settings::Below::Each`]).
    pub gits: Option<Gits>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Claude Code decides, with its settings and its person.
    GoesOn,
    /// The step is refused, and why.
    No(String),
    /// Refused as every step is by now, until the person does something: why, and what the
    /// channel hears.
    Shut(String, &'static str),
    /// It's refused, and the turn ends with it.
    End(String),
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
        if !self.is_the_hook(asked) {
            return Verdict::NotTheHook;
        }
        let step = Step {
            event: word("event"),
            tool: word("tool"),
            mode: word("mode"),
            cwd: word("cwd"),
        };
        match self.why_not(&step) {
            Some(verdict) => verdict,
            None => Verdict::GoesOn,
        }
    }

    /// Whether Claude Code's own hook says this, and not the AI.
    pub fn is_the_hook(&self, asked: &Value) -> bool {
        !self.secret.is_empty() && asked["secret"] == *self.secret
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
            && self.new_git().is_none()
    }

    /// Why nothing runs once a `.git` turned up further down, and what the channel hears. If the
    /// folder can't be looked through, there could be one.
    pub fn new_git(&self) -> Option<(String, &'static str)> {
        self.new_git_by(Instant::now() + LOOKS)
    }

    fn new_git_by(&self, until: Instant) -> Option<(String, &'static str)> {
        let before = self.gits.as_ref()?;
        let now = match gits_below(&self.folder, Some(until)) {
            Ok(now) => now,
            Err(why) if why.is::<TooLong>() => {
                let why = format!(
                    "yapp-agent looks for new git folders before each step. In {} that takes more \
                     than {} seconds, so this step is refused. Tell your person: take big folders \
                     that the agent doesn't need out of it, or try again if the computer is busy.",
                    self.folder.display(),
                    LOOKS.as_secs()
                );
                return Some((why, TOO_LONG));
            }
            Err(why) => return Some((format!("{why:#}"), CLOSED)),
        };
        Some(match now.new_since(before)? {
            New::Git(git) => {
                let why = format!(
                    "{} is new since this console was started. Git takes the programs it starts \
                     from there. Tell your person: don't run git in this folder, look what's in \
                     it, and take it away.",
                    git.display()
                );
                (why, NEW_GIT)
            }
            New::Closed(folder) => {
                let why = format!(
                    "{} can't be read, and that's new since this console was started. A git \
                     folder could be in there, and git takes the programs it starts from one. \
                     Tell your person: don't run git in this folder, and look what's in there. If you \
                     know it, start the console again.",
                    folder.display()
                );
                (why, CLOSED)
            }
        })
    }

    fn why_not(&self, step: &Step<'_>) -> Option<Verdict> {
        let no = |why: &str| Some(Verdict::No(why.to_owned()));
        let shut = |why: String, told| Some(Verdict::Shut(why, told));
        let Step {
            event,
            tool,
            mode,
            cwd,
        } = *step;
        if event != "PreToolUse" {
            return no("yapp-agent doesn't know this hook.");
        }
        if tool == ours(HOOK) {
            return no("This tool is for Claude Code itself, not for you.");
        }
        if let Some(why) = self.wrong_from_the_start() {
            return shut(why, NOT_RIGHT);
        }
        // The person can move the console, and it takes the settings from there.
        let cwd = Path::new(cwd);
        let real = cwd.is_absolute().then(|| cwd.canonicalize().ok()).flatten();
        let Some(cwd) = real.filter(|cwd| cwd.starts_with(&self.folder)) else {
            let why = format!(
                "This agent works in {}, and the console is somewhere else. Tell your person: \
                 close it and start it again.",
                self.folder.display()
            );
            return shut(why, ELSEWHERE);
        };
        // They can turn up while it works, and count at once.
        if let Err(why) = no_settings_of_its_own(&cwd, &self.home) {
            return shut(why.to_string(), SETTINGS);
        }
        if let Some((why, told)) = self.new_git() {
            return shut(why, told);
        }
        if mode != MODE {
            let why = "This agent works only in the mode that asks its person. Tell them: press \
                       Shift+Tab until the bar says manual mode.";
            return shut(why.to_owned(), MODE_IS_ANOTHER);
        }
        if !TOOLS.contains(&tool) && !OURS.iter().any(|name| tool == ours(name)) {
            return no("This tool isn't on the agent's list. Do without it.");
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
            Verdict::No(why) | Verdict::Shut(why, _) => no(why),
            Verdict::End(why) => {
                let mut answer = no(why);
                answer["continue"] = false.into();
                answer["stopReason"] = why.as_str().into();
                answer
            }
            Verdict::NotTheHook => no("This tool is for Claude Code itself, not for you."),
        }
    }
}

// What the channel hears of it. No path and no name: everybody there reads it.
const NOT_RIGHT: &str = "My console isn't set up right, so it refuses each of my steps. It says \
    there why.";
const ELSEWHERE: &str = "My console is in another folder now, so it refuses each of my steps. \
    Close it and start it again.";
const SETTINGS: &str = "Settings for Claude Code turned up in my folder, so my console refuses each \
    of my steps. It says there which. Take them away.";
const NEW_GIT: &str = "A new git folder turned up further down in my folder, so my console refuses \
    each of my steps. It says there where. Don't run git there before you took it away.";
const CLOSED: &str = "A folder in mine can't be read any more, so there could be a new git folder in \
    it, and my console refuses each of my steps. It says there which. Don't run git there before \
    you looked.";
const TOO_LONG: &str = "I couldn't look through my folder for new git folders, as that takes too \
    long. Until it can, my console refuses each of my steps.";
const MODE_IS_ANOTHER: &str = "My console is in another mode, so it refuses each of my steps. Press \
    Shift+Tab there until the bar says the mode it had at the start, and write again.";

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
            gits: None,
        };
        (home, guard)
    }

    fn step(guard: &Guard, tool: &str, mode: &str) -> Value {
        json!({ "secret": "s3cret", "event": "PreToolUse", "tool": tool, "mode": mode,
            "cwd": guard.folder })
    }

    fn refused(guard: &Guard, asked: &Value, why: &str) {
        match guard.look(asked) {
            Verdict::No(said) | Verdict::Shut(said, _) => {
                assert!(said.contains(why), "{asked}: {said}");
            }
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

    /// A command made it, and the person's own `git status` would start what its settings name.
    #[test]
    fn a_new_git_folder_further_down_is_refused_at_the_next_step() {
        let (_home, guard) = guard();
        std::fs::create_dir_all(guard.folder.join("vendor/old/.git")).unwrap();
        let guard = Guard {
            gits: Some(gits_below(&guard.folder, None).unwrap()),
            ..guard
        };
        let goes_on = |guard: &Guard| {
            let asked = step(guard, "Read", "default");
            assert_eq!(guard.look(&asked), Verdict::GoesOn);
            assert!(guard.is_right());
        };
        // Neither the one from before nor the project's own.
        std::fs::create_dir(guard.folder.join(".git")).unwrap();
        goes_on(&guard);
        let planted = guard.folder.join("src").join("deep").join(".git");
        let parent = planted.parent().unwrap();
        std::fs::create_dir(parent).unwrap();
        // A folder, or a file that leads to one.
        for folder in [true, false] {
            match folder {
                true => std::fs::create_dir(&planted).unwrap(),
                false => std::fs::write(&planted, "gitdir: ../../x").unwrap(),
            }
            refused(
                &guard,
                &step(&guard, "Read", "default"),
                planted.to_str().unwrap(),
            );
            assert!(matches!(
                guard.look(&step(&guard, "Bash", "default")),
                Verdict::Shut(..)
            ));
            assert!(!guard.is_right(), "no order goes in either");
            match folder {
                true => std::fs::remove_dir(&planted).unwrap(),
                false => std::fs::remove_file(&planted).unwrap(),
            }
            goes_on(&guard);
        }
        // Where the sandbox holds them all, nothing is looked for.
        std::fs::create_dir(&planted).unwrap();
        goes_on(&Guard {
            gits: None,
            ..guard
        });
    }

    /// Another folder in its place, and the first one shut so that nobody finds it.
    #[cfg(unix)]
    #[test]
    fn a_git_folder_in_place_of_a_hidden_one_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_home, guard) = guard();
        let (vendor, old) = (guard.folder.join("vendor"), guard.folder.join("old"));
        std::fs::create_dir_all(vendor.join(".git")).unwrap();
        let guard = Guard {
            gits: Some(gits_below(&guard.folder, None).unwrap()),
            ..guard
        };
        let may = |mode| std::fs::set_permissions(&old, std::fs::Permissions::from_mode(mode));
        std::fs::rename(&vendor, &old).unwrap();
        may(0o000).unwrap();
        let asked = step(&guard, "Read", "default");
        refused(&guard, &asked, "old can't be read");
        refused(&guard, &asked, "If you know it, start the console again.");
        std::fs::create_dir_all(vendor.join(".git")).unwrap();
        refused(&guard, &asked, "vendor/.git is new");
        may(0o700).unwrap();
    }

    #[test]
    fn a_look_that_takes_too_long_says_thats_why() {
        let (_home, guard) = guard();
        assert_eq!(guard.new_git_by(Instant::now()), None);
        let guard = Guard {
            gits: Some(Gits::default()),
            ..guard
        };
        let (why, told) = guard.new_git_by(Instant::now()).unwrap();
        assert!(why.contains("takes more than 5 seconds"), "{why}");
        assert!(told.contains("takes too long"), "{told}");
        assert_eq!(guard.new_git(), None);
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
