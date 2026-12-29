//! How the console is started: a small script that a person calls in a terminal. It asks us
//! to look around and write the settings anew ([`prepare`]), and then becomes Claude Code.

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

/// `text` as one word for a shell, whatever is in it.
pub fn word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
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
         {ours} prepare --agent {own} || exit 1\n\
         exec /usr/bin/env -i {names} \\\n  \
           {claude} --setting-sources project --tools {tools} --strict-mcp-config \\\n  \
           --mcp-config {servers} \\\n  \
           --settings {settings} \\\n  \
           --permission-mode {MODE} \\\n  \
           --dangerously-load-development-channels server:{SERVER}\n",
        folder = path(line.folder),
        ours = path(line.ours),
        own = path(own.path()),
        names = names.join(" "),
        claude = path(line.claude),
        tools = word(&TOOLS.join(",")),
        servers = path(&own.servers()),
        settings = path(&own.settings()),
    )
}

/// Look whether the agent in `own` may start, and write its settings with a new secret.
pub fn prepare(own: &Own, around: &Around, ours: &Path) -> Result<()> {
    // Another console goes by the files that are there.
    let _held = own.hold()?;
    own.check_private()?;
    BotToken::from_file(&own.token())?;
    let config = Config::read(own)?;
    let folder = folder::check(&config.folder, around)?;
    folder::is_outside(ours, &folder)?;
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let below = Below::here(&folder)?;
    let settings = settings::claude(&folder, &config.list.runs, &secret, &below)?;
    let servers = settings::servers(ours, own.path())?;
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
            &format!("'/opt/yapp-agent' prepare --agent '{own_folder}' || exit 1"),
            &format!("exec /usr/bin/env -i {} \\", names.join(" ")),
            "  '/Users/mira/.local/bin/claude' --setting-sources project \
             --tools 'Bash,Read,Edit,Write' --strict-mcp-config \\",
            &format!("  --mcp-config '{own_folder}/mcp.json' \\"),
            &format!("  --settings '{own_folder}/claude.json' \\"),
            "  --permission-mode default \\",
            "  --dangerously-load-development-channels server:yapp",
            "",
        ];
        assert_eq!(script(&line, &own), whole.join("\n"));
    }
}
