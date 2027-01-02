//! Pictures sent from memory (quick capture): held on this device first, uploaded only
//! once the hold ends, and never queued.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_client_core::{
    ClientError, ClientHandle, ConnectionState, Picture, PictureHold, PictureSent, PictureTo,
};
use yapp_domain::ChannelId;
use yapp_protocol::peace::FilterAction;

const T: Duration = support::PATIENCE;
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
    Picture::new("Capture.png".into(), PNG.to_vec())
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

/// The newest message there is sent, and this computer's clock is past it. A message has this
/// computer's time until it's sent and the server's from then on, which may be a little ahead:
/// only now is the next one surely newer.
async fn sent_and_past(c: &ClientHandle, ch: ChannelId) {
    let past = || async {
        let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        rows(c, ch).last().is_some_and(|newest| {
            newest.state == DeliveryState::Sent && i128::from(newest.created_at_ms) < now
        })
    };
    assert!(eventually(T, past).await);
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
    let huge = Picture::new("Capture.png".into(), vec![0; 25 * 1024 * 1024 + 1]);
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
    sent_and_past(&alice, general).await;
    alice.send_message(direct, "two").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [direct, general]);
    sent_and_past(&alice, direct).await;
    alice.send_message(general, "three").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [general, direct]);
    assert_eq!(alice.last_written_in(1).unwrap(), [general]);
    // Others' messages don't make a place yours.
    assert!(eventually(T, || async { rows(&bob, direct).len() == 1 }).await);
    assert_eq!(bob.last_written_in(5).unwrap(), []);
    // One still waiting to go counts too: you just wrote there.
    sent_and_past(&alice, general).await;
    env.stop_server().await;
    alice.send_message(direct, "four").await.unwrap();
    assert_eq!(alice.last_written_in(5).unwrap(), [direct, general]);
}

/// How many messages the server has in `ch`.
async fn posted(env: &Env, ch: ChannelId) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel_id = $1")
        .bind(ch.as_uuid())
        .fetch_one(&env.pool)
        .await
        .unwrap()
}

/// No upload is stored until this is dropped: the server gets as far as that and waits.
async fn no_uploads<'a>(env: &Env) -> sqlx::Transaction<'a, sqlx::Postgres> {
    let mut held = env.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE attachments IN EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    held
}

