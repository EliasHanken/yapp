//! What Claude Code is told: `claude.json`, its settings, and `mcp.json`, the one server it
//! gets. They lie beside the token, where the agent can't read or change them. Why each line
//! is there: docs/plans/2026-12-29-agents-console.md, "How the console is started".

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};

/// What we're called in `mcp.json`. Our tools are `mcp__yapp__…` by it.
pub const SERVER: &str = "yapp";
/// The tool for Claude Code's own hooks.
pub const HOOK: &str = "hook";
/// Claude Code's own tools that an agent has, and no other. Both `--tools` and the guard go
/// by it.
pub const TOOLS: [&str; 4] = ["Bash", "Read", "Edit", "Write"];
/// Where Claude asks its person, and the only mode the guard lets through.
pub const MODE: &str = "default";
/// How long the hook may take, in seconds. After it the step is refused.
const HOOK_SECONDS: u32 = 10;

/// Tools that `--tools` leaves out already, named once more: they work on without the
/// person, reach the web or the person's other sessions.
const NO_TOOLS: [&str; 14] = [
    "SendMessage",
    "ListAgents",
    "WebFetch",
    "WebSearch",
    "Agent",
    "Monitor",
    "CronCreate",
    "ScheduleWakeup",
    "RemoteTrigger",
    "PushNotification",
    "SendUserFile",
    "Artifact",
    "Skill",
    "Workflow",
];

/// What's never written, at any depth: it steers tools later, outside the sandbox.
const NO_FOLDERS: [&str; 4] = [".github", ".claude", ".vscode", ".idea"];
const NO_FILES: [&str; 4] = [".mcp.json", "CLAUDE.md", "CLAUDE.local.md", "AGENTS.md"];
/// Of git's folder these two, for commands: without the rest git itself would stop.
const NO_GIT: [&str; 2] = [".git/hooks", ".git/config"];

/// How the bans for commands reach what's further down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Below {
    /// `**` in the middle of a path works: macOS.
    Anywhere,
    /// It doesn't, on Linux: each path that's there now. One made later isn't covered.
    Each(Vec<PathBuf>),
}

impl Below {
    /// For `project` on this computer.
    pub fn here(project: &Path) -> Result<Below> {
        if cfg!(target_os = "macos") {
            return Ok(Below::Anywhere);
        }
        let mut found = Vec::new();
        look_for_bans(project, &mut found)?;
        found.sort();
        Ok(Below::Each(found))
    }
}

/// Every path in `folder` that's never written. It follows no links: what they lead to is
/// outside, or found on its own.
fn look_for_bans(folder: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        // A command can't go in there either.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", folder.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("Can't read {}", folder.display()))?;
        let (name, path) = (entry.file_name(), entry.path());
        let name = name.to_string_lossy();
        if NO_FOLDERS.contains(&&*name) || NO_FILES.contains(&&*name) {
            found.push(path);
        } else if name == ".git" {
            found.extend(NO_GIT.map(|part| folder.join(part)));
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            look_for_bans(&path, found)?;
        }
    }
    Ok(())
}

/// The bans for the AI's file tools. A full path begins with two slashes here.
fn no_edits(project: &str) -> Vec<String> {
    let folders = [".git"].into_iter().chain(NO_FOLDERS);
    let folders = folders.map(|name| format!("{name}/**"));
    let names = folders.chain(NO_FILES.map(str::to_owned));
    names
        .flat_map(|name| {
            [
                format!("Edit(/{project}/{name})"),
                format!("Edit(/{project}/**/{name})"),
            ]
        })
        .collect()
}

/// The bans for commands. A full path begins with one slash here.
fn no_writes(project: &str, below: &Below) -> Result<Vec<String>> {
    let names = || NO_GIT.into_iter().chain(NO_FOLDERS).chain(NO_FILES);
    let mut all: Vec<String> = names().map(|name| format!("{project}/{name}")).collect();
    match below {
        Below::Anywhere => all.extend(names().map(|name| format!("{project}/**/{name}"))),
        Below::Each(found) => {
            for path in found {
                let path = text(path)?;
                if !all.iter().any(|there| there == path) {
                    all.push(path.to_owned());
                }
            }
        }
    }
    Ok(all)
}

fn text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("{} has a name that isn't text.", path.display()))
}

