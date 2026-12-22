//! Stickers from the client (M1.5 slice 5): add one to a workspace or your own, list
//! them, fetch an image, send one (it arrives as a sticker attachment), remove one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, Stickers, UploadKind};
use yapp_domain::MAX_STICKER_BYTES;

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
async fn a_sticker_added_and_sent_arrives_as_a_sticker(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);
    let file = env.dir.path().join("thumbs.png");
    std::fs::write(&file, PNG).unwrap();

    assert!(matches!(
        alice
            .add_sticker(Stickers::Workspace(ws), "  ", &file)
            .await,
        Err(ClientError::InvalidName(_))
    ));
    let team = alice
        .add_sticker(Stickers::Workspace(ws), "Thumbs up", &file)
        .await
        .unwrap();
    let mine = bob
        .add_sticker(Stickers::Mine, "Mine", &file)
        .await
        .unwrap();
    let names = |list: Vec<yapp_protocol::http::StickerDto>| {
        list.into_iter()
            .map(|s| s.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(bob.stickers(Stickers::Workspace(ws)).await.unwrap()),
        ["Thumbs up"]
    );
    assert_eq!(names(bob.stickers(Stickers::Mine).await.unwrap()), ["Mine"]);
    assert!(alice.stickers(Stickers::Mine).await.unwrap().is_empty());
    let image = bob.sticker_file(&team).await.unwrap();
    assert_eq!(std::fs::read(image).unwrap(), PNG);

    bob.send_sticker(ch, &mine).await.unwrap();
    let arrived = || async {
        let Ok(view) = alice.open_channel(ch) else {
            return false;
        };
        let rows = view.rows(0..view.len()).unwrap();
        rows.first()
            .is_some_and(|r| r.attachments.len() == 1 && r.attachments[0].sticker)
    };
    assert!(eventually(T, arrived).await, "a sticker, not a plain file");

    bob.remove_sticker(Stickers::Mine, mine.id).await.unwrap();
    assert!(bob.stickers(Stickers::Mine).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_changed_collection_is_announced(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let file = env.dir.path().join("wave.png");
    std::fs::write(&file, PNG).unwrap();
    let mut events = bob.events();
    let ws = Stickers::Workspace(env.s.ws_a);
    alice.add_sticker(ws, "Wave", &file).await.unwrap();
    let told = async {
        loop {
            if let yapp_client_core::ClientEvent::StickersChanged(which) =
                events.recv().await.unwrap()
            {
                return which;
            }
        }
    };
    assert_eq!(tokio::time::timeout(T, told).await.expect("told"), ws);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sticker_over_the_limit_is_refused_before_sending_and_says_the_limit(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let big = env.dir.path().join("big.png");
    let mut bytes = PNG.to_vec();
    bytes.resize(1_600 * 1024, 0);
    std::fs::write(&big, bytes).unwrap();
    // With the server gone, only the client can refuse it.
    env.stop_server().await;
    let refused = alice.add_sticker(Stickers::Mine, "Big", &big).await;
    assert!(matches!(
        refused,
        Err(ClientError::FileTooLarge {
            what: UploadKind::Sticker,
            max_bytes: Some(MAX_STICKER_BYTES),
        })
    ));
    assert_eq!(
        refused.unwrap_err().to_string(),
        "stickers can be up to 512 KB"
    );
}
