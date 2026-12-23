//! Remind me (`reminders.v1`, beta slice 9). A reminder is its owner's alone: set on a
//! message they can read, listed only to them, and told only to their own devices that
//! speak reminders. At its time it comes due once; "only if nobody replies" drops it if
//! someone else wrote after the message; and one on a message its owner can no longer
//! read (or that was deleted) never comes due and is never listed, so it can't reveal
//! the message.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::MessageDto;
use yapp_protocol::reminders::{ReminderDto, RemindersResponse};
use yapp_server::app::Config;

const QUIET: Duration = Duration::from_millis(300);
const FEATURES: &[&str] = &["resume.v1", "threads.v1", "reminders.v1"];

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        sends_per_user: (100, Duration::from_secs(10)),
        ..Config::default()
    }
}

fn in_ms(ms: i64) -> String {
    let at = OffsetDateTime::now_utc() + time::Duration::milliseconds(ms);
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, body: Value) -> MessageDto {
        let mut body = body;
        body["client_message_id"] = json!(uuid::Uuid::now_v7());
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn remind(
        &self,
        token: &str,
        ch: ChannelId,
        message: MessageId,
        body: Value,
    ) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/messages/{message}/reminder")))
            .bearer_auth(token)
            .header("yapp-features", "threads.v1, reminders.v1")
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// The time of the reminders on `messages` has come. Set for later and moved here, they
    /// come due only once a test has seen what comes before, however slow the machine.
    async fn time_comes(&self, messages: &[MessageId]) {
        let messages: Vec<_> = messages.iter().map(|m| m.as_uuid()).collect();
        let set = "UPDATE message_reminders SET remind_at = now() WHERE message_id = ANY($1)";
        let moved = sqlx::query(set).bind(messages).execute(&self.pool).await;
        assert!(moved.unwrap().rows_affected() > 0);
    }

    async fn clear(&self, token: &str, ch: ChannelId, message: MessageId) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/channels/{ch}/messages/{message}/reminder")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn reminders(&self, token: &str) -> Vec<ReminderDto> {
        let r = self
            .http
            .get(self.url("/v1/reminders"))
            .bearer_auth(token)
            .header("yapp-features", "threads.v1, reminders.v1")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<RemindersResponse>().await.unwrap().reminders
    }
}

/// Nothing `pick` takes arrives for a little while.
async fn nothing(ws: &mut Ws, pick: impl Fn(&ServerFrame) -> bool) {
    let until = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        if let Ok(Some(frame)) = ServerFrame::decode(&t) {
            assert!(!pick(&frame), "unexpected {frame:?}");
        }
    }
}

fn changed(f: ServerFrame) -> Option<()> {
    matches!(f, ServerFrame::RemindersChanged).then_some(())
}

