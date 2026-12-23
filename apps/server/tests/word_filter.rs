//! The word filter (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): owners and
//! admins list words that block a message or hold it for a moderator. A blocked message
//! reaches no one and its sender sees the workspace's note; a held one reaches no one
//! until a moderator releases it. Edits are screened too, and moderators are exempt.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, HistoryResponse, MessageDto};
use yapp_protocol::peace::{HeldResponse, WordFilterResponse};
use yapp_protocol::version::{FEATURES_HEADER, MODERATION};

impl Ctx {
    async fn filter(
        &self,
        token: &str,
        ws: WorkspaceId,
        pattern: &str,
        action: &str,
    ) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/workspaces/{ws}/word-filter"),
            &json!({ "pattern": pattern, "action": action }),
        )
        .await
    }

    /// Post `text` in `ch` as an app speaking `moderation.v1`, with this key.
    async fn say_as_new_app(
        &self,
        token: &str,
        ch: ChannelId,
        key: ClientMessageId,
        text: &str,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/messages")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, MODERATION)
            .json(&json!({ "client_message_id": key, "body": text }))
            .send()
            .await
            .unwrap()
    }

    async fn history_bodies(&self, token: &str, ch: ChannelId) -> Vec<String> {
        let r = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await;
        let h: HistoryResponse = r.json().await.unwrap();
        h.messages.into_iter().map(|m| m.body).collect()
    }

    async fn held(&self, token: &str, ws: WorkspaceId) -> reqwest::Response {
        self.get(token, &format!("/v1/workspaces/{ws}/held")).await
    }
}

