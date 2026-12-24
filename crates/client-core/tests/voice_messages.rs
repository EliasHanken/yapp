//! Voice messages from the client (`voice_messages.v1`): uploaded, sent, and held by
//! others as what they are. The recording here only looks like Opus: nothing decodes it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, VoiceSpeed};
use yapp_domain::{AttachmentId, ChannelId, UserId};
use yapp_ogg_opus::Writer;
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::voice_messages::{FILE_NAME, MAX_BYTES, Waveform};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let view = c.open_channel(ch).ok()?;
    view.rows(0..view.len()).unwrap().pop()
}

/// Two seconds.
fn recording() -> Vec<u8> {
    let mut file = Writer::new(0);
    for _ in 0..100 {
        file.push(&[31 << 3; 80]).unwrap();
    }
    file.finish(96_000).unwrap()
}

fn waveform() -> Waveform {
    Waveform::new(std::array::from_fn(|part| part as u8 % 16))
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_voice_message_arrives_as_one_and_is_still_one_after_a_restart(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_voice_messages());
    let ch = env.s.a_general;

    let file = alice
        .upload_voice_message(ch, recording(), waveform())
        .await
        .unwrap();
    assert_eq!(file.name, FILE_NAME);
    let voice = file.voice.expect("a voice message");
    assert_eq!((voice.duration_ms, voice.waveform), (2_000, waveform()));

    let sent = vec![file.clone()];
    alice
        .send_message_with(ch, "listen", sent.clone())
        .await
        .unwrap();
    assert!(
        eventually(T, || async {
            last(&bob, ch).is_some_and(|m| m.attachments == sent)
        })
        .await
    );
    assert_eq!(bob.voice_recording(&file).await.unwrap(), recording());

    // That Bob played it, and how fast, is kept on his device.
    assert!(bob.voice_messages_played().unwrap().is_empty());
    bob.voice_message_played(file.id).unwrap();
    bob.voice_message_played(file.id).unwrap();
    bob.set_voice_speed(VoiceSpeed::Faster).unwrap();

    bob.shutdown().await;
    let again = ClientHandle::restore(env.config(env.origin(), "bob"))
        .await
        .unwrap()
        .expect("a stored session");
    assert_eq!(
        last(&again, ch).unwrap().attachments,
        sent,
        "from the cache"
    );
    let played = again.voice_messages_played().unwrap();
    assert_eq!(played.into_iter().collect::<Vec<_>>(), [file.id]);
    assert_eq!(again.voice_speed(), VoiceSpeed::Faster);
}

/// What says it's larger than a voice message can be isn't downloaded.
#[tokio::test]
async fn one_that_is_too_large_is_not_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let client = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
        .await
        .unwrap();
    let file = AttachmentDto {
        id: AttachmentId::new(),
        name: FILE_NAME.into(),
        size: MAX_BYTES + 1,
        content_type: "audio/ogg".into(),
        image: None,
        sticker: false,
        voice: None,
        video: None,
    };
    let refused = client.voice_recording(&file).await;
    assert!(
        matches!(refused, Err(ClientError::FileTooLarge { .. })),
        "{refused:?}"
    );
}

/// Nor is more of it taken than that, whatever the server said of its size.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_that_turns_out_too_large_is_given_up(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    let ch = env.s.a_general;
    let path = env.dir.path().join("long.ogg");
    std::fs::write(&path, vec![1; MAX_BYTES as usize + 1]).unwrap();
    let long = alice.upload_attachment(ch, &path).await.unwrap();
    alice
        .send_message_with(ch, "", vec![long.clone()])
        .await
        .unwrap();
    let said = AttachmentDto { size: 9, ..long };
    // Until it's sent, Bob may not fetch it at all.
    let given_up = eventually(T, || async {
        let asked = bob.voice_recording(&said).await;
        matches!(asked, Err(ClientError::FileTooLarge { .. }))
    });
    assert!(given_up.await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_voice_messages_is_not_asked(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    // Online, to a server that would take it: only the gate refuses.
    alice.pretend_server_has_voice_messages(false);
    let refused = alice
        .upload_voice_message(env.s.a_general, recording(), waveform())
        .await;
    assert!(matches!(refused, Err(ClientError::ServerOutdated)));
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

#[tokio::test]
async fn before_a_connection_there_are_none() {
    let dir = tempfile::tempdir().unwrap();
    let client = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
        .await
        .unwrap();
    assert!(!client.server_has_voice_messages());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_recording_too_large_is_refused_before_sending(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    // With the server gone, only the client can refuse.
    env.stop_server().await;
    let refused = alice
        .upload_voice_message(env.s.a_general, vec![0; MAX_BYTES as usize + 1], waveform())
        .await;
    assert!(
        matches!(
            refused,
            Err(ClientError::FileTooLarge {
                max_bytes: Some(MAX_BYTES),
                ..
            })
        ),
        "{refused:?}"
    );
}

/// Every file under `dir`.
fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let paths = entries.map(|entry| entry.unwrap().path());
    paths
        .flat_map(|path| match path.is_dir() {
            true => files_under(&path),
            false => vec![path],
        })
        .collect()
}

/// Signing out leaves nothing here, not even by an upload that ends after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_upload_that_ends_after_signing_out_leaves_no_recording(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (uploading, ch) = (alice.clone(), env.s.a_general);

    // The server has the recording, but can't note it down until this is let go.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE attachments IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let upload = tokio::spawn(async move {
        uploading
            .upload_voice_message(ch, recording(), waveform())
            .await
    });
    let waiting = "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation \
                   JOIN pg_database d ON d.oid = l.database \
                   WHERE NOT l.granted AND c.relname = 'attachments' \
                   AND d.datname = current_database()";
    assert!(
        eventually(T, || async {
            let n: i64 = sqlx::query_scalar(waiting).fetch_one(&pool).await.unwrap();
            n > 0
        })
        .await,
        "the upload is with the server"
    );

    alice.logout().await.unwrap();
    held.rollback().await.unwrap();
    let ended = upload.await.unwrap();
    let left = files_under(&env.dir.path().join("alice"));
    let sound: Vec<_> = left
        .iter()
        .filter(|path| std::fs::read(path).unwrap() == recording())
        .collect();
    assert!(sound.is_empty(), "{sound:?}");
    assert!(matches!(ended, Err(ClientError::Closed)), "{ended:?}");
}