/// Wait up to `secs` for `check` to hold.
async fn eventually<F: std::future::Future<Output = bool>>(
    secs: u64,
    mut check: impl FnMut() -> F,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "not in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reminder_is_its_owners_alone_and_comes_due_once(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.say(&bob, ch, json!({"body": "the deploy plan"})).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut alice_old = c.gateway(&alice).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;

    let r = c
        .remind(&alice, ch, m.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let set: ReminderDto = r.json().await.unwrap();
    assert_eq!((set.message.id, set.due_since), (m.id, None));
    next_matching(&mut alice_ws, "reminders.changed", changed).await;
    assert_eq!(c.reminders(&alice).await, std::slice::from_ref(&set));
    assert!(
        c.reminders(&bob).await.is_empty(),
        "Bob has none, and can't see Alice's"
    );
    nothing(&mut bob_ws, |f| matches!(f, ServerFrame::RemindersChanged)).await;
    // Bob clearing "it" clears nothing of Alice's.
    assert_eq!(
        c.clear(&bob, ch, m.id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.reminders(&alice).await.len(), 1);

    // At its time it comes due, told once to Alice's devices that speak reminders.
    c.time_comes(&[m.id]).await;
    next_matching(&mut alice_ws, "reminders.changed", changed).await;
    let due = c.reminders(&alice).await;
    assert_eq!(due.len(), 1);
    let since = due[0].due_since.expect("due");
    nothing(&mut alice_ws, |f| {
        matches!(f, ServerFrame::RemindersChanged)
    })
    .await;
    nothing(&mut alice_old, |f| {
        matches!(f, ServerFrame::RemindersChanged)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(c.reminders(&alice).await[0].due_since, Some(since), "once");

    // Cleared, it's gone, and her devices hear of it.
    assert_eq!(
        c.clear(&alice, ch, m.id).await.status(),
        StatusCode::NO_CONTENT
    );
    next_matching(&mut alice_ws, "reminders.changed", changed).await;
    assert!(c.reminders(&alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn setting_needs_a_readable_message_and_a_time_ahead(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let private = c
        .say(&alice, c.s.a_private, json!({"body": "secret"}))
        .await;
    let at = json!({"remind_at": in_ms(60_000)});
    // A message Bob can't read: as if it didn't exist, even with the right channel.
    let r = c.remind(&bob, c.s.a_private, private.id, at.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.remind(&bob, c.s.a_general, private.id, at.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not in that channel");
    // A time that has passed, or too far ahead.
    let mine = c.say(&bob, c.s.a_general, json!({"body": "hi"})).await;
    let r = c
        .remind(
            &bob,
            c.s.a_general,
            mine.id,
            json!({"remind_at": in_ms(-1000)}),
        )
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    let far = json!({"remind_at": in_ms(400 * 24 * 3600 * 1000)});
    let r = c.remind(&bob, c.s.a_general, mine.id, far).await;
    assert_eq!(error_code(r).await, "invalid_request");
    // "Only if nobody replies" only on your own.
    let theirs = c.say(&alice, c.s.a_general, json!({"body": "hello"})).await;
    let only = json!({"remind_at": in_ms(60_000), "only_if_no_reply": true});
    let r = c.remind(&bob, c.s.a_general, theirs.id, only.clone()).await;
    assert_eq!(error_code(r).await, "invalid_request");
    let r = c.remind(&bob, c.s.a_general, mine.id, only).await;
    assert_eq!(r.status(), StatusCode::OK);
    // An unknown field is refused, as in every request.
    let r = c
        .remind(
            &bob,
            c.s.a_general,
            mine.id,
            json!({"remind_at": in_ms(60_000), "x": 1}),
        )
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_if_nobody_replies_reminds_only_after_silence(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let only = || json!({"remind_at": in_ms(60_000), "only_if_no_reply": true});

    // Bob writes in the channel after it: dropped.
    let answered = c.say(&alice, ch, json!({"body": "can you review?"})).await;
    c.remind(&alice, ch, answered.id, only()).await;
    c.say(&bob, ch, json!({"body": "on it"})).await;
    // Bob replies in its thread: dropped too.
    let threaded = c.say(&alice, ch, json!({"body": "thoughts?"})).await;
    c.remind(&alice, ch, threaded.id, only()).await;
    // Nobody but Alice writes after it (Bob's thread reply isn't in the channel): it
    // reminds. And a plain reminder reminds whatever is written after.
    let silent = c.say(&alice, ch, json!({"body": "anyone?"})).await;
    c.remind(&alice, ch, silent.id, only()).await;
    let plain = c.say(&alice, ch, json!({"body": "lunch?"})).await;
    c.remind(&alice, ch, plain.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    c.say(&alice, ch, json!({"body": "hello?"})).await;
    c.say(
        &bob,
        ch,
        json!({"body": "sure", "thread_root": threaded.id}),
    )
    .await;
    c.say(&bob, ch, json!({"body": "yes!", "thread_root": plain.id}))
        .await;
    assert_eq!(c.reminders(&alice).await.len(), 4, "all waiting");

    c.time_comes(&[answered.id, threaded.id, silent.id, plain.id])
        .await;
    eventually(3, || async {
        let now = c.reminders(&alice).await;
        now.len() == 2 && now.iter().all(|r| r.due_since.is_some())
    })
    .await;
    let mut left: Vec<MessageId> = (c.reminders(&alice).await.iter())
        .map(|r| r.message.id)
        .collect();
    left.sort();
    let mut expected = vec![silent.id, plain.id];
    expected.sort();
    assert_eq!(left, expected);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reminder_on_a_message_you_lose_access_to_never_reveals_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let kept = c.say(&alice, ch, json!({"body": "the plan"})).await;
    let r = c
        .remind(&bob, ch, kept.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let soon = c.say(&alice, ch, json!({"body": "the other plan"})).await;
    c.remind(&bob, ch, soon.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    let deleted = c.say(&alice, ch, json!({"body": "oops"})).await;
    c.remind(&bob, ch, deleted.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(c.reminders(&bob).await.len(), 3);

    // A deleted message leaves the list at once.
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", deleted.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert_eq!(c.reminders(&bob).await.len(), 2);

    // Bob leaves the workspace: nothing of the channel is listed any more...
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.reminders(&bob).await.is_empty());
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    c.time_comes(&[soon.id]).await;
    // ...and at its time the due one is dropped, not brought due: told as a change
    // that carries nothing, and gone for good even if he came back.
    next_matching(&mut bob_ws, "reminders.changed", changed).await;
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM message_reminders WHERE user_id = $1 AND message_id = $2",
    )
    .bind(c.s.bob.as_uuid())
    .bind(soon.id.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(held, 0);
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let back: Vec<MessageId> = (c.reminders(&bob).await.iter())
        .map(|r| r.message.id)
        .collect();
    assert_eq!(back, [kept.id], "only the one still waiting");
    // Setting one on a message he can't read is refused as if it weren't there.
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c
        .remind(&bob, ch, kept.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn reminders_you_cant_see_dont_hold_the_cap(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, json!({"body": "the plan"})).await;
    // As many reminders as the cap, all on messages deleted since: none listed.
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body, deleted_at) \
         SELECT gen_random_uuid(), channel_id, 1000000 + g, author_id, gen_random_uuid(), body, now() \
         FROM messages, generate_series(1, $2) g WHERE id = $1",
    )
    .bind(m.id.as_uuid())
    .bind(yapp_domain::MAX_REMINDERS as i32)
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO message_reminders (user_id, message_id, remind_at) \
         SELECT $1, id, now() + interval '1 hour' FROM messages WHERE deleted_at IS NOT NULL",
    )
    .bind(c.s.alice.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert!(c.reminders(&alice).await.is_empty());
    // Nothing to clear, so they don't count.
    let r = c
        .remind(&alice, ch, m.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reminder_the_app_couldnt_show_is_refused_not_kept(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, json!({"body": "thoughts?"})).await;
    let reply = c
        .say(&bob, ch, json!({"body": "yes", "thread_root": root.id}))
        .await;
    // An app without threads can't be sent a reply only in a thread: refused, and
    // nothing kept that it would never see.
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{ch}/messages/{}/reminder", reply.id)))
        .bearer_auth(&alice)
        .header("yapp-features", "reminders.v1")
        .json(&json!({"remind_at": in_ms(60_000)}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM message_reminders")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(held, 0);
    // With threads, it's set and answered.
    let r = c
        .remind(&alice, ch, reply.id, json!({"remind_at": in_ms(60_000)}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn leaving_and_coming_back_cant_go_past_the_cap(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let secret = c
        .say(&alice, c.s.a_private, json!({"body": "secret"}))
        .await;
    // The cap's worth of reminders, all in the private channel.
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
         SELECT gen_random_uuid(), channel_id, 1000000 + g, author_id, gen_random_uuid(), body \
         FROM messages, generate_series(1, $2) g WHERE id = $1",
    )
    .bind(secret.id.as_uuid())
    .bind(yapp_domain::MAX_REMINDERS as i32)
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO message_reminders (user_id, message_id, remind_at) \
         SELECT $1, id, now() + interval '1 hour' FROM messages \
         WHERE channel_id = $2 AND seq > 1000000",
    )
    .bind(c.s.alice.as_uuid())
    .bind(c.s.a_private.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let m = c.say(&alice, c.s.a_general, json!({"body": "hi"})).await;
    let at = json!({"remind_at": in_ms(60_000)});
    let r = c.remind(&alice, c.s.a_general, m.id, at.clone()).await;
    assert_eq!(error_code(r).await, "invalid_request", "at the cap");
    // She leaves the private channel: those can't be seen or cleared, so one more is
    // allowed...
    let members = "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2";
    sqlx::query(members)
        .bind(c.s.a_private.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.remind(&alice, c.s.a_general, m.id, at).await;
    assert_eq!(r.status(), StatusCode::OK);
    // ...and coming back doesn't take her past it.
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(c.s.a_private.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM message_reminders WHERE user_id = $1")
        .bind(c.s.alice.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert!(held <= yapp_domain::MAX_REMINDERS as i64, "{held} held");
}
