//! Attachments from the client (M1 slice 7): upload, send, receive, download.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::time::Duration;
use yapp_protocol::http::GifChange;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, UploadKind};
use yapp_domain::ChannelId;
use yapp_protocol::http::{AttachmentDto, ImageInfo};

const T: Duration = Duration::from_secs(5);
/// The test server's attachment limit (its default).
const LIMIT: u64 = 25 * 1024 * 1024;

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

fn rows(c: &ClientHandle, ch: ChannelId) -> Vec<MessageView> {
    let Ok(v) = c.open_channel(ch) else {
        return Vec::new();
    };
    v.rows(0..v.len()).unwrap()
}

fn file(env: &Env, name: &str, bytes: &[u8]) -> PathBuf {
    let path = env.dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_photo_sent_here_arrives_elsewhere_and_downloads_intact(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;

    let photo = alice
        .upload_attachment(ch, &file(&env, "cat.png", PNG))
        .await
        .unwrap();
    assert_eq!(photo.name, "cat.png");
    assert_eq!(
        photo.image,
        Some(ImageInfo {
            width: 1,
            height: 1
        })
    );
    alice
        .send_message_with(ch, "look", vec![photo.clone()])
        .await
        .unwrap();
    assert_eq!(
        rows(&alice, ch)[0].attachments,
        vec![photo.clone()],
        "shown here at once, while it sends"
    );

    assert!(
        eventually(T, || async {
            rows(&bob, ch)
                .first()
                .is_some_and(|r| r.attachments == vec![photo.clone()])
        })
        .await
    );
    let path = bob.attachment_file(&photo).await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), PNG);
    assert_eq!(
        bob.attachment_file(&photo).await.unwrap(),
        path,
        "kept for next time"
    );
    let mine = alice.attachment_file(&photo).await.unwrap();
    assert_eq!(
        std::fs::read(mine).unwrap(),
        PNG,
        "the sender has it without a download"
    );
}

/// Whether the system knows `path` was downloaded.
#[cfg(target_os = "macos")]
fn marked_as_downloaded(path: &std::path::Path) -> bool {
    rustix::fs::getxattr(path, "com.apple.quarantine", &mut [0u8; 256]).is_ok()
}

#[cfg(windows)]
fn marked_as_downloaded(path: &std::path::Path) -> bool {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::read_to_string(stream).is_ok_and(|mark| mark.contains("ZoneId=3"))
}

