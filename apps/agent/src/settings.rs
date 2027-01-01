//! What Claude Code is told: `claude.json`, its settings, and `mcp.json`, the one server it
//! gets. They lie beside the token, where the agent can't read or change them. Why each line
//! is there: docs/plans/2026-12-29-agents-console.md, "How the console is started".

mod builder;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};

use crate::list;
pub use builder::{GIT_STEERS, NOTES, Opens, and_one_without_git, builder};

/// What we're called in `mcp.json`. Our tools are `mcp__yapp__…` by it.
pub const SERVER: &str = "yapp";
/// The tool for Claude Code's own hooks.
pub const HOOK: &str = "hook";
/// What we call the second hook of a step, which tells its file.
pub const FILE: &str = "File";
/// And the one that tells of a command: whether it's for the background, and in Auto what it is.
pub const COMMAND: &str = "Command";
/// What Claude Code puts in here for our hook: whether a command is for the background.
pub const BACKGROUND: &str = "${tool_input.run_in_background}";
/// And whether it's to run outside the sandbox.
pub const OUTSIDE: &str = "${tool_input.dangerouslyDisableSandbox}";
/// Claude Code's hook for a step that Auto stopped.
pub const STOPPED: &str = "PermissionDenied";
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
pub const MAKE_PAGE: &str = "make_page";
pub const ADD_PICTURE: &str = "add_picture";
pub const PAGES: [&str; 5] = [READ_PAGE, EDIT_PAGE, TAKE_TASK, MAKE_PAGE, ADD_PICTURE];
/// Says how a job stands. The program writes it down, in the page of that job.
pub const SHOW: &str = "show";
/// And those to work with the other agent of the same owner: to ask it, to read what it asks or
/// answers, and to read what was said in the channel.
pub const ASK: &str = "ask";
pub const READ_REQUEST: &str = "read_request";
pub const READ_CHANNEL: &str = "read_channel";
/// Puts a chart, a list or test results under its next answer.
pub const ADD_TO_ANSWER: &str = "add_to_answer";
pub const OURS: [&str; 13] = [
    HELLO,
    REPLY,
    SAY,
    READ_PAGE,
    EDIT_PAGE,
    TAKE_TASK,
    MAKE_PAGE,
    ADD_PICTURE,
    SHOW,
    ASK,
    READ_REQUEST,
    READ_CHANNEL,
    ADD_TO_ANSWER,
];
/// Of ours, what the console asks its person about as it does about a command: a page that they
/// didn't choose a place for. The page of a job is made where they did. In Auto our hook asks once
/// another agent's words may be behind it.
pub const ASKED_ABOUT: [&str; 1] = [MAKE_PAGE];
/// Those that only an agent has that we start ourselves ([`crate::tools`]): its promise, where it
/// is, something to look at, and the result.
pub const BEGIN: &str = "begin";
pub const NOW: &str = "now";
pub const READY: &str = "ready";
pub const FINISH: &str = "finish";
pub const MORE: [&str; 4] = [BEGIN, NOW, READY, FINISH];
/// Claude Code's own tools that an agent has, and no other. Both `--tools` and the guard go
/// by it.
pub const TOOLS: [&str; 4] = ["Bash", "Read", "Edit", "Write"];
/// Where Claude asks its person: the only mode the guard lets through, but for [`AUTO`].
pub const MODE: &str = "default";
/// Where a second AI looks at each command in the person's place. Only in a console that its
/// person started for it.
pub const AUTO: &str = "auto";
/// What a person is asked about in Auto too. **No wall:** a command written another way goes by
/// it. What holds is that there's no sign-in to push with and no network.
const ASK_IN_AUTO: [&str; 3] = ["Bash(git push)", "Bash(git push *)", "Bash(gh *)"];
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
/// one. These are what a project reads to run, and a Builder may.
pub const ENVIRONMENT: [&str; 7] = [
    ".env",
    "*.env",
    ".envrc",
    ".env.[a-df-zA-DF-Z0-9]*",
    ".env.e[a-wyzA-WYZ0-9]*",
    ".env-*",
    ".env_*",
];
/// And these are for signing, for signing in, or a whole infrastructure's: no level reads them.
pub const KEYS: [&str; 25] = [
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

/// A Mac's terminals: that of a command's session, and each by its name, the old ones too. They're
/// its person's, to read and to write in.
const TERMINALS: [&str; 9] = [
    "/dev/tty",
    "/dev/ttys*",
    "/dev/ttyp*",
    "/dev/ttyq*",
    "/dev/ttyr*",
    "/dev/ttyt*",
    "/dev/ttyu*",
    "/dev/ttyv*",
    "/dev/ttyw*",
];

fn terminals(below: &Below) -> &'static [&'static str] {
    match below {
        Below::Anywhere => &TERMINALS,
        Below::Each(_) => &[],
    }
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
    all.extend(terminals(below).iter().map(|&name| name.to_owned()));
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

/// What one level shuts and another may open, as Claude Code takes it.
struct Shut {
    tools: Vec<&'static str>,
    /// Rules for the AI's file tools, for what they never write.
    edits: Vec<String>,
    /// Paths that no command writes.
    writes: Vec<String>,
    /// Paths that neither reads.
    secrets: Vec<String>,
}

/// Each of `names` in `project`, at the top and at any depth.
fn anywhere(project: &str, names: &[&str]) -> Vec<String> {
    let both = |name: &&str| [format!("{project}/{name}"), format!("{project}/**/{name}")];
    names.iter().flat_map(both).collect()
}

/// `claude.json` for the agent in a project, whose owner lets `runs` go without a question.
/// The hook says `secret` to be known. The only file it stands in besides is ours.
pub fn claude(at: &Places<'_>, runs: &[String], secret: &str, below: &Below) -> Result<Value> {
    let project = text(at.project)?;
    let shut = Shut {
        tools: NO_TOOLS.into(),
        edits: no_edits(project),
        writes: no_writes(project, below)?,
        secrets: anywhere(project, &[&ENVIRONMENT[..], &KEYS].concat()),
    };
    walls(at, runs, secret, below, shut)
}

fn walls(
    at: &Places<'_>,
    runs: &[String],
    secret: &str,
    below: &Below,
    shut: Shut,
) -> Result<Value> {
    let project = text(at.project)?;
    // With a path it's for each tool that writes, new files too. `Edit(*)` is for the tool Edit
    // alone, and then the console asks before it makes a file.
    let mut allow = vec![format!("Edit(/{project}/**)")];
    let unasked = OURS.into_iter().filter(|tool| !ASKED_ABOUT.contains(tool));
    allow.extend(unasked.map(ours));
    allow.extend(runs.iter().map(|command| format!("Bash({command})")));
    let agents = text(at.agents)?;
    let sign_ins = at.sign_ins.iter().map(|file| text(file));
    let sign_ins = sign_ins.collect::<Result<Vec<_>>>()?;
    let Shut {
        tools,
        edits,
        writes,
        secrets,
    } = shut;
    let mut deny: Vec<String> = tools.into_iter().map(str::to_owned).collect();
    deny.push(NO_LEAVING.to_owned());
    // The general block covers these as well. By name they stay shut if that changes.
    deny.push(format!("Read(/{agents}/**)"));
    deny.extend(sign_ins.iter().map(|file| format!("Read(/{file})")));
    deny.extend(edits);
    deny.extend(secrets.iter().map(|file| format!("Read(/{file})")));
    let no_reads = [agents].into_iter().chain(sign_ins);
    // Its wildcards work for reading on Linux too.
    let no_reads = no_reads.chain(secrets.iter().map(String::as_str));
    let no_reads: Vec<&str> = no_reads.chain(terminals(below).iter().copied()).collect();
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
                "denyWrite": writes,
            },
        },
        // A command left running in the background would outlive a Stop, and nobody would see it.
        "env": { "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS": "1" },
        "hooks": hooks(secret, false),
    }))
}

