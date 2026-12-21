//! One message from stdin to `/v1/mcp`, and its answer back to stdout.
//!
//! Only transport here, no MCP logic: the bridge mirrors into headers what MCP's
//! Streamable HTTP transport asks a client to (the protocol version, `Mcp-Method`,
//! `Mcp-Name`), carries `Mcp-Session-Id` if the server hands one out, relays a JSON
//! answer or every event of an event stream, and turns what isn't a JSON-RPC answer (the
//! server unreachable, a refused token, AI tools off) into a JSON-RPC error for that
//! request. Diagnostics name what happened, never the token or a message's contents.

use std::io::Write;
use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt as _};
use url::Url;

use super::sse;
use super::token::McpToken;

/// The largest answer relayed, whole or as one event stream.
pub const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How long one request may take, answer and any stream included.
const REQUEST_DEADLINE: Duration = Duration::from_secs(5 * 60);
/// The longest protocol version put in a header (they look like `2026-07-28`).
const MAX_VERSION_BYTES: usize = 32;
/// The longest value mirrored into `Mcp-Method` or `Mcp-Name`.
const MAX_MIRRORED_BYTES: usize = 1024;

const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";
const METHOD_HEADER: &str = "mcp-method";
const NAME_HEADER: &str = "mcp-name";
/// Where a 2026-07-28 request names its version: `params._meta`.
const VERSION_POINTER: &str = "/params/_meta/io.modelcontextprotocol~1protocolVersion";

/// JSON-RPC error codes the bridge answers with.
pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    /// The bridge's own, for everything between it and the server (JSON-RPC's range for
    /// implementation-defined server errors). `data.reason` says which.
    pub const BRIDGE: i64 = -32000;
}

/// The bridge: where it posts, with what, and the little the transport carries over.
pub struct Bridge {
    http: reqwest::Client,
    endpoint: Url,
    token: McpToken,
    /// `Mcp-Session-Id`, if the server gave one.
    session: Option<HeaderValue>,
    /// The version a 2025-11-25 `initialize` agreed on, which that revision's transport
    /// sends as `MCP-Protocol-Version` on every later request.
    version: Option<HeaderValue>,
    deadline: Duration,
}

/// What a line sent asks back.
struct Sent {
    /// A request's id: it gets one answer. `None` for a notification or a response to
    /// the server, which get none.
    id: Option<Value>,
    initialize: bool,
}

impl Sent {
    fn of(message: &Value) -> Sent {
        let Some(object) = message.as_object() else {
            // Not one message (a batch, a bare value): the server's error comes back.
            return Sent {
                id: Some(Value::Null),
                initialize: false,
            };
        };
        let method = object.get("method").and_then(Value::as_str);
        let is_response = object.contains_key("result") || object.contains_key("error");
        let id = match (method, object.get("id")) {
            (Some(_), id) => id.cloned(),
            (None, _) if is_response => None,
            (None, id) => Some(id.cloned().unwrap_or(Value::Null)),
        };
        Sent {
            id,
            initialize: method == Some("initialize"),
        }
    }
}

/// Why a request got the bridge's own error.
enum Failure {
    Unauthorized,
    /// The server's own `503`: it runs without `--mcp`.
    AiToolsOff,
    /// A `503` without the server's body: switched off, or down behind a proxy.
    Unavailable,
    Redirect(StatusCode),
    TooLarge,
    Unreachable(&'static str),
    StreamEnded,
    NoAnswer,
    MismatchedId,
    Timeout,
    Http(StatusCode, Option<u64>),
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Failure::Unauthorized => "The AI token is invalid, expired or revoked. Make a new one \
                 in YAPP: Settings › You › AI tools."
                .into(),
            Failure::AiToolsOff => "AI tools are off on this server (HTTP 503).".into(),
            Failure::Unavailable => "AI tools are off on this server or workspace, or the server \
                 is unavailable (HTTP 503)."
                .into(),
            Failure::Redirect(_) => "The server answered with a redirect, which yapp-cli mcp \
                 doesn't follow. Check YAPP_SERVER: it should be the server's own address."
                .into(),
            Failure::TooLarge => {
                "The server's answer was over 16 MiB, so yapp-cli mcp dropped it.".into()
            }
            Failure::Unreachable(what) => format!("Couldn't reach the YAPP server: {what}."),
            Failure::StreamEnded => "The server's event stream ended before it answered.".into(),
            Failure::NoAnswer => "The server sent no answer.".into(),
            Failure::MismatchedId => "The server's answer was for another request.".into(),
            Failure::Timeout => "The YAPP server didn't answer in time.".into(),
            Failure::Http(StatusCode::FORBIDDEN, _) => {
                "The server refused the request (HTTP 403).".into()
            }
            Failure::Http(StatusCode::TOO_MANY_REQUESTS, Some(s)) => {
                format!("Too many requests to the YAPP server; try again in {s} s.")
            }
            Failure::Http(StatusCode::TOO_MANY_REQUESTS, None) => {
                "Too many requests to the YAPP server; try again shortly.".into()
            }
            Failure::Http(status, _) => format!(
                "The YAPP server answered HTTP {} without a JSON-RPC answer.",
                status.as_u16()
            ),
        }
    }

    fn data(&self) -> Value {
        let (reason, status) = match self {
            Failure::Unauthorized => ("unauthorized", Some(StatusCode::UNAUTHORIZED)),
            Failure::AiToolsOff => ("ai_tools_off", Some(StatusCode::SERVICE_UNAVAILABLE)),
            Failure::Unavailable => ("unavailable", Some(StatusCode::SERVICE_UNAVAILABLE)),
            Failure::Redirect(s) => ("redirect", Some(*s)),
            Failure::TooLarge => ("too_large", None),
            Failure::Unreachable(_) | Failure::StreamEnded => ("unreachable", None),
            Failure::NoAnswer => ("no_answer", None),
            Failure::MismatchedId => ("mismatched_id", None),
            Failure::Timeout => ("timeout", None),
            Failure::Http(s, _) => ("http", Some(*s)),
        };
        let mut data = json!({ "reason": reason });
        if let Some(s) = status {
            data["http_status"] = s.as_u16().into();
        }
        if let Failure::Http(_, Some(retry)) = self {
            data["retry_after_s"] = (*retry).into();
        }
        data
    }
}

