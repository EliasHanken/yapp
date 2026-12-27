//! Sending later and silently (#165). A scheduled message is its author's alone until
//! it's due: nobody else sees or can touch it. At its time it goes out through the normal
//! path with the read and post rules checked again; if they no longer allow it, it stays
//! with the author marked failed. Edits and cancels race the sender safely, and a
//! restart neither loses a due message nor sends it twice. A silent message carries the
//! flag everywhere it's read.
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
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ScheduledMessageId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{HistoryResponse, MessageDto};
use yapp_protocol::scheduled::{ScheduledListResponse, ScheduledMessageDto};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::testing::server_pool;

const QUIET: Duration = Duration::from_millis(300);

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        sends_per_user: (100, Duration::from_secs(10)),
        ..Config::default()
    }
}

fn in_ms(ms: i64) -> OffsetDateTime {
    OffsetDateTime::now_utc() + time::Duration::milliseconds(ms)
}

const HOUR: i64 = 3_600_000;

/// As if `hours` had gone by for all that waits: a test does what it wants before a message is
/// due in its own time, and then it's due at once.
async fn hours_pass(pool: &PgPool, hours: i32) {
    sqlx::query("UPDATE scheduled_messages SET send_at = send_at - make_interval(hours => $1)")
        .bind(hours)
        .execute(pool)
        .await
        .unwrap();
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

impl Ctx {
    async fn schedule(&self, token: &str, ch: ChannelId, body: Value) -> reqwest::Response {
        self.post_json(token, &format!("/v1/channels/{ch}/scheduled"), &body)
            .await
    }

    async fn scheduled(
        &self,
        token: &str,
        ch: ChannelId,
        text: &str,
        at: OffsetDateTime,
    ) -> ScheduledMessageDto {
        let r = self
            .schedule(
                token,
                ch,
                json!({"client_message_id": uuid::Uuid::now_v7(), "body": text, "send_at": rfc3339(at)}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn mine(&self, token: &str) -> Vec<ScheduledMessageDto> {
        let r = self.get(token, "/v1/scheduled").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ScheduledListResponse>().await.unwrap().messages
    }

    async fn edit_scheduled(
        &self,
        token: &str,
        id: ScheduledMessageId,
        body: Value,
    ) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/scheduled/{id}")))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn cancel(&self, token: &str, id: ScheduledMessageId) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/scheduled/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn history(&self, token: &str, ch: ChannelId) -> Vec<MessageDto> {
        let r = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<HistoryResponse>().await.unwrap().messages
    }
}

/// Nothing `pick` takes arrives for a little while.
async fn nothing(ws: &mut Ws, pick: impl Fn(ServerFrame) -> bool) {
    let until = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        if let Ok(Some(frame)) = ServerFrame::decode(&t) {
            assert!(!pick(frame.clone()), "unexpected {frame:?}");
        }
    }
}

/// Wait for `check` to hold.
async fn eventually(check: impl AsyncFnMut() -> bool) {
    assert!(support::comes_true(check).await, "not in time");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_scheduled_message_is_its_authors_alone_until_it_goes_out(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut bob_ws = c.gateway(&bob).await;
    let mut alice_ws = c.gateway(&alice).await;
    let ch = c.s.a_general;

    let waiting = c
        .scheduled(&alice, ch, "see you at nine", in_ms(HOUR))
        .await;
    assert_eq!(waiting.body, "see you at nine");
    assert_eq!(waiting.channel_id, ch);
    assert!(waiting.failed.is_none());
    // Alice's devices hear of it; nobody else does.
    let list = next_matching(&mut alice_ws, "scheduled.changed", |f| match f {
        ServerFrame::ScheduledChanged(l) => Some(l),
        _ => None,
    })
    .await;
    assert_eq!(list.messages, std::slice::from_ref(&waiting));
    nothing(&mut bob_ws, |f| {
        matches!(
            f,
            ServerFrame::ScheduledChanged(_) | ServerFrame::MessageCreated { .. }
        )
    })
    .await;

    // Bob can't see, change or cancel it, and can't tell it exists.
    assert_eq!(c.mine(&alice).await, std::slice::from_ref(&waiting));
    assert!(c.mine(&bob).await.is_empty());
    assert!(
        c.history(&bob, ch)
            .await
            .iter()
            .all(|m| m.body != "see you at nine")
    );
    let r = c
        .edit_scheduled(&bob, waiting.id, json!({"body": "hijacked"}))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.cancel(&bob, waiting.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    hours_pass(&c.pool, 2).await;
    // At its time it goes out as Alice's, as any message does, and leaves her list.
    let sent = next_matching(&mut bob_ws, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(sent.body, "see you at nine");
    assert_eq!(sent.author.id, c.s.alice);
    assert_eq!(sent.client_message_id, waiting.client_message_id);
    assert!(!sent.silent);
    eventually(async || c.mine(&alice).await.is_empty()).await;
    // Sent: it can no longer be changed or cancelled as a scheduled message.
    let r = c
        .edit_scheduled(&alice, waiting.id, json!({"body": "late"}))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.cancel(&alice, waiting.id).await.status(),
        StatusCode::NOT_FOUND
    );
    let bodies: Vec<_> = c
        .history(&bob, ch)
        .await
        .into_iter()
        .map(|m| m.body)
        .collect();
    assert_eq!(bodies.iter().filter(|b| *b == "see you at nine").count(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn scheduling_needs_post_access_a_future_time_and_text(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let cmid = || uuid::Uuid::now_v7();
    let at = rfc3339(in_ms(60_000));

    // A channel Bob can't read: refused as if it didn't exist.
    let r = c
        .schedule(
            &bob,
            c.s.a_private,
            json!({"client_message_id": cmid(), "body": "hi", "send_at": at}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c
        .schedule(
            &bob,
            c.s.b_general,
            json!({"client_message_id": cmid(), "body": "hi", "send_at": at}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A time that has passed, or too far ahead.
    let past = rfc3339(in_ms(-1000));
    let r = c
        .schedule(
            &bob,
            c.s.a_general,
            json!({"client_message_id": cmid(), "body": "hi", "send_at": past}),
        )
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    let far = rfc3339(in_ms(400 * 24 * 3600 * 1000));
    let r = c
        .schedule(
            &bob,
            c.s.a_general,
            json!({"client_message_id": cmid(), "body": "hi", "send_at": far}),
        )
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    // Nothing to send.
    let r = c
        .schedule(
            &bob,
            c.s.a_general,
            json!({"client_message_id": cmid(), "body": "  ", "send_at": at}),
        )
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    // An edit is held to the same rules.
    let waiting = c.scheduled(&bob, c.s.a_general, "hi", in_ms(60_000)).await;
    let r = c
        .edit_scheduled(&bob, waiting.id, json!({"send_at": past}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    let r = c
        .edit_scheduled(&bob, waiting.id, json!({"body": ""}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    assert!(c.mine(&bob).await.iter().all(|m| m.body == "hi"));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_same_key_schedules_once(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let body = json!({"client_message_id": uuid::Uuid::now_v7(), "body": "once", "send_at": rfc3339(in_ms(60_000))});
    let first = c.schedule(&bob, c.s.a_general, body.clone()).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let again = c.schedule(&bob, c.s.a_general, body).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(
        first.json::<ScheduledMessageDto>().await.unwrap(),
        again.json::<ScheduledMessageDto>().await.unwrap()
    );
    assert_eq!(c.mine(&bob).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_person_has_at_most_a_hundred_waiting(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    sqlx::query(
        "INSERT INTO scheduled_messages (id, author_id, channel_id, client_message_id, body, send_at) \
         SELECT gen_random_uuid(), $1, $2, gen_random_uuid(), 'x', now() + interval '1 day' \
         FROM generate_series(1, 100)",
    )
    .bind(c.s.bob.as_uuid())
    .bind(c.s.a_general.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c
        .schedule(&bob, c.s.a_general, json!({"client_message_id": uuid::Uuid::now_v7(), "body": "one more", "send_at": rfc3339(in_ms(60_000))}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
}

#[sqlx::test(migrations = "./migrations")]
async fn edits_and_cancels_apply_until_it_is_sent(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut alice_ws = c.gateway(&alice).await;
    let ch = c.s.a_general;

    let dropped = c.scheduled(&bob, ch, "never mind", in_ms(HOUR)).await;
    assert_eq!(
        c.cancel(&bob, dropped.id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.cancel(&bob, dropped.id).await.status(),
        StatusCode::NOT_FOUND
    );

    let moved = c.scheduled(&bob, ch, "first draft", in_ms(3 * HOUR)).await;
    let r = c
        .edit_scheduled(
            &bob,
            moved.id,
            json!({"body": "final words", "send_at": rfc3339(in_ms(HOUR)), "silent": true}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let edited: ScheduledMessageDto = r.json().await.unwrap();
    assert_eq!(edited.body, "final words");
    assert!(edited.silent);
    assert_eq!(edited.id, moved.id);
    // Past its new time, and not its old one.
    hours_pass(&c.pool, 2).await;

    let sent = next_matching(&mut alice_ws, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(sent.body, "final words");
    assert!(sent.silent, "sent silently, as edited");
    nothing(&mut alice_ws, |f| {
        matches!(f, ServerFrame::MessageCreated { .. })
    })
    .await;
    assert!(
        c.history(&alice, ch)
            .await
            .iter()
            .all(|m| m.body != "never mind")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_cancel_or_edit_racing_the_send_either_wins_or_finds_it_gone(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    // One on its way out as it's cancelled, and then one as it's edited.
    race_the_send(&c, &bob, 0).await;
    race_the_send(&c, &bob, 1).await;
}

/// Eight are cancelled and eight edited, all due, while number `first` is being sent.
async fn race_the_send(c: &Ctx, bob: &str, first: usize) {
    let ch = c.s.a_general;
    let name = |i: usize| format!("race {first}-{i}");
    let mut waiting = Vec::new();
    for i in 0..16 {
        waiting.push(c.scheduled(bob, ch, &name(i), in_ms(3_600_000)).await);
    }
    // The first gets no further than the channel, which is held.
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(ch.as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();
    let due =
        "UPDATE scheduled_messages SET send_at = now() - make_interval(secs => (id = $1)::int)";
    sqlx::query(due)
        .bind(waiting[first].id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.someone_waits().await;
    let changes = waiting.iter().enumerate().map(async |(i, w)| {
        if i % 2 == 0 {
            c.cancel(bob, w.id).await.status()
        } else {
            let body = json!({"body": format!("edited {}", name(i))});
            c.edit_scheduled(bob, w.id, body).await.status()
        }
    });
    let (answers, ()) = tokio::join!(futures_util::future::join_all(changes), async {
        c.so_many_wait(2).await;
        held.commit().await.unwrap();
    });
    assert_eq!(answers[first], StatusCode::NOT_FOUND, "it was on its way");
    eventually(async || c.mine(bob).await.is_empty()).await;
    let bodies: Vec<String> = c
        .history(bob, ch)
        .await
        .into_iter()
        .map(|m| m.body)
        .collect();
    let count = |b: &str| bodies.iter().filter(|x| *x == b).count();
    for (i, status) in answers.into_iter().enumerate() {
        let (old, new) = (name(i), format!("edited {}", name(i)));
        match (i % 2 == 0, status) {
            // Cancelled in time: never sent.
            (true, StatusCode::NO_CONTENT) => assert_eq!(count(&old), 0, "{i}"),
            // Edited in time: sent once, edited.
            (false, StatusCode::OK) => assert_eq!((count(&old), count(&new)), (0, 1), "{i}"),
            // Too late: it had gone out once, as it was.
            (_, StatusCode::NOT_FOUND) => assert_eq!((count(&old), count(&new)), (1, 0), "{i}"),
            (_, other) => panic!("{i}: {other}"),
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn losing_access_before_its_time_drops_it_and_tells_the_author(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut alice_ws = c.gateway(&alice).await;
    let mut bob_ws = c.gateway(&bob).await;
    let ch = c.s.a_general;
    let waiting = c.scheduled(&bob, ch, "from the past", in_ms(HOUR)).await;
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    hours_pass(&c.pool, 2).await;

    // Bob's devices learn it failed, and why; it waits in his list until he removes it.
    let failed = next_matching(&mut bob_ws, "scheduled.changed", |f| match f {
        ServerFrame::ScheduledChanged(l) if l.messages.iter().any(|m| m.failed.is_some()) => {
            Some(l)
        }
        _ => None,
    })
    .await;
    assert_eq!(failed.messages.len(), 1);
    assert_eq!(failed.messages[0].id, waiting.id);
    assert!(
        failed.messages[0]
            .failed
            .as_deref()
            .unwrap()
            .contains("no longer")
    );
    nothing(&mut alice_ws, |f| {
        matches!(f, ServerFrame::MessageCreated { .. })
    })
    .await;
    assert!(
        c.history(&alice, ch)
            .await
            .iter()
            .all(|m| m.body != "from the past")
    );
    // It isn't tried again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(c.mine(&bob).await, failed.messages);
    // A failed one can't be revived by editing it; it can be removed.
    let r = c
        .edit_scheduled(&bob, waiting.id, json!({"send_at": rfc3339(in_ms(60_000))}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    assert_eq!(
        c.cancel(&bob, waiting.id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(c.mine(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_due_while_the_server_was_down_goes_out_once_it_is_back(pool: PgPool) {
    let c = Ctx::with_config(pool.clone(), quick()).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let waiting = c
        .scheduled(&alice, ch, "while you slept", in_ms(HOUR))
        .await;
    // A send that committed but crashed before leaving the queue: the message exists
    // already, under the same key.
    let posted: MessageDto = c
        .post(
            &alice,
            ch,
            json!({"client_message_id": uuid::Uuid::now_v7(), "body": "half done"}),
        )
        .await
        .json()
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO scheduled_messages (id, author_id, channel_id, client_message_id, body, send_at) \
         VALUES (gen_random_uuid(), $1, $2, $3, 'half done', now() + interval '1 hour')",
    )
    .bind(c.s.alice.as_uuid())
    .bind(ch.as_uuid())
    .bind(posted.client_message_id.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let Ctx { srv, .. } = c;
    srv.shutdown().await.unwrap();
    hours_pass(&pool, 2).await;

    let srv = spawn(
        AppState::with_config(server_pool(&pool), quick()),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.addr);
    let http = support::http();
    let token: Value = http
        .post(format!("{base}/v1/sessions"))
        .json(&json!({"username": "alice", "password": support::PW}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = token["token"].as_str().unwrap().to_owned();
    let mine = || async {
        let r = http
            .get(format!("{base}/v1/scheduled"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        r.json::<ScheduledListResponse>().await.unwrap().messages
    };
    eventually(async || mine().await.is_empty()).await;
    let history: HistoryResponse = http
        .get(format!("{base}/v1/channels/{ch}/messages"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let count = |b: &str| history.messages.iter().filter(|m| m.body == b).count();
    assert_eq!(count("while you slept"), 1);
    assert_eq!(count("half done"), 1, "the replay doesn't post it twice");
    assert!(
        history
            .messages
            .iter()
            .any(|m| m.client_message_id == waiting.client_message_id)
    );
    srv.shutdown().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn a_silent_message_says_so_to_everyone_reading_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut bob_ws = c.gateway(&bob).await;
    let ch = c.s.a_general;
    let r = c
        .post(&alice, ch, json!({"client_message_id": uuid::Uuid::now_v7(), "body": "@bob no rush", "silent": true}))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let posted: MessageDto = r.json().await.unwrap();
    assert!(posted.silent);
    let live = next_matching(&mut bob_ws, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert!(live.silent);
    let held = c.history(&bob, ch).await;
    assert!(held.iter().find(|m| m.id == posted.id).unwrap().silent);
    // A normal one doesn't.
    let r = c
        .post(
            &alice,
            ch,
            json!({"client_message_id": uuid::Uuid::now_v7(), "body": "loud"}),
        )
        .await;
    assert!(!r.json::<MessageDto>().await.unwrap().silent);

    // Scheduled silently: sent silently.
    let r = c
        .schedule(
            &alice,
            ch,
            json!({"client_message_id": uuid::Uuid::now_v7(), "body": "later, quietly", "silent": true, "send_at": rfc3339(in_ms(HOUR))}),
        )
        .await;
    assert!(r.json::<ScheduledMessageDto>().await.unwrap().silent);
    hours_pass(&c.pool, 2).await;
    let later = next_matching(&mut bob_ws, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } if message.body == "later, quietly" => {
            Some(message)
        }
        _ => None,
    })
    .await;
    assert!(later.silent);
}

/// Keeping the peace (beta slice 5b): a message due while its author is timed out fails
/// and says why, rather than being tried every round for a week.
#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_authors_scheduled_message_fails_and_says_why(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let waiting = c.scheduled(&bob, ch, "after the break", in_ms(HOUR)).await;
    assert_eq!(
        c.time_out(&alice, c.s.ws_a, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    hours_pass(&c.pool, 2).await;
    eventually(async || {
        c.mine(&bob).await.iter().any(|m| {
            m.id == waiting.id && m.failed.as_deref().is_some_and(|f| f.contains("timed out"))
        })
    })
    .await;
    assert!(
        c.history(&alice, ch)
            .await
            .iter()
            .all(|m| m.body != "after the break")
    );
}

/// Under slow mode a scheduled message waits for its author's turn, then goes out.
#[sqlx::test(migrations = "./migrations")]
async fn a_scheduled_message_waits_its_turn_under_slow_mode(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let slow = 600;
    assert_eq!(
        c.set_slow_mode(&alice, ch, slow).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.say(&bob, ch, "first").await.status(), StatusCode::CREATED);
    let waiting = c.scheduled(&bob, ch, "second", in_ms(HOUR)).await;
    hours_pass(&c.pool, 2).await;
    // Due again at its turn, not tried every round until then.
    let its_turn = in_ms(i64::from(slow) * 1000 / 2);
    let put_off = async || c.mine(&bob).await.iter().all(|m| m.send_at > its_turn);
    eventually(put_off).await;
    let mine = c.mine(&bob).await;
    assert_eq!(mine.len(), 1, "still waiting");
    assert_eq!(mine[0].id, waiting.id);
    assert!(mine[0].failed.is_none(), "{mine:?}");
    let sent = async || {
        let history = c.history(&alice, ch).await;
        history.iter().any(|m| m.body == "second")
    };
    assert!(!sent().await);
    // Its turn comes.
    sqlx::query("UPDATE slow_mode_posts SET posted_at = posted_at - interval '1 hour'")
        .execute(&c.pool)
        .await
        .unwrap();
    hours_pass(&c.pool, 1).await;
    eventually(sent).await;
    assert!(c.mine(&bob).await.is_empty());
}

/// Templates and the welcome page (beta slice 6): a message due while its author hasn't
/// agreed to the workspace's new rules fails and says why.
#[sqlx::test(migrations = "./migrations")]
async fn a_scheduled_message_due_before_agreeing_to_the_rules_fails(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let waiting = c.scheduled(&bob, ch, "after the rules", in_ms(HOUR)).await;
    let r = c
        .put_json(
            &alice,
            &format!("/v1/workspaces/{}/welcome", c.s.ws_a),
            &json!({ "rules": "Be kind." }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    hours_pass(&c.pool, 2).await;
    eventually(async || {
        c.mine(&bob)
            .await
            .iter()
            .any(|m| m.id == waiting.id && m.failed.as_deref().is_some_and(|f| f.contains("rules")))
    })
    .await;
    assert!(
        c.history(&alice, ch)
            .await
            .iter()
            .all(|m| m.body != "after the rules")
    );
}

/// Two changes at once: what the later one left is what an app is told last, though the list
/// read for the first took longer.
#[sqlx::test(migrations = "./migrations")]
async fn a_list_read_before_a_change_isnt_told_after_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let ch = c.s.a_general;
    let mut ws = c.gateway(&bob).await;
    // The first list read, with what it found, waits for as long as the test holds this lock.
    for sql in [
        "CREATE SEQUENCE lists",
        "CREATE FUNCTION first_list_waits() RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$ BEGIN \
           IF current_query() LIKE '%ORDER BY send_at, id' AND nextval('lists') = 1 THEN \
             PERFORM pg_advisory_xact_lock(1); END IF; RETURN true; END $$",
        "ALTER TABLE scheduled_messages RENAME TO scheduled_kept",
        "CREATE VIEW scheduled_messages AS SELECT * FROM scheduled_kept WHERE first_list_waits()",
    ] {
        sqlx::query(sql).execute(&c.pool).await.unwrap();
    }
    let mut held = c.pool.begin().await.unwrap();
    let lock = sqlx::query("SELECT pg_advisory_xact_lock(1)");
    lock.execute(&mut *held).await.unwrap();

    let first = c.scheduled(&bob, ch, "never mind", in_ms(HOUR));
    let then = async {
        c.someone_waits().await;
        let id = sqlx::query_scalar("SELECT id FROM scheduled_kept");
        let id = ScheduledMessageId::from_uuid(id.fetch_one(&c.pool).await.unwrap());
        assert_eq!(c.cancel(&bob, id).await.status(), StatusCode::NO_CONTENT);
        held.commit().await.unwrap();
    };
    tokio::join!(first, then);
    assert!(c.mine(&bob).await.is_empty());
    let last = c.scheduled(&bob, ch, "this one", in_ms(HOUR)).await;

    let mut told = Vec::new();
    while told.last() != Some(&vec![last.id]) {
        let list = next_matching(&mut ws, "scheduled.changed", |f| match f {
            ServerFrame::ScheduledChanged(l) => Some(l.messages),
            _ => None,
        });
        told.push(list.await.iter().map(|m| m.id).collect::<Vec<_>>());
    }
    assert_eq!(told, [vec![], vec![last.id]]);
}
