//! `yapp-cli mcp`: a stdio bridge to the server's read-only MCP endpoint, for AI tools
//! that only start local MCP servers (Connect slice 9, ADR-0020 §2,
//! docs/plans/2026-12-20-connect.md part 3, docs/guides/ai-tools.md).
//!
//! It's dumb on purpose: it reads newline-delimited JSON-RPC on stdin, posts each message
//! to `{YAPP_SERVER}/v1/mcp` with the personal AI token, and writes what comes back to
//! stdout, a line each. It holds no tools and no rules; the server decides everything.
//! The only state it keeps is what MCP's HTTP transport asks a client to carry
//! ([`relay`]). It reads one message at a time and stops at the end of stdin.
//!
//! - **The token** comes from `YAPP_MCP_TOKEN` or a `0600` file named in
//!   `YAPP_MCP_TOKEN_FILE` ([`token`]), never a flag, and is never printed.
//! - **The server** must be `https://`, or plain `http://` only to this computer
//!   ([`endpoint`]). No redirect is followed.
//! - **stdout carries only JSON-RPC.** Diagnostics go to stderr, briefly: what happened,
//!   never the token or a message's contents.
//! - **No proxy, no redirect**, whatever the environment says.
//! - **Caps:** lines of 64 KiB in, as the server takes ([`yapp_mcp_lines`]); a longer one is
//!   answered with an error whose id is null. Answers of 16 MiB back, and 5 minutes a
//!   request.

pub mod endpoint;
pub mod relay;
pub mod sse;
pub mod token;

#[cfg(test)]
mod tests;

use std::io::Write;
use std::process::ExitCode;

use anyhow::Result;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncWrite, BufReader};
use url::Url;
use yapp_mcp_lines::{Line, MAX_LINE_BYTES};

use relay::{Bridge, code, error, note, write_line};
use token::McpToken;

/// Run the bridge on this process's stdin and stdout, for the server at `server`.
pub async fn run(server: &Url) -> Result<ExitCode> {
    let endpoint = endpoint::of(server)?;
    let token = McpToken::from_env()?;
    let mut diag = std::io::stderr();
    note(&mut diag, &format!("relaying to {endpoint}"));
    let mut bridge = Bridge::new(endpoint, token)?;
    let input = BufReader::new(tokio::io::stdin());
    serve(&mut bridge, input, tokio::io::stdout(), diag).await?;
    Ok(ExitCode::SUCCESS)
}

/// Relay every line of `input` through `bridge`, answers to `out`, notes to `diag`, until
/// `input` ends.
pub async fn serve<R, W, E>(
    bridge: &mut Bridge,
    mut input: R,
    mut out: W,
    mut diag: E,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    E: Write,
{
    while let Some(line) = yapp_mcp_lines::next_line(&mut input, MAX_LINE_BYTES).await? {
        match line {
            Line::TooLong => {
                note(&mut diag, "skipped a line over 64 KiB");
                let answer = error(
                    &Value::Null,
                    code::INVALID_REQUEST,
                    "Message too large: yapp-cli mcp reads lines up to 64 KiB",
                    None,
                );
                write_line(&mut out, &answer).await?;
            }
            Line::Message(bytes) if bytes.trim_ascii().is_empty() => {}
            Line::Message(bytes) => bridge.relay(&bytes, &mut out, &mut diag).await?,
        }
    }
    Ok(())
}
