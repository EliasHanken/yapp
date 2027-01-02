//! What the pass-through prints for each request: one line of method, route template,
//! status and error code ("POST /v1/bot/channels/:id/messages 403 missing_scope").
//!
//! Never a body, a header, a query string or a token, and no ids: a path is printed as
//! its route's template, so the line says what the bot did without saying where.

/// The bot API's routes (the server's `/v1/bot/…` in `apps/server/src/app.rs`), as
/// templates: a `:name` segment stands for any one segment.
const ROUTES: &[&str] = &[
    "/v1/bot/me",
    "/v1/bot/token",
    "/v1/bot/gateway",
    "/v1/bot/members",
    "/v1/bot/channels/:id/messages",
    "/v1/bot/channels/:id/readers",
    "/v1/bot/channels/:id/messages/:message_id",
    "/v1/bot/channels/:id/messages/:message_id/reactions/:emoji",
    "/v1/bot/interactions/:id/answer",
    "/v1/bot/channels/:id/widgets/:widget_id",
];

/// `path` as its route's template. A path no known route matches keeps the bot API's
/// own words (`v1`, `bot`, `channels`…) only until the first segment that isn't one;
/// that segment and every one after it is `:id`, so a name, a slug or an id never
/// prints.
pub fn template(path: &str) -> String {
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    for route in ROUTES {
        let parts: Vec<&str> = route.trim_start_matches('/').split('/').collect();
        let matches = parts.len() == segments.len()
            && parts.iter().zip(&segments).all(|(p, s)| {
                if p.starts_with(':') {
                    !s.is_empty()
                } else {
                    p == s
                }
            });
        if matches {
            return (*route).to_owned();
        }
    }
    let known = segments
        .iter()
        .take_while(|s| s.is_empty() || route_word(s))
        .count();
    let generic: Vec<&str> = segments
        .iter()
        .enumerate()
        .map(|(i, s)| if i < known { s } else { ":id" })
        .collect();
    format!("/{}", generic.join("/"))
}

/// A literal word of one of the bot API's routes.
fn route_word(s: &str) -> bool {
    ROUTES
        .iter()
        .flat_map(|r| r.split('/'))
        .any(|w| !w.is_empty() && !w.starts_with(':') && w == s)
}

/// The methods printed as they are; anything else is `OTHER`.
const METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
];

/// The server's error code from an answer's body (`{"error":{"code":"missing_scope"}}`),
/// if it has one that looks like a code. Nothing else from the body is kept.
pub fn error_code(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let code = value.get("error")?.get("code")?.as_str()?;
    let looks_like_a_code = !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    looks_like_a_code.then(|| code.to_owned())
}