/// Nothing is posted in `ch` until this is dropped, though uploads for it are stored:
/// this lock on its row stops only the post's own.
async fn no_posts<'a>(env: &Env, ch: ChannelId) -> sqlx::Transaction<'a, sqlx::Postgres> {
    let mut held = env.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR NO KEY UPDATE")
        .bind(ch.as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();
    held
}

/// The server waits for a lock of ours, in the statement with `part` in it.
async fn waits(env: &Env, part: &str) -> bool {
    let waiting = || async {
        let queries: Vec<String> = sqlx::query_scalar(
            "SELECT query FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_all(&env.pool)
        .await
        .unwrap();
        queries.iter().any(|q| q.contains(part))
    };
    eventually(T, waiting).await
}

/// `client` sends `picture` to `ch` with `text`, now.
fn send(
    client: &ClientHandle,
    ch: ChannelId,
    picture: &Arc<Picture>,
    text: &'static str,
    hold: &PictureHold,
) -> tokio::task::JoinHandle<Result<PictureSent, ClientError>> {
    let (client, picture, hold) = (client.clone(), picture.clone(), hold.clone());
    tokio::spawn(async move {
        client
            .send_picture(PictureTo::Channel(ch), &picture, text, NOW, &hold)
            .await
    })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn refused_by_slow_mode_it_isnt_sent_now_or_later(pool: PgPool) {
    let env = Env::new(pool).await;
    let (bob, ch) = (env.client("bob").await, env.s.a_general);
    online(&bob).await;
    sqlx::query("UPDATE channels SET slow_mode_s = 600 WHERE id = $1")
        .bind(ch.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    let (picture, hold) = (Arc::new(capture()), PictureHold::default());
    let first = send(&bob, ch, &picture, "one", &hold).await.unwrap();
    assert_eq!(first.unwrap(), PictureSent::In(ch));
    assert_eq!(posted(&env, ch).await, 1, "sent means it's there");

    let (another, hold) = (Arc::new(capture()), PictureHold::default());
    let refused = send(&bob, ch, &another, "two", &hold).await.unwrap();
    assert!(
        matches!(refused, Err(ClientError::RateLimited { .. })),
        "{refused:?}"
    );
    assert_eq!(posted(&env, ch).await, 1);
    // One in the queue would show here, waiting to go by itself.
    assert_eq!(rows(&bob, ch).len(), 1, "it isn't queued");
    sqlx::query("UPDATE channels SET slow_mode_s = 0 WHERE id = $1")
        .bind(ch.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    let hold = PictureHold::default();
    let again = send(&bob, ch, &another, "two", &hold).await.unwrap();
    assert_eq!(again.unwrap(), PictureSent::In(ch));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_that_never_came_is_said_and_trying_again_makes_no_second_message(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, ch) = (env.client_via(&proxy, "alice").await, env.s.a_general);
    online(&alice).await;
    let picture = Arc::new(capture());
    // The post waits in the server, and its answer is lost.
    let held = no_posts(&env, ch).await;
    let sending = send(&alice, ch, &picture, "first", &PictureHold::default());
    assert!(waits(&env, "FROM channels WHERE id = $1 FOR UPDATE").await);
    proxy.set_blackhole_downstream(true);
    held.rollback().await.unwrap();
    assert!(eventually(T, || async { posted(&env, ch).await == 1 }).await);
    proxy.cut_all().await;
    let unknown = sending.await.unwrap();
    proxy.set_blackhole_downstream(false);
    assert!(
        matches!(unknown, Err(ClientError::MaybeSent)),
        "first: {unknown:?}"
    );

    // A second try that doesn't get as far as asking doesn't know either.
    proxy.set_accepting(false);
    let still_unknown = send(&alice, ch, &picture, "first", &PictureHold::default());
    let still_unknown = still_unknown.await.unwrap();
    assert!(
        matches!(still_unknown, Err(ClientError::MaybeSent)),
        "second: {still_unknown:?}"
    );
    proxy.set_accepting(true);

    support::back_online(&[&alice]).await;
    let again = send(
        &alice,
        ch,
        &picture,
        "better words",
        &PictureHold::default(),
    );
    assert_eq!(again.await.unwrap().unwrap(), PictureSent::In(ch));
    assert_eq!(posted(&env, ch).await, 1);
    let there = rows(&alice, ch).remove(0);
    assert_eq!(there.body, "better words", "as sent last");
    assert_eq!(there.attachments.len(), 1);

    // Somewhere else it's a message of its own.
    let private = env.s.a_private;
    let moved = send(&alice, private, &picture, "", &PictureHold::default());
    assert_eq!(moved.await.unwrap().unwrap(), PictureSent::In(private));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_word_that_holds_text_refuses_a_picture_and_says_so(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice
        .add_filtered_word(env.s.ws_a, "pineapple", FilterAction::Hold)
        .await
        .unwrap();
    let (picture, hold) = (Arc::new(capture()), PictureHold::default());
    let refused = send(&bob, ch, &picture, "pineapple", &hold).await.unwrap();
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
    assert_eq!(posted(&env, ch).await, 0);
    assert!(rows(&bob, ch).is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn stopped_while_its_uploading_it_ends_at_once_and_is_never_posted(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, ch) = (env.client("alice").await, env.s.a_general);
    online(&alice).await;
    let (picture, hold) = (Arc::new(capture()), PictureHold::default());
    let held = no_uploads(&env).await;
    let sending = send(&alice, ch, &picture, "", &hold);
    assert!(waits(&env, "INSERT INTO attachments").await);
    hold.stop();
    let stopped = tokio::time::timeout(T, sending).await;
    held.rollback().await.unwrap();
    let stopped = stopped.expect("at once").unwrap();
    assert!(matches!(stopped, Err(ClientError::Closed)), "{stopped:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(posted(&env, ch).await, 0);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_upload_that_ends_after_signing_out_leaves_nothing_on_disk(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, ch) = (env.client("alice").await, env.s.a_general);
    online(&alice).await;
    let file = env.dir.path().join("Holiday.png");
    std::fs::write(&file, PNG).unwrap();
    let held = no_uploads(&env).await;
    let uploading = tokio::spawn({
        let (client, file) = (alice.clone(), file.clone());
        async move { client.upload_attachment(ch, &file).await }
    });
    assert!(waits(&env, "INSERT INTO attachments").await);
    alice.logout().await.unwrap();
    held.rollback().await.unwrap();
    let late = uploading.await.unwrap();
    std::fs::remove_file(&file).unwrap();
    let kept: Vec<_> = (files(env.dir.path()).into_iter())
        .filter(|path| std::fs::read(path).is_ok_and(|bytes| bytes == PNG))
        .collect();
    assert!(kept.is_empty(), "{kept:?}");
    assert!(matches!(late, Err(ClientError::Closed)), "{late:?}");
}
