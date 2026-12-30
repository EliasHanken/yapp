//! How the console is started: a small script that a person calls in a terminal. It asks us
//! to look around and write the settings anew ([`prepare`]), and then becomes Claude Code.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context as _, Result};
use uuid::Uuid;
use yapp_bot::BotToken;

use crate::config::Config;
use crate::folder::{self, Around};
use crate::own::{Kind, Own};
use crate::settings::{self, Below, MODE, SERVER, TOOLS};

/// What the console gets of the terminal's variables. The AI's commands see what it sees, so
/// keys stay out, also an API key that would be used in place of the person's plan.
const NAMES: [&str; 8] = [
    "HOME", "USER", "LOGNAME", "PATH", "SHELL", "TERM", "LANG", "TMPDIR",
];
/// These too, for somebody who uses them.
pub const MAYBE: [&str; 9] = [
    "CLAUDE_CONFIG_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
];

/// Git looks at these before any file. The console asks git about the folder by itself, outside
/// the sandbox: then no config there may name a program, and no folder that only looks like a
/// git folder counts as one.
const GIT: [&str; 3] = [
    "GIT_CONFIG_COUNT=2",
    "GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=false",
    "GIT_CONFIG_KEY_1=safe.bareRepository GIT_CONFIG_VALUE_1=explicit",
];

/// How Claude Code is told to let our own server, and no other, put words before the AI. Its
/// maker's name for it is that loud because it goes round their list of looked-at channels. It
/// opens nothing else, and Claude Code asks its person about it at each start.
const CHANNEL: &str = "--dangerously-load-development-channels";

/// `text` as one word for a shell, whatever is in it.
pub fn word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The names of the terminal's variables that a console gets, of those that are set.
pub fn names() -> impl Iterator<Item = &'static str> {
    let set = |name: &&str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    NAMES.into_iter().chain(MAYBE).filter(set)
}

/// What git goes by in a console, as names and values.
pub fn git() -> impl Iterator<Item = (&'static str, &'static str)> {
    let words = GIT.into_iter().flat_map(str::split_whitespace);
    words.filter_map(|word| word.split_once('='))
}

/// How Claude Code is told of its walls: the same in [`script`] and in a check of them.
pub fn walls(own: &Own) -> [std::ffi::OsString; 11] {
    [
        "--setting-sources".into(),
        "project".into(),
        "--tools".into(),
        TOOLS.join(",").into(),
        "--strict-mcp-config".into(),
        "--mcp-config".into(),
        own.servers().into(),
        "--settings".into(),
        own.settings().into(),
        "--permission-mode".into(),
        MODE.into(),
    ]
}

/// What a script is made of.
#[derive(Debug, Clone)]
pub struct Line<'a> {
    pub folder: &'a Path,
    /// This program.
    pub ours: &'a Path,
    pub claude: &'a Path,
    /// Which of [`MAYBE`] its person uses.
    pub also: Vec<&'static str>,
}

/// The whole script. No secret is in it: it can be read in `ps` by everybody here.
pub fn script(line: &Line<'_>, own: &Own) -> String {
    let path = |path: &Path| word(&path.display().to_string());
    // One that isn't set stays unset: an empty one means something else.
    let names = NAMES.iter().chain(&line.also);
    let names: Vec<_> = names
        .map(|name| format!("${{{name}:+{name}=\"${name}\"}}"))
        .collect();
    format!(
        "#!/bin/sh\n\
         # Written by yapp-agent setup, which writes it anew.\n\
         cd {folder} || exit 1\n\
         {ours} prepare --agent {own} \\\n  \
           --claude {claude} || exit 1\n\
         exec /usr/bin/env -i {names} \\\n  \
           {git} \\\n  \
           {claude} --setting-sources project --tools {tools} --strict-mcp-config \\\n  \
           --mcp-config {servers} \\\n  \
           --settings {settings} \\\n  \
           --permission-mode {MODE} \\\n  \
           {CHANNEL} server:{SERVER}\n",
        folder = path(line.folder),
        ours = path(line.ours),
        own = path(own.path()),
        names = names.join(" "),
        git = GIT.join(" \\\n  "),
        claude = path(line.claude),
        tools = word(&TOOLS.join(",")),
        servers = path(&own.servers()),
        settings = path(&own.settings()),
    )
}

/// The programs a console is made of, and where the terminal looks for others.
#[derive(Debug, Clone)]
pub struct Programs<'a> {
    pub ours: &'a Path,
    pub claude: &'a Path,
    /// The terminal's `PATH`, if it has one.
    pub path: Option<&'a OsStr>,
}