/// The line for one request: `method`, `path` (templated here), the answer's `status`
/// and the server's error `code`, if any, and a `note` of the pass-through's own.
pub fn line(method: &str, path: &str, status: u16, code: Option<&str>, note: &str) -> String {
    let method = METHODS.iter().find(|m| **m == method).unwrap_or(&"OTHER");
    let mut line = format!("[api] {method} {} {status}", template(path));
    if let Some(code) = code {
        line.push(' ');
        line.push_str(code);
    }
    if !note.is_empty() {
        line.push_str(" (");
        line.push_str(note);
        line.push(')');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNEL: &str = "01900000-0000-7000-8000-00000000000a";
    const MESSAGE: &str = "01900000-0000-7000-8000-000000000028";

    #[test]
    fn the_bot_apis_routes_print_as_their_templates() {
        let cases = [
            ("/v1/bot/me", "/v1/bot/me"),
            ("/v1/bot/gateway", "/v1/bot/gateway"),
            (
                &format!("/v1/bot/channels/{CHANNEL}/messages"),
                "/v1/bot/channels/:id/messages",
            ),
            (
                &format!("/v1/bot/channels/{CHANNEL}/messages/{MESSAGE}"),
                "/v1/bot/channels/:id/messages/:message_id",
            ),
            (
                &format!("/v1/bot/channels/{CHANNEL}/messages/{MESSAGE}/reactions/%F0%9F%91%8D"),
                "/v1/bot/channels/:id/messages/:message_id/reactions/:emoji",
            ),
            (
                &format!("/v1/bot/interactions/{MESSAGE}/answer"),
                "/v1/bot/interactions/:id/answer",
            ),
            (
                &format!("/v1/bot/channels/{CHANNEL}/widgets/standup"),
                "/v1/bot/channels/:id/widgets/:widget_id",
            ),
        ];
        for (path, want) in cases {
            assert_eq!(template(path), want, "{path}");
        }
    }

    #[test]
    fn an_unknown_route_keeps_the_apis_words_until_the_first_other() {
        assert_eq!(
            template(&format!("/v1/bot/threads/{MESSAGE}/replies")),
            "/v1/bot/:id/:id/:id"
        );
        assert_eq!(
            template("/v1/bot/channels/general-chat/messages/x/y"),
            "/v1/bot/channels/:id/:id/:id/:id"
        );
        assert_eq!(template("/v2/bot/x/alice.dice"), "/:id/:id/:id/:id");
        assert_eq!(template("/v1/bot/users/alice"), "/v1/bot/:id/:id");
        assert_eq!(template("/"), "/");
    }

    #[test]
    fn an_unknown_method_prints_as_other() {
        assert_eq!(
            line("PATCH", "/v1/bot/me", 405, None, ""),
            "[api] PATCH /v1/bot/me 405"
        );
        let odd = line("YAPP_B_SECRETMETHOD", "/v1/bot/me", 400, None, "");
        assert_eq!(odd, "[api] OTHER /v1/bot/me 400");
    }

    #[test]
    fn no_id_ever_reaches_the_line() {
        for path in [
            format!("/v1/bot/channels/{CHANNEL}/messages/{MESSAGE}"),
            format!("/v1/bot/channels/{CHANNEL}/nonsense/{MESSAGE}/more"),
            format!("/v1/bot/{CHANNEL}"),
        ] {
            let line = line("PATCH", &path, 404, Some("not_found"), "");
            assert!(!line.contains("0190"), "{line}");
        }
    }

    #[test]
    fn a_token_shaped_string_never_reaches_the_line() {
        let token = "yapp_b_Zx9-token-shaped-secret";
        let line = line(
            "POST",
            &format!("/v1/bot/channels/{token}/messages/{token}x/{token}"),
            401,
            error_code(
                format!(r#"{{"error":{{"code":"{token}","message":"{token}"}}}}"#).as_bytes(),
            )
            .as_deref(),
            "",
        );
        assert!(!line.contains("Zx9"), "{line}");
        assert!(!line.contains("yapp_b_"), "{line}");
    }

    #[test]
    fn the_line_says_method_route_status_and_code() {
        let body = br#"{"error":{"code":"missing_scope","message":"needs messages:write"}}"#;
        assert_eq!(
            line(
                "POST",
                &format!("/v1/bot/channels/{CHANNEL}/messages"),
                403,
                error_code(body).as_deref(),
                ""
            ),
            "[api] POST /v1/bot/channels/:id/messages 403 missing_scope"
        );
        assert_eq!(
            line("GET", "/v1/bot/me", 200, None, ""),
            "[api] GET /v1/bot/me 200"
        );
        assert_eq!(
            line(
                "POST",
                &format!("/v1/bot/interactions/{MESSAGE}/answer"),
                200,
                None,
                "caught"
            ),
            "[api] POST /v1/bot/interactions/:id/answer 200 (caught)"
        );
    }

    #[test]
    fn only_a_code_shaped_code_is_kept_from_a_body() {
        assert_eq!(
            error_code(br#"{"error":{"code":"rate_limited"}}"#).as_deref(),
            Some("rate_limited")
        );
        assert_eq!(error_code(br#"{"error":{"code":"Has Spaces"}}"#), None);
        assert_eq!(error_code(br#"{"message":"hi"}"#), None);
        assert_eq!(error_code(b"not json"), None);
    }
}