/// No message frame arrives on `ws` for a while.
async fn no_message(ws: &mut Ws) {
    let until = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        if let Ok(Some(frame)) = ServerFrame::decode(&t) {
            assert!(
                !matches!(
                    frame,
                    ServerFrame::MessageCreated { .. } | ServerFrame::ThreadReply { .. }
                ),
                "unexpected {frame:?}"
            );
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_filtered_word_never_reaches_other_readers(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.filter(&alice, ws, "darn", "block").await.status(),
        StatusCode::CREATED
    );
    let r = c
        .put_json(
            &alice,
            &format!("/v1/workspaces/{ws}/word-filter/note"),
            &json!({ "note": "Keep it kind here" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let root = c.said(&bob, ch, "a fine thread").await;
    let mut alices_app = c.gateway(&alice).await;

    let r = c.say(&bob, ch, "well DARN it").await;
    assert_eq!(
        r.status(),
        StatusCode::BAD_REQUEST,
        "older apps mark it failed"
    );
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "filtered");
    assert_eq!(v["error"]["message"], "Keep it kind here");
    // A thread reply, a forum-free channel's poll and a mention go nowhere either.
    let r = c
        .post(
            &bob,
            ch,
            json!({ "client_message_id": ClientMessageId::new(), "body": "d4rn",
                "thread_root": root }),
        )
        .await;
    assert_eq!(error_code(r).await, "filtered");
    let r = c
        .post(
            &bob,
            ch,
            json!({ "client_message_id": ClientMessageId::new(), "body": "",
                "poll": { "question": "which?", "options": ["fine", "darn"] } }),
        )
        .await;
    assert_eq!(error_code(r).await, "filtered");
    let r = c.say(&bob, ch, "@alice d a r n").await;
    assert_eq!(error_code(r).await, "filtered");

    no_message(&mut alices_app).await;
    assert!(
        c.history_bodies(&alice, ch)
            .await
            .iter()
            .all(|b| !b.to_lowercase().contains("darn") && !b.contains("d a r n"))
    );
    let found = c
        .http
        .get(c.url("/v1/search"))
        .query(&[("q", "darn")])
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    let found: Value = found.json().await.unwrap();
    assert_eq!(
        found["messages"].as_array().map(Vec::len),
        Some(0),
        "{found}"
    );
    let thread: Value = c
        .get(&alice, &format!("/v1/channels/{ch}/threads/{root}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(!thread.to_string().contains("d4rn"), "{thread}");
    // An innocent longer word passes.
    assert_eq!(
        c.say(&bob, ch, "darned socks").await.status(),
        StatusCode::CREATED
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_held_message_reaches_readers_only_when_released(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.filter(&alice, ws, "heck", "hold").await.status(),
        StatusCode::CREATED
    );
    let mut alices_app = c.gateway_with(&alice, &["resume.v1", MODERATION]).await;

    // An app that knows is told it's held, never which entry matched.
    let key = ClientMessageId::new();
    let r = c.say_as_new_app(&bob, ch, key, "oh heck").await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let receipt: Value = r.json().await.unwrap();
    assert_eq!(receipt["client_message_id"], json!(key));
    assert!(receipt.get("matched").is_none(), "{receipt}");
    assert!(!receipt.to_string().contains("heck"), "{receipt}");
    // Sent again: held still, once.
    let again: Value = c
        .say_as_new_app(&bob, ch, key, "oh heck")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(again, receipt);
    // An older app is refused, so it never shows it as sent; it is held all the same.
    let r = c.say(&bob, ch, "what the heck").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "filtered");
    assert_eq!(
        v["error"]["message"],
        "Your message is waiting for a moderator"
    );

    next_matching(&mut alices_app, "held.changed", |f| match f {
        ServerFrame::HeldChanged { workspace_id } if workspace_id == ws => Some(()),
        _ => None,
    })
    .await;
    assert!(
        c.history_bodies(&alice, ch)
            .await
            .iter()
            .all(|b| !b.contains("heck"))
    );
    assert_eq!(c.held(&bob, ws).await.status(), StatusCode::FORBIDDEN);
    let held: HeldResponse = c.held(&alice, ws).await.json().await.unwrap();
    assert_eq!(held.held.len(), 2);
    assert_eq!(held.held[0].body, "oh heck");
    assert_eq!(held.held[0].matched, "heck");
    assert_eq!(held.held[0].author.id, c.s.bob);

    let r = c
        .post_json(
            &alice,
            &format!("/v1/held/{}/release", held.held[0].id),
            &json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let released = next_matching(&mut alices_app, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(released.body, "oh heck");
    assert_eq!(released.client_message_id, key, "the author's app knows it");
    let history: HistoryResponse = c
        .get(&alice, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert!(
        history
            .messages
            .iter()
            .any(|m: &MessageDto| m.id == released.id)
    );
    // Sent again after release: the message, not a hold.
    let r = c.say_as_new_app(&bob, ch, key, "oh heck").await;
    assert_eq!(r.status(), StatusCode::OK);

    let r = c
        .delete(&alice, &format!("/v1/held/{}", held.held[1].id))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let held: HeldResponse = c.held(&alice, ws).await.json().await.unwrap();
    assert!(held.held.is_empty());
    assert!(
        c.history_bodies(&alice, ch)
            .await
            .iter()
            .all(|b| b != "what the heck")
    );
    let r = c
        .delete(&alice, &format!("/v1/held/{}", uuid::Uuid::now_v7()))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/audit"))
        .await
        .json()
        .await
        .unwrap();
    let actions: Vec<AuditAction> = log.entries.iter().map(|e| e.action).collect();
    assert_eq!(
        actions
            .iter()
            .filter(|a| **a == AuditAction::MessageHeld)
            .count(),
        2
    );
    assert!(actions.contains(&AuditAction::MessageReleased));
    assert!(actions.contains(&AuditAction::WordFilterChanged));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_cannot_slip_a_filtered_word_in(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.filter(&alice, ws, "heck", "hold").await.status(),
        StatusCode::CREATED
    );
    let said = c.said(&bob, ch, "hello").await;
    // A hold is a block on an edit: it can't be held without hiding the original.
    let r = c.edit(&bob, ch, said, "oh h3ck").await;
    assert_eq!(error_code(r).await, "filtered");
    assert_eq!(c.history_bodies(&alice, ch).await, vec!["hello".to_owned()]);
    assert_eq!(
        c.edit(&bob, ch, said, "hello there").await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_owners_and_admins_manage_the_filter(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    assert_eq!(
        c.filter(&bob, ws, "darn", "block").await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.filter(&moderator, ws, "darn", "block").await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c.filter(&alice, ws, "Darn*", "block").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let entry: Value = r.json().await.unwrap();
    assert_eq!(entry["pattern"], "darn*");
    // The same after normalizing: a duplicate.
    assert_eq!(
        error_code(c.filter(&alice, ws, "d4rn*", "hold").await).await,
        "name_taken"
    );
    assert_eq!(
        error_code(c.filter(&alice, ws, "!", "block").await).await,
        "invalid_request"
    );
    assert_eq!(
        error_code(c.filter(&alice, ws, "darn", "maybe").await).await,
        "invalid_request"
    );
    let list: WordFilterResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/word-filter"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(list.entries.len(), 1);
    assert_eq!(
        c.get(&bob, &format!("/v1/workspaces/{ws}/word-filter"))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let r = c
        .delete(
            &alice,
            &format!("/v1/workspaces/{ws}/word-filter/{}", list.entries[0].id),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .delete(
            &alice,
            &format!("/v1/workspaces/{ws}/word-filter/{}", list.entries[0].id),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// Someone who handles reports decides on the messages of people below them, not on their
/// own or a colleague's.
#[sqlx::test(migrations = "./migrations")]
async fn a_held_message_is_for_someone_above_its_author(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (kim, kims) = c.joined("kim", ws, "member").await;
    let (_, mias) = c.joined("mia", ws, "member").await;
    let r = c.filter(&alice, ws, "heck", "hold").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    // Bob and kim handle reports, and are held to the filter all the same.
    let role = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO workspace_roles (id, workspace_id, name, switches, staff) \
         VALUES ($1, $2, 'Reports', '{handle_reports}', true)",
    )
    .bind(role)
    .bind(ws.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    for who in [c.s.bob, kim] {
        sqlx::query(
            "INSERT INTO member_roles (workspace_id, user_id, role_id) VALUES ($1, $2, $3)",
        )
        .bind(ws.as_uuid())
        .bind(who.as_uuid())
        .bind(role)
        .execute(&c.pool)
        .await
        .unwrap();
    }
    for (who, text) in [
        (&bob, "heck, bob"),
        (&kims, "heck, kim"),
        (&mias, "heck, mia"),
    ] {
        let r = c
            .say_as_new_app(who, ch, ClientMessageId::new(), text)
            .await;
        assert_eq!(r.status(), StatusCode::ACCEPTED, "{text}");
    }
    let held: HeldResponse = c.held(&bob, ws).await.json().await.unwrap();
    let of = |text: &str| held.held.iter().find(|h| h.body == text).unwrap().id;
    for theirs in ["heck, bob", "heck, kim"] {
        let id = of(theirs);
        let release = format!("/v1/held/{id}/release");
        let r = c.post_json(&bob, &release, &json!({})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{theirs}");
        let r = c.delete(&bob, &format!("/v1/held/{id}")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{theirs}");
    }
    let release = format!("/v1/held/{}/release", of("heck, mia"));
    let r = c.post_json(&bob, &release, &json!({})).await;
    assert!(r.status().is_success(), "a member's: {}", r.status());
    let r = c
        .delete(&alice, &format!("/v1/held/{}", of("heck, bob")))
        .await;
    assert!(
        r.status().is_success(),
        "the owner's to say: {}",
        r.status()
    );
}