impl Bridge {
    /// A bridge posting to `endpoint` (checked by [`super::endpoint::of`]) with `token`.
    /// Follows no redirects and uses no proxy, whatever the environment says: the token
    /// goes to that server and nowhere else.
    pub fn new(endpoint: Url, token: McpToken) -> anyhow::Result<Bridge> {
        let tls = yapp_client_core::tls_client_config(&[])?;
        let builder = reqwest::Client::builder()
            .tls_backend_preconfigured((*tls).clone())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            .no_proxy()
            .user_agent(concat!("yapp-cli/", env!("CARGO_PKG_VERSION")));
        Ok(Bridge {
            http: builder.build()?,
            endpoint,
            token,
            session: None,
            version: None,
            deadline: REQUEST_DEADLINE,
        })
    }

    /// This bridge with a shorter deadline per request, for tests.
    #[cfg(test)]
    pub fn with_deadline(self, deadline: Duration) -> Bridge {
        Bridge { deadline, ..self }
    }

    /// Relay one line: post it and write what comes back. Fails only when writing to
    /// `out` does.
    pub async fn relay<W, E>(
        &mut self,
        line: &[u8],
        out: &mut W,
        diag: &mut E,
    ) -> std::io::Result<()>
    where
        W: AsyncWrite + Unpin,
        E: Write,
    {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            note(diag, "a line wasn't JSON; answered with a parse error");
            let answer = error(&Value::Null, code::PARSE_ERROR, "Parse error", None);
            return write_line(out, &answer).await;
        };
        let sent = Sent::of(&message);
        if sent.initialize {
            // A new handshake starts afresh.
            self.session = None;
            self.version = None;
        }
        let request = self
            .http
            .post(self.endpoint.clone())
            .headers(self.headers(&message))
            .body(line.to_vec());
        let deadline = self.deadline;
        let exchange = async {
            match request.send().await {
                Ok(response) => self.answer(&sent, response, out, diag).await,
                Err(e) => {
                    self.fail(&sent, Failure::Unreachable(describe(&e)), out, diag)
                        .await
                }
            }
        };
        match tokio::time::timeout(deadline, exchange).await {
            Ok(written) => written,
            Err(_) => self.fail(&sent, Failure::Timeout, out, diag).await,
        }
    }

    /// The headers for `message`: the token, the content types, and what the transport
    /// mirrors from the body or carries over.
    fn headers(&self, message: &Value) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, self.token.bearer());
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        // A version in the body is the one sent, or none if it's odd: never another.
        let version = match message.pointer(VERSION_POINTER) {
            Some(v) => v.as_str().and_then(version_header),
            None => self.version.clone(),
        };
        if let Some(version) = version {
            headers.insert(VERSION_HEADER, version);
        }
        if let Some(session) = &self.session {
            headers.insert(SESSION_HEADER, session.clone());
        }
        if let Some(method) = message
            .get("method")
            .and_then(Value::as_str)
            .and_then(mirrored)
        {
            headers.insert(METHOD_HEADER, method);
        }
        if let Some(name) = mirrored_name(message).and_then(mirrored) {
            headers.insert(NAME_HEADER, name);
        }
        headers
    }

    async fn answer<W, E>(
        &mut self,
        sent: &Sent,
        mut response: Response,
        out: &mut W,
        diag: &mut E,
    ) -> std::io::Result<()>
    where
        W: AsyncWrite + Unpin,
        E: Write,
    {
        let status = response.status();
        match response.headers().get(SESSION_HEADER) {
            Some(id) if id.as_bytes().iter().all(u8::is_ascii_graphic) => {
                self.session = Some(id.clone());
            }
            Some(_) => note(diag, "ignored a session id that isn't visible ASCII"),
            // The transport's sign that a session ended: the next `initialize` starts one.
            None if status == StatusCode::NOT_FOUND && self.session.is_some() => {
                note(diag, "the server ended the MCP session");
                self.session = None;
            }
            None => {}
        }
        let failure = match status {
            StatusCode::UNAUTHORIZED => Some(Failure::Unauthorized),
            s if s.is_redirection() => Some(Failure::Redirect(s)),
            _ => None,
        };
        if let Some(failure) = failure {
            return self.fail(sent, failure, out, diag).await;
        }
        let streamed = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| {
                t.trim_start()
                    .to_ascii_lowercase()
                    .starts_with("text/event-stream")
            });
        if streamed && status.is_success() {
            return self.relay_stream(sent, response, out, diag).await;
        }
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = match read_capped(&mut response).await {
            Ok(body) => body,
            Err(_) if status == StatusCode::SERVICE_UNAVAILABLE => Vec::new(),
            Err(Read::TooLarge) => return self.fail(sent, Failure::TooLarge, out, diag).await,
            Err(Read::Broken(e)) => {
                return self
                    .fail(sent, Failure::Unreachable(describe(&e)), out, diag)
                    .await;
            }
        };
        if status == StatusCode::SERVICE_UNAVAILABLE {
            let failure = match serde_json::from_slice::<Value>(&body) {
                Ok(v) if v.pointer("/error/code") == Some(&json!("unavailable")) => {
                    Failure::AiToolsOff
                }
                _ => Failure::Unavailable,
            };
            return self.fail(sent, failure, out, diag).await;
        }
        let rpc = one_line(&body).filter(|(_, value)| value.get("jsonrpc").is_some());
        match (&sent.id, rpc) {
            (Some(id), Some((_, value))) if !answers(&value, id) => {
                self.fail(sent, Failure::MismatchedId, out, diag).await
            }
            (Some(_), Some((line, value))) => {
                self.learn(sent, &value);
                write_line(out, &line).await
            }
            (Some(_), None) if status.is_success() => {
                self.fail(sent, Failure::NoAnswer, out, diag).await
            }
            (Some(_), None) => {
                self.fail(sent, Failure::Http(status, retry_after), out, diag)
                    .await
            }
            // A notification or response gets no answer, whatever came back.
            (None, _) if status.is_success() => Ok(()),
            (None, _) => {
                note(
                    diag,
                    &format!(
                        "the server refused a notification (HTTP {})",
                        status.as_u16()
                    ),
                );
                Ok(())
            }
        }
    }

    /// An event stream: each event's JSON, a line each, until the request's answer.
    async fn relay_stream<W, E>(
        &mut self,
        sent: &Sent,
        mut response: Response,
        out: &mut W,
        diag: &mut E,
    ) -> std::io::Result<()>
    where
        W: AsyncWrite + Unpin,
        E: Write,
    {
        let mut parser = sse::Parser::default();
        let mut total = 0usize;
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => {
                    return self
                        .fail(sent, Failure::Unreachable(describe(&e)), out, diag)
                        .await;
                }
            };
            total += chunk.len();
            if total > MAX_ANSWER_BYTES {
                return self.fail(sent, Failure::TooLarge, out, diag).await;
            }
            for data in parser.push(&chunk) {
                let Some((line, value)) = one_line(&data) else {
                    note(diag, "skipped an event that wasn't JSON");
                    continue;
                };
                let answered = sent.id.as_ref().is_some_and(|id| answers(&value, id));
                if !answered && is_answer(&value) {
                    note(diag, "dropped an answer meant for another request");
                    continue;
                }
                if answered {
                    self.learn(sent, &value);
                }
                write_line(out, &line).await?;
                if answered {
                    // Nothing more is owed for this request.
                    return Ok(());
                }
            }
        }
        match sent.id {
            Some(_) => self.fail(sent, Failure::StreamEnded, out, diag).await,
            None => Ok(()),
        }
    }

    /// What the transport carries over from an answer: the version `initialize` agreed.
    fn learn(&mut self, sent: &Sent, answer: &Value) {
        if !sent.initialize {
            return;
        }
        self.version = answer
            .pointer("/result/protocolVersion")
            .and_then(Value::as_str)
            .and_then(version_header);
    }

    /// Say what went wrong on stderr and, for a request, answer it with the bridge's error.
    async fn fail<W, E>(
        &self,
        sent: &Sent,
        failure: Failure,
        out: &mut W,
        diag: &mut E,
    ) -> std::io::Result<()>
    where
        W: AsyncWrite + Unpin,
        E: Write,
    {
        let message = failure.message();
        note(diag, &message);
        match &sent.id {
            Some(id) => {
                let answer = error(id, code::BRIDGE, &message, Some(failure.data()));
                write_line(out, &answer).await
            }
            None => Ok(()),
        }
    }
}

