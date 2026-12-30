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
/// What we call the second hook of a step, which tells its file.
pub const FILE: &str = "File";
/// Claude Code's hook for a console that's about to ask its person.
pub const ASKS: &str = "PermissionRequest";
/// Our tools for the AI: to show that the hook is there, to answer an order, and to say
/// something in between.
pub const HELLO: &str = "hello";
pub const REPLY: &str = "reply";
pub const SAY: &str = "say";
/// And those for the pages in Docs that its person let it into.
pub const READ_PAGE: &str = "read_page";
pub const EDIT_PAGE: &str = "edit_page";
pub const TAKE_TASK: &str = "take_task";
pub const PAGES: [&str; 3] = [READ_PAGE, EDIT_PAGE, TAKE_TASK];
/// And those to work with the other agent of the same owner: to ask it, to read what it asks or
/// answers, and to read what was said in the channel.
pub const ASK: &str = "ask";
pub const READ_REQUEST: &str = "read_request";
pub const READ_CHANNEL: &str = "read_channel";
pub const OURS: [&str; 9] = [
    HELLO,
    REPLY,
    SAY,
    READ_PAGE,
    EDIT_PAGE,
    TAKE_TASK,
    ASK,
    READ_REQUEST,
    READ_CHANNEL,
];
/// Claude Code's own tools that an agent has, and no other. Both `--tools` and the guard go
/// by it.
pub const TOOLS: [&str; 4] = ["Bash", "Read", "Edit", "Write"];
/// Where Claude asks its person, and the only mode the guard lets through.
pub const MODE: &str = "default";
/// How long the hook may take, in seconds. After it the step is refused.
const HOOK_SECONDS: u32 = 10;

/// The third line, on purpose: `--tools` leaves these out, and the guard refuses what isn't on
/// its list. They work on without the person, reach the web or the person's other sessions, so
/// they stay away also if one of the two gives way. A tool that isn't here is no gap.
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

/// The command that takes the console to another folder, and to the settings there.
const NO_LEAVING: &str = "Cd";

/// What's never written, at any depth: it steers tools later, outside the sandbox. Of `.git`
/// nothing at all: whoever writes any of it can have the person's next `git status` start a
/// program. So the agent doesn't commit.
pub const NO_FOLDERS: [&str; 12] = [
    ".git",
    ".github",
    ".claude",
    ".codex",
    ".agents",
    ".vscode",
    ".idea",
    ".cursor",
    ".zed",
    ".gemini",
    ".windsurf",
    ".husky",
];
pub const NO_FILES: [&str; 8] = [
    ".gitmodules",
    ".mcp.json",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "GEMINI.md",
    ".cursorrules",
    ".windsurfrules",
];

/// Files in the project that commonly hold secrets, at any depth. What the agent can't read it
/// can't tell. `.env.example` is there to be read, and neither list takes an exception, so the
/// patterns for the others leave out what begins with `ex`, in capitals too: a Mac takes both for
/// one.
const NO_READS: [&str; 32] = [
    ".env",
    "*.env",
    ".envrc",
    ".env.[a-df-zA-DF-Z0-9]*",
    ".env.e[a-wyzA-WYZ0-9]*",
    ".env-*",
    ".env_*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.p8",
    "*.ppk",
    "*.pfx",
    "*.jks",
    "*.keystore",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
    ".npmrc",
    ".pypirc",
    ".netrc",
    ".pgpass",
    ".git-credentials",
    ".htpasswd",
    "credentials.json",
    "*.tfvars",
    "*.tfvars.json",
    "*.tfstate",
    "*.tfstate.*",
];

/// Where this session's own socket is, and what proves that one who writes there belongs to it.
/// The sandbox shuts the socket and the session refuses what comes by it, so a command has no
/// use for them.
const NO_VARIABLES: [&str; 2] = [
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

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
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            look_for_bans(&path, found)?;
        }
    }
    Ok(())
}

/// The bans for the AI's file tools. A full path begins with two slashes here.
fn no_edits(project: &str) -> Vec<String> {
    let folders = NO_FOLDERS.iter().flat_map(|name| {
        // The entry itself too: a file or a link in its place would do as well.
        [(*name).to_owned(), format!("{name}/**")]
    });
    let names = folders.chain(NO_FILES.map(str::to_owned));
    let at_each = |name: String| {
        let top = format!("Edit(/{project}/{name})");
        [top, format!("Edit(/{project}/**/{name})")]
    };
    names.flat_map(at_each).collect()
}

/// The bans for commands. A full path begins with one slash here.
fn no_writes(project: &str, below: &Below) -> Result<Vec<String>> {
    let names = || NO_FOLDERS.into_iter().chain(NO_FILES);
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

/// The folders and files that the settings are about.
#[derive(Debug, Clone)]
pub struct Places<'a> {
    pub project: &'a Path,
    /// Where all agents have their tokens and settings.
    pub agents: &'a Path,
    /// Files with Claude Code's own sign-in and keys.
    pub sign_ins: &'a [PathBuf],
}

