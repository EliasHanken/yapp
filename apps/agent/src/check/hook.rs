//! The MCP server of a check: our hook alone, with the same guard behind it as in a real
//! console. It writes down which steps it was asked about.

use std::fs::File;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt as _, BufReader};
use yapp_mcp_lines::{Line, MAX_LINE_BYTES, next_line};

use crate::claude::Version;
use crate::folder::{self, Around};
use crate::guard::{Apart, Guard, Rests, Verdict};
use crate::mcp::{REVISION, answer, error, told};
use crate::own::Own;
use crate::settings::{FILE, HOOK, SERVER};

/// What the hook heard, a line for each.
pub fn heard(own: &Own) -> std::path::PathBuf {
    own.path().join("heard")
}

/// Serve the check whose own folder this is, until its console closes.
pub async fn run(own: &Own, builds: bool) -> Result<()> {
    let around = Around::here(own.all())?;
    let here = std::env::current_dir().and_then(|here| here.canonicalize());
    let folder = here.context("Can't tell the folder")?;
    let mut hook = Hook {
        guard: Guard {
            builds,
            top_git: folder::top_git(&folder),
            apart: Apart::default(),
            rests: Rests::default(),
            secret: std::fs::read_to_string(own.secret())?,
            folder,
            home: around.home,
            wrong: None,
            version: None,
            connected: builds,
            auto: None,
            gits: None,
            more: &[],
        },
        heard: File::options().append(true).open(heard(own))?,
    };
    let mut input = BufReader::new(tokio::io::stdin());
    let mut out = tokio::io::stdout();
    while let Some(line) = next_line(&mut input, MAX_LINE_BYTES).await? {
        let Line::Message(line) = line else { continue };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if let Some(said) = hook.asked(&message)? {
            out.write_all(format!("{said}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

struct Hook {
    guard: Guard,
    heard: File,
}

impl Hook {
    fn asked(&mut self, message: &Value) -> Result<Option<Value>> {
        let Some(id) = message.get("id") else {
            return Ok(None);
        };
        let params = &message["params"];
        let result = match message["method"].as_str() {
            Some("initialize") => {
                let version = params["clientInfo"]["version"].as_str();
                self.guard.version = version.and_then(Version::read);
                json!({ "protocolVersion": REVISION, "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") } })
            }
            Some("ping") => json!({}),
            Some("tools/list") => json!({ "tools": [{ "name": HOOK,
                "description": "For Claude Code itself.",
                "inputSchema": { "type": "object" } }] }),
            Some("tools/call") if params["name"] == HOOK => self.told(&params["arguments"])?,
            _ => return Ok(Some(error(id, -32601, "Method not found"))),
        };
        Ok(Some(answer(id, &result)))
    }

    fn told(&mut self, asked: &Value) -> Result<Value> {
        if !self.guard.is_the_hook(asked) {
            return Ok(told(&Verdict::NotTheHook.answer().to_string(), true));
        }
        let verdict = match asked["event"].as_str() {
            Some("PreToolUse") => self.guard.look(asked),
            // A Builder's alone, as nobody here asks about a console in Auto.
            Some(FILE) => self.guard.look_at_file(asked, false),
            _ => Verdict::GoesOn,
        };
        let goes_on = verdict == Verdict::GoesOn;
        let line = json!({ "event": asked["event"], "id": asked["id"], "tool": asked["tool"],
            "goes_on": goes_on, "command": asked["command"], "cwd": asked["cwd"] });
        writeln!(self.heard, "{line}")?;
        Ok(told(&verdict.answer().to_string(), false))
    }
}

/// What it wrote down.
pub fn read(file: &Path) -> Vec<Value> {
    let all = std::fs::read_to_string(file).unwrap_or_default();
    all.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}