/// A JSON-RPC error answer, as one line.
pub fn error(id: &Value, code: i64, message: &str, data: Option<Value>) -> Vec<u8> {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
        .to_string()
        .into_bytes()
}

/// Write `line` and a newline to stdout, at once.
pub async fn write_line<W: AsyncWrite + Unpin>(out: &mut W, line: &[u8]) -> std::io::Result<()> {
    out.write_all(line).await?;
    out.write_all(b"\n").await?;
    out.flush().await
}

/// One brief line on stderr. Never the token, never a message's contents.
pub fn note<E: Write>(diag: &mut E, what: &str) {
    let _ = writeln!(diag, "yapp-cli mcp: {what}");
}

/// Whether `value` is an answer: a result or an error, not a request or notification.
fn is_answer(value: &Value) -> bool {
    value.get("method").is_none() && (value.get("result").is_some() || value.get("error").is_some())
}

/// Whether `value` is the answer to the request `id`: the same id, compared exactly (`1`
/// isn't `1.0`), or a null one on an error, for an id the server couldn't read.
fn answers(value: &Value, id: &Value) -> bool {
    is_answer(value)
        && match value.get("id") {
            Some(Value::Null) => id.is_null() || value.get("error").is_some(),
            Some(other) => other == id,
            None => false,
        }
}

