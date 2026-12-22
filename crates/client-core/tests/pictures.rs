//! Pictures sent from memory (quick capture): held on this device first, uploaded only
//! once the hold ends, and never queued.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{
    ClientError, ClientHandle, ConnectionState, Picture, PictureHold, PictureSent, PictureTo,
};
use yapp_domain::ChannelId;

const T: Duration = Duration::from_secs(5);
const NOW: Duration = Duration::ZERO;
/// Longer than any test: a hold only taking back ends.
const LONG: Duration = Duration::from_secs(3600);

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn capture() -> Picture {
    Picture {
        name: "Capture.png".into(),
        bytes: PNG.to_vec(),
    }
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn rows(c: &ClientHandle, ch: ChannelId) -> Vec<MessageView> {
    let Ok(v) = c.open_channel(ch) else {
        return Vec::new();
    };
    v.rows(0..v.len()).unwrap()
}

/// How many files the server holds, sent or not.
async fn uploads(env: &Env) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM attachments")
        .fetch_one(&env.pool)
        .await
        .unwrap()
}

/// Every file under `dir`, by its path.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        match entry.file_type().unwrap().is_dir() {
            true => found.extend(files(&entry.path())),
            false => found.push(entry.path()),
        }
    }
    found
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picture_goes_with_its_caption_once_its_hold_ends(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let sent = alice
        .send_picture(
            PictureTo::Channel(ch),
            &capture(),
            "look at this",
            Duration::from_millis(50),
            &PictureHold::default(),
        )
        .await
        .unwrap();
    assert_eq!(sent, PictureSent::In(ch));
    assert!(eventually(T, || async { rows(&bob, ch).len() == 1 }).await);
    let got = rows(&bob, ch).remove(0);
    assert_eq!(got.body, "look at this");
    assert_eq!(got.attachments[0].name, "Capture.png");
    let copy = bob.attachment_file(&got.attachments[0]).await.unwrap();
    assert_eq!(std::fs::read(copy).unwrap(), PNG);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_its_held_nothing_reaches_the_server_or_the_disk_and_taken_back_nothing_ever_does(
    pool: PgPool,
) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let holds_it = |path: &std::path::PathBuf| {
        std::fs::read(path).is_ok_and(|bytes| bytes.windows(PNG.len()).any(|w| w == PNG))
    };
    let undo = PictureHold::default();
    let (client, hold) = (alice.clone(), undo.clone());
    let sending = tokio::spawn(async move {
        client
            .send_picture(PictureTo::Channel(ch), &capture(), "oops", LONG, &hold)
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(uploads(&env).await, 0, "still only here");
    assert!(rows(&alice, ch).is_empty());
    assert!(!files(env.dir.path()).iter().any(holds_it), "not on disk");

    assert!(undo.take_back());
    assert_eq!(sending.await.unwrap().unwrap(), PictureSent::TakenBack);
    assert_eq!(uploads(&env).await, 0);
    assert!(rows(&alice, ch).is_empty());
    assert!(!files(env.dir.path()).iter().any(holds_it));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_conversation_begins_only_once_the_hold_ends(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let bob = PictureTo::Person(env.s.bob);
    let undo = PictureHold::default();
    assert!(undo.take_back());
    let before = alice.directs().unwrap().len();
    alice
        .send_picture(bob, &capture(), "", NOW, &undo)
        .await
        .unwrap();
    assert_eq!(
        alice.directs().unwrap().len(),
        before,
        "none for an undone one"
    );

    let sent = alice
        .send_picture(bob, &capture(), "", NOW, &PictureHold::default())
        .await
        .unwrap();
    let PictureSent::In(ch) = sent else {
        panic!("sent, not {sent:?}");
    };
    assert!(alice.directs().unwrap().iter().any(|d| d.id == ch));
    assert_eq!(rows(&alice, ch).len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_when_the_hold_ends_it_fails_and_isnt_queued(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    env.stop_server().await;
    let failed = alice
        .send_picture(
            PictureTo::Channel(ch),
            &capture(),
            "later?",
            NOW,
            &PictureHold::default(),
        )
        .await;
    assert!(matches!(failed, Err(ClientError::Network(_))), "{failed:?}");
    env.start_server().await;
    online(&alice).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(rows(&alice, ch).is_empty(), "it never sends itself");
    assert_eq!(uploads(&env).await, 0);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_place_lost_during_the_hold_refuses_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let client = bob.clone();
    let sending = tokio::spawn(async move {
        let hold = Duration::from_millis(300);
        client
            .send_picture(
                PictureTo::Channel(ch),
                &capture(),
                "",
                hold,
                &PictureHold::default(),
            )
            .await
    });
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(env.s.bob.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    let refused = sending.await.unwrap();
    assert!(
        matches!(refused, Err(ClientError::NotFound | ClientError::Forbidden)),
        "{refused:?}"
    );
    assert_eq!(uploads(&env).await, 0);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_cant_go_is_said_before_the_hold(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let to = PictureTo::Channel(env.s.a_general);
    let huge = Picture {
        name: "Capture.png".into(),
        bytes: vec![0; 25 * 1024 * 1024 + 1],
    };
    let hold = PictureHold::default();
    let refused = tokio::time::timeout(T, alice.send_picture(to, &huge, "", LONG, &hold))
        .await
        .expect("at once");
    assert!(
        matches!(refused, Err(ClientError::FileTooLarge { .. })),
        "{refused:?}"
    );
    let caption = "x".repeat(100_000);
    let refused =
        tokio::time::timeout(T, alice.send_picture(to, &capture(), &caption, LONG, &hold))
            .await
            .expect("at once");
    assert!(
        matches!(refused, Err(ClientError::InvalidMessage(_))),
        "{refused:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_places_you_wrote_in_last_come_newest_first(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let general = env.s.a_general;
    assert_eq!(alice.last_written_in(5).unwrap(), []);
    let direct = alice.open_direct(&[env.s.bob]).await.unwrap();
    alice.send_message(general, "one").await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    alice.send_message(direct, "two").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [direct, general]);
    tokio::time::sleep(Duration::from_millis(20)).await;
    alice.send_message(general, "three").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [general, direct]);
    assert_eq!(alice.last_written_in(1).unwrap(), [general]);
    // Others' messages don't make a place yours.
    assert!(eventually(T, || async { rows(&bob, direct).len() == 1 }).await);
    assert_eq!(bob.last_written_in(5).unwrap(), []);
    // One still waiting to go counts too: you just wrote there.
    env.stop_server().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    alice.send_message(direct, "four").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [direct, general]);
}
