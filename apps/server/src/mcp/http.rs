//! `POST /v1/mcp`, MCP's Streamable HTTP transport in its simplest form: one JSON-RPC
//! message a request, one `application/json` answer, no event streams, no sessions
//! (any other method is `405`, by the router). And `GET /v1/account/ai-tokens/{id}/activity`,
//! a token's Recent use for its owner.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use yapp_domain::AccessTokenId;
use yapp_protocol::ai_tokens::{AiTokenActivityResponse, AiTool};

use super::rpc::{self, Era, Message, Request, RpcError};
use super::tools::{self, Failure};
use super::{INSTRUCTIONS, LEGACY_VERSION, LIST_TTL_MS, MODERN_VERSION};
use crate::ai_tokens::AiTokenCaller;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::parse_id;

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const VERSION_HEADER: &str = "mcp-protocol-version";
const METHOD_HEADER: &str = "mcp-method";
const NAME_HEADER: &str = "mcp-name";

/// What the log line says of a request: only names we know, never the client's text.
struct Line {
    method: &'static str,
    tool: &'static str,
}

/// `POST /v1/mcp`. The token is checked before the body is read; the router caps the
/// body at [`super::MAX_REQUEST_BYTES`].
pub async fn mcp(
    State(state): State<AppState>,
    caller: AiTokenCaller,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut line = Line {
        method: "unreadable",
        tool: "-",
    };
    let response = handle(&state, &caller, &headers, &body, &mut line).await;
    // One line a request: never arguments, never an error's message.
    tracing::info!(
        token = %caller.token,
        method = line.method,
        tool = line.tool,
        status = response.status().as_u16(),
        "MCP request"
    );
    response
}

async fn handle(
    state: &AppState,
    caller: &AiTokenCaller,
    headers: &HeaderMap,
    body: &[u8],
    line: &mut Line,
) -> Response {
    let message = match rpc::parse(body) {
        Ok(m) => m,
        Err(refused) => {
            let (id, e) = *refused;
            return rpc::error(id, &e);
        }
    };
    let id = match &message {
        Message::Request(r) => r.id.clone(),
        Message::Notification => Value::Null,
    };
    // Every request counts, per token and per person across their tokens.
    let limited = state
        .mcp_token_limiter
        .check(&format!("token:{}", caller.token))
        .map_err(|r| ("over this token's limit of requests a minute", r.0))
        .and_then(|()| {
            state
                .mcp_person_limiter
                .check(&format!("person:{}", caller.user_id()))
                .map_err(|r| ("over your limit of AI tool requests a minute", r.0))
        });
    if let Err((what, retry_after_s)) = limited {
        tracing::info!(token = %caller.token, "MCP request over a per-minute limit");
        return rpc::error(id, &RpcError::limited(what, retry_after_s));
    }
    let request = match message {
        // `notifications/initialized` and the like: nothing to do, nothing to say.
        Message::Notification => {
            line.method = "notification";
            return StatusCode::ACCEPTED.into_response();
        }
        Message::Request(r) => r,
    };
    line.method = method_label(&request.method);
    if request.method == "initialize" {
        return rpc::result(
            request.id,
            Era::Legacy,
            rpc::initialize_result(INSTRUCTIONS),
        );
    }
    let era = match era_of(headers, &request) {
        Ok(era) => era,
        Err(e) => return rpc::error(request.id, &e),
    };
    match (era, request.method.as_str()) {
        (Era::Modern, "server/discover") => {
            rpc::result(request.id, era, rpc::discover_result(INSTRUCTIONS))
        }
        (Era::Legacy, "ping") => rpc::result(request.id, era, Map::new()),
        (_, "tools/list") => {
            let mut result = Map::new();
            result.insert("tools".into(), Value::Array(tools::definitions(caller)));
            if era == Era::Modern {
                result.insert("ttlMs".into(), LIST_TTL_MS.into());
                result.insert("cacheScope".into(), "private".into());
            }
            rpc::result(request.id, era, result)
        }
        (_, "tools/call") => call(state, caller, era, request, line).await,
        _ => rpc::error(request.id, &RpcError::method_not_found(era)),
    }
}

async fn call(
    state: &AppState,
    caller: &AiTokenCaller,
    era: Era,
    request: Request,
    line: &mut Line,
) -> Response {
    let Some(tool) = request
        .params
        .get("name")
        .and_then(Value::as_str)
        .and_then(AiTool::named)
    else {
        return rpc::error(request.id, &RpcError::invalid_params(era, "Unknown tool"));
    };
    line.tool = tool.as_str();
    let args = match request.params.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(a)) => a.clone(),
        Some(_) => {
            return rpc::error(
                request.id,
                &RpcError::invalid_params(era, "arguments must be an object"),
            );
        }
    };
    let (text, is_error) = match tools::call(state, caller, tool, &args).await {
        Ok(answer) => (tools::text(&answer.body), false),
        Err(Failure::Tool(why)) => (why, true),
        Err(Failure::Limited {
            what,
            retry_after_s,
        }) => {
            tracing::info!(token = %caller.token, tool = tool.as_str(), "MCP call over a daily limit");
            return rpc::error(request.id, &RpcError::limited(what, retry_after_s));
        }
        Err(Failure::Internal(e)) => {
            tracing::error!(token = %caller.token, tool = tool.as_str(), error = %e, "MCP call failed");
            return rpc::error(request.id, &RpcError::internal());
        }
    };
    let Value::Object(result) = json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    }) else {
        unreachable!("an object literal")
    };
    rpc::result(request.id, era, result)
}

