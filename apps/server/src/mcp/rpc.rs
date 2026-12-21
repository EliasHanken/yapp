//! JSON-RPC 2.0 by hand, on `serde_json::Value`: one message per request, as MCP's
//! Streamable HTTP transport sends it. Five methods don't need a framework.
//!
//! Every error message here is one of our own fixed sentences. None quotes the request:
//! serde's messages do (`invalid type: string "..."`), and an error's message must never
//! carry someone's search words into a log or back out unasked.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use super::{LEGACY_VERSION, MODERN_VERSION, SERVER_NAME, SUPPORTED_VERSIONS};

/// Which revision of MCP a request speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    /// 2026-07-28: no handshake, the version and capabilities in every request's
    /// `_meta`, and the transport's headers mirroring the body.
    Modern,
    /// 2025-11-25: an `initialize` handshake, then the version in the
    /// `MCP-Protocol-Version` header. Served statelessly: we keep no session.
    Legacy,
}

/// JSON-RPC's own codes, and MCP's (2026-07-28 `basic/index`, "Error Codes").
pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;
    /// Over a limit: an application code, outside JSON-RPC's reserved range (MCP asks
    /// new codes to be allocated there), with the HTTP status it goes with.
    pub const RATE_LIMITED: i64 = 429;
}

/// A JSON-RPC error answer, and the HTTP status it goes with.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub status: StatusCode,
    pub code: i64,
    pub message: &'static str,
    pub data: Option<Value>,
    pub retry_after_s: Option<u64>,
}

impl RpcError {
    fn new(status: StatusCode, code: i64, message: &'static str) -> RpcError {
        RpcError {
            status,
            code,
            message,
            data: None,
            retry_after_s: None,
        }
    }

    pub fn parse_error() -> RpcError {
        RpcError::new(StatusCode::BAD_REQUEST, code::PARSE_ERROR, "Parse error")
    }

    pub fn invalid_request() -> RpcError {
        RpcError::new(
            StatusCode::BAD_REQUEST,
            code::INVALID_REQUEST,
            "Invalid Request",
        )
    }

    /// A method this server doesn't have: `404` for a modern request, as the transport
    /// asks; in a legacy body, with `200`.
    pub fn method_not_found(era: Era) -> RpcError {
        RpcError::new(
            match era {
                Era::Modern => StatusCode::NOT_FOUND,
                Era::Legacy => StatusCode::OK,
            },
            code::METHOD_NOT_FOUND,
            "Method not found",
        )
    }

    /// Params that don't fit the method: `400` for a modern request, in a legacy body
    /// with `200`. `message` is one of ours.
    pub fn invalid_params(era: Era, message: &'static str) -> RpcError {
        RpcError::new(
            match era {
                Era::Modern => StatusCode::BAD_REQUEST,
                Era::Legacy => StatusCode::OK,
            },
            code::INVALID_PARAMS,
            message,
        )
    }

    pub fn header_mismatch(message: &'static str) -> RpcError {
        RpcError::new(StatusCode::BAD_REQUEST, code::HEADER_MISMATCH, message)
    }

    /// A version we don't speak, naming the ones we do. `requested` is echoed only
    /// when it looks like a version (`YYYY-MM-DD`): nothing else of the request is.
    pub fn unsupported_version(requested: Option<&str>) -> RpcError {
        let requested = requested.filter(|v| looks_like_version(v));
        RpcError {
            data: Some(json!({ "supported": SUPPORTED_VERSIONS, "requested": requested })),
            ..RpcError::new(
                StatusCode::BAD_REQUEST,
                code::UNSUPPORTED_PROTOCOL_VERSION,
                "Unsupported protocol version: this server speaks 2026-07-28 and 2025-11-25",
            )
        }
    }

    pub fn limited(message: &'static str, retry_after_s: u64) -> RpcError {
        RpcError {
            data: Some(json!({ "retry_after_s": retry_after_s })),
            retry_after_s: Some(retry_after_s),
            ..RpcError::new(StatusCode::TOO_MANY_REQUESTS, code::RATE_LIMITED, message)
        }
    }

    pub fn internal() -> RpcError {
        RpcError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            code::INTERNAL_ERROR,
            "Internal error",
        )
    }
}

fn looks_like_version(v: &str) -> bool {
    v.len() == 10
        && v.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// A request: its id (a string or an integer, never null), method and params.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: Value,
    pub method: String,
    pub params: Map<String, Value>,
}

/// What one POST carried.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request(Request),
    /// Needs no answer; we act on none.
    Notification,
}

/// The longest string id we answer to: an id is echoed in every answer, so it mustn't
/// carry a second body.
pub const MAX_ID_BYTES: usize = 256;

/// Read one JSON-RPC message. On failure, the id to answer with (null if unreadable) and
/// the error, boxed: the pair is large and the happy path shouldn't carry its size.
pub fn parse(body: &[u8]) -> Result<Message, Box<(Value, RpcError)>> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| (Value::Null, RpcError::parse_error()))?;
    // A batch, or anything that isn't one message.
    let Value::Object(mut object) = value else {
        return Err(Box::new((Value::Null, RpcError::invalid_request())));
    };
    let id = match object.remove("id") {
        None => None,
        Some(Value::String(id)) if id.len() <= MAX_ID_BYTES => Some(Value::String(id)),
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => Some(Value::Number(n)),
        // Null, a fraction, a string past MAX_ID_BYTES, or anything else: MCP's ids are
        // strings or integers, and a long one isn't echoed back.
        Some(_) => return Err(Box::new((Value::Null, RpcError::invalid_request()))),
    };
    let answer_to = id.clone().unwrap_or(Value::Null);
    if object.get("jsonrpc") != Some(&Value::String("2.0".into())) {
        return Err(Box::new((answer_to, RpcError::invalid_request())));
    }
    let Some(Value::String(method)) = object.remove("method") else {
        return Err(Box::new((answer_to, RpcError::invalid_request())));
    };
    let Some(id) = id else {
        return Ok(Message::Notification);
    };
    let params = match object.remove("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(p)) => p,
        // MCP's params are always an object. The era isn't known yet: a plain 400.
        Some(_) => {
            return Err(Box::new((
                id,
                RpcError::new(
                    StatusCode::BAD_REQUEST,
                    code::INVALID_PARAMS,
                    "params must be an object",
                ),
            )));
        }
    };
    Ok(Message::Request(Request { id, method, params }))
}