/// The same settings for a console in Auto. All the rest in them, each wall too, stays as it was
/// tried.
pub fn for_auto(mut settings: Value, secret: &str) -> Value {
    if let Some(all) = settings.as_object_mut() {
        all.remove("disableAutoMode");
    }
    settings["permissions"]["defaultMode"] = AUTO.into();
    settings["permissions"]["ask"] = json!(ASK_IN_AUTO);
    // A command on the owner's list is looked at too.
    settings["autoMode"] = json!({ "classifyAllShell": true });
    settings["hooks"] = hooks(secret, true);
    settings
}

/// Names without a dot that [Claude Code protects](https://code.claude.com/docs/en/permission-modes#protected-paths).
const STEER: [&str; 7] = [
    "lefthook.yml",
    "lefthook.yaml",
    "bunfig.toml",
    "gradle-wrapper.properties",
    "maven-wrapper.properties",
    "pyrightconfig.json",
    "remote-settings.json",
];

/// Whether a file at `path` in the project may steer a tool. A console started in "Ask me" asks
/// before it's written, and in Auto Claude Code decides that alone. Every name with a dot in front
/// counts, more than Claude Code's own list: that can grow without us. So does one that isn't plain
/// ASCII.
pub fn may_steer(path: &Path) -> bool {
    path.components().any(|part| {
        let part = part.as_os_str().to_string_lossy();
        // A disk may take one letter for another, and only a Mac's knows which.
        !part.is_ascii()
            || part.starts_with('.')
            || STEER.iter().any(|name| part.eq_ignore_ascii_case(name))
    })
}

