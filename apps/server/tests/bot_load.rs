//! Load on the apps platform (M3 slice 9): a bot hammering the API is held to its limits
//! while the people chatting don't notice, and 10,000 events queued for a dead bot stay
//! bounded, new ones go straight to dead letters, and other apps still get theirs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use futures_util::{StreamExt, stream};
use hooks::{Hook, MESSAGE_EVENTS, quick};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use uuid::Uuid;
use yapp_app_manifest::bounds;
use yapp_server::apps::outbox::QUEUE_CAP;

/// How many requests the hammering bot sends.
const HAMMER: usize = 400;

/// How many it has in flight at once: a client with a connection pool, as the SDK is.
/// Hundreds of brand-new connections in one burst would overflow the operating system's
/// queue of connections waiting to be accepted (128 on macOS) and reset some of anyone's,
/// before the server sees them: that's for the reverse proxy in front (T36).
const IN_FLIGHT: usize = 64;

/// The slowest a person's post may be while a bot hammers or a queue is full. Posts take
/// milliseconds; this is generous so a busy test machine doesn't fail it.
const CHAT_STAYS_QUICK: Duration = Duration::from_secs(2);

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_hammering_the_api_is_held_to_its_limits_and_chat_carries_on(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bot = c
        .bot_app(&alice, "com.example.hammer", &app_support::SCOPES, "")
        .await;
    let general = c.s.a_general;
    let messages = c.url(&format!("/v1/bot/channels/{general}/messages"));

    let client = support::http();
    let started = Instant::now();
    let hammering = stream::iter(0..HAMMER)
        .map(|n| {
            let request = if n % 2 == 0 {
                client.post(&messages).json(&json!({
                    "client_message_id": Uuid::now_v7(),
                    "body": format!("spam {n}"),
                }))
            } else {
                client.get(&messages)
            };
            let request = request.bearer_auth(&bot.token);
            async move { (n % 2 == 0, request.send().await.unwrap().status()) }
        })
        .buffer_unordered(IN_FLIGHT)
        .collect::<Vec<_>>();
    let chatting = async {
        let mut slowest = Duration::ZERO;
        for n in 0..10 {
            let sent = Instant::now();
            c.says(&alice, general, &format!("alice {n}")).await;
            slowest = slowest.max(sent.elapsed());
        }
        slowest
    };
    let (answers, slowest) = tokio::join!(hammering, chatting);
    let elapsed = started.elapsed();

    let (mut writes, mut reads, mut refused) = (0_i64, 0_i64, 0);
    for (write, status) in answers {
        match (write, status) {
            (true, StatusCode::CREATED) => writes += 1,
            (false, StatusCode::OK) => reads += 1,
            (_, StatusCode::TOO_MANY_REQUESTS) => refused += 1,
            other => panic!("only answers or 429, never {other:?}"),
        }
    }
    // One write a second in a channel, and the reads a minute.
    let seconds = i64::try_from(elapsed.as_secs()).unwrap() + 1;
    assert!(
        (1..=seconds).contains(&writes),
        "{writes} writes in {elapsed:?}"
    );
    assert!(
        (1..=bounds::READS_PER_MINUTE).contains(&reads),
        "{reads} reads"
    );
    assert!(refused > HAMMER / 2, "{refused} refused");
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages m JOIN users u ON u.id = m.author_id \
         WHERE u.kind = 'bot'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(stored, writes, "a refused write stored nothing");
    assert!(
        slowest < CHAT_STAYS_QUICK,
        "alice's slowest post took {slowest:?} while the bot hammered"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn ten_thousand_events_for_a_dead_bot_stay_bounded_and_hold_up_no_one(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    // A webhook nobody listens on any more: every attempt is refused.
    let gone = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let (_, dead) = c
        .hooked_app(
            &alice,
            "com.example.dead",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(gone),
        )
        .await;
    // One real event, then copies of it up to the cap: all sendable, none deliverable.
    c.says(&alice, c.s.a_general, "the first of many").await;
    sqlx::query(
        "INSERT INTO app_events \
           (id, installation_id, app_id, workspace_id, channel_id, message_id, type, data) \
         SELECT gen_random_uuid(), e.installation_id, e.app_id, e.workspace_id, \
                e.channel_id, e.message_id, e.type, e.data \
         FROM app_events e, generate_series(2, $2) WHERE e.installation_id = $1",
    )
    .bind(dead.installation.id.as_uuid())
    .bind(QUEUE_CAP)
    .execute(&c.pool)
    .await
    .unwrap();
    let (hook, addr) = Hook::start(0).await;
    c.hooked_app(
        &alice,
        "com.example.alive",
        &["messages:read"],
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;

    for n in 0..3 {
        let body = format!("still flowing {n}");
        let sent = Instant::now();
        c.says(&alice, c.s.a_general, &body).await;
        assert!(
            sent.elapsed() < CHAT_STAYS_QUICK,
            "posting took {:?}",
            sent.elapsed()
        );
        hook.until("the other app's event", |got| {
            got.iter()
                .any(|r| String::from_utf8_lossy(&r.body).contains(&body))
        })
        .await;
        assert!(
            sent.elapsed() < CHAT_STAYS_QUICK,
            "the other app waited {:?} behind a dead one",
            sent.elapsed()
        );
    }

    let (queued, dead_letters): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE dead_at IS NULL), \
                count(*) FILTER (WHERE dead_at IS NOT NULL AND last_error = 'queue_full') \
         FROM app_events WHERE installation_id = $1",
    )
    .bind(dead.installation.id.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(queued, QUEUE_CAP, "the queue stops at its cap");
    assert_eq!(
        dead_letters, 3,
        "each new event went straight to dead letters"
    );
    let deadline = Instant::now() + hooks::PATIENCE;
    let why = loop {
        let tried = c.installation(&alice, dead.installation.id).await;
        if let Some(why) = tried.last_delivery.and_then(|d| d.error) {
            break why;
        }
        assert!(Instant::now() < deadline, "a failed attempt recorded");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(why, "couldn't connect", "its admins can see why");
}