/// `claude.json` for the agent in a project, whose owner lets `runs` go without a question.
/// The hook says `secret` to be known. The only file it stands in besides is ours.
pub fn claude(at: &Places<'_>, runs: &[String], secret: &str, below: &Below) -> Result<Value> {
    let project = text(at.project)?;
    // With a path it's for each tool that writes, new files too. `Edit(*)` is for the tool Edit
    // alone, and then the console asks before it makes a file.
    let mut allow = vec![format!("Edit(/{project}/**)")];
    allow.extend(OURS.map(ours));
    allow.extend(runs.iter().map(|command| format!("Bash({command})")));
    let agents = text(at.agents)?;
    let sign_ins = at.sign_ins.iter().map(|file| text(file));
    let sign_ins = sign_ins.collect::<Result<Vec<_>>>()?;
    let mut deny: Vec<String> = NO_TOOLS.map(str::to_owned).into();
    deny.push(NO_LEAVING.to_owned());
    // The general block covers these as well. By name they stay shut if that changes.
    deny.push(format!("Read(/{agents}/**)"));
    deny.extend(sign_ins.iter().map(|file| format!("Read(/{file})")));
    deny.extend(no_edits(project));
    let anywhere = |name: &str| [format!("{project}/{name}"), format!("{project}/**/{name}")];
    let secrets: Vec<String> = NO_READS.into_iter().flat_map(anywhere).collect();
    deny.extend(secrets.iter().map(|file| format!("Read(/{file})")));
    let no_reads = [agents].into_iter().chain(sign_ins);
    // Its wildcards work for reading on Linux too.
    let no_reads: Vec<&str> = no_reads.chain(secrets.iter().map(String::as_str)).collect();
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
        "disableSkillShellExecution": true,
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
            // Each session has a socket where the person's others leave it messages, and a command
            // could put words into any of them. `allowUnixSockets` stays out: a list would add up
            // with others', and without one every socket is shut.
            "network": { "allowedDomains": [], "strictAllowlist": true,
                "allowAllUnixSockets": false },
            "credentials": { "envVars": NO_VARIABLES
                .map(|name| json!({ "name": name, "mode": "deny" })) },
            "filesystem": {
                "denyRead": no_reads,
                "denyWrite": no_writes(project, below)?,
            },
        },
        // A command left running in the background would outlive a Stop, and nobody would see it.
        "env": { "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS": "1" },
        "hooks": hooks(secret),
    }))
}

/// What Claude Code asks and tells us as it works. Of a step we hear the tool, and a file's path.
/// Never the command, what's in a file, or what came out.
fn hooks(secret: &str) -> Value {
    let hook = |event: &str, more: &[(&str, &str)]| {
        let mut input = json!({ "secret": secret, "event": event });
        for (name, value) in more {
            input[*name] = (*value).into();
        }
        json!({ "type": "mcp_tool", "server": SERVER, "tool": HOOK, "input": input,
            "timeout": HOOK_SECONDS })
    };
    let mut asks = hook(
        "PreToolUse",
        &[
            ("id", "${tool_use_id}"),
            ("tool", "${tool_name}"),
            ("mode", "${permission_mode}"),
            ("cwd", "${cwd}"),
        ],
    );
    // No answer from us is a no.
    asks["onFailure"] = "block".into();
    let id = ("id", "${tool_use_id}");
    // By itself: what a path that isn't there turns into, the docs don't say, and the hook
    // above has to work for a command too.
    let file = hook(FILE, &[id, ("file", "${tool_input.file_path}")]);
    let always = |hook: Value| json!([{ "hooks": [hook] }]);
    json!({
        "PreToolUse": [
            { "matcher": "*", "hooks": [asks] },
            { "matcher": "Read|Edit|Write", "hooks": [file] },
        ],
        "PermissionRequest": always(hook(ASKS, &[("tool", "${tool_name}")])),
        "PostToolUse": always(hook("PostToolUse", &[id])),
        "PostToolUseFailure": always(hook("PostToolUseFailure", &[id])),
        "PostToolBatch": always(hook("PostToolBatch", &[])),
        "UserPromptSubmit": always(hook("UserPromptSubmit", &[])),
        "Stop": always(hook("Stop", &[])),
        "StopFailure": always(hook("StopFailure", &[("error", "${error}")])),
        "Interrupt": always(hook("Interrupt", &[])),
    })
}

/// What Claude Code calls our `tool`.
pub fn ours(tool: &str) -> String {
    format!("mcp__{SERVER}__{tool}")
}

/// `mcp.json`: Claude Code starts `program`, which is us, for the agent in `own`.
pub fn servers(program: &Path, own: &Path) -> Result<Value> {
    servers_with(program, "mcp", own)
}