/// Whether `command` is on the owner's list, by the strict rule: the words of an entry exactly,
/// and where it ends in `*`, more plain words. A full path or another folder's in those asks, and
/// so does a flag that names other settings.
pub fn is_listed(command: &str, runs: &[String]) -> bool {
    let sets = |word: &str| {
        word.starts_with('/')
            || word.contains("=/")
            || word.contains("..")
            || word.starts_with("--config")
    };
    runs.iter().any(|entry| match entry.strip_suffix(" *") {
        Some(named) => command.strip_prefix(named).is_some_and(|more| {
            more.is_empty()
                || more.strip_prefix(' ').is_some_and(|more| {
                    // The same signs as an entry, and no star.
                    list::check(more).is_ok() && !more.contains('*') && !more.split(' ').any(sets)
                })
        }),
        None => command == entry,
    })
}

/// As Claude Code fills it in.
pub const ITS_COMMAND: &str = "${tool_input.command}";

/// What Claude Code asks and tells us as it works. Of a step we hear the tool, and a file's path.
/// Never what's in a file, or what came out. The command only in Auto, where our hook asks about it
/// and not Claude Code, and with [`tell_the_command`].
fn hooks(secret: &str, auto: bool) -> Value {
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
    let mut file = hook(FILE, &[id, ("file", "${tool_input.file_path}")]);
    let background = ("background", BACKGROUND);
    let mut command = hook(COMMAND, &[id, background]);
    command["onFailure"] = "block".into();
    if auto {
        command["input"]["command"] = ITS_COMMAND.into();
        command["input"]["cwd"] = "${cwd}".into();
        // Here this one asks too, so without its answer nothing is written.
        file["input"]["tool"] = "${tool_name}".into();
        file["onFailure"] = "block".into();
    }
    // It doesn't say which step it's about, but the command does.
    let mut question = hook(ASKS, &[("tool", "${tool_name}")]);
    if auto {
        question["input"]["command"] = "${tool_input.command}".into();
    }
    let always = |hook: Value| json!([{ "hooks": [hook] }]);
    let mut all = json!({
        "PreToolUse": [
            { "matcher": "*", "hooks": [asks] },
            { "matcher": "Read|Edit|Write", "hooks": [file] },
            { "matcher": "Bash", "hooks": [command] },
        ],
        "PermissionRequest": always(question),
        "PostToolUse": always(hook("PostToolUse", &[id])),
        "PostToolUseFailure": always(hook("PostToolUseFailure", &[id])),
        "PostToolBatch": always(hook("PostToolBatch", &[])),
        "UserPromptSubmit": always(hook("UserPromptSubmit", &[])),
        "Stop": always(hook("Stop", &[])),
        "StopFailure": always(hook("StopFailure", &[("error", "${error}")])),
        "Interrupt": always(hook("Interrupt", &[])),
    });
    if auto {
        // Its reason stays out: we've words of our own for it.
        all[STOPPED] = always(hook(STOPPED, &[id]));
    }
    all
}