/// Who we are, in every answer's `serverInfo`.
pub fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "version": crate::version::text() })
}

/// A result answer. A modern one carries `resultType` and `serverInfo` in `_meta`.
pub fn result(id: Value, era: Era, mut result: Map<String, Value>) -> Response {
    if era == Era::Modern {
        result.insert("resultType".into(), "complete".into());
        let meta = result
            .entry("_meta")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(meta) = meta {
            meta.insert("io.modelcontextprotocol/serverInfo".into(), server_info());
        }
    }
    let body = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    (StatusCode::OK, Json(body)).into_response()
}

/// An error answer.
pub fn error(id: Value, e: &RpcError) -> Response {
    let mut error = json!({ "code": e.code, "message": e.message });
    if let Some(data) = &e.data {
        error["data"] = data.clone();
    }
    let body = json!({ "jsonrpc": "2.0", "id": id, "error": error });
    let mut response = (e.status, Json(body)).into_response();
    if let Some(s) = e.retry_after_s
        && let Ok(v) = HeaderValue::from_str(&s.to_string())
    {
        response.headers_mut().insert(header::RETRY_AFTER, v);
    }
    response
}

/// The legacy handshake's answer (2025-11-25 `initialize`): whatever version the client
/// asked for, the one legacy version we speak, as that revision's negotiation says.
pub fn initialize_result(instructions: &str) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "protocolVersion": LEGACY_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": server_info(),
        "instructions": instructions,
    }) else {
        unreachable!("an object literal")
    };
    map
}

/// The modern `server/discover` result (2026-07-28).
pub fn discover_result(instructions: &str) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "supportedVersions": [MODERN_VERSION],
        "capabilities": { "tools": {} },
        "instructions": instructions,
        "ttlMs": super::LIST_TTL_MS,
        "cacheScope": "private",
    }) else {
        unreachable!("an object literal")
    };
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(body: &str) -> (Value, RpcError) {
        *parse(body.as_bytes()).unwrap_err()
    }

    #[test]
    fn a_request_and_a_notification_parse() {
        let m = parse(br#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#).unwrap();
        assert_eq!(
            m,
            Message::Request(Request {
                id: json!(7),
                method: "tools/list".into(),
                params: Map::new()
            })
        );
        let m = parse(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
        assert_eq!(m, Message::Notification);
        let m = parse(br#"{"jsonrpc":"2.0","id":"a","method":"x","params":{"k":1}}"#).unwrap();
        let Message::Request(r) = m else { panic!() };
        assert_eq!((r.id, r.params["k"].clone()), (json!("a"), json!(1)));
    }

    #[test]
    fn what_isnt_one_message_is_refused_without_quoting_it() {
        let secret = "secret-words-9f2";
        for (body, code) in [
            (
                format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{secret}"),
                code::PARSE_ERROR,
            ),
            (
                format!("[{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{secret}\"}}]"),
                code::INVALID_REQUEST,
            ),
            (
                format!("{{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"{secret}\"}}"),
                code::INVALID_REQUEST,
            ),
            (
                format!("{{\"jsonrpc\":\"2.0\",\"id\":null,\"method\":\"{secret}\"}}"),
                code::INVALID_REQUEST,
            ),
            (
                format!("{{\"jsonrpc\":\"2.0\",\"id\":1.5,\"method\":\"{secret}\"}}"),
                code::INVALID_REQUEST,
            ),
            (
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":3}".to_owned(),
                code::INVALID_REQUEST,
            ),
            (
                format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"x\",\"params\":[\"{secret}\"]}}"
                ),
                code::INVALID_PARAMS,
            ),
        ] {
            let (_, e) = err(&body);
            assert_eq!(e.code, code, "{body}");
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert!(!format!("{e:?}").contains(secret));
        }
    }

    #[test]
    fn a_long_string_id_is_refused_and_not_echoed() {
        let fits = "i".repeat(MAX_ID_BYTES);
        let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":\"{fits}\",\"method\":\"x\"}}");
        assert!(matches!(parse(body.as_bytes()), Ok(Message::Request(_))));
        let long = "i".repeat(MAX_ID_BYTES + 1);
        let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":\"{long}\",\"method\":\"x\"}}");
        let (id, e) = err(&body);
        assert_eq!((id, e.code), (Value::Null, code::INVALID_REQUEST));
    }

    #[test]
    fn only_a_version_shaped_value_is_echoed() {
        let e = RpcError::unsupported_version(Some("1900-01-01"));
        assert_eq!(e.data.unwrap()["requested"], "1900-01-01");
        let e = RpcError::unsupported_version(Some("my secret words"));
        assert_eq!(e.data.unwrap()["requested"], Value::Null);
        assert!(!looks_like_version("2026-07-2x") && !looks_like_version("20260-7-28"));
    }
}
