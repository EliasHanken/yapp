//! Pictures leave this device without their hidden notes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use yapp_client_core::{
    ClientError, ClientHandle, ConnectionState, GoingUp, ProfileImage, Stickers,
};
use yapp_picture_notes::samples::{KINDS, PLACE, plain, png_chunk, with_notes};
use yapp_picture_notes::{Kind, without_notes};
use yapp_protocol::http::AttachmentDto;

const T: Duration = support::PATIENCE;

async fn online(env: &Env, user: &str) -> ClientHandle {
    let c = env.client(user).await;
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
    c
}

fn file(env: &Env, name: &str, bytes: &[u8]) -> PathBuf {
    let path = env.dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn names_the_place(bytes: &[u8]) -> bool {
    bytes.windows(PLACE.len()).any(|w| w == PLACE.as_bytes())
}

/// A PNG that shows, with a part nobody here knows and that says it can't do without it.
fn odd_png() -> Vec<u8> {
    let (head, rest) = plain(Kind::Png).split_at(33);
    let part = png_chunk(b"PLac", PLACE.as_bytes());
    [head, &part, rest].concat()
}

/// What `reader` gets of `file`, once `sender` has sent it.
async fn arrives(
    sender: &ClientHandle,
    reader: &ClientHandle,
    env: &Env,
    file: &AttachmentDto,
) -> Vec<u8> {
    let ch = env.s.a_general;
    let sent = sender.send_message_with(ch, "look", vec![file.clone()]);
    sent.await.unwrap();
    assert!(eventually(T, || async { reader.attachment_file(file).await.is_ok() }).await);
    std::fs::read(reader.attachment_file(file).await.unwrap()).unwrap()
}

async fn uploads(pool: &PgPool) -> i64 {
    let count = sqlx::query_scalar("SELECT count(*) FROM attachments");
    count.fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_photo_in_a_message_goes_without_its_notes(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    for kind in KINDS {
        let photo = with_notes(kind);
        let path = file(&env, "photo", &photo);
        let sent = alice.upload_attachment(env.s.a_general, &path).await;
        let sent = sent.unwrap();
        let got = arrives(&alice, &bob, &env, &sent).await;
        assert!(!names_the_place(&got), "{kind:?} arrived with its place");
        assert_eq!(Some(got), without_notes(&photo).unwrap(), "{kind:?}");
        assert!(sent.image.is_some(), "{kind:?} still shows");
        assert_eq!(std::fs::read(&path).unwrap(), photo, "your own file stays");
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_file_that_is_no_picture_goes_as_it_is(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    // A picture inside a document is part of the document.
    let document = [b"%PDF-1.7\n", &with_notes(Kind::Jpeg)[..]].concat();
    for (name, bytes) in [("report.pdf", document), ("photo.jpg", b"not one".to_vec())] {
        let files = [file(&env, name, &bytes)];
        let sent = alice.upload_attachments(env.s.a_general, &files, &[]);
        let sent = sent.await.unwrap();
        assert_eq!(arrives(&alice, &bob, &env, &sent[0]).await, bytes, "{name}");
    }
}

/// What shows them as they go is told which of them the server has, and as what.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn each_file_is_told_of_once_the_server_has_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = online(&env, "alice").await;
    let files = [
        file(&env, "beach.jpg", plain(Kind::Jpeg)),
        file(&env, "notes.txt", b"hello"),
    ];
    let still_to_go = vec![GoingUp::of(1), GoingUp::of(5)];
    let (tells, told) = tokio::sync::watch::channel(still_to_go.clone());
    let nowhere = [files[0].clone(), env.dir.path().join("gone.txt")];
    let refused = alice.upload_telling(env.s.a_general, &nowhere, &[], &tells);
    refused.await.unwrap_err();
    assert_eq!(*told.borrow(), still_to_go, "none goes if one is missing");

    let sent = alice.upload_telling(env.s.a_general, &files, &[], &tells);
    let sent = sent.await.unwrap();
    let now = sent.iter().map(|file| GoingUp {
        size: file.size,
        sent: file.size,
        there: Some(file.id),
    });
    assert!(told.borrow().iter().copied().eq(now));
}

/// On a line that stops on the way, some of it has gone and the rest hasn't.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_file_tells_how_much_of_it_has_gone(pool: PgPool) {
    const UPLOAD: &str = "/attachments?name=long.txt";
    let env = Env::new(pool).await;
    let line = FaultProxy::start(env.addr).await;
    let alice = env.client_via(&line, "alice").await;
    assert!(
        eventually(T, || async {
            alice.connection() == ConnectionState::Online
        })
        .await
    );
    // More than a line can hold that nobody reads from.
    let bytes: Vec<u8> = (0..24 << 20).map(|nth| (nth / 7) as u8).collect();
    let size = bytes.len() as u64;
    let files = [file(&env, "long.txt", &bytes)];
    let (tells, mut told) = tokio::sync::watch::channel(vec![GoingUp::of(size)]);

    line.hold_requests(Some(UPLOAD));
    let (sender, channel) = (alice.clone(), env.s.a_general);
    let sent =
        tokio::spawn(async move { (sender.upload_telling(channel, &files, &[], &tells)).await });
    let some = tokio::time::timeout(T, told.wait_for(|files| files[0].sent > 0)).await;
    let some = some.expect("it goes").unwrap()[0];
    assert!(some.sent < size && some.size == size, "{some:?}");
    assert_eq!(some.there, None);

    line.hold_requests(None);
    let sent = sent.await.unwrap().unwrap();
    let all = told.borrow()[0];
    assert_eq!((all.sent, all.there), (size, Some(sent[0].id)));
    let bob = online(&env, "bob").await;
    assert!(
        arrives(&alice, &bob, &env, &sent[0]).await == bytes,
        "whole"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn pictures_whose_notes_stay_go_only_once_you_say_so(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    let ch = env.s.a_general;
    let heic = with_notes(Kind::Other);
    let files = [
        file(&env, "beach.jpg", &with_notes(Kind::Jpeg)),
        file(&env, "boat.heic", &heic),
        file(&env, "odd.png", &odd_png()),
        file(&env, "notes.txt", b"hello"),
    ];

    let refused = alice.upload_attachments(ch, &files, &[]);
    let ClientError::NotesStay { files: stay } = refused.await.unwrap_err() else {
        panic!("it isn't what was asked about");
    };
    assert!(stay.iter().map(|f| &f.path).eq(&files[1..3]), "{stay:?}");
    let alone = alice.upload_attachment(ch, &files[1]).await.unwrap_err();
    assert!(matches!(alone, ClientError::NotesStay { .. }), "{alone:?}");
    assert_eq!(uploads(&pool).await, 0, "nothing left this device");

    // A yes to one is no yes to another.
    let other = alice.upload_attachments(ch, &files, &stay[..1]);
    match other.await.unwrap_err() {
        ClientError::NotesStay { files } => assert_eq!(files, stay[1..]),
        e => panic!("{e:?}"),
    }
    assert_eq!(uploads(&pool).await, 0, "still nothing");

    let sent = alice.upload_attachments(ch, &files, &stay);
    let sent = sent.await.unwrap();
    assert_eq!(sent.len(), 4);
    let jpeg = arrives(&alice, &bob, &env, &sent[0]).await;
    assert!(!names_the_place(&jpeg), "what can be cleaned still is");
    assert_eq!(arrives(&alice, &bob, &env, &sent[1]).await, heic);
}

/// The server cleans these as well, so what shows the app does is what it won't send.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn profile_pictures_stickers_and_emoji_are_cleaned_before_they_go(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = online(&env, "alice").await;
    let odd = file(&env, "odd.png", &odd_png());
    let stays = |e: ClientError| matches!(e, ClientError::NotesStay { .. });
    for which in [ProfileImage::Avatar, ProfileImage::Banner] {
        assert!(stays(
            alice.set_profile_image(which, &odd).await.unwrap_err()
        ));
    }
    let sticker = alice.add_sticker(Stickers::Mine, "Odd", &odd).await;
    assert!(stays(sticker.unwrap_err()));
    let emoji = alice.add_custom_emoji(env.s.ws_a, "odd", &odd).await;
    assert!(stays(emoji.unwrap_err()));

    let photo = file(&env, "me.jpg", &with_notes(Kind::Jpeg));
    let me = alice.set_profile_image(ProfileImage::Avatar, &photo);
    let id = me.await.unwrap().user.avatar.expect("a picture");
    let shown = std::fs::read(alice.profile_image_file(id).await.unwrap()).unwrap();
    assert!(!names_the_place(&shown));
}
