//! `yapp-agent mcp`: the MCP server that Claude Code starts, over stdio. For now it has one
//! tool, `hook`, for Claude Code's own hook. The way to YAPP and the tools for it come next.
//!
//! **It runs outside the sandbox**, as every MCP server does. So a tool here takes no path,
//! command or address.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use yapp_mcp_lines::{Line, MAX_LINE_BYTES, next_line};

use crate::claude::Version;
use crate::config::Config;
use crate::folder::{self, Around};
use crate::guard::{Guard, Verdict};
use crate::own::Own;
use crate::settings::{HOOK, SERVER};

/// The revision with channels. A server on the newer one can't have any.
const REVISION: &str = "2025-11-25";

/// Serve the agent in `own` on this process's stdin and stdout, until the console closes.
pub async fn run(own: PathBuf) -> Result<ExitCode> {
    let own = Own::at(own);
    let around = Around::here(own.all())?;
    let held = own.hold();
    let secret = std::fs::read_to_string(own.secret()).unwrap_or_default();
    let here = std::env::current_dir().context("Can't tell the folder")?;
    let folder = held.as_ref().map_err(|e| format!("{e:#}"));
    let folder =
        folder.and_then(|_| right_place(&own, &here, &around).map_err(|e| format!("{e:#}")));
    let guard = Guard {
        secret: secret.trim().to_owned(),
        home: around.home,
        wrong: folder.as_ref().err().cloned(),
        // Where it isn't right nothing runs anyway.
        folder: folder.unwrap_or(here),
        version: None,
    };
    let input = BufReader::new(tokio::io::stdin());
    serve(guard, input, tokio::io::stdout()).await?;
    drop(held);
    Ok(ExitCode::SUCCESS)
}

/// The folder it was set up for, if that's `here` and still right.
fn right_place(own: &Own, here: &Path, around: &Around) -> Result<PathBuf> {
    let config = Config::read(own)?;
    let folder = folder::check(&config.folder, around)?;
    if !here.canonicalize().is_ok_and(|here| here == folder) {
        bail!(
            "This agent works in {}. Start it with {}",
            folder.display(),
            own.start().display()
        );
    }
    Ok(folder)
}

/// Answer each line of `input` on `out`, until `input` ends.
pub async fn serve(
    mut guard: Guard,
    mut input: impl AsyncBufRead + Unpin,
    mut out: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    while let Some(line) = next_line(&mut input, MAX_LINE_BYTES).await? {
        let answer = match line {
            Line::TooLong => Some(error(&Value::Null, -32600, "Message too large")),
            Line::Message(bytes) if bytes.trim_ascii().is_empty() => None,
            Line::Message(bytes) => match serde_json::from_slice(&bytes) {
                Ok(message) => answer(&mut guard, &message),
                Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
            },
        };
        if let Some(answer) = answer {
            out.write_all(format!("{answer}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

/// Nothing for a notification, or an answer to something we never asked.
fn answer(guard: &mut Guard, message: &Value) -> Option<Value> {
    let id = message.get("id")?;
    let params = &message["params"];
    let result = match message["method"].as_str()? {
        "initialize" => {
            let version = params["clientInfo"]["version"].as_str();
            guard.version = version.and_then(Version::read);
            json!({
                "protocolVersion": REVISION,
                "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [the_hooks_tool()] }),
        "tools/call" if params["name"] == HOOK => asked_by_hook(guard, &params["arguments"]),
        "tools/call" => return Some(error(id, -32602, "No such tool")),
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn the_hooks_tool() -> Value {
    let word = json!({ "type": "string" });
    json!({
        "name": HOOK,
        "description": "For Claude Code itself, not for you.",
        // Only tidiness: the AI may see it all the same. What holds is the refusal.
        "_meta": { "anthropic/alwaysLoad": false },
        "inputSchema": {
            "type": "object",
            "properties": { "secret": word, "event": word, "tool": word, "mode": word,
                "cwd": word },
            "required": ["secret", "event"],
        },
    })
}

fn asked_by_hook(guard: &Guard, asked: &Value) -> Value {
    let verdict = guard.look(asked);
    let text = verdict.answer().to_string();
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": verdict == Verdict::NotTheHook,
    })
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn said(lines: &str) -> Vec<Value> {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().canonicalize().unwrap();
        let guard = Guard {
            secret: "s3cret".into(),
            home: folder.parent().unwrap().to_owned(),
            folder: folder.clone(),
            wrong: None,
            version: None,
        };
        let mut out = Vec::new();
        let lines = lines.replace("HERE", folder.to_str().unwrap());
        serve(guard, lines.as_bytes(), &mut out).await.unwrap();
        let out = String::from_utf8(out).unwrap();
        out.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn call(id: u32, method: &str, params: Value) -> String {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string() + "\n"
    }

    #[tokio::test]
    async fn it_never_speaks_the_newer_mcp() {
        let lines = call(1, "server/discover", json!({}))
            + &call(
                2,
                "initialize",
                json!({ "protocolVersion": "2026-07-28",
                "clientInfo": { "name": "claude-code", "version": "2.1.358" } }),
            )
            + "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n"
            + &call(3, "tools/list", json!({}))
            + &call(4, "ping", json!({}));
        let said = said(&lines).await;
        assert_eq!(said.len(), 4, "{said:#?}");
        assert_eq!(said[0]["error"]["code"], -32601);
        assert_eq!(said[1]["result"]["protocolVersion"], "2025-11-25");
        // No channel before there's a way to YAPP.
        assert_eq!(said[1]["result"]["capabilities"], json!({ "tools": {} }));
        assert_eq!(said[2]["result"]["tools"][0]["name"], "hook");
        assert_eq!(said[3]["result"], json!({}));
    }

    #[tokio::test]
    async fn the_hook_hears_one_text_with_the_verdict_in_it() {
        let step = |secret: &str, mode: &str| {
            json!({ "name": "hook", "arguments": { "secret": secret, "event": "PreToolUse",
                "tool": "Bash", "mode": mode, "cwd": "HERE" } })
        };
        let hello = json!({ "clientInfo": { "version": "2.1.358" } });
        let lines = call(1, "initialize", hello)
            + &call(2, "tools/call", step("s3cret", "default"))
            + &call(3, "tools/call", step("s3cret", "auto"))
            + &call(4, "tools/call", step("guessed", "default"))
            + &call(5, "tools/call", json!({ "name": "other" }));
        let said = said(&lines).await;
        let text = |n: usize| said[n]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            (text(1), &said[1]["result"]["isError"]),
            ("{}", &json!(false))
        );
        assert!(text(2).contains("\"deny\"") && said[2]["result"]["isError"] == false);
        assert!(text(3).contains("\"deny\"") && said[3]["result"]["isError"] == true);
        assert_eq!(said[4]["error"]["code"], -32602);
        assert!(!format!("{said:?}").contains("s3cret"));
    }

    #[tokio::test]
    async fn a_bad_line_doesnt_end_it() {
        let long = format!("{{\"a\":\"{}\"}}\n", "a".repeat(MAX_LINE_BYTES));
        let said = said(&(long + "nonsense\n\n[]\n" + &call(1, "ping", json!({})))).await;
        assert_eq!(said.len(), 3, "{said:#?}");
        assert_eq!(said[2]["id"], 1);
    }
}