/// A protocol version as a header: visible ASCII, at most [`MAX_VERSION_BYTES`].
fn version_header(version: &str) -> Option<HeaderValue> {
    let fits = !version.is_empty()
        && version.len() <= MAX_VERSION_BYTES
        && version.bytes().all(|b| b.is_ascii_graphic());
    fits.then(|| HeaderValue::from_str(version).ok()).flatten()
}

/// `bytes` as JSON on one line: as sent when it already is one line, else re-encoded.
fn one_line(bytes: &[u8]) -> Option<(Vec<u8>, Value)> {
    let trimmed = bytes.trim_ascii();
    let value: Value = serde_json::from_slice(trimmed).ok()?;
    let line = if trimmed.iter().any(|&b| b == b'\n' || b == b'\r') {
        value.to_string().into_bytes()
    } else {
        trimmed.to_vec()
    };
    Some((line, value))
}

/// The name a 2026-07-28 request mirrors into `Mcp-Name`.
fn mirrored_name(message: &Value) -> Option<&str> {
    let field = match message.get("method")?.as_str()? {
        "tools/call" | "prompts/get" => "name",
        "resources/read" => "uri",
        _ => return None,
    };
    message.get("params")?.get(field)?.as_str()
}

/// A mirrored header's value: as is when it's plain visible ASCII, else in the
/// `=?base64?…?=` form (2026-07-28 "Value Encoding"). Nothing past
/// [`MAX_MIRRORED_BYTES`]: the server then refuses the request for the missing header.
pub fn mirrored(value: &str) -> Option<HeaderValue> {
    if value.len() > MAX_MIRRORED_BYTES {
        return None;
    }
    let plain = value.bytes().all(|b| (0x20..0x7f).contains(&b))
        && !value.starts_with(' ')
        && !value.ends_with(' ')
        && !value.starts_with("=?base64?");
    if plain {
        return HeaderValue::from_str(value).ok();
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(value);
    HeaderValue::from_str(&format!("=?base64?{encoded}?=")).ok()
}

enum Read {
    TooLarge,
    Broken(reqwest::Error),
}

/// The whole body, up to [`MAX_ANSWER_BYTES`].
async fn read_capped(response: &mut Response) -> Result<Vec<u8>, Read> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_ANSWER_BYTES as u64)
    {
        return Err(Read::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Read::Broken)? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(Read::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// What went wrong reaching the server, in a few words: never the error's own text,
/// which can carry the address and more.
fn describe(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "it timed out"
    } else if e.is_connect() {
        "couldn't connect"
    } else if e.is_body() || e.is_decode() {
        "the connection broke"
    } else {
        "the request failed"
    }
}
