//! Personal AI tokens and the AI tools switch in the app's core (`mcp.v1`, ADR-0020),
//! against the real server: an admin turns AI tools on, a member makes a token with
//! their password (and two-step code) and gets it once with configs to copy, lists and
//! revokes it; the admin sees members' tokens without the token and revokes them;
//! turning AI tools off ends them all; and without `--mcp` nothing that widens is sent.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually, server_config};
use yapp_client_core::ai_tokens::config_name;
use yapp_client_core::two_factor::{NOT_A_CODE, WRONG_CODE};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::WorkspaceId;
use yapp_protocol::ai_tokens::{AiScope, CreateAiTokenRequest, TOKEN_PREFIX};
use yapp_server::app::Config;
use yapp_server::two_factor::totp;

async fn online(c: &ClientHandle) {
    assert!(
        eventually(Duration::from_secs(10), || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

/// A server started with `--mcp`.
async fn with_mcp(pool: PgPool) -> Env {
    Env::with_config(
        pool,
        Config {
            mcp: true,
            ..server_config()
        },
    )
    .await
}

/// What the page sends for a token called `name` in `workspace`.
fn ask(workspace: WorkspaceId, name: &str, password: &str) -> CreateAiTokenRequest {
    CreateAiTokenRequest {
        workspace_id: workspace,
        name: name.into(),
        scopes: vec![AiScope::MessagesRead],
        private_channels: false,
        expires_in_days: 7,
        password: password.into(),
        code: None,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_member_makes_a_token_sees_it_once_and_revokes_it(pool: PgPool) {
    let env = with_mcp(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(bob.server_has_ai_tools());
    let ws = env.s.ws_a;

    let before = bob.ai_tokens().await.unwrap();
    assert!(before.workspaces.is_empty(), "off by default");
    let e = bob.create_ai_token(ask(ws, "AI", PW)).await.unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");

    let page = alice.set_workspace_ai_tools(ws, true).await.unwrap();
    assert!(page.enabled && page.tokens.is_empty());
    assert_eq!(bob.ai_tokens().await.unwrap().workspaces, [ws]);

    let e = bob
        .create_ai_token(ask(ws, "AI", "not my password"))
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");

    let made = bob
        .create_ai_token(ask(ws, "  Claude on my laptop  ", PW))
        .await
        .unwrap();
    assert_eq!(made.token.name, "Claude on my laptop");
    assert_eq!(made.token.workspace_id, ws);
    assert_eq!(
        made.token.scopes,
        [AiScope::ChannelsRead, AiScope::MessagesRead]
    );
    assert!(!made.token.private_channels);
    let origin = env.origin().to_string();
    assert_eq!(
        made.endpoint(),
        format!("{}/v1/mcp", origin.trim_end_matches('/'))
    );
    // Plain `assert!`s: a failure never prints the token.
    assert!(made.secret().starts_with(TOKEN_PREFIX));
    assert!(
        !format!("{made:?}").contains(made.secret()),
        "Debug hides it"
    );
    let name = config_name("Workspace A");
    assert!(made.http_config(&name).contains(made.secret()));
    assert!(made.stdio_config(&name).contains(made.secret()));

    let mine = bob.ai_tokens().await.unwrap();
    assert_eq!(mine.tokens.len(), 1);
    assert_eq!(mine.tokens[0].id, made.token.id);
    assert_eq!(mine.tokens[0].last_used_at, None, "never used yet");

    bob.revoke_ai_token(made.token.id).await.unwrap();
    assert!(bob.ai_tokens().await.unwrap().tokens.is_empty());
    let e = bob.revoke_ai_token(made.token.id).await.unwrap_err();
    assert!(matches!(e, ClientError::NotFound), "{e:?}");

    bob.create_ai_token(ask(ws, "One", PW)).await.unwrap();
    bob.create_ai_token(ask(ws, "Two", PW)).await.unwrap();
    assert_eq!(bob.ai_tokens().await.unwrap().tokens.len(), 2);
    bob.revoke_all_ai_tokens().await.unwrap();
    assert!(bob.ai_tokens().await.unwrap().tokens.is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_admin_sees_members_tokens_revokes_them_and_switches_off(pool: PgPool) {
    let env = with_mcp(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;

    let e = bob.workspace_ai_tools(ws).await.unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");
    let e = bob.set_workspace_ai_tools(ws, true).await.unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");

    alice.set_workspace_ai_tools(ws, true).await.unwrap();
    let first = bob.create_ai_token(ask(ws, "First", PW)).await.unwrap();
    let second = bob.create_ai_token(ask(ws, "Second", PW)).await.unwrap();
    let page = alice.workspace_ai_tools(ws).await.unwrap();
    assert!(page.enabled);
    let names: Vec<_> = page.tokens.iter().map(|t| t.token.name.as_str()).collect();
    assert_eq!(names, ["Second", "First"], "newest first");
    assert!(page.tokens.iter().all(|t| t.user.username == "bob"));

    alice
        .revoke_member_ai_token(ws, first.token.id)
        .await
        .unwrap();
    let left: Vec<_> = bob
        .ai_tokens()
        .await
        .unwrap()
        .tokens
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(left, [second.token.id]);

    let off = alice.set_workspace_ai_tools(ws, false).await.unwrap();
    assert!(!off.enabled && off.tokens.is_empty(), "every token ended");
    let mine = bob.ai_tokens().await.unwrap();
    assert!(mine.tokens.is_empty() && mine.workspaces.is_empty());
    let on = alice.set_workspace_ai_tools(ws, true).await.unwrap();
    assert!(on.tokens.is_empty(), "on again starts empty");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn with_two_step_sign_in_a_token_needs_the_code(pool: PgPool) {
    let env = with_mcp(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    alice.set_workspace_ai_tools(ws, true).await.unwrap();

    let setup = bob.two_factor_setup(PW).await.unwrap();
    let key = totp::decode_secret(&setup.secret).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
    let code_at = |steps: u64| totp::code_at(&key, now + steps * totp::PERIOD);
    bob.two_factor_enable(&code_at(0)).await.unwrap();

    let e = bob.create_ai_token(ask(ws, "AI", PW)).await.unwrap_err();
    assert!(matches!(e, ClientError::TwoFactorRequired), "{e:?}");
    let not_a_code = CreateAiTokenRequest {
        code: Some("12".into()),
        ..ask(ws, "AI", PW)
    };
    let e = bob.create_ai_token(not_a_code).await.unwrap_err();
    assert!(
        matches!(&e, ClientError::Refused(m) if m == NOT_A_CODE),
        "{e:?}"
    );
    let wrong = CreateAiTokenRequest {
        code: Some("000000".into()),
        ..ask(ws, "AI", PW)
    };
    let e = bob.create_ai_token(wrong).await.unwrap_err();
    assert!(
        matches!(&e, ClientError::Refused(m) if m == WRONG_CODE),
        "{e:?}"
    );

    // As people type it, with the authenticator app's space.
    let next = code_at(1);
    let typed = format!("{} {}", &next[..3], &next[3..]);
    let right = CreateAiTokenRequest {
        code: Some(typed),
        ..ask(ws, "AI", PW)
    };
    let made = bob.create_ai_token(right).await.unwrap();
    assert!(made.secret().starts_with(TOKEN_PREFIX));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_mcp_nothing_that_widens_is_sent(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(!bob.server_has_ai_tools(), "not listed without --mcp");

    let e = bob.create_ai_token(ask(ws, "AI", PW)).await.unwrap_err();
    assert!(
        matches!(e, ClientError::ServerOutdated),
        "refused here: {e:?}"
    );
    let e = alice.set_workspace_ai_tools(ws, true).await.unwrap_err();
    assert!(matches!(e, ClientError::ServerOutdated), "{e:?}");

    // What only narrows, or reads, goes through as the server allows.
    assert!(bob.ai_tokens().await.unwrap().tokens.is_empty());
    let off = alice.set_workspace_ai_tools(ws, false).await.unwrap();
    assert!(!off.enabled);
    bob.revoke_all_ai_tokens().await.unwrap();
}
