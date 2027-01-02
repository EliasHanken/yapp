//! The AI tools that we can start: what's installed here, and how each is signed in. **We never read
//! a tool's sign-in.** We ask the tool what kind it is, and if it doesn't say, its person.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;
use tokio::time::timeout;

use crate::claude::{self, Version};
use crate::empty::Empty;
use crate::start;
use crate::wants::{self, Wants};

const PATIENCE: Duration = Duration::from_secs(20);
const SETTINGS_FOLDER: &str = "CLAUDE_CONFIG_DIR";

/// An AI tool, by what's different in each. The rest is the same for all.
pub trait Tool: Sync {
    /// In our files.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// The program that a terminal with this `PATH` starts, if it's there.
    fn find(&self, path: &OsStr) -> Option<PathBuf>;
    /// What to call it with to hear its version, and whether that's one we can start.
    fn version(&self) -> &'static [&'static str];
    fn fits(&self, said: &str) -> Result<Version>;
    /// The same for how it's signed in.
    fn signed_in(&self) -> &'static [&'static str];
    fn reads_signed_in(&self, said: &str) -> Option<Pays>;
    /// How its person signs in with a key.
    fn with_a_key(&self) -> &'static str;
    /// What it asks about, by the name of its own tool and what that's called with.
    fn wants(&self, tool: &str, with: &Value) -> Wants;
}

/// Who pays for what the AI does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pays {
    /// An API key, under terms for programs.
    Key,
    /// A person's own plan, for that person alone.
    Plan,
    /// It isn't signed in.
    Nobody,
}

pub struct ClaudeCode;

impl Tool for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn find(&self, path: &OsStr) -> Option<PathBuf> {
        claude::find(path).ok()
    }

    fn version(&self) -> &'static [&'static str] {
        &["--version"]
    }

    fn fits(&self, said: &str) -> Result<Version> {
        let version = Version::read(said).context("Claude Code doesn't say its version.")?;
        version.check()?;
        Ok(version)
    }

    fn signed_in(&self) -> &'static [&'static str] {
        &["auth", "status"]
    }

    /// Its `authMethod`, by [its docs](https://code.claude.com/docs/en/cli-reference). Nothing else
    /// of the answer is looked at: a name and an address may be in it.
    fn reads_signed_in(&self, said: &str) -> Option<Pays> {
        let said: Value = serde_json::from_str(said).ok()?;
        match said["authMethod"].as_str()? {
            "api_key" | "api_key_helper" | "third_party" => Some(Pays::Key),
            // The second is what `claude setup-token` makes of a plan.
            "claude.ai" | "oauth_token" => Some(Pays::Plan),
            "none" => Some(Pays::Nobody),
            _ => None,
        }
    }

    fn with_a_key(&self) -> &'static str {
        "claude auth login --console"
    }

    fn wants(&self, tool: &str, with: &Value) -> Wants {
        wants::of_claude(tool, with)
    }
}

/// Each we know, the one we'd rather have first.
pub const ALL: [&dyn Tool; 1] = [&ClaudeCode];

pub fn by_id(id: &str) -> Result<&'static dyn Tool> {
    let tool = ALL.into_iter().find(|tool| tool.id() == id);
    tool.with_context(|| format!("This yapp-agent doesn't know the AI tool “{id}”."))
}

/// Those that are installed here.
pub fn installed(path: &OsStr) -> Vec<(&'static dyn Tool, PathBuf)> {
    let found = ALL
        .into_iter()
        .filter_map(|tool| Some((tool, tool.find(path)?)));
    found.collect()
}

/// What a tool gets of our own variables: today's few names and no key, with its settings in
/// `settings` if its person keeps them elsewhere.
pub fn environment(settings: Option<&Path>) -> Vec<(OsString, OsString)> {
    let ours = start::names().filter(|name| *name != SETTINGS_FOLDER);
    let ours = ours.filter_map(|name| Some((name.into(), std::env::var_os(name)?)));
    let settings = settings.map(|folder| (SETTINGS_FOLDER.into(), folder.into()));
    ours.chain(settings).collect()
}

/// Where its person keeps the tool's settings, if they say another place in this terminal.
pub fn settings_folder() -> Option<PathBuf> {
    let said = std::env::var_os(SETTINGS_FOLDER).filter(|said| !said.is_empty());
    said.map(PathBuf::from)
}

/// Whether `program` is a version that we can start. **This starts it, outside every wall**, so
/// whoever asks has looked first that no agent can change it.
pub async fn version(tool: &dyn Tool, program: &Path, empty: &Empty) -> Result<Version> {
    let settings = settings_folder();
    let said = says(program, tool.version(), settings.as_deref(), empty).await?;
    tool.fits(&said)
}

