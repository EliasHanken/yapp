//! Profiles from the client (M1 slice 7b): edit your own, see others' change live.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, ProfileImage};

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
async fn a_new_name_and_picture_reach_colleagues_and_messages(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = alice.send_message(ch, "hi").await.unwrap();
    assert!(
        eventually(T, || async {
            alice
                .sent_message(key)
                .unwrap()
                .and_then(|m| m.seq)
                .is_some()
        })
        .await
    );
    // A view is the messages held when it's opened: open it once bob has the message.
    let held = || async { bob.open_channel(ch).unwrap().len() == 1 };
    assert!(eventually(T, held).await);
    let view = bob.open_channel(ch).unwrap();

    let mine = alice
        .update_profile(Some("Alice L."), Some("Builds things."))
        .await
        .unwrap();
    assert_eq!(mine.bio, "Builds things.");
    assert_eq!(
        alice.user().display_name,
        "Alice L.",
        "your own name, at once"
    );

    let path = env.dir.path().join("me.png");
    std::fs::write(&path, PNG).unwrap();
    let pictured = alice
        .set_profile_image(ProfileImage::Avatar, &path)
        .await
        .unwrap();
    let avatar = pictured.user.avatar.expect("a picture");

    // Bob's view of alice's message follows, live.
    assert!(
        eventually(T, || async {
            let rows = view.rows(0..view.len()).unwrap();
            rows[0].author.display_name == "Alice L." && rows[0].author.avatar == Some(avatar)
        })
        .await
    );
    let file = bob.profile_image_file(avatar).await.unwrap();
    assert_eq!(std::fs::read(file).unwrap(), PNG);
    let seen = bob.profile(env.s.alice).await.unwrap();
    assert_eq!(seen.bio, "Builds things.");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn bad_profiles_are_refused_before_sending(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let err = alice.update_profile(Some("   "), None).await.unwrap_err();
    assert!(matches!(err, ClientError::InvalidProfile(_)), "{err:?}");
    let err = alice
        .update_profile(None, Some(&"x".repeat(301)))
        .await
        .unwrap_err();
    assert!(matches!(err, ClientError::InvalidProfile(_)), "{err:?}");

    let path = env.dir.path().join("notes.txt");
    std::fs::write(&path, b"not an image").unwrap();
    let err = alice
        .set_profile_image(ProfileImage::Banner, &path)
        .await
        .unwrap_err();
    assert!(matches!(err, ClientError::Refused(_)), "{err:?}");
}
