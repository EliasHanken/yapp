//! Reports from the client (beta slice 5b): reporting a message or a person, the
//! moderators' queue and its open count, and resolving.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId, Role};
use yapp_protocol::reports::{ReportReason, ResolveAction};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// The first message `c` holds in `ch` that says `text`, once it has an id.
async fn message_saying(c: &ClientHandle, ch: ChannelId, text: &str) -> MessageId {
    let found = || async {
        let v = c.open_channel(ch).ok()?;
        let rows = v.rows(0..v.len()).ok()?;
        rows.into_iter().find(|r| r.body == text).and_then(|r| r.id)
    };
    let deadline = tokio::time::Instant::now() + T;
    loop {
        if let Some(id) = found().await {
            return id;
        }
        assert!(tokio::time::Instant::now() < deadline, "no {text:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reported_message_reaches_the_moderators_and_is_resolved(pool: PgPool) {
    let env = Env::new(pool).await;
    let ws = env.s.ws_a;
    yapp_server::testing::add_member(&env.pool, ws, env.s.carol, "member").await;
    let (alice, bob, carol) = (
        env.client("alice").await,
        env.client("bob").await,
        env.client("carol").await,
    );
    for c in [&alice, &bob, &carol] {
        online(c).await;
    }
    assert!(alice.server_has_moderation(), "this server takes reports");
    alice
        .set_role(ws, env.s.bob, Role::Moderator)
        .await
        .unwrap();
    let ch = env.s.a_general;
    carol.send_message(ch, "buy cheap stuff").await.unwrap();
    let spam = message_saying(&alice, ch, "buy cheap stuff").await;

    alice
        .report_message(ch, spam, ReportReason::Spam, "again")
        .await
        .unwrap();
    let told = || async { bob.open_reports(ws) == 1 };
    assert!(
        eventually(T, told).await,
        "the count reaches the moderator live"
    );
    let queue = bob.reports(ws, true).await.unwrap();
    assert_eq!(queue.len(), 1);
    let group = &queue[0];
    assert_eq!(group.message_id, Some(spam));
    assert_eq!(group.reports[0].note, "again");
    assert_eq!(
        group.snapshot.as_ref().map(|s| s.body.as_str()),
        Some("buy cheap stuff")
    );
    assert!(
        carol.reports(ws, true).await.is_err(),
        "members have no queue"
    );

    bob.resolve_report(group.reports[0].id, ResolveAction::DeleteMessage, "")
        .await
        .unwrap();
    let cleared = || async { bob.open_reports(ws) == 0 };
    assert!(eventually(T, cleared).await);
    assert!(bob.reports(ws, true).await.unwrap().is_empty());
    assert_eq!(bob.reports(ws, false).await.unwrap().len(), 1, "closed");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_person_can_be_reported_once_while_it_is_open(pool: PgPool) {
    let env = Env::new(pool).await;
    let ws = env.s.ws_a;
    yapp_server::testing::add_member(&env.pool, ws, env.s.carol, "member").await;
    let bob = env.client("bob").await;
    online(&bob).await;
    bob.report_person(ws, env.s.carol, ReportReason::Harassment, "", false)
        .await
        .unwrap();
    // Again is fine (nothing new), and the owner sees one.
    bob.report_person(ws, env.s.carol, ReportReason::Harassment, "", false)
        .await
        .unwrap();
    let alice = env.client("alice").await;
    online(&alice).await;
    let queue = alice.reports(ws, true).await.unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].target.as_ref().map(|t| t.id), Some(env.s.carol));
}

/// The badge's count is there when a moderator's app starts, not only after the next
/// change, and goes once they're no longer a moderator.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_count_is_there_on_start_and_gone_once_demoted(pool: PgPool) {
    let env = Env::new(pool).await;
    let ws = env.s.ws_a;
    yapp_server::testing::add_member(&env.pool, ws, env.s.carol, "member").await;
    let alice = env.client("alice").await;
    online(&alice).await;
    alice
        .set_role(ws, env.s.bob, Role::Moderator)
        .await
        .unwrap();
    alice
        .report_person(ws, env.s.carol, ReportReason::Spam, "", false)
        .await
        .unwrap();

    let bob = env.client("bob").await;
    online(&bob).await;
    let told = || async { bob.open_reports(ws) == 1 };
    assert!(eventually(T, told).await, "counted as the app connects");
    alice.set_role(ws, env.s.bob, Role::Member).await.unwrap();
    let gone = || async { bob.open_reports(ws) == 0 };
    assert!(eventually(T, gone).await, "nothing waits for a member");
}