/// The revision `request` speaks, checked against the transport's headers.
///
/// - Its `_meta` names a version: 2026-07-28. `MCP-Protocol-Version` must match it,
///   the client's capabilities must be there, and `Mcp-Method` (and for `tools/call`,
///   `Mcp-Name`) must match the body.
/// - Else `MCP-Protocol-Version: 2025-11-25`, after an `initialize`.
/// - Anything else is a version we don't speak, named in the answer.
fn era_of(headers: &HeaderMap, request: &Request) -> Result<Era, RpcError> {
    let header = |name: &str| headers.get(name).map(|v| v.to_str().ok());
    let meta = request.params.get("_meta").and_then(Value::as_object);
    let Some(version) = meta.and_then(|m| m.get(VERSION_KEY)) else {
        return match header(VERSION_HEADER) {
            Some(Some(LEGACY_VERSION)) => Ok(Era::Legacy),
            Some(Some(MODERN_VERSION)) => Err(RpcError::invalid_params(
                Era::Modern,
                "io.modelcontextprotocol/protocolVersion is required in _meta",
            )),
            Some(other) => Err(RpcError::unsupported_version(other)),
            None => Err(RpcError::unsupported_version(None)),
        };
    };
    let Some(version) = version.as_str() else {
        return Err(RpcError::invalid_params(
            Era::Modern,
            "io.modelcontextprotocol/protocolVersion must be text",
        ));
    };
    match header(VERSION_HEADER) {
        None => {
            return Err(RpcError::header_mismatch(
                "Header mismatch: MCP-Protocol-Version is missing",
            ));
        }
        Some(h) if h != Some(version) => {
            return Err(RpcError::header_mismatch(
                "Header mismatch: MCP-Protocol-Version doesn't match the body's protocol version",
            ));
        }
        Some(_) => {}
    }
    if version != MODERN_VERSION {
        return Err(RpcError::unsupported_version(Some(version)));
    }
    if !meta
        .and_then(|m| m.get(CAPABILITIES_KEY))
        .is_some_and(Value::is_object)
    {
        return Err(RpcError::invalid_params(
            Era::Modern,
            "io.modelcontextprotocol/clientCapabilities is required in _meta",
        ));
    }
    if header(METHOD_HEADER) != Some(Some(request.method.as_str())) {
        return Err(RpcError::header_mismatch(
            "Header mismatch: Mcp-Method is missing or doesn't match the body's method",
        ));
    }
    if request.method == "tools/call" {
        let named = headers.get(NAME_HEADER).and_then(|v| decoded(v.as_bytes()));
        let name = request.params.get("name").and_then(Value::as_str);
        if named.is_none() || named.as_deref() != name {
            return Err(RpcError::header_mismatch(
                "Header mismatch: Mcp-Name is missing or doesn't match the body's tool name",
            ));
        }
    }
    Ok(Era::Modern)
}

/// A mirrored header's value: as is, or decoded from `=?base64?…?=` (2026-07-28 "Value
/// Encoding"). `None` if it's neither visible ASCII nor valid in that form.
fn decoded(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw)
        .ok()
        .filter(|t| t.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b)))?;
    match text
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
    {
        Some(inner) => base64::engine::general_purpose::STANDARD
            .decode(inner)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        None => Some(text.to_owned()),
    }
}

/// A method's name for the log, if it's one we know.
fn method_label(method: &str) -> &'static str {
    match method {
        "initialize" => "initialize",
        "ping" => "ping",
        "server/discover" => "server/discover",
        "tools/list" => "tools/list",
        "tools/call" => "tools/call",
        _ => "other",
    }
}

/// `GET /v1/account/ai-tokens/{id}/activity`: Recent use, for the token's owner alone.
/// Works without `--mcp`: seeing what a token did never waits.
pub async fn activity(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<Json<AiTokenActivityResponse>, AppError> {
    let id = parse_id::<AccessTokenId>(&id)?;
    Ok(Json(
        super::activity::of_token(&state.pool, session.user.id, id).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_names_decode() {
        assert_eq!(
            decoded(b"search_messages").as_deref(),
            Some("search_messages")
        );
        assert_eq!(
            decoded(b"=?base64?SGVsbG8sIOS4lueVjA==?=").as_deref(),
            Some("Hello, \u{4e16}\u{754c}")
        );
        assert_eq!(decoded(b"=?base64?not base64?="), None);
        assert_eq!(decoded(b"bad\x01value"), None);
    }
}