/// Our hook hears each command as well, in the settings of an agent that we start ourselves: one that's
/// too long to be shown is refused with the reason, which a no to Claude Code's question can't have. And where the shell
/// is, since what a command does hangs on that.
pub fn tell_the_command(settings: &mut Value) {
    let hook = settings.pointer_mut("/hooks/PreToolUse/2/hooks/0/input");
    if let Some(input) = hook {
        input["command"] = ITS_COMMAND.into();
        input["cwd"] = "${cwd}".into();
    }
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

    pub(super) const SHOP: &str = "/Users/mira/agents/shop";
    pub(super) const AGENTS: &str = "/Users/mira/Library/Application Support/yapp-agent";
    pub(super) const SIGN_INS: [&str; 2] = [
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
    fn the_command_is_told_to_the_hook_for_commands() {
        let mut settings = shop(&Below::Anywhere);
        tell_the_command(&mut settings);
        let hook = &settings["hooks"]["PreToolUse"][2];
        assert_eq!(hook["matcher"], "Bash");
        let input = &hook["hooks"][0]["input"];
        assert_eq!(
            (&input["event"], &input["command"]),
            (&json!(COMMAND), &json!(ITS_COMMAND))
        );
    }

    /// Taken back what's named here, it's the same as without.
    #[test]
    fn auto_opens_no_wall() {
        let asks = shop(&Below::Anywhere);
        let mut auto = for_auto(asks.clone(), "s3cret");
        assert_eq!(auto["autoMode"], json!({ "classifyAllShell": true }));
        assert_eq!(auto["permissions"]["defaultMode"], "auto");
        let ask = strings(&auto["permissions"]["ask"]).join(" ");
        assert!(ask.contains("git push") && ask.contains("gh *"), "{ask}");
        let tells = &auto["hooks"]["PermissionDenied"][0]["hooks"][0]["input"];
        assert!(!tells.to_string().contains("reason"), "{tells}");
        let command = &mut auto["hooks"]["PreToolUse"][2]["hooks"][0]["input"];
        assert_eq!(command["command"], "${tool_input.command}");
        assert_eq!(command["cwd"], "${cwd}");
        for more in ["command", "cwd"] {
            command.as_object_mut().unwrap().remove(more);
        }
        let asks_for = &mut auto["hooks"]["PermissionRequest"][0]["hooks"][0]["input"];
        assert_eq!(asks_for["command"], "${tool_input.command}");
        asks_for.as_object_mut().unwrap().remove("command");
        let file = &mut auto["hooks"]["PreToolUse"][1]["hooks"][0];
        assert_eq!(file["input"]["tool"], "${tool_name}");
        assert_eq!(file["onFailure"], "block");
        file["input"].as_object_mut().unwrap().remove("tool");
        file.as_object_mut().unwrap().remove("onFailure");
        auto["hooks"]
            .as_object_mut()
            .unwrap()
            .remove("PermissionDenied");
        auto.as_object_mut().unwrap().remove("autoMode");
        auto["disableAutoMode"] = "disable".into();
        auto["permissions"]["defaultMode"] = "default".into();
        auto["permissions"].as_object_mut().unwrap().remove("ask");
        assert_eq!(auto, asks);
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

    pub(super) fn strings(list: &Value) -> Vec<&str> {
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

    #[test]
    fn a_command_on_a_mac_gets_no_terminal() {
        for (below, has) in [(Below::Anywhere, true), (Below::Each(vec![]), false)] {
            let files = &shop(&below)["sandbox"]["filesystem"];
            for list in ["denyRead", "denyWrite"] {
                for name in TERMINALS {
                    assert_eq!(strings(&files[list]).contains(&name), has, "{list} {name}");
                }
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
