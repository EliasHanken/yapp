//! The compatibility rule (ADR-0007) on a live connection: what a newer server sends
//! that this build doesn't know (a frame type, or a value in a frame it does know) is
//! skipped or read as `Unknown`, and the connection carries on.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{Presence, Status};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_a_newer_server_sends_never_breaks_the_connection(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (a, b, ch) = (env.s.alice, env.s.bob, env.s.a_general);
    assert!(eventually(T, || async { alice.status_of(b) == Status::Online }).await);
    let mut events = alice.events();

    let newer = [
        // A frame type this build doesn't know, twice (logged once).
        r#"{"t":"forum.post_updated","d":{"post":{"title":"Hi"}}}"#.to_owned(),
        r#"{"t":"forum.post_updated","d":{"post":{"title":"Hi again"}}}"#.to_owned(),
        // Frames it knows, with values it doesn't.
        format!(r#"{{"t":"presence.updated","d":{{"user_id":"{b}","status":"in_a_call"}}}}"#),
        r#"{"t":"presence.set","d":{"presence":"focus"}}"#.to_owned(),
    ];
    for text in &newer {
        assert_eq!(env.hub.send_raw_to_user(a, text).delivered, 1, "{text}");
    }

    // Still the same connection: bob's typing reaches alice.
    bob.typing(ch).await.unwrap();
    assert!(eventually(T, || async { alice.typing_in(ch) == [b] }).await);
    assert_eq!(alice.status_of(b), Status::Unknown, "read, not refused");
    assert_eq!(alice.my_presence(), Presence::Unknown);
    assert_eq!(
        alice.my_status(),
        Status::Unknown,
        "neither online nor offline, never claimed online"
    );
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, ClientEvent::Connection(ref s) if *s != ConnectionState::Online),
            "the connection dropped: {event:?}"
        );
    }
    assert_eq!(alice.connection(), ConnectionState::Online);
}
