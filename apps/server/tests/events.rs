//! Events by signed webhook (M3 slice 4, ADR-0016 sections 4 to 6): written with the
//! change, sent after commit in order per channel, signed, retried, re-checked when
//! sent, dead-lettered, and never in the way of a post.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hooks::{Hook, MESSAGE_EVENTS, PATIENCE, Received, quick};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Ctx;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::apps::WebhookDto;
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::queue::{self, Taken, Via};
use yapp_server::apps::signing;

fn kinds(envelopes: &[EventEnvelope]) -> Vec<&'static str> {
    envelopes.iter().map(|e| e.event.type_name()).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn events_arrive_signed_and_in_order_per_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (app, installed) = c
        .hooked_app(
            &alice,
            "com.example.watch",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let ch = c.s.a_general;

    let first = c.says(&alice, ch, "first").await;
    let second = c.says(&alice, ch, "second").await;
    // Delivered before the edit, which would otherwise rewrite the queued text.
    hook.until("two events", |g| g.len() >= 2).await;
    let path = |m: MessageId| c.url(&format!("/v1/channels/{ch}/messages/{m}"));
    let r = c
        .http
        .patch(path(first))
        .bearer_auth(&alice)
        .json(&json!({ "body": "first, edited" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .http
        .put(format!("{}/reactions/%F0%9F%91%8D", path(second)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    // Delivered before the delete, which would otherwise take them back.
    hook.until("four events", |g| g.len() >= 4).await;
    let r = c
        .http
        .delete(path(first))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    let got = hook.until("five events", |g| g.len() >= 5).await;
    let envelopes: Vec<EventEnvelope> = got.iter().map(Received::envelope).collect();
    assert_eq!(
        kinds(&envelopes),
        [
            "message.created",
            "message.created",
            "message.updated",
            "reaction.added",
            "message.deleted"
        ]
    );
    match &envelopes[0].event {
        Event::MessageCreated(d) => {
            assert_eq!((d.message.id, d.message.body.as_str()), (first, "first"));
            assert_eq!(
                (d.message.author.id, d.message.author.bot),
                (c.s.alice, false)
            );
        }
        other => panic!("{other:?}"),
    }
    match &envelopes[3].event {
        Event::ReactionAdded(d) => assert_eq!((d.message_id, d.emoji.as_str()), (second, "👍")),
        other => panic!("{other:?}"),
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut ids = std::collections::HashSet::new();
    for (r, e) in got.iter().zip(&envelopes) {
        assert!(ids.insert(e.delivery_id), "delivery ids are unique");
        assert_eq!(e.version, 1);
        assert_eq!(e.app_id, app.app.id);
        assert_eq!(e.installation_id, installed.installation.id);
        assert_eq!(e.workspace_id, c.s.ws_a);
        assert_eq!(r.header("yapp-delivery"), e.delivery_id.to_string());
        assert_eq!(r.header("yapp-event"), e.event.type_name());
        assert_eq!(r.header("user-agent"), "YAPP-Webhooks/1");
        assert_eq!(r.header("content-type"), "application/json");
        let ts: i64 = r.header("yapp-timestamp").parse().unwrap();
        assert!((now - ts).abs() < 300);
        assert_eq!(
            r.header("yapp-signature"),
            signing::signature(&app.webhook_secret, ts, &r.body)
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_failed_delivery_is_retried_with_the_same_id_while_its_lane_waits(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(2).await;
    let (app, _) = c
        .hooked_app(
            &alice,
            "com.example.retry",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let one = c.says(&alice, c.s.a_general, "one").await;
    let two = c.says(&alice, c.s.a_general, "two").await;

    let got = hook
        .until("two delivered", |g| {
            g.iter().filter(|r| r.answered.is_success()).count() >= 2
        })
        .await;
    let order: Vec<(MessageId, bool)> = got
        .iter()
        .map(|r| match r.envelope().event {
            Event::MessageCreated(d) => (d.message.id, r.answered.is_success()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        order,
        [(one, false), (one, false), (one, true), (two, true)],
        "the second waits for the first"
    );
    let first_id = got[0].envelope().delivery_id;
    assert!(
        got[..3]
            .iter()
            .all(|r| r.envelope().delivery_id == first_id)
    );
    for r in &got {
        let ts: i64 = r.header("yapp-timestamp").parse().unwrap();
        assert_eq!(
            r.header("yapp-signature"),
            signing::signature(&app.webhook_secret, ts, &r.body)
        );
    }
    c.drained("delivered events leave the queue").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_the_bot_may_no_longer_see_is_dropped_unsent(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(usize::MAX).await;
    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.lost",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let bot = installed.installation.bot.id;
    let members = c.url(&format!("/v1/channels/{}/members/{bot}", c.s.a_private));
    let r = c
        .http
        .put(&members)
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());

    c.says(&alice, c.s.a_private, "secret plans").await;
    hook.until("an attempt", |g| !g.is_empty()).await;
    let r = c
        .http
        .delete(&members)
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());

    c.drained("the event is dropped").await;
    let attempts = hook.received().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(hook.received().len(), attempts, "and never tried again");
    assert!(hook.delivered().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_dead_webhook_never_slows_a_post(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                development: true,
                poll: Duration::from_millis(50),
                ..DeliveryConfig::default()
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    // Takes the connection and never answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = silent.local_addr().unwrap();
    let (connected_tx, mut connected) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = silent.accept().await {
            let _ = connected_tx.send(());
            held.push(socket);
        }
    });
    c.hooked_app(
        &alice,
        "com.example.dead",
        &["messages:read"],
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;

    c.says(&alice, c.s.a_general, "wake it").await;
    tokio::time::timeout(PATIENCE, connected.recv())
        .await
        .expect("a delivery is under way");
    let started = Instant::now();
    for n in 0..5 {
        c.says(&alice, c.s.a_general, &format!("still quick {n}"))
            .await;
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "posts took {:?} with a webhook hanging",
        started.elapsed()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_failing_too_long_is_a_dead_letter_and_its_lane_moves_on(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    c.hooked_app(
        &alice,
        "com.example.dl",
        &["messages:read"],
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;

    c.says(&alice, c.s.a_general, "poison").await;
    let fine = c.says(&alice, c.s.a_general, "fine").await;
    hook.until("retried", |g| g.len() >= 2).await;
    // A day of failing, without the wait; "fine", never tried, was queued just now.
    sqlx::query(
        "UPDATE app_events SET first_attempt_at = now() - interval '25 hours' WHERE attempts > 0",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    hook.until("the next one", |g| {
        g.iter().any(|r| r.answered.is_success())
    })
    .await;
    let delivered = hook.delivered();
    match &delivered[0].event {
        Event::MessageCreated(d) => assert_eq!(d.message.id, fine),
        other => panic!("{other:?}"),
    }
    let (reason, attempts): (String, i32) =
        sqlx::query_as("SELECT last_error, attempts FROM app_events WHERE dead_at IS NOT NULL")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "HTTP 500");
    assert!(attempts >= 2, "{attempts}");

    // Kept a week, then gone.
    sqlx::query("UPDATE app_events SET dead_at = now() - interval '8 days'")
        .execute(&c.pool)
        .await
        .unwrap();
    let deadline = Instant::now() + PATIENCE;
    loop {
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM app_events")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        if left == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "old dead letters are deleted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_installations_that_may_know_get_an_event(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    // No webhooks: what each is queued stays in the queue to be counted.
    // Subscribed, with the scope, in public channels only; and posting itself.
    let (_, watcher) = c
        .hooked_app(
            &alice,
            "com.example.watcher",
            &["messages:read", "messages:write"],
            MESSAGE_EVENTS,
            None,
        )
        .await;
    // Not subscribed to anything.
    let (_, deaf) = c
        .hooked_app(&alice, "com.example.deaf", &["messages:read"], "", None)
        .await;
    // Disabled.
    let (_, off) = c
        .hooked_app(
            &alice,
            "com.example.off",
            &["messages:read"],
            MESSAGE_EVENTS,
            None,
        )
        .await;
    let r = c.act(&alice, off.installation.id, "disable").await;
    assert!(r.status().is_success());

    c.says(&alice, c.s.a_private, "not for bots").await;
    let r = c
        .http
        .post(c.url(&format!("/v1/bot/channels/{}/messages", c.s.a_general)))
        .bearer_auth(&watcher.token)
        .json(&json!({ "client_message_id": Uuid::now_v7(), "body": "my own" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let public = c.says(&alice, c.s.a_general, "for bots").await;

    let queued = |installation: yapp_domain::InstallationId| {
        let pool = c.pool.clone();
        async move {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT data FROM app_events WHERE installation_id = $1 AND type = 'message.created'",
            )
            .bind(installation.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
            rows
        }
    };
    let watched = queued(watcher.installation.id).await;
    assert_eq!(watched.len(), 1, "{watched:#?}");
    assert_eq!(watched[0]["message"]["id"], json!(public));
    assert!(queued(deaf.installation.id).await.is_empty());
    assert!(queued(off.installation.id).await.is_empty());
}

/// Uninstalling holds the installation, then drops what it has queued. An event reaching
/// its bot just then is still sent once: noting that it arrived never holds the event
/// while it waits for the installation.
#[sqlx::test(migrations = "./migrations")]
async fn an_event_arriving_while_its_app_is_uninstalled_is_sent_once(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.greeter",
            &[],
            "events = [\"app.installed\"]\n",
            Some(addr),
        )
        .await;
    let installation = installed.installation.id.as_uuid();
    // Until its delivery is noted on the installation too, which comes after it left the
    // queue: held up by the lock below, it would keep the second event waiting behind it.
    let noted = "SELECT bool_and(last_delivery_at IS NOT NULL) FROM app_installations";
    until_true(&c.pool, noted).await;

    let mut uninstalling = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM app_installations WHERE id = $1 FOR UPDATE")
        .bind(installation)
        .execute(&mut *uninstalling)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO app_events (id, installation_id, app_id, workspace_id, type, data) \
         SELECT gen_random_uuid(), id, app_id, workspace_id, 'app.installed', $2 \
         FROM app_installations WHERE id = $1",
    )
    .bind(installation)
    .bind(json!({ "version": "1.0.0", "scopes": [] }))
    .execute(&c.pool)
    .await
    .unwrap();
    hook.until("the second event", |g| g.len() >= 2).await;
    let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock')";
    until_true(&c.pool, waits).await;
    sqlx::query("DELETE FROM app_events WHERE installation_id = $1")
        .bind(installation)
        .execute(&mut *uninstalling)
        .await
        .unwrap();
    uninstalling.rollback().await.unwrap();

    c.drained("the second event is noted").await;
    assert_eq!(hook.received().len(), 2, "sent once each");
}

/// Wait until `question`, a query for one boolean, says yes.
async fn until_true(pool: &PgPool, question: &'static str) {
    let deadline = Instant::now() + PATIENCE;
    while !sqlx::query_scalar::<_, bool>(question)
        .fetch_one(pool)
        .await
        .unwrap()
    {
        assert!(Instant::now() < deadline, "never: {question}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn joins_installs_and_uninstalls_are_events_too(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.greeter",
            &["members:read"],
            "events = [\"app.installed\", \"app.uninstalled\", \"workspace.member.joined\"]\n",
            Some(addr),
        )
        .await;
    hook.until("installed", |g| !g.is_empty()).await;

    let invite: Value = c
        .post_json(
            &alice,
            &format!("/v1/workspaces/{}/invites", c.s.ws_a),
            &json!({}),
        )
        .await
        .json()
        .await
        .unwrap();
    let carol = c.login("carol").await;
    let r = c
        .post_json(
            &carol,
            "/v1/invites/join",
            &json!({ "code": invite["code"] }),
        )
        .await;
    assert!(r.status().is_success());
    hook.until("joined", |g| g.len() >= 2).await;

    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{}", installed.installation.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let got = hook.until("uninstalled", |g| g.len() >= 3).await;
    let envelopes: Vec<EventEnvelope> = got.iter().map(Received::envelope).collect();
    assert_eq!(
        kinds(&envelopes),
        [
            "app.installed",
            "workspace.member.joined",
            "app.uninstalled"
        ]
    );
    match &envelopes[0].event {
        Event::AppInstalled(d) => assert_eq!(
            (d.version.as_str(), d.scopes.clone()),
            ("1.0.0", vec!["members:read".to_owned()])
        ),
        other => panic!("{other:?}"),
    }
    match &envelopes[1].event {
        Event::WorkspaceMemberJoined(d) => {
            assert_eq!((d.member.id, d.member.bot), (c.s.carol, false));
        }
        other => panic!("{other:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_full_queue_sends_new_events_straight_to_dead_letters(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    // No webhook: its events wait for the bot gateway.
    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.full",
            &["messages:read"],
            MESSAGE_EVENTS,
            None,
        )
        .await;
    sqlx::query(
        "INSERT INTO app_events (id, installation_id, app_id, workspace_id, type, data) \
         SELECT gen_random_uuid(), i.id, i.app_id, i.workspace_id, 'message.created', '{}' \
         FROM app_installations i, generate_series(1, 10000) WHERE i.id = $1",
    )
    .bind(installed.installation.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    c.says(&alice, c.s.a_general, "one too many").await;
    let reason: String =
        sqlx::query_scalar("SELECT last_error FROM app_events WHERE dead_at IS NOT NULL")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "queue_full");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_developer_sets_a_webhook_and_only_to_a_public_https_address(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let (app, _) = c
        .hooked_app(&alice, "com.example.addr", &["messages:read"], "", None)
        .await;
    let id = app.app.id;

    let r = c
        .set_webhook(&bob, id, json!("https://bot.example.com/hook"))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not bob's app");
    for refused in [
        "http://bot.example.com/hook",
        "https://127.0.0.1/hook",
        "https://169.254.169.254/latest",
        "https://10.0.0.1/",
        "https://[::ffff:127.0.0.1]/",
        "https://2130706433/",
        "https://user:pw@bot.example.com/",
    ] {
        let r = c.set_webhook(&alice, id, json!(refused)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{refused}");
    }
    let r = c
        .set_webhook(&alice, id, json!("https://bot.example.com/hook"))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let set: WebhookDto = r.json().await.unwrap();
    assert_eq!(set.url.as_deref(), Some("https://bot.example.com/hook"));
    let r = c.set_webhook(&alice, id, Value::Null).await;
    assert_eq!(r.json::<WebhookDto>().await.unwrap().url, None);
}

// --- What we keep of a message: never more than its author has left ---

impl Ctx {
    async fn edit_as(&self, token: &str, channel: ChannelId, message: MessageId, body: &str) {
        let r = self
            .http
            .patch(self.url(&format!("/v1/channels/{channel}/messages/{message}")))
            .bearer_auth(token)
            .json(&json!({ "body": body }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn delete_as(&self, token: &str, channel: ChannelId, message: MessageId) {
        let r = self
            .http
            .delete(self.url(&format!("/v1/channels/{channel}/messages/{message}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    /// Events held anywhere (queued or dead) whose data mentions `text`.
    async fn holding(&self, text: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app_events WHERE data::text LIKE $1")
            .bind(format!("%{text}%"))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn bodies(got: &[Received]) -> String {
    got.iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_deleted_before_delivery_is_never_sent_only_its_deletion(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    // Its webhook is set only later, so nothing goes out before the delete.
    let (app, _) = c
        .hooked_app(
            &alice,
            "com.example.late",
            &["messages:read"],
            MESSAGE_EVENTS,
            None,
        )
        .await;
    let regret = c.says(&alice, c.s.a_general, "my bank pin is 1234").await;
    c.edit_as(&alice, c.s.a_general, regret, "my bank pin is 9999")
        .await;
    c.delete_as(&alice, c.s.a_general, regret).await;
    assert_eq!(
        c.holding("bank pin").await,
        0,
        "the text is gone with the delete"
    );

    let r = c
        .set_webhook(&alice, app.app.id, json!(format!("http://{addr}/hook")))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    hook.until("the deletion", |g| !g.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = hook.received();
    assert_eq!(
        kinds(&got.iter().map(Received::envelope).collect::<Vec<_>>()),
        ["message.deleted"]
    );
    assert!(!bodies(&got).contains("bank pin"));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_before_delivery_means_the_old_text_is_never_sent(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (app, _) = c
        .hooked_app(
            &alice,
            "com.example.edits",
            &["messages:read"],
            MESSAGE_EVENTS,
            None,
        )
        .await;
    let m = c.says(&alice, c.s.a_general, "meet at the old place").await;
    c.edit_as(&alice, c.s.a_general, m, "meet at the cafe")
        .await;
    c.edit_as(&alice, c.s.a_general, m, "meet at the new place")
        .await;
    assert_eq!(c.holding("old place").await, 0);
    assert_eq!(c.holding("the cafe").await, 0);

    let r = c
        .set_webhook(&alice, app.app.id, json!(format!("http://{addr}/hook")))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    hook.until("the newest text", |g| g.len() >= 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = hook.received();
    let text = bodies(&got);
    assert!(
        !text.contains("old place") && !text.contains("the cafe"),
        "{text}"
    );
    let envelopes: Vec<EventEnvelope> = got.iter().map(Received::envelope).collect();
    assert_eq!(kinds(&envelopes), ["message.created", "message.updated"]);
    for e in &envelopes {
        match &e.event {
            Event::MessageCreated(d) | Event::MessageUpdated(d) => {
                assert_eq!(d.message.body, "meet at the new place");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// An event its bot may no longer get is dropped, unsent; but one that became a dead
/// letter meanwhile (the sender's expiry ran between `take`'s look and its re-check)
/// stays one: a dead letter is final, and kept. Dropping it raced the sender on a slow
/// runner and lost `a_dead_letter_keeps_no_message_text`'s row.
#[sqlx::test(migrations = "./migrations")]
async fn dropping_an_unsendable_event_never_takes_a_dead_letter(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    // No webhook and no bot connected: nothing but this test attempts them.
    c.hooked_app(
        &alice,
        "com.example.dropped",
        &["messages:read"],
        MESSAGE_EVENTS,
        None,
    )
    .await;
    c.says(&alice, c.s.a_general, "first").await;
    c.says(&alice, c.s.a_general, "second").await;
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM app_events WHERE message_id IS NOT NULL ORDER BY ord")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    let [live, dead] = ids[..] else {
        panic!("two events: {ids:?}");
    };
    sqlx::query(
        "UPDATE app_events SET dead_at = now(), data = '{}'::jsonb, last_error = 'expired' \
         WHERE id = $1",
    )
    .bind(dead)
    .execute(&c.pool)
    .await
    .unwrap();
    let there = |id: Uuid| {
        let pool = c.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM app_events WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert!(matches!(
        queue::drop_unsendable(&c.pool, dead).await.unwrap(),
        Taken::Nothing
    ));
    assert_eq!(there(dead).await, 1, "the dead letter stays");
    assert!(matches!(
        queue::drop_unsendable(&c.pool, live).await.unwrap(),
        Taken::Dropped
    ));
    assert_eq!(there(live).await, 0, "a waiting event goes");
}

/// An attempt still in flight when its event expired, and failing (or answered) after,
/// leaves it a dead letter: a dead letter is final, and never comes back without its
/// data to be tried again.
#[sqlx::test(migrations = "./migrations")]
async fn an_attempt_ending_after_its_event_expired_leaves_it_dead(pool: PgPool) {
    let config = quick();
    let c = Ctx::with_config(pool, config.clone()).await;
    let alice = c.login("alice").await;
    // No webhook and no bot connected: nothing but this test attempts it.
    c.hooked_app(
        &alice,
        "com.example.in-flight",
        &["messages:read"],
        MESSAGE_EVENTS,
        None,
    )
    .await;
    c.says(&alice, c.s.a_general, "in flight").await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM app_events")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let Taken::Send(event) = queue::take(&c.pool, id, Via::Gateway).await.unwrap() else {
        panic!("sendable");
    };
    // The sender's expiry, while the attempt is out.
    sqlx::query(
        "UPDATE app_events SET dead_at = now(), data = '{}'::jsonb, last_error = 'expired' \
         WHERE id = $1",
    )
    .bind(id)
    .execute(&c.pool)
    .await
    .unwrap();
    let dead = || async {
        sqlx::query_as::<_, (bool, Value)>(
            "SELECT dead_at IS NOT NULL, data FROM app_events WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&c.pool)
        .await
        .unwrap()
    };
    let how = queue::Failed {
        why: "HTTP 500",
        problem: yapp_server::apps::app_log::Problem::Http(500),
        took: None,
    };
    queue::failed(&c.pool, &event, &how, &config.delivery)
        .await
        .unwrap();
    assert_eq!(dead().await, Some((true, json!({}))), "a failure after it");
    queue::delivered(&c.pool, &event, std::time::Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(dead().await, Some((true, json!({}))), "an answer after it");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_dead_letter_keeps_no_message_text(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    c.hooked_app(
        &alice,
        "com.example.dead-text",
        &["messages:read"],
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;
    let m = c.says(&alice, c.s.a_general, "poison and a secret").await;
    // Tried and refused (the webhook answers "poison" with an error), then a day of
    // failing without the wait, as in `an_event_failing_too_long_is_a_dead_letter...`:
    // the next attempt or the sender's next look makes it a dead letter. Not a 200 ms
    // `dead_after` in real time: that timed out on a slow Windows runner, and an attempt
    // still in flight when it ran out can bring the event back for a moment. If this
    // fails, the message says where the event stands.
    hook.until("tried", |got| !got.is_empty()).await;
    sqlx::query(
        "UPDATE app_events SET first_attempt_at = now() - interval '25 hours' \
         WHERE message_id = $1",
    )
    .bind(m.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let deadline = Instant::now() + PATIENCE;
    loop {
        let dead: i64 =
            sqlx::query_scalar("SELECT count(*) FROM app_events WHERE dead_at IS NOT NULL")
                .fetch_one(&c.pool)
                .await
                .unwrap();
        if dead > 0 {
            break;
        }
        let waiting: Vec<(i32, Option<String>)> =
            sqlx::query_as("SELECT attempts, last_error FROM app_events")
                .fetch_all(&c.pool)
                .await
                .unwrap();
        assert!(
            Instant::now() < deadline,
            "dead-lettered: still waiting {waiting:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(c.holding("secret").await, 0, "a dead letter keeps no text");
    let (kind, message): (String, Option<Uuid>) =
        sqlx::query_as("SELECT type, message_id FROM app_events WHERE dead_at IS NOT NULL")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(
        (kind.as_str(), message),
        ("message.created", Some(m.as_uuid()))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn events_waiting_for_the_gateway_expire_like_webhooks(pool: PgPool) {
    let mut config = quick();
    config.delivery.dead_after = Duration::from_millis(200);
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    c.hooked_app(
        &alice,
        "com.example.gw",
        &["messages:read"],
        MESSAGE_EVENTS,
        None,
    )
    .await;
    c.says(&alice, c.s.a_general, "nobody is listening").await;
    let deadline = Instant::now() + PATIENCE;
    loop {
        let reason: Option<String> =
            sqlx::query_scalar("SELECT last_error FROM app_events WHERE dead_at IS NOT NULL")
                .fetch_optional(&c.pool)
                .await
                .unwrap();
        if let Some(reason) = reason {
            assert_eq!(reason, "expired");
            break;
        }
        assert!(Instant::now() < deadline, "expired");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(c.holding("listening").await, 0);
}

/// A webhook address that takes connections and never answers; each connection made
/// is counted in what it returns.
async fn silent_hook() -> (SocketAddr, Arc<Mutex<usize>>) {
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = silent.local_addr().unwrap();
    let connections = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&connections);
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = silent.accept().await {
            *counted.lock().unwrap() += 1;
            held.push(socket);
        }
    });
    (addr, connections)
}

const INSTALLED: &str = "events = [\"app.installed\"]\n";

#[sqlx::test(migrations = "./migrations")]
async fn one_slow_app_in_many_workspaces_doesnt_starve_the_others(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                in_flight: 4,
                lanes_per_app: 2,
                timeout: Duration::from_secs(10),
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (silent, connections) = silent_hook().await;
    // The slow app, installed in five workspaces: five lanes, each hanging for 10 s.
    let (slow, _) = c
        .hooked_app(&alice, "com.example.slow", &[], INSTALLED, Some(silent))
        .await;
    for n in 0..4 {
        let ws = yapp_server::testing::insert_workspace(&c.pool, &format!("WS {n}")).await;
        yapp_server::testing::add_member(&c.pool, ws, c.s.alice, "owner").await;
        let r = c.install(&alice, ws, slow.app.id, "1.0.0", &[]).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
    let deadline = Instant::now() + PATIENCE;
    while *connections.lock().unwrap() < 2 {
        assert!(Instant::now() < deadline, "the slow app's attempts started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (hook, addr) = Hook::start(0).await;
    let started = Instant::now();
    c.hooked_app(&alice, "com.example.quick", &[], INSTALLED, Some(addr))
        .await;
    hook.until("the other app's event", |g| !g.is_empty()).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?} behind a slow app",
        started.elapsed()
    );
    assert_eq!(*connections.lock().unwrap(), 2, "at most 2 lanes per app");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_that_keeps_timing_out_is_paused(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                timeout: Duration::from_millis(200),
                breaker_after: 3,
                breaker_pause: Duration::from_secs(60),
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (silent, connections) = silent_hook().await;
    c.hooked_app(&alice, "com.example.slow", &[], INSTALLED, Some(silent))
        .await;
    let deadline = Instant::now() + PATIENCE;
    while *connections.lock().unwrap() < 3 {
        assert!(Instant::now() < deadline, "three attempts timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Without the pause it'd be tried again about every 250 ms.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        *connections.lock().unwrap(),
        3,
        "paused after three timeouts"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_installation_shows_its_admins_how_its_last_delivery_went(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (_, broken) = Hook::start(usize::MAX).await;
    let (_, working) = Hook::start(0).await;
    let (_, failing) = c
        .hooked_app(
            &alice,
            "com.example.broken",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(broken),
        )
        .await;
    let (_, fine) = c
        .hooked_app(
            &alice,
            "com.example.fine",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(working),
        )
        .await;
    c.says(&alice, c.s.a_general, "hello").await;

    let deadline = Instant::now() + Duration::from_secs(10);
    let (failing, fine) = loop {
        let failing = c.installation(&alice, failing.installation.id).await;
        let fine = c.installation(&alice, fine.installation.id).await;
        if failing.last_delivery.is_some() && fine.last_delivery.is_some() {
            break (failing, fine);
        }
        assert!(
            Instant::now() < deadline,
            "both tried: {failing:?} {fine:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let failed = failing.last_delivery.unwrap();
    assert_eq!(
        failed.error.as_deref(),
        Some("HTTP 500"),
        "why, in a few words"
    );
    let delivered = fine.last_delivery.unwrap();
    assert_eq!(delivered.error, None);
    assert!(delivered.at <= time::OffsetDateTime::now_utc());
}

/// A temporary room's messages are deleted when it ends: not kept for an app that isn't
/// connected.
#[sqlx::test(migrations = "./migrations")]
async fn a_room_that_ends_takes_its_events_with_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    c.hooked_app(
        &alice,
        "com.example.away",
        &["messages:read"],
        MESSAGE_EVENTS,
        None,
    )
    .await;
    let rooms = async |method: reqwest::Method, path: String| {
        let r = (c.http.request(method, c.url(&path)))
            .header("yapp-features", "rooms.v1")
            .bearer_auth(&alice)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.status());
        r
    };
    let start = format!("/v1/workspaces/{}/rooms", c.s.ws_a);
    let made = rooms(reqwest::Method::POST, start).await;
    let made: yapp_protocol::rooms::StartRoomResponse = made.json().await.unwrap();
    let room = made.channel.id;
    c.says(&alice, room, "only in the room").await;
    c.says(&alice, c.s.a_general, "stays").await;
    assert_eq!(c.queued().await, 2);
    rooms(reqwest::Method::DELETE, format!("/v1/rooms/{room}")).await;
    let left: Vec<String> = sqlx::query_scalar("SELECT data::text FROM app_events")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("stays"));
}

/// A post holds its channel and then writes down what apps are told, which needs its
/// workspace; what changes the workspace and then wants that channel can't stand in its way.
#[sqlx::test(migrations = "./migrations")]
async fn a_post_apps_hear_of_and_a_change_to_the_workspace_both_go_through(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.hooked_app(
        &alice,
        "com.example.watch",
        &["messages:read"],
        MESSAGE_EVENTS,
        None,
    )
    .await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let message = c.says(&bob, ch, "rude").await;
    let report = json!({
        "message": { "channel_id": ch, "message_id": message },
        "reason": "harassment",
    });
    let r = c.post_json(&alice, "/v1/reports", &report).await;
    assert!(r.status().is_success(), "{}", r.status());
    let report: Uuid = sqlx::query_scalar("SELECT id FROM reports")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    // Every post takes a while, holding its channel.
    for sql in [
        "CREATE FUNCTION linger() RETURNS trigger LANGUAGE plpgsql \
         AS 'BEGIN PERFORM pg_sleep(0.5); RETURN NEW; END'",
        "CREATE TRIGGER linger BEFORE INSERT ON messages \
         FOR EACH ROW EXECUTE FUNCTION linger()",
    ] {
        sqlx::query(sql).execute(&c.pool).await.unwrap();
    }
    let mut stuck = Vec::new();
    for (method, path, body) in [
        (
            Method::POST,
            format!("/v1/reports/{report}/resolve"),
            json!({ "action": "delete_message" }),
        ),
        (
            Method::POST,
            format!("/v1/workspaces/{ws}/webhooks"),
            json!({ "name": "CI", "channel_id": ch }),
        ),
        (
            Method::PUT,
            format!("/v1/workspaces/{ws}/welcome"),
            json!({ "description": "", "rules": "", "suggested": [ch] }),
        ),
    ] {
        let change = async {
            someone_posts(&c.pool).await;
            let request = c.http.request(method, c.url(&path)).bearer_auth(&alice);
            request.json(&body).send().await.unwrap()
        };
        let post = json!({ "client_message_id": Uuid::now_v7(), "body": "meanwhile" });
        let (posted, changed) = tokio::join!(c.post(&bob, ch, post), change);
        for (what, r) in [("the post", posted), ("the change", changed)] {
            if !r.status().is_success() {
                stuck.push(format!("{path}: {what} got {}", r.status()));
            }
        }
    }
    assert!(stuck.is_empty(), "{stuck:#?}");
}

/// Wait until a post lingers.
async fn someone_posts(pool: &PgPool) {
    let lingers = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                   WHERE datname = current_database() AND wait_event = 'PgSleep')";
    for _ in 0..200 {
        if sqlx::query_scalar(lingers).fetch_one(pool).await.unwrap() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nobody posts");
}