/// How `program` is signed in, if it says so. Started as in [`version`].
pub async fn pays(
    tool: &dyn Tool,
    program: &Path,
    settings: Option<&Path>,
    empty: &Empty,
) -> Result<Option<Pays>> {
    let said = says(program, tool.signed_in(), settings, empty).await?;
    Ok(tool.reads_signed_in(&said))
}

/// What `program` says, started in `empty`, whatever it thinks of it.
pub async fn says(
    program: &Path,
    args: &[&str],
    settings: Option<&Path>,
    empty: &Empty,
) -> Result<String> {
    let asked = Command::new(program)
        .args(args)
        .env_clear()
        .envs(environment(settings))
        .current_dir(empty.path())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let said = timeout(PATIENCE, asked)
        .await
        .map_err(|_| anyhow!("{} doesn't answer.", program.display()))?
        .with_context(|| format!("Can't start {}", program.display()))?;
    Ok(String::from_utf8_lossy(&said.stdout).into_owned())
}

/// Whether this yapp-agent starts an AI on a person's own plan. Until its maker says yes in writing,
/// a release doesn't, unless it's built with `YAPP_AGENT_OWN_PLAN=yes`. This is that one switch, and
/// no other way depends on it.
pub fn own_plan_is_on() -> bool {
    is_on(option_env!("YAPP_AGENT_OWN_PLAN"), !cfg!(debug_assertions))
}

fn is_on(told: Option<&str>, release: bool) -> bool {
    match told {
        Some(told) => told == "yes",
        None => !release,
    }
}

/// Whether we may start `tool`, signed in like this.
pub fn may_start(tool: &dyn Tool, pays: Pays, own_plan: bool) -> Result<()> {
    let (name, key) = (tool.name(), tool.with_a_key());
    match pays {
        Pays::Key => Ok(()),
        Pays::Plan if own_plan => Ok(()),
        Pays::Plan => bail!(
            "{name} is signed in with your own plan here. This version of yapp-agent works with an \
             API key only: the maker hasn't said clearly yet that a plan may be used this way. To \
             use a key, run: {key}"
        ),
        Pays::Nobody => bail!("{name} isn't signed in here. To sign in with an API key: {key}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_starts_nothing_on_a_plan_until_its_told() {
        assert!(!is_on(None, true) && is_on(None, false));
        assert!(is_on(Some("yes"), true));
        for not in ["no", "", "1", "Yes"] {
            assert!(!is_on(Some(not), true) && !is_on(Some(not), false), "{not}");
        }
        let may = |pays, plan| may_start(&ClaudeCode, pays, plan);
        assert!(may(Pays::Key, false).is_ok() && may(Pays::Plan, true).is_ok());
        let why = may(Pays::Plan, false).unwrap_err().to_string();
        assert!(
            why.contains("your own plan") && why.contains("--console"),
            "{why}"
        );
        assert!(may(Pays::Nobody, true).is_err());
    }

    /// A tool takes settings from the folder it's started in, and from those above it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_tool_is_asked_where_nobody_else_can_put_settings() {
        let dir = tempfile::tempdir().unwrap();
        let agents = dir.path().canonicalize().unwrap().join("agents");
        let program = dir.path().join("tool");
        crate::made_up_program::makes_program(&program, "#!/bin/sh\npwd -P\nls -A\n");
        let empty = Empty::new(&agents).unwrap();
        let said = says(&program, &[], None, &empty).await.unwrap();
        // Its own folder, and nothing in it.
        assert_eq!(said, format!("{}\n", empty.path().display()));
        assert!(empty.path().starts_with(&agents), "{said}");
    }

    /// A kind that's new is nobody's to guess.
    #[test]
    fn how_claude_is_signed_in_is_read_and_not_guessed() {
        let reads = |method: &str| {
            let said = format!("{{\"loggedIn\": true, \"authMethod\": \"{method}\"}}");
            ClaudeCode.reads_signed_in(&said)
        };
        for key in ["api_key", "api_key_helper", "third_party"] {
            assert_eq!(reads(key), Some(Pays::Key), "{key}");
        }
        for plan in ["claude.ai", "oauth_token"] {
            assert_eq!(reads(plan), Some(Pays::Plan), "{plan}");
        }
        assert_eq!(reads("none"), Some(Pays::Nobody));
        assert_eq!(reads("something_new"), None);
        for said in ["", "Not logged in", "{}", "[]"] {
            assert_eq!(ClaudeCode.reads_signed_in(said), None, "{said}");
        }
    }
}
