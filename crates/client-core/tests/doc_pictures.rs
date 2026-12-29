//! Pictures in docs from the client, against a real server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::ClientError;
use yapp_picture_notes::samples::with_notes;
use yapp_picture_notes::{Kind, without_notes};
use yapp_protocol::docs::picture_address;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picture_goes_into_a_doc_without_its_notes_and_comes_back(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let has = eventually(support::PATIENCE, || async {
        alice.server_has_doc_pictures()
    });
    assert!(has.await);
    let ws = env.s.ws_a;
    let page = alice.new_doc(ws, None, "Map", "").await.unwrap();
    let map = page.summary.id;
    env.for_managers(map).await;
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("cave.png");
    std::fs::write(&photo, with_notes(Kind::Png)).unwrap();
    let sent = alice.add_doc_picture(map, &photo).await.unwrap();
    // Bob only reads: it's there for him once the page shows it.
    let early = bob.doc_picture(map, sent.id).await;
    assert!(matches!(early, Err(ClientError::NotFound)), "{early:?}");
    let text = format!("![The cave]({})", picture_address(sent.id));
    alice.save_doc(&page, "Map", &text).await.unwrap();
    for reader in [&alice, &bob] {
        let shown = reader.doc_picture(map, sent.id).await.unwrap();
        let size = (shown.size.width, shown.size.height);
        assert_eq!(size, (sent.width, sent.height));
        let kept = std::fs::read(&shown.path).unwrap();
        assert_eq!(Some(kept), without_notes(&with_notes(Kind::Png)).unwrap());
    }
    // Also once it's on this device.
    let other = alice
        .new_doc(ws, None, "Other", "")
        .await
        .unwrap()
        .summary
        .id;
    let elsewhere = alice.doc_picture(other, sent.id).await;
    assert!(
        matches!(elsewhere, Err(ClientError::NotFound)),
        "it's of one doc only: {elsewhere:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_isnt_a_picture_goes_into_no_doc(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let map = alice.new_doc(env.s.ws_a, None, "Map", "").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let words = dir.path().join("cave.png");
    std::fs::write(&words, "not a picture").unwrap();
    let sent = alice.add_doc_picture(map.summary.id, &words).await;
    assert!(sent.is_err(), "{sent:?}");
}
