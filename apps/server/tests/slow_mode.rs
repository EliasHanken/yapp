//! Slow mode (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): seconds between one
//! person's posts in a channel, enforced by the server, kept across a restart; those who
//! may set it are exempt.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse};
use yapp_protocol::version::MODERATION;

/// The slow mode `token`'s app (speaking `moderation.v1`) is shown for `ch`.
async fn shown_slow_mode(c: &Ctx, token: &str, ch: yapp_domain::ChannelId) -> u32 {
    let list: ListWorkspacesResponse = c
        .http
        .get(c.url("/v1/workspaces"))
        .bearer_auth(token)
        .header("yapp-features", MODERATION)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    list.workspaces
        .iter()
        .flat_map(|w| &w.channels)
        .find(|x| x.id == ch)
        .unwrap()
        .slow_mode_s
}

#[sqlx::test(migrations = "./migrations")]
async fn slow_mode_is_enforced_by_the_server_not_the_composer(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ch = c.s.a_general;
    let (_, moderator) = c.joined("mona", c.s.ws_a, "moderator").await;
    let bob = c.login("bob").await;

    assert_eq!(c.set_slow_mode(&bob, ch, 10).await, StatusCode::FORBIDDEN);
    for bad in [1, 4, 21_601] {
        assert_eq!(
            c.set_slow_mode(&moderator, ch, bad).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(
        c.set_slow_mode(&moderator, ch, 10).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(shown_slow_mode(&c, &bob, ch).await, 10);

    assert_eq!(c.say(&bob, ch, "one").await.status(), StatusCode::CREATED);
    let r = c.say(&bob, ch, "two").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=10).contains(&retry), "{retry}");
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["limit"], "slow_mode");

    // A thread reply in the same channel waits too.
    let root: Value = c
        .say(&c.login("alice").await, ch, "a root")
        .await
        .json()
        .await
        .unwrap();
    let reply = json!({ "client_message_id": yapp_domain::ClientMessageId::new(),
        "body": "r", "thread_root": root["id"] });
    let r = c.post(&bob, ch, reply).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);

    // Off again: posting is free.
    assert_eq!(
        c.set_slow_mode(&moderator, ch, 0).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.say(&bob, ch, "three").await.status(), StatusCode::CREATED);

    let log: AuditLogResponse = c
        .get(&moderator, &format!("/v1/workspaces/{}/audit", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    let changes = log
        .entries
        .iter()
        .filter(|e| e.action == AuditAction::SlowModeChanged)
        .count();
    assert_eq!(changes, 2, "audited");
}

#[sqlx::test(migrations = "./migrations")]
async fn slow_mode_survives_a_restart(pool: PgPool) {
    let mut c = Ctx::new(pool).await;
    let ch = c.s.a_general;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    assert_eq!(
        c.set_slow_mode(&alice, ch, 60).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.say(&bob, ch, "one").await.status(), StatusCode::CREATED);
    c.restart().await;
    let r = c.say(&bob, ch, "two").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn moderators_are_exempt(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ch = c.s.a_general;
    let (_, moderator) = c.joined("mona", c.s.ws_a, "moderator").await;
    let alice = c.login("alice").await;
    assert_eq!(
        c.set_slow_mode(&alice, ch, 60).await,
        StatusCode::NO_CONTENT
    );
    // The word filter (beta slice 5b's second part) spares them too.
    let r = c
        .post_json(
            &alice,
            &format!("/v1/workspaces/{}/word-filter", c.s.ws_a),
            &serde_json::json!({ "pattern": "darn", "action": "block" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    for who in [&moderator, &alice] {
        for text in ["one", "two darn"] {
            assert_eq!(c.say(who, ch, text).await.status(), StatusCode::CREATED);
        }
    }
    // A member is not.
    let bob = c.login("bob").await;
    assert_eq!(error_code(c.say(&bob, ch, "darn").await).await, "filtered");
    c.say(&bob, ch, "one").await;
    let r = c.say(&bob, ch, "two").await;
    assert_eq!(error_code(r).await, "rate_limited");
}