#[cfg(any(target_os = "macos", windows))]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn files_from_others_are_marked_as_downloaded_kept_and_saved(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    let ch = env.s.a_general;
    let own = file(&env, "cat.png", PNG);
    let photo = alice.upload_attachment(ch, &own).await.unwrap();
    alice
        .send_message_with(ch, "look", vec![photo.clone()])
        .await
        .unwrap();
    assert!(
        eventually(T, || async { bob.attachment_file(&photo).await.is_ok() }).await,
        "sent"
    );

    let kept = bob.attachment_file(&photo).await.unwrap();
    assert!(marked_as_downloaded(&kept), "what the image viewer opens");
    let saved = env.dir.path().join("saved.png");
    bob.save_attachment(&photo, saved.clone()).await.unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), PNG);
    assert!(marked_as_downloaded(&saved), "what was saved");
    assert!(
        !marked_as_downloaded(&own),
        "the file it was sent from is left alone"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_file_alone_is_a_message_but_nothing_at_all_is_not(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let notes = alice
        .upload_attachment(ch, &file(&env, "notes.txt", b"hello"))
        .await
        .unwrap();
    assert_eq!(notes.image, None);
    alice.send_message_with(ch, "", vec![notes]).await.unwrap();
    assert!(
        eventually(T, || async {
            rows(&alice, ch).first().is_some_and(|r| r.id.is_some())
        })
        .await,
        "the server took it"
    );
    assert!(matches!(
        alice.send_message_with(ch, "  ", vec![]).await,
        Err(ClientError::InvalidMessage(_))
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_file_over_the_limit_is_refused_with_a_reason(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let big = file(&env, "big.bin", &vec![0u8; 26 * 1024 * 1024]);
    let refused = alice.upload_attachment(env.s.a_general, &big).await;
    assert!(matches!(
        refused,
        Err(ClientError::FileTooLarge {
            what: UploadKind::File,
            max_bytes: Some(LIMIT),
        })
    ));
    assert_eq!(
        refused.unwrap_err().to_string(),
        "files can be up to 25 MB",
        "the reason names the limit"
    );
}

/// Whatever the server allows, and whatever it says of its size.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_more_of_a_video_is_fetched_than_one_can_be(pool: PgPool) {
    let config = yapp_server::app::Config {
        max_attachment_bytes: 2 * LIMIT,
        ..support::server_config()
    };
    let env = Env::with_config(pool, config).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    let ch = env.s.a_general;
    let long = file(&env, "long.mp4", &vec![1; LIMIT as usize + 1]);
    let long = alice.upload_attachment(ch, &long).await.unwrap();
    alice
        .send_message_with(ch, "", vec![long.clone()])
        .await
        .unwrap();
    for size in [LIMIT + 1, 9] {
        let said = AttachmentDto {
            size,
            ..long.clone()
        };
        // Until it's sent, Bob may not fetch it at all.
        let given_up = eventually(T, || async {
            let asked = bob.video_file(&said).await;
            matches!(asked, Err(ClientError::FileTooLarge { .. }))
        });
        assert!(given_up.await, "said to be {size}");
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_file_over_the_servers_limit_is_refused_before_sending(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let big = file(&env, "big.bin", &vec![0u8; 26 * 1024 * 1024]);
    // The server said its limit on connecting; with it gone, only the client can refuse.
    env.stop_server().await;
    assert!(matches!(
        alice.upload_attachment(env.s.a_general, &big).await,
        Err(ClientError::FileTooLarge {
            max_bytes: Some(LIMIT),
            ..
        })
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_servers_upload_limit_is_known_once_connected(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(
        eventually(T, || async { alice.upload_limit() == Some(LIMIT) }).await,
        "known before anything is picked, so a too-large file can be marked at once"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn editing_adds_text_to_files_and_removes_files(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let mut files = Vec::new();
    for name in ["a.txt", "b.txt"] {
        let f = file(&env, name, name.as_bytes());
        files.push(alice.upload_attachment(ch, &f).await.unwrap());
    }
    alice.send_message_with(ch, "", files).await.unwrap();
    assert!(
        eventually(T, || async {
            rows(&alice, ch).first().is_some_and(|r| r.id.is_some())
        })
        .await
    );
    let sent = rows(&alice, ch).remove(0);
    let (gone, kept) = (sent.attachments[0].id, sent.attachments[1].id);

    alice
        .edit_message_with(ch, sent.id.unwrap(), "just b now", &[gone], GifChange::Keep)
        .await
        .unwrap();
    let row = rows(&alice, ch).remove(0);
    assert_eq!(row.body, "just b now", "at once, here");
    assert_eq!(
        row.attachments.iter().map(|f| f.id).collect::<Vec<_>>(),
        vec![kept]
    );

    assert!(matches!(
        alice
            .edit_message_with(ch, sent.id.unwrap(), " ", &[kept], GifChange::Keep)
            .await,
        Err(ClientError::Refused(_))
    ));
}

/// Whatever a server sends.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_damaged_picture_is_kept_but_not_shown(pool: PgPool) {
    use yapp_client_core::{ProfileImage, Stickers};
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let png = file(&env, "cat.png", PNG);
    let (ws, ch) = (env.s.ws_a, env.s.a_general);
    let photo = alice.upload_attachment(ch, &png).await.unwrap();
    let sticker = (alice.add_sticker(Stickers::Mine, "Cat", &png).await).unwrap();
    let emoji = alice.add_custom_emoji(ws, "our_cat", &png).await.unwrap();
    let profile = (alice.set_profile_image(ProfileImage::Avatar, &png).await).unwrap();
    let avatar = profile.user.avatar.unwrap();

    let kept = [
        alice.picture_file(&photo).await.unwrap(),
        alice.sticker_file(&sticker).await.unwrap(),
        alice.custom_emoji_file(&emoji).await.unwrap(),
        alice.profile_image_file(avatar).await.unwrap(),
    ];
    // Bob gets others in their place.
    use yapp_picture_notes::samples::cut_off;
    let bob = env.client("bob").await;
    online(&bob).await;
    (alice.send_message_with(ch, "", vec![photo.clone()]).await).unwrap();
    let sent = || async { rows(&alice, ch).first().is_some_and(|r| r.seq.is_some()) };
    assert!(eventually(T, sent).await);
    let folder = bob.attachment_file(&photo).await.unwrap();
    for path in kept {
        let path = folder.with_file_name(path.file_name().unwrap());
        std::fs::write(path, cut_off(yapp_picture_notes::Kind::WebP)).unwrap();
    }
    let refused = |shown| matches!(shown, Err(ClientError::NotShown));
    assert!(refused(bob.picture_file(&photo).await));
    assert!(refused(bob.sticker_file(&sticker).await));
    assert!(refused(bob.custom_emoji_file(&emoji).await));
    assert!(refused(bob.profile_image_file(avatar).await));
    let saved = env.dir.path().join("saved.png");
    bob.save_attachment(&photo, saved.clone()).await.unwrap();
    assert!(saved.exists(), "it can still be saved");
}