/// The same, with another `part` of us.
pub fn servers_with(program: &Path, part: &str, own: &Path) -> Result<Value> {
    let args = [part, "--agent", text(own)?];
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
    const AGENTS: &str = "/Users/mira/Library/Application Support/yapp-agent";
    const SIGN_INS: [&str; 2] = [
        "/Users/mira/.claude/.credentials.json",
        "/Users/mira/.claude.json",
    ];

    fn shop(below: &Below) -> Value {
        let runs = ["cargo test *".to_owned(), "cargo fmt".to_owned()];
        let sign_ins = SIGN_INS.map(PathBuf::from);
        let at = Places {
            project: Path::new(SHOP),
            agents: Path::new(AGENTS),
            sign_ins: &sign_ins,
        };
        claude(&at, &runs, "s3cret", below).unwrap()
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
        for folder in [
            ".git",
            ".github",
            ".claude",
            ".codex",
            ".agents",
            ".vscode",
            ".idea",
            ".cursor",
            ".zed",
            ".gemini",
            ".windsurf",
            ".husky",
        ] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                // What's in it, and the entry itself: a file, a link or another folder there
                // would do as well.
                for edit in [
                    format!("Edit(/{at}/{folder})"),
                    format!("Edit(/{at}/{folder}/**)"),
                ] {
                    assert!(edits.contains(&&*edit), "{edit}");
                }
                let write = format!("{at}/{folder}");
                assert!(writes.contains(&&*write), "{write}");
            }
        }
        for file in [
            ".gitmodules",
            ".mcp.json",
            "CLAUDE.md",
            "CLAUDE.local.md",
            "AGENTS.md",
            "GEMINI.md",
            ".cursorrules",
            ".windsurfrules",
        ] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                let (edit, write) = (format!("Edit(/{at}/{file})"), format!("{at}/{file}"));
                assert!(
                    edits.contains(&&*edit) && writes.contains(&&*write),
                    "{write}"
                );
            }
        }
    }

    /// By name, whatever the general block outside the project does: commands and file tools.
    #[test]
    fn the_agents_folder_and_the_sign_in_are_never_read() {
        let settings = shop(&Below::Anywhere);
        let reads = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
        assert_eq!(reads[..3], [&[AGENTS][..], &SIGN_INS[..]].concat());
        let deny = strings(&settings["permissions"]["deny"]);
        assert!(deny.contains(&&*format!("Read(/{AGENTS}/**)")), "{deny:#?}");
        for file in SIGN_INS {
            assert!(deny.contains(&&*format!("Read(/{file})")), "{deny:#?}");
        }
    }

    /// For the file tools and for commands. What the agent can't read it can't tell.
    #[test]
    fn secrets_in_the_project_are_never_read() {
        let settings = shop(&Below::Anywhere);
        let reads = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
        let deny = strings(&settings["permissions"]["deny"]);
        for name in [
            ".env",
            "*.env",
            ".envrc",
            "*.pem",
            "*.key",
            "*.p12",
            "*.p8",
            "*.ppk",
            ".env-*",
            ".env_*",
            "credentials.json",
            "*.tfvars",
            "*.tfvars.json",
            "*.tfstate",
            "*.tfstate.*",
            "id_rsa",
            "id_ed25519",
            ".npmrc",
            ".pypirc",
            ".netrc",
            ".git-credentials",
        ] {
            for at in [SHOP.to_owned(), format!("{SHOP}/**")] {
                let (read, rule) = (format!("{at}/{name}"), format!("Read(/{at}/{name})"));
                assert!(reads.contains(&&*read) && deny.contains(&&*rule), "{read}");
            }
        }
        // The one that's there to be read. Neither list can make an exception.
        let env = |name: &&&str| name.contains("/.env.");
        for pattern in reads.iter().filter(env) {
            let after = pattern.rsplit_once("/.env.").unwrap().1;
            assert!(
                matches!(after, "[a-df-zA-DF-Z0-9]*" | "e[a-wyzA-WYZ0-9]*"),
                "{after}"
            );
        }
        assert_eq!(reads.iter().filter(env).count(), 4);
    }

    /// `/cd` would take another folder's settings and hooks in. Skills could run a command of
    /// their own while they're read.
    #[test]
    fn the_console_stays_in_its_folder() {
        let settings = shop(&Below::Anywhere);
        assert!(strings(&settings["permissions"]["deny"]).contains(&"Cd"));
        assert_eq!(settings["disableSkillShellExecution"], true);
        let hook = &settings["hooks"]["PreToolUse"][0]["hooks"][0];
        assert_eq!(hook["input"]["cwd"], "${cwd}");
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
        let at = Places {
            project,
            agents: Path::new(AGENTS),
            sign_ins: &[],
        };
        let settings = claude(&at, &[], "s", &Below::Each(found)).unwrap();
        let writes = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
        assert!(
            !writes.iter().any(|write| write.contains('*')),
            "{writes:#?}"
        );
        let full = |name: &str| project.join(name).to_str().unwrap().to_owned();
        for name in [
            ".github",
            ".git",
            "CLAUDE.md",
            "a/.github",
            "a/b/.git",
            "a/b/AGENTS.md",
            "deep/er/.claude",
        ] {
            let there = writes.iter().filter(|write| **write == full(name)).count();
            assert_eq!(there, 1, "{name}: {writes:#?}");
        }
        assert!(!writes.contains(&&*full("src/main.rs")));
    }
}
