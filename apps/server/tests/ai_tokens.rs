//! Personal AI tokens and the workspace's AI tools switch (`mcp.v1`, ADR-0020, Connect
//! slice 6). A token reads one workspace for one person's AI tool, through `/v1/mcp`
//! only (slice 7). Making one takes the password (and the two-step code), under the
//! password-change limit; it is said once and kept only as its SHA-256. It ends when its
//! owner or a manager revokes it, when the workspace's switch goes off, when its owner
//! changes their password, uses a recovery code, has two-step sign-in reset or asks to
//! delete their account, and when they leave, are removed or are banned; it works only
//! while their membership is older than it.
//!
//! `/v1/mcp` comes in slice 7, so the extractor it will use is tried here on a route of
//! the tests' own (`/test/ai-token`), served beside every real route.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{AccessTokenId, UserId, Username, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiScope, AiTokenCreatedResponse, AiTokensResponse, AiToolsResponse,
};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame, close};
use yapp_protocol::http::{AuditAction, AuditLogResponse, RecoveryCodesResponse};
use yapp_protocol::version::{ACCOUNT, FEATURES_HEADER, MCP, TWO_FACTOR};
use yapp_server::ai_tokens::AiTokenCaller;
use yapp_server::app::{AppState, Config};
use yapp_server::testing::server_pool;
use yapp_server::two_factor::totp;

/// A server with `--mcp`.
fn with_mcp() -> Config {
    Config {
        mcp: true,
        ..Config::default()
    }
}

/// What the tests' own route says of the caller its extractor found.
async fn probe(caller: AiTokenCaller) -> Json<Value> {
    Json(json!({
        "token": caller.token,
        "user": caller.user.username,
        "workspace": caller.workspace,
        "scopes": caller.scopes,
        "private_channels": caller.private_channels,
    }))
}

/// Every real route plus `/test/ai-token`, on `state`, served on a port of its own.
async fn serve_with_probe(state: AppState) -> SocketAddr {
    let app = yapp_server::app::router(state.clone()).merge(
        Router::new()
            .route("/test/ai-token", get(probe))
            .with_state(state),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    addr
}

struct Ai {
    c: Ctx,
    /// Serves every route and the probe, on the same state as `c`'s server.
    probe: SocketAddr,
}

impl std::ops::Deref for Ai {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.c
    }
}

impl Ai {
    async fn new(pool: PgPool) -> Ai {
        Ai::with_config(pool, with_mcp()).await
    }

    async fn with_config(pool: PgPool, config: Config) -> Ai {
        let c = Ctx::with_config(pool, config).await;
        let probe = serve_with_probe(c.srv.state().clone()).await;
        Ai { c, probe }
    }

    fn probe_url(&self, path: &str) -> String {
        format!("http://{}{path}", self.probe)
    }