/// `claude.json` for the agent in `project`, whose owner lets `runs` go without a question.
/// The hook says `secret` to be known. The only file it stands in besides is ours.
pub fn claude(project: &Path, runs: &[String], secret: &str, below: &Below) -> Result<Value> {
    let project = text(project)?;
    let mut allow = vec!["Edit(*)".to_owned()];
    allow.extend(runs.iter().map(|command| format!("Bash({command})")));
    let mut deny: Vec<String> = NO_TOOLS.map(str::to_owned).into();
    deny.extend(no_edits(project));
    Ok(json!({
        "disableAutoMode": "disable",
        "disableAllHooks": false,
        "crossSessionInbound": "refuse",
        "enableArtifact": false,
        "disableClaudeAiConnectors": true,
        "autoMemoryEnabled": false,
        "disableRemoteControl": true,
        "disableAgentView": true,
        "disableWorkflows": true,
        "permissions": {
            "defaultMode": MODE,
            "disableBypassPermissionsMode": "disable",
            "blockReadsOutsideWorkingDirectories": true,
            "blockWritesOutsideWorkingDirectories": true,
            "allow": allow,
            "deny": deny,
        },
        "sandbox": {
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false,
            "autoAllowBashIfSandboxed": false,
            "network": { "allowedDomains": [], "strictAllowlist": true },
            "filesystem": { "denyWrite": no_writes(project, below)? },
        },
        "hooks": { "PreToolUse": [{
            "matcher": "*",
            "hooks": [{
                "type": "mcp_tool",
                "server": SERVER,
                "tool": HOOK,
                "input": {
                    "secret": secret,
                    "event": "PreToolUse",
                    "tool": "${tool_name}",
                    "mode": "${permission_mode}",
                },
                "timeout": HOOK_SECONDS,
                // No answer from us is a no.
                "onFailure": "block",
            }],
        }] },
    }))
}

/// `mcp.json`: Claude Code starts `program`, which is us, for the agent in `own`.
pub fn servers(program: &Path, own: &Path) -> Result<Value> {
    let args = ["mcp", "--agent", text(own)?];
    Ok(json!({ "mcpServers": { SERVER: {
        "command": text(program)?,
        "args": args,
        "alwaysLoad": true,
    } } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = "/Users/mira/agents/shop";

    fn shop(below: &Below) -> Value {
        let runs = ["cargo test *".to_owned(), "cargo fmt".to_owned()];
        claude(Path::new(SHOP), &runs, "s3cret", below).unwrap()
    }

    /// Whole, so that no line goes, comes or changes unseen.
    #[test]
    fn the_settings_are_written_like_this() {
        let like_this: Value = serde_json::from_str(include_str!("settings/shop.json")).unwrap();
        let written = shop(&Below::Anywhere);
        let pretty = serde_json::to_string_pretty(&written).unwrap();
        assert_eq!(written, like_this, "{pretty}");
    }

    #[test]
    fn it_gets_one_server_and_that_is_us() {
        let own = Path::new("/Users/mira/Library/Application Support/yapp-agent/atlas");
        let servers = servers(Path::new("/opt/yapp/yapp-agent"), own).unwrap();
        let ours = json!({ "mcpServers": { "yapp": {
            "command": "/opt/yapp/yapp-agent",
            "args": ["mcp", "--agent", own.to_str().unwrap()],
            "alwaysLoad": true,
        } } });
        assert_eq!(servers, ours);
    }

    fn strings(list: &Value) -> Vec<&str> {
        let list = list.as_array().unwrap();
        list.iter().map(|one| one.as_str().unwrap()).collect()
    }

    /// For the file tools and for commands, at the top and further down, with full paths.
    #[test]
    fn every_name_is_banned_in_both_lists() {
        let settings = shop(&Below::Anywhere);
        let edits = strings(&settings["permissions"]["deny"]);
        let writes = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
        for folder in [".github", ".claude", ".vscode", ".idea", ".git"] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                let edit = format!("Edit(/{at}/{folder}/**)");
                assert!(edits.contains(&&*edit), "{edit}");
                if folder != ".git" {
                    let write = format!("{at}/{folder}");
                    assert!(writes.contains(&&*write), "{write}");
                }
            }
        }
        for file in [".mcp.json", "CLAUDE.md", "CLAUDE.local.md", "AGENTS.md"] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                let (edit, write) = (format!("Edit(/{at}/{file})"), format!("{at}/{file}"));
                assert!(
                    edits.contains(&&*edit) && writes.contains(&&*write),
                    "{write}"
                );
            }
        }
        for part in [".git/hooks", ".git/config"] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                assert!(writes.contains(&&*format!("{at}/{part}")), "{part}");
            }
        }
        assert!(!writes.iter().any(|write| write.ends_with("/.git")));
    }

    /// `**` in the middle means nothing there, and nobody would be told.
    #[cfg(unix)]
    #[test]
    fn on_linux_each_that_is_there_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        for folder in ["a/.github/x", "a/b/.git", ".git", "deep/er/.claude", "src"] {
            fs::create_dir_all(project.join(folder)).unwrap();
        }
        for file in ["CLAUDE.md", "a/b/AGENTS.md", "src/main.rs"] {
            fs::write(project.join(file), "").unwrap();
        }
        let mut found = Vec::new();
        look_for_bans(project, &mut found).unwrap();
        let settings = claude(project, &[], "s", &Below::Each(found)).unwrap();
        let writes = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
        assert!(
            !writes.iter().any(|write| write.contains('*')),
            "{writes:#?}"
        );
        let full = |name: &str| project.join(name).to_str().unwrap().to_owned();
        for name in [
            ".github",
            ".git/hooks",
            "CLAUDE.md",
            "a/.github",
            "a/b/.git/config",
            "a/b/AGENTS.md",
            "deep/er/.claude",
        ] {
            let there = writes.iter().filter(|write| **write == full(name)).count();
            assert_eq!(there, 1, "{name}: {writes:#?}");
        }
        assert!(!writes.contains(&&*full("src/main.rs")));
    }
}
