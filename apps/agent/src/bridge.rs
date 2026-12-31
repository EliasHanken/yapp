//! The bridge between ACP and Claude Code, which the makers of the protocol publish: it's fetched
//! once, at one version, and needs Node.js.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use tokio::process::Command;
use tokio::time::timeout;

use crate::empty::Empty;
use crate::own::{Kind, Own};
use crate::{config, folder, tool};

/// The one we read and know. Another may do other things by itself.
pub const VERSION: &str = "0.120.1";
const NAME: &str = "claude-agent-acp";
/// What's told of it before the yes.
pub const WHAT: &str = "claude-agent-acp 0.120.1 and the four packages it needs, 22 MB, from \
    registry.npmjs.org. It's what lets YAPP speak to Claude Code. Each has to be the one that this \
    yapp-agent knows";
/// It and all it needs, each at one version with its checksum. Without what npm calls optional, which
/// is another whole Claude Code, and peers, which it only takes types from. Made by
/// `npm install --package-lock-only --ignore-scripts --legacy-peer-deps`.
const PACKAGE: &str = include_str!("../bridge/package.json");
const LOCK: &str = include_str!("../bridge/package-lock.json");
const NODE: &str = "node";
const NPM: &str = "npm";
/// The lowest that the bridge runs on.
const LOWEST_NODE: u32 = 22;
const FETCHES: Duration = Duration::from_mins(5);

/// Node.js on this computer, which runs the bridge, and its npm, which fetches it.
#[derive(Debug, Clone)]
pub struct Node {
    node: PathBuf,
    npm: PathBuf,
}

impl Node {
    /// Those that a terminal with this `path` starts.
    pub fn find(path: &OsStr) -> Result<Node> {
        let find = |name: &str| {
            let folders = std::env::split_paths(path).filter(|folder| folder.is_absolute());
            let mut files = folders.map(|folder| folder.join(name));
            files.find(|file| file.is_file()).with_context(|| {
                format!(
                    "This needs Node.js {LOWEST_NODE} or newer, and {name} isn't here, or not on \
                     the PATH. Get it from https://nodejs.org"
                )
            })
        };
        Ok(Node {
            node: find(NODE)?,
            npm: find(NPM)?,
        })
    }

    /// Whether whoever works in `folder`, and every agent in `agents`, can change neither.
    pub fn is_outside(&self, folder: &Path, agents: &Path) -> Result<()> {
        let folders = config::folders(agents)?;
        for folder in folders.iter().map(PathBuf::as_path).chain([folder]) {
            folder::is_outside(&self.node, folder)?;
            folder::is_outside(&self.npm, folder)?;
        }
        Ok(())
    }

    /// Whether the bridge runs on it. This starts it.
    pub async fn check(&self, empty: &Empty) -> Result<()> {
        let said = tool::says(&self.node, &["--version"], None, empty).await?;
        let major = said.trim().trim_start_matches('v').split('.').next();
        let major = major.and_then(|major| major.parse::<u32>().ok());
        if major.is_none_or(|major| major < LOWEST_NODE) {
            bail!(
                "This needs Node.js {LOWEST_NODE} or newer, and here is {}. Get it from \
                 https://nodejs.org",
                said.trim()
            );
        }
        Ok(())
    }
}

/// Where the bridge lies, for all agents of this person: no agent can write there.
fn place(agents: &Path) -> PathBuf {
    agents.join(".bridge").join(VERSION)
}

fn script(place: &Path) -> PathBuf {
    let its = place.join("node_modules/@agentclientprotocol").join(NAME);
    its.join("dist/index.js")
}

/// Whether the one we know is here, with just what we know it to need.
pub fn is_here(agents: &Path) -> bool {
    let place = place(agents);
    let lock = std::fs::read_to_string(place.join("package-lock.json"));
    lock.is_ok_and(|lock| lock == LOCK) && script(&place).is_file()
}

/// Fetch it, **only after its person said yes.** npm compares each package with its checksum, and
/// runs none of their scripts. All of it is there in the end, or nothing.
pub async fn fetch(agents: &Path, with: &Node) -> Result<()> {
    let (new, place) = (Empty::new(agents)?, place(agents));
    let into = Own::at(new.path().to_owned());
    into.put(&new.path().join("package.json"), PACKAGE, Kind::Kept)?;
    into.put(&new.path().join("package-lock.json"), LOCK, Kind::Kept)?;
    let cache = new.path().join(".cache");
    let mut npm = Command::new(&with.npm);
    npm.args([
        "ci",
        "--ignore-scripts",
        "--omit=optional",
        "--legacy-peer-deps",
    ])
    .args([
        "--no-audit",
        "--no-fund",
        "--registry=https://registry.npmjs.org/",
    ])
    .arg("--cache")
    .arg(&cache)
    .env_clear()
    .envs(tool::environment(None))
    // Its person's own settings for npm can name another registry, or hold a key for one.
    .env("npm_config_userconfig", new.path().join("none"))
    .env("npm_config_globalconfig", new.path().join("none-either"))
    .current_dir(new.path())
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    let ran = timeout(FETCHES, npm.output()).await;
    let ran = ran.map_err(|_| anyhow!("npm took too long to fetch {NAME}"))?;
    let ran = ran.with_context(|| format!("Can't start {}", with.npm.display()))?;
    if !ran.status.success() || !script(new.path()).is_file() {
        let why = String::from_utf8_lossy(&ran.stderr);
        let why = why.lines().find(|line| !line.trim().is_empty());
        bail!(
            "npm couldn't fetch {NAME}: {}",
            why.unwrap_or("it didn't say why")
        );
    }
    let moves = || {
        let _ = std::fs::remove_dir_all(&cache);
        if place.exists() {
            std::fs::remove_dir_all(&place)?;
        }
        std::fs::create_dir_all(agents.join(".bridge"))?;
        std::fs::rename(new.path(), &place)
    };
    moves().with_context(|| format!("Can't write in {}", place.display()))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// What's fetched is this and nothing newer.
    #[test]
    fn each_package_has_one_place_one_version_and_a_checksum() {
        let lock: Value = serde_json::from_str(LOCK).unwrap();
        let package: Value = serde_json::from_str(PACKAGE).unwrap();
        let its = format!("@agentclientprotocol/{NAME}");
        assert_eq!(package["dependencies"], json!({ its.as_str(): VERSION }));
        let all = lock["packages"].as_object().unwrap();
        assert_eq!(all[&format!("node_modules/{its}")]["version"], VERSION);
        assert!(WHAT.contains(VERSION));
        let fetched = all
            .iter()
            .filter(|(name, one)| !name.is_empty() && one["optional"] != true);
        let mut names: Vec<_> = fetched.map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "node_modules/@agentclientprotocol/claude-agent-acp",
                "node_modules/@agentclientprotocol/sdk",
                "node_modules/@anthropic-ai/claude-agent-sdk",
                "node_modules/diff",
                "node_modules/zod",
            ]
        );
        for (name, one) in all.iter().filter(|(name, _)| !name.is_empty()) {
            let begins = |what: &str, with: &str| one[what].as_str().unwrap().starts_with(with);
            assert!(begins("integrity", "sha512-"), "{name}");
            assert!(begins("resolved", "https://registry.npmjs.org/"), "{name}");
            assert!(one["hasInstallScript"].is_null(), "{name}");
        }
    }
}