    /// The probe as `token`: its status, and what it said.
    async fn use_token(&self, token: &str) -> (StatusCode, Value) {
        let r = self
            .http
            .get(self.probe_url("/test/ai-token"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn works(&self, token: &str) -> bool {
        match self.use_token(token).await.0 {
            StatusCode::OK => true,
            StatusCode::UNAUTHORIZED => false,
            other => panic!("the probe answered {other}"),
        }
    }

    async fn set_switch(&self, token: &str, ws: WorkspaceId, enabled: bool) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/ai-tools")))
            .bearer_auth(token)
            .json(&json!({ "enabled": enabled }))
            .send()
            .await
            .unwrap()
    }

    async fn switch_on(&self, token: &str, ws: WorkspaceId) {
        let r = self.set_switch(token, ws, true).await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn mint(&self, token: &str, body: Value) -> reqwest::Response {
        self.post_json(token, "/v1/account/ai-tokens", &body).await
    }

    /// A token for `ws`, made as `token`'s person (whose password is [`PW`]).
    async fn minted(&self, token: &str, ws: WorkspaceId) -> AiTokenCreatedResponse {
        let r = self
            .mint(
                token,
                json!({ "workspace_id": ws, "name": "My AI", "password": PW }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    /// Alice turns AI tools on in `ws_a`, and `user` makes a token there.
    async fn token_for(&self, user: &str) -> (String, AiTokenCreatedResponse) {
        let alice = self.login("alice").await;
        self.switch_on(&alice, self.s.ws_a).await;
        let session = self.login(user).await;
        let made = self.minted(&session, self.s.ws_a).await;
        (session, made)
    }

    async fn mine(&self, token: &str) -> AiTokensResponse {
        let r = self.get(token, "/v1/account/ai-tokens").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn delete(&self, token: &str, path: &str) -> reqwest::Response {
        self.http
            .delete(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn audit_of(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String, Value)> {
        let log: AuditLogResponse = self
            .get(token, &format!("/v1/workspaces/{ws}/audit"))
            .await
            .json()
            .await
            .unwrap();
        log.entries
            .into_iter()
            .map(|e| {
                let target = e.target.map(|t| json!(t.username)).unwrap_or(Value::Null);
                (e.action, e.detail, target)
            })
            .collect()
    }

    async fn revoked_at_is_set(&self, id: AccessTokenId) -> bool {
        sqlx::query_scalar("SELECT revoked_at IS NOT NULL FROM access_tokens WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

// ---- Making one ----------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_token_is_shown_once_and_stored_hashed(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    assert!(made.secret.starts_with("yapp_mcp_"));
    // 256 random bits, base64url without padding.
    assert_eq!(made.secret.len(), "yapp_mcp_".len() + 43);
    assert_eq!(made.token.workspace_id, c.s.ws_a);
    assert_eq!(made.token.scopes, vec![AiScope::ChannelsRead]);
    assert!(
        !made.token.private_channels,
        "private channels off by default"
    );
    assert_eq!(made.token.last_used_at, None);
    let days = (made.token.expires_at - made.token.created_at).whole_days();
    assert_eq!(days, 30, "30 days by default");

    // Only its SHA-256 is kept.
    let (hash, row): (Vec<u8>, String) = sqlx::query_as(
        "SELECT token_hash, row_to_json(t)::text FROM access_tokens t WHERE id = $1",
    )
    .bind(made.token.id.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(hash, Sha256::digest(made.secret.as_bytes()).to_vec());
    let random_part = &made.secret["yapp_mcp_".len()..];
    assert!(!row.contains(random_part), "nothing of the token is stored");

    // Never said again: not in the list, the managers' list or the audit log.
    let alice = c.login("alice").await;
    for (who, path) in [
        (&bob, "/v1/account/ai-tokens".to_owned()),
        (&alice, format!("/v1/workspaces/{}/ai-tools", c.s.ws_a)),
        (&alice, format!("/v1/workspaces/{}/audit", c.s.ws_a)),
    ] {
        let text = c.get(who, &path).await.text().await.unwrap();
        assert!(!text.contains(random_part), "{path}");
    }
    let listed = c.mine(&bob).await;
    assert_eq!(listed.tokens, vec![made.token.clone()]);
    assert!(c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn minting_needs_the_password_and_code_and_wrong_ones_are_limited(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    c.switch_on(&alice, c.s.ws_a).await;
    let bob = c.login("bob").await;
    let body = |password: &str, code: Option<String>| json!({ "workspace_id": c.s.ws_a, "name": "AI", "password": password, "code": code });
    let r = c.mint(&bob, body("not my password", None)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "wrong_password");

    // With two-step sign-in on, the code too, used up as at sign-in.
    let setup: Value = c
        .http
        .post(c.url("/v1/account/two-factor/setup"))
        .bearer_auth(&bob)
        .header(FEATURES_HEADER, TWO_FACTOR)
        .json(&json!({ "password": PW }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let secret = totp::decode_secret(setup["secret"].as_str().unwrap()).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
    let code_at = |steps: u64| totp::code_at(&secret, now + steps * totp::PERIOD);
    let r = c
        .http
        .post(c.url("/v1/account/two-factor/enable"))
        .bearer_auth(&bob)
        .header(FEATURES_HEADER, TWO_FACTOR)
        .json(&json!({ "code": code_at(0) }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.mint(&bob, body(PW, None)).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(r).await, "two_factor_required");
    let r = c.mint(&bob, body(PW, Some("000000".into()))).await;
    assert_eq!(error_code(r).await, "invalid_two_factor");
    let next = code_at(1);
    let r = c.mint(&bob, body(PW, Some(next.clone()))).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = c.mint(&bob, body(PW, Some(next))).await;
    assert_eq!(
        error_code(r).await,
        "invalid_two_factor",
        "a code's step works once"
    );

    // Every attempt counts under the password-change key: changing the password and
    // making tokens share one limit, so a stolen session can't guess through either.
    let limit = Config::default().login_attempts.0;
    let mut refused = false;
    for _ in 0..limit {
        let r = c
            .post_json(
                &bob,
                "/v1/account/password",
                &json!({ "current_password": "guess", "new_password": "a new long password" }),
            )
            .await;
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            refused = true;
            break;
        }
    }
    assert!(refused, "the password-change limit filled up");
    let r = c.mint(&bob, body(PW, Some(code_at(2)))).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_token_request_is_checked(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    c.switch_on(&alice, c.s.ws_a).await;
    let bob = c.login("bob").await;
    let ws = c.s.ws_a;
    for (bad, why) in [
        (json!({ "name": "" }), "empty name"),
        (json!({ "name": "a".repeat(41) }), "41 characters"),
        (json!({ "name": "two\nlines" }), "two lines"),
        (json!({ "name": "hidden\u{202e}" }), "a hidden character"),
        (json!({ "expires_in_days": 0 }), "no expiry"),
        (json!({ "expires_in_days": 365 }), "a year"),
        (json!({ "expires_in_days": 91 }), "past 90 days"),
        (json!({ "scopes": ["messages:write"] }), "a write scope"),
    ] {
        let mut body = json!({ "workspace_id": ws, "name": "AI", "password": PW });
        for (k, v) in bad.as_object().unwrap() {
            body[k] = v.clone();
        }
        let r = c.mint(&bob, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{why}");
    }

    // Every token reads channels; the scopes asked for come back once each, in order.
    let r = c
        .mint(
            &bob,
            json!({ "workspace_id": ws, "name": "AI", "password": PW,
                    "scopes": ["members:read", "messages:read", "members:read"],
                    "private_channels": true, "expires_in_days": 90 }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let made: AiTokenCreatedResponse = r.json().await.unwrap();
    assert_eq!(made.token.scopes, AiScope::ALL.to_vec());
    assert!(made.token.private_channels);
    assert_eq!(
        (made.token.expires_at - made.token.created_at).whole_days(),
        90
    );
    let (_, seen) = c.use_token(&made.secret).await;
    assert_eq!(
        seen["scopes"],
        json!(["channels:read", "messages:read", "members:read"])
    );
    assert_eq!(seen["private_channels"], json!(true));

    // A workspace you're not in doesn't exist to you; one with AI tools off is refused.
    let r = c
        .mint(
            &bob,
            json!({ "workspace_id": c.s.ws_b, "name": "AI", "password": PW }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let carol = c.login("carol").await;
    let r = c
        .mint(
            &carol,
            json!({ "workspace_id": c.s.ws_b, "name": "AI", "password": PW }),
        )
        .await;
    assert_eq!(
        r.status(),
        StatusCode::FORBIDDEN,
        "AI tools are off in ws_b"
    );

    // At most five live tokens per person per workspace.
    for _ in 1..5 {
        c.minted(&bob, ws).await;
    }
    let r = c
        .mint(
            &bob,
            json!({ "workspace_id": ws, "name": "AI", "password": PW }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let one = c.mine(&bob).await.tokens[0].id;
    let r = c
        .delete(&bob, &format!("/v1/account/ai-tokens/{one}"))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    c.minted(&bob, ws).await;
}

// ---- The switch ----------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn the_switch_is_off_by_default_and_only_managers_turn_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let tools: AiToolsResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/ai-tools"))
        .await
        .json()
        .await
        .unwrap();
    assert!(!tools.enabled && tools.tokens.is_empty());
    assert!(c.mine(&bob).await.workspaces.is_empty());
    let r = c
        .mint(
            &bob,
            json!({ "workspace_id": ws, "name": "AI", "password": PW }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    assert_eq!(
        c.set_switch(&bob, ws, true).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.set_switch(&carol, ws, true).await.status(),
        StatusCode::NOT_FOUND
    );
    for who in [&bob, &carol] {
        let r = c.get(who, &format!("/v1/workspaces/{ws}/ai-tools")).await;
        assert!(matches!(
            r.status(),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ));
    }
    let r = c.set_switch(&alice, ws, true).await;
    let on: AiToolsResponse = r.json().await.unwrap();
    assert!(on.enabled);
    // Turning it on again changes nothing and isn't recorded twice.
    c.switch_on(&alice, ws).await;
    assert_eq!(c.mine(&bob).await.workspaces, vec![ws]);
    c.minted(&bob, ws).await;
    let audit = c.audit_of(&alice, ws).await;
    let switched: Vec<_> = audit
        .iter()
        .filter(|(a, ..)| *a == AuditAction::AiToolsEnabled)
        .collect();
    assert_eq!(switched.len(), 1, "{audit:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn without_mcp_the_server_doesnt_list_it_or_make_tokens(pool: PgPool) {
    let c = Ai::with_config(pool, Config::default()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let features = ready_features(&c, &alice).await;
    assert!(!features.contains(&MCP.to_owned()), "{features:?}");
    let r = c.set_switch(&alice, c.s.ws_a, true).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let r = c
        .mint(
            &bob,
            json!({ "workspace_id": c.s.ws_a, "name": "AI", "password": PW }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    // What only narrows keeps working.
    assert_eq!(
        c.set_switch(&alice, c.s.ws_a, false).await.status(),
        StatusCode::OK
    );
    assert!(c.mine(&bob).await.tokens.is_empty());
    let r = c.delete(&bob, "/v1/account/ai-tokens").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn with_mcp_the_server_lists_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    let features = ready_features(&c, &alice).await;
    assert!(features.contains(&MCP.to_owned()), "{features:?}");
}

/// The features `ready` names to an app asking for every feature this build has.
async fn ready_features(c: &Ctx, token: &str) -> Vec<String> {
    let features: Vec<&str> = yapp_protocol::version::FEATURES.to_vec();
    let mut ws = hello(c.srv.addr, token, &features).await;
    support::next_matching(&mut ws, "ready", |f| match f {
        ServerFrame::Ready(ready) => Some(ready.features),
        _ => None,
    })
    .await
}

/// A gateway connection to `addr` that has said hello with `token`.
async fn hello(addr: SocketAddr, token: &str, features: &[&str]) -> support::Ws {
    let url = format!("ws://{addr}/v1/gateway");
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: features.iter().map(|f| (*f).to_owned()).collect(),
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ws
}

// ---- Lists, revoking and the audit log -----------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn you_list_and_revoke_your_own_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, first) = c.token_for("bob").await;
    let second = c.minted(&bob, c.s.ws_a).await;
    let listed = c.mine(&bob).await;
    let ids: Vec<_> = listed.tokens.iter().map(|t| t.id).collect();
    assert_eq!(ids, vec![second.token.id, first.token.id], "newest first");

    // Someone else's token is no token at all.
    let alice = c.login("alice").await;
    let r = c
        .delete(&alice, &format!("/v1/account/ai-tokens/{}", first.token.id))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(c.works(&first.secret).await);

    let r = c
        .delete(&bob, &format!("/v1/account/ai-tokens/{}", first.token.id))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .delete(&bob, &format!("/v1/account/ai-tokens/{}", first.token.id))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "revoked already");
    assert_eq!(c.mine(&bob).await.tokens.len(), 1);

    let audit = c.audit_of(&alice, c.s.ws_a).await;
    assert!(audit.contains(&(AuditAction::AiTokenCreated, "My AI".into(), json!("bob"))));
    assert!(audit.contains(&(AuditAction::AiTokenRevoked, "My AI".into(), json!("bob"))));
}

#[sqlx::test(migrations = "./migrations")]
async fn managers_see_members_tokens_and_their_last_use_and_revoke_them(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let tools: AiToolsResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/ai-tools"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(tools.tokens.len(), 1);
    assert_eq!(tools.tokens[0].user.username, "bob");
    assert_eq!(tools.tokens[0].token.last_used_at, None);

    assert!(c.works(&made.secret).await);
    let tools: AiToolsResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/ai-tools"))
        .await
        .json()
        .await
        .unwrap();
    assert!(tools.tokens[0].token.last_used_at.is_some(), "last use");
    let bob = c.login("bob").await;
    assert!(c.mine(&bob).await.tokens[0].last_used_at.is_some());

    // Members and outsiders can't revoke others' tokens.
    let carol = c.login("carol").await;
    let path = format!("/v1/workspaces/{ws}/ai-tools/tokens/{}", made.token.id);
    assert_eq!(c.delete(&bob, &path).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        c.delete(&carol, &path).await.status(),
        StatusCode::NOT_FOUND
    );
    // A token of another workspace isn't this one's to revoke.
    let other = format!(
        "/v1/workspaces/{}/ai-tools/tokens/{}",
        c.s.ws_b, made.token.id
    );
    assert_eq!(
        c.delete(&carol, &other).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.delete(&alice, &path).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(!c.works(&made.secret).await);
    let audit = c.audit_of(&alice, ws).await;
    assert!(audit.contains(&(AuditAction::AiTokenRevoked, "My AI".into(), json!("bob"))));
}

// ---- Confinement: this token here only, and no other token here ----------------------

#[sqlx::test(migrations = "./migrations")]
async fn the_extractor_takes_only_ai_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    let (status, seen) = c.use_token(&made.secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen["user"], "bob");
    assert_eq!(seen["workspace"], json!(c.s.ws_a));
    assert_eq!(seen["token"], json!(made.token.id));

    // A session token, a bot token, made-up ones and none at all are refused.
    let alice = c.login("alice").await;
    let bot =
        c.c.bot_app(&alice, "com.example.dice", &["messages:read"], "")
            .await
            .token;
    for wrong in [
        bob.as_str(),
        bot.as_str(),
        "yapp_mcp_",
        "yapp_mcp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        &made.secret[..made.secret.len() - 1],
        &made.secret.replacen("yapp_mcp_", "yapp_s_", 1),
    ] {
        assert_eq!(c.use_token(wrong).await.0, StatusCode::UNAUTHORIZED);
    }
    let r = c
        .http
        .get(c.probe_url("/test/ai-token"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_ai_token_cant_use_the_api_or_the_gateway(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let token = made.secret.as_str();
    let (ws, general) = (c.s.ws_a, c.s.a_general);
    for path in [
        "/v1/account".to_owned(),
        "/v1/account/ai-tokens".to_owned(),
        "/v1/sessions".to_owned(),
        "/v1/workspaces".to_owned(),
        format!("/v1/workspaces/{ws}/members"),
        format!("/v1/workspaces/{ws}/ai-tools"),
        format!("/v1/workspaces/{ws}/audit"),
        format!("/v1/channels/{general}/messages"),
        format!("/v1/channels/{general}/pins"),
        "/v1/search?q=hello".to_owned(),
        "/v1/dms/requests".to_owned(),
        "/v1/bot/me".to_owned(),
        "/v1/bot/members".to_owned(),
        format!("/v1/bot/channels/{general}/messages"),
    ] {
        let r = c
            .http
            .get(c.probe_url(&path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    for (path, body) in [
        (
            format!("/v1/channels/{general}/messages"),
            json!({ "client_msg_id": uuid::Uuid::now_v7(), "body": "from the AI" }),
        ),
        // What an app may ask people a yes for is for a person to approve.
        (
            format!("/v1/workspaces/{ws}/apps"),
            json!({ "app_id": uuid::Uuid::now_v7(), "version": "1.0.0", "scopes": [] }),
        ),
        (
            format!("/v1/installations/{}/approve", uuid::Uuid::now_v7()),
            json!({ "version": "1.0.0", "scopes": [] }),
        ),
        (
            "/v1/account/ai-tokens".to_owned(),
            json!({ "workspace_id": ws, "name": "AI", "password": PW }),
        ),
    ] {
        let r = c
            .http
            .post(c.probe_url(&path))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let r = c
        .http
        .delete(c.probe_url("/v1/account/ai-tokens"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(c.works(token).await, "and it still works where it should");

    // The gateway closes on it as on any token it doesn't know.
    let mut socket = hello(c.probe, token, &[]).await;
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Close(Some(frame)))) => break u16::from(frame.code),
            Some(Ok(_)) => continue,
            other => panic!("expected a close, got {other:?}"),
        }
    };
    assert_eq!(closed, close::AUTH_FAILED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_request_with_an_origin_is_refused(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let r = c
        .http
        .get(c.probe_url("/test/ai-token"))
        .bearer_auth(&made.secret)
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn failed_lookups_are_limited_per_address(pool: PgPool) {
    let c = Ai::with_config(
        pool,
        Config {
            ai_token_failures_per_address: (3, Duration::from_secs(60)),
            ..with_mcp()
        },
    )
    .await;
    let (_bob, made) = c.token_for("bob").await;
    // Lookups that work never count.
    for _ in 0..5 {
        assert!(c.works(&made.secret).await);
    }
    for _ in 0..3 {
        assert_eq!(
            c.use_token("yapp_mcp_made-up").await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let r = c
        .http
        .get(c.probe_url("/test/ai-token"))
        .bearer_auth("yapp_mcp_made-up")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    // A shared address (a NAT, a tailnet) full of someone else's mistakes doesn't lock
    // out a token that works: only lookups that fail are held to the limit.
    assert!(c.works(&made.secret).await, "a valid token still works");
    assert_eq!(
        c.use_token("yapp_mcp_made-up").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn last_use_is_written_at_most_once_a_minute(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let last_used = || async {
        sqlx::query_scalar::<_, Option<time::OffsetDateTime>>(
            "SELECT last_used_at FROM access_tokens WHERE id = $1",
        )
        .bind(made.token.id.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap()
    };
    assert!(c.works(&made.secret).await);
    let first = last_used().await.expect("written on first use");
    assert!(c.works(&made.secret).await);
    assert_eq!(last_used().await, Some(first), "not again within a minute");
    sqlx::query(
        "UPDATE access_tokens SET last_used_at = now() - interval '2 minutes' WHERE id = $1",
    )
    .bind(made.token.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert!(c.works(&made.secret).await);
    assert!(
        last_used().await.unwrap() > first,
        "written again after a minute"
    );
}

// ---- Races: making a token while something that ends it happens ------------------------

/// How many of `user`'s tokens are live.
async fn live_tokens(c: &Ctx, user: UserId) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM access_tokens \
         WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(user.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap()
}

/// What a token is made with, by its maker, in a workspace.
const WORKSPACE: &str = "SELECT 1 FROM workspaces WHERE id = ANY($1) FOR UPDATE";
const MEMBER: &str = "SELECT 1 FROM memberships WHERE user_id = ANY($1) FOR UPDATE";
/// As a change to the account holds it: what's written about its owner goes on.
const OWNER: &str = "SELECT 1 FROM users WHERE id = ANY($1) FOR NO KEY UPDATE";

#[sqlx::test(migrations = "./migrations")]
async fn a_token_made_during_a_password_change_doesnt_survive_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    c.switch_on(&alice, c.s.ws_a).await;
    let bob = c.login("bob").await;
    let mint = |password: &str| {
        let body = json!({ "workspace_id": c.s.ws_a, "name": "Race", "password": password });
        c.mint(&bob, body)
    };
    let change = async |old: &str, new: &str| {
        let body = json!({ "current_password": old, "new_password": new });
        let r = c.post_json(&bob, "/v1/account/password", &body).await;
        r.status()
    };
    // The change comes after the password was found right, and before the token is made.
    let held = c.hold(WORKSPACE, &[c.s.ws_a.as_uuid()]).await;
    let new = "second long password";
    let (minted, changed) = c.overtaken(held, mint(PW), change(PW, new)).await;
    assert_eq!(changed, StatusCode::NO_CONTENT);
    assert_eq!(minted.status(), StatusCode::FORBIDDEN);
    assert_eq!(live_tokens(&c, c.s.bob).await, 0);

    // The token goes first, and the change revokes it.
    let held = c.hold(OWNER, &[c.s.bob.as_uuid()]).await;
    let changing = change(new, "third long password");
    let (minted, changed) = c.one_behind_the_other(held, mint(new), changing).await;
    assert_eq!(minted.status(), StatusCode::CREATED);
    assert_eq!(changed, StatusCode::NO_CONTENT);
    assert_eq!(live_tokens(&c, c.s.bob).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_token_made_while_leaving_doesnt_survive_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    c.switch_on(&alice, c.s.ws_a).await;
    let bob = c.login("bob").await;
    let mint = || {
        let body = json!({ "workspace_id": c.s.ws_a, "name": "Race", "password": PW });
        c.mint(&bob, body)
    };
    let path = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    // Leaving goes first, and the workspace is no longer his.
    let held = c.hold(MEMBER, &[c.s.bob.as_uuid()]).await;
    let (left, minted) = c
        .one_behind_the_other(held, c.delete(&bob, &path), mint())
        .await;
    assert_eq!(left.status(), StatusCode::NO_CONTENT);
    assert_eq!(minted.status(), StatusCode::NOT_FOUND);
    assert_eq!(live_tokens(&c, c.s.bob).await, 0);

    // The token goes first, and leaving revokes it.
    rejoin(&c, c.s.ws_a, c.s.bob).await;
    let held = c.hold(OWNER, &[c.s.bob.as_uuid()]).await;
    let (minted, left) = c
        .one_behind_the_other(held, mint(), c.delete(&bob, &path))
        .await;
    assert_eq!(minted.status(), StatusCode::CREATED);
    assert_eq!(left.status(), StatusCode::NO_CONTENT);
    assert_eq!(live_tokens(&c, c.s.bob).await, 0);
}

/// Being removed takes the workspace, and then writes of the person in the log: making a
/// token takes both in that order too, or each would wait for the other.
#[sqlx::test(migrations = "./migrations")]
async fn making_a_token_and_being_removed_dont_wait_for_each_other(pool: PgPool) {
    let c = Ai::new(pool).await;
    let alice = c.login("alice").await;
    c.switch_on(&alice, c.s.ws_a).await;
    let bob = c.login("bob").await;
    let held = c.hold(MEMBER, &[c.s.bob.as_uuid()]).await;
    let member = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    let mint = json!({ "workspace_id": c.s.ws_a, "name": "Race", "password": PW });
    let removing = c.delete(&alice, &member);
    let (removed, minted) = c
        .one_behind_the_other(held, removing, c.mint(&bob, mint))
        .await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(minted.status(), StatusCode::NOT_FOUND);
    assert_eq!(live_tokens(&c, c.s.bob).await, 0);
}

// ---- Every way a token ends ----------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn an_expired_token_ends(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    sqlx::query(
        "UPDATE access_tokens SET created_at = now() - interval '31 days', \
         expires_at = now() - interval '1 day' WHERE id = $1",
    )
    .bind(made.token.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn revoke_all_ends_every_token_of_yours(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, first) = c.token_for("bob").await;
    let second = c.minted(&bob, c.s.ws_a).await;
    let alice = c.login("alice").await;
    let alices = c.minted(&alice, c.s.ws_a).await;
    let r = c.delete(&bob, "/v1/account/ai-tokens").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(!c.works(&first.secret).await);
    assert!(!c.works(&second.secret).await);
    assert!(c.works(&alices.secret).await, "only the caller's");
    assert!(c.mine(&bob).await.tokens.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn switching_ai_tools_off_ends_every_token_for_good(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let alice = c.login("alice").await;
    let r = c.set_switch(&alice, c.s.ws_a, false).await;
    let off: AiToolsResponse = r.json().await.unwrap();
    assert!(!off.enabled && off.tokens.is_empty());
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
    c.switch_on(&alice, c.s.ws_a).await;
    assert!(!c.works(&made.secret).await, "turning it on starts empty");
    let audit = c.audit_of(&alice, c.s.ws_a).await;
    assert!(
        audit
            .iter()
            .any(|(a, ..)| *a == AuditAction::AiToolsDisabled)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_password_change_ends_your_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    let r = c
        .post_json(
            &bob,
            "/v1/account/password",
            &json!({ "current_password": PW, "new_password": "a new long password" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_ends_your_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    let codes: RecoveryCodesResponse = c
        .post_json(
            &bob,
            "/v1/account/recovery-codes",
            &json!({ "password": PW }),
        )
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .post_json(
            &bob,
            "/v1/account/recovery-codes/confirm",
            &json!({ "batch": codes.batch }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.works(&made.secret).await);
    let r = c
        .http
        .post(c.url("/v1/account/recover"))
        .json(&json!({
            "username": "bob",
            "recovery_code": codes.recovery_codes[0],
            "new_password": "a new long password",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_resetting_two_step_sign_in_ends_your_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let username = Username::parse("bob").unwrap();
    yapp_server::two_factor::turn_off_by_operator(&c.pool, &username)
        .await
        .unwrap()
        .unwrap();
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_to_delete_your_account_ends_your_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    let r = c
        .http
        .post(c.url("/v1/account/delete"))
        .bearer_auth(&bob)
        .header(FEATURES_HEADER, ACCOUNT)
        .json(&json!({ "password": PW, "username": "bob", "delete_messages": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn leaving_ends_your_token_and_rejoining_doesnt_revive_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, made) = c.token_for("bob").await;
    let r = c
        .delete(
            &bob,
            &format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
    rejoin(&c, c.s.ws_a, c.s.bob).await;
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn being_removed_ends_your_token(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let alice = c.login("alice").await;
    let r = c
        .delete(
            &alice,
            &format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn being_banned_ends_your_token(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    let alice = c.login("alice").await;
    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{}/bans/{}", c.s.ws_a, c.s.bob)))
        .bearer_auth(&alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    assert!(c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_token_works_only_while_the_membership_is_older_than_it(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    // Were a membership ever to come back without `remove_in` revoking the token (a
    // path added later, a restore), the token still wouldn't work.
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.works(&made.secret).await, "no membership");
    rejoin(&c, c.s.ws_a, c.s.bob).await;
    assert!(!c.revoked_at_is_set(made.token.id).await);
    assert!(!c.works(&made.secret).await, "a membership younger than it");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operators_switch_stops_every_token(pool: PgPool) {
    let c = Ai::new(pool.clone()).await;
    let (_bob, made) = c.token_for("bob").await;
    assert!(c.works(&made.secret).await);
    // The same database, served by a server started without `--mcp`.
    let state = AppState::with_config(server_pool(&pool), Config::default());
    let off = serve_with_probe(state).await;
    let r = c
        .http
        .get(format!("http://{off}/test/ai-token"))
        .bearer_auth(&made.secret)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_account_or_a_workspace_switched_off_by_hand_stops_its_tokens(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (_bob, made) = c.token_for("bob").await;
    // Checked on every call, not only revoked once: a row flipped some other way (an
    // operator's SQL) stops the token too.
    sqlx::query("UPDATE workspaces SET ai_tools_enabled = false WHERE id = $1")
        .bind(c.s.ws_a.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.works(&made.secret).await);
    sqlx::query("UPDATE workspaces SET ai_tools_enabled = true WHERE id = $1")
        .bind(c.s.ws_a.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.works(&made.secret).await);
    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.works(&made.secret).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn ended_tokens_are_deleted_after_30_days(pool: PgPool) {
    let c = Ai::new(pool).await;
    let (bob, old) = c.token_for("bob").await;
    let recent = c.minted(&bob, c.s.ws_a).await;
    let live = c.minted(&bob, c.s.ws_a).await;
    sqlx::query("UPDATE access_tokens SET revoked_at = now() - interval '31 days' WHERE id = $1")
        .bind(old.token.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_tokens SET revoked_at = now() - interval '29 days' WHERE id = $1")
        .bind(recent.token.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    // Not how many it took: the server's own first pass may only come now, and take them.
    yapp_server::ai_tokens::prune(&c.pool).await.unwrap();
    let left: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM access_tokens ORDER BY id")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    let mut expected = vec![recent.token.id.as_uuid(), live.token.id.as_uuid()];
    expected.sort();
    assert_eq!(left, expected);
}

/// `user` joins `ws` again (as a join link would), now.
async fn rejoin(c: &Ctx, ws: WorkspaceId, user: UserId) {
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(ws.as_uuid())
        .bind(user.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
}
