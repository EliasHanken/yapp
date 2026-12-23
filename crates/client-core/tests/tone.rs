//! Focus, Mixed or Play from the client: the workspace's, and your own before it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::Tone;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_own_choice_goes_before_the_workspaces(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(bob.server_has_tones());
    assert_eq!(bob.tone_in(Some(ws)), Tone::Mixed);

    alice.set_workspace_tone(ws, Tone::Play).await.unwrap();
    assert_eq!(alice.workspace_tone(ws), Tone::Play, "known at once");
    assert!(eventually(T, || async { bob.tone_in(Some(ws)) == Tone::Play }).await);
    assert_eq!(bob.tone_in(None), Tone::Mixed, "a conversation has none");

    bob.set_own_tone(Some(Tone::Focus)).await.unwrap();
    assert_eq!(bob.tone_in(Some(ws)), Tone::Focus);
    assert_eq!(bob.tone_in(None), Tone::Focus);
    assert_eq!(bob.workspace_tone(ws), Tone::Play, "theirs is as it was");
    bob.set_own_tone(None).await.unwrap();
    assert_eq!(bob.tone_in(Some(ws)), Tone::Play);
}