/// Look whether the agent in `own` may start, and write its settings with a new secret.
pub fn prepare(own: &Own, around: &Around, with: &Programs<'_>) -> Result<()> {
    let ours = with.ours;
    // Another console goes by the files that are there.
    let _held = own.hold()?;
    own.check_private()?;
    BotToken::from_file(&own.token())?;
    let config = Config::read(own)?;
    let folder = folder::check(&config.folder, around)?;
    folder::is_outside(ours, &folder)?;
    folder::is_outside(with.claude, &folder)?;
    if let Some(path) = with.path {
        folder::path_is_outside(path, &folder)?;
    }
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let below = Below::here(&folder)?;
    let sign_ins = around.sign_ins();
    let at = settings::Places {
        project: &folder,
        agents: &around.agents,
        sign_ins: &sign_ins,
    };
    let settings = settings::claude(&at, &config.list.runs, &secret, &below)?;
    let servers = settings::servers(ours, own.path())?;
    let gits = match below {
        Below::Anywhere => None,
        Below::Each(_) => Some(folder::gits_below(&folder, None)?),
    };
    let gits = serde_json::to_string(&gits).context("A folder there has a name that isn't text")?;
    // Whoever starts it sits here, so a Stop from before is over, and nothing runs yet.
    for left in [own.stopped(), own.read_up_to()] {
        match std::fs::remove_file(&left) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                let left = left.display();
                return Err(e).with_context(|| format!("Can't take away {left}, from last time"));
            }
            _ => {}
        }
    }
    own.put(&own.gits(), &gits, Kind::Kept)?;
    own.put(&own.secret(), &secret, Kind::Kept)?;
    own.put(&own.settings(), &format!("{settings:#}\n"), Kind::Kept)?;
    own.put(&own.servers(), &format!("{servers:#}\n"), Kind::Kept)
}

/// This program, where Claude Code finds it again.
pub fn ours() -> Result<std::path::PathBuf> {
    let ours = std::env::current_exe().and_then(|exe| exe.canonicalize());
    ours.context("Can't tell where yapp-agent is")
}

// Agents aren't set up on Windows itself, whose paths are written another way.
#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_line_is_this() {
        let own = Own::at("/Users/mira/Library/Application Support/yapp-agent/atlas".into());
        let line = Line {
            folder: Path::new("/Users/mira/it's a shop"),
            ours: Path::new("/opt/yapp-agent"),
            claude: Path::new("/Users/mira/.local/bin/claude"),
            also: vec!["CLAUDE_CONFIG_DIR"],
        };
        let own_folder = "/Users/mira/Library/Application Support/yapp-agent/atlas";
        let names = "HOME USER LOGNAME PATH SHELL TERM LANG TMPDIR CLAUDE_CONFIG_DIR";
        let names: Vec<_> = names
            .split(' ')
            .map(|n| format!("${{{n}:+{n}=\"${n}\"}}"))
            .collect();
        let whole = [
            "#!/bin/sh",
            "# Written by yapp-agent setup, which writes it anew.",
            r"cd '/Users/mira/it'\''s a shop' || exit 1",
            &format!("'/opt/yapp-agent' prepare --agent '{own_folder}' \\"),
            "  --claude '/Users/mira/.local/bin/claude' || exit 1",
            &format!("exec /usr/bin/env -i {} \\", names.join(" ")),
            "  GIT_CONFIG_COUNT=2 \\",
            "  GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=false \\",
            "  GIT_CONFIG_KEY_1=safe.bareRepository GIT_CONFIG_VALUE_1=explicit \\",
            "  '/Users/mira/.local/bin/claude' --setting-sources project \
             --tools 'Bash,Read,Edit,Write' --strict-mcp-config \\",
            &format!("  --mcp-config '{own_folder}/mcp.json' \\"),
            &format!("  --settings '{own_folder}/claude.json' \\"),
            r"  --permission-mode default \",
            "  --dangerously-load-development-channels server:yapp",
            "",
        ];
        let script = script(&line, &own);
        assert_eq!(script, whole.join("\n"));
        // A check of the walls starts it with the same ones, in this order.
        let words = script.replace(['\'', '\\', '\n'], " ");
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let walls = walls(&own).map(|word| word.into_string().unwrap());
        assert!(words.contains(&walls.join(" ")), "{words}");
    }
}
