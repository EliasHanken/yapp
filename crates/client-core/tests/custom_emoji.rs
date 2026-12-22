//! Workspace custom emoji from the client (M1.5 slice 3): an admin adds one from a file,
//! other members' clients hear of it, list it and fetch its image; removing it shows
//! everywhere too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};

const T: Duration = Duration::from_secs(5);

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_added_emoji_reaches_other_members_with_its_image(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(bob.custom_emoji(ws).await.unwrap().is_empty());
    let mut bobs_events = bob.events();

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wave.png");
    std::fs::write(&file, PNG).unwrap();
    assert!(matches!(
        alice.add_custom_emoji(ws, "Not Valid", &file).await,
        Err(ClientError::InvalidName(_))
    ));
    let wave = alice
        .add_custom_emoji(ws, "blob_wave", &file)
        .await
        .unwrap();
    assert_eq!(
        alice.cached_custom_emoji(ws).map(|l| l.len()),
        Some(1),
        "shows at once for the one who added it"
    );

    let told = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::CustomEmojiChanged { workspace_id }) = bobs_events.recv().await {
                return workspace_id;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(told, ws);
    let list = bob.custom_emoji(ws).await.unwrap();
    assert_eq!(
        list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["blob_wave"]
    );
    let image = bob.custom_emoji_file(&list[0]).await.unwrap();
    assert_eq!(std::fs::read(image).unwrap(), PNG);

    alice.remove_custom_emoji(ws, wave.id).await.unwrap();
    let gone = || async { bob.custom_emoji(ws).await.is_ok_and(|l| l.is_empty()) };
    assert!(eventually(T, gone).await);
}
