//! Videos leave this device without their hidden notes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, StuckFile};
use yapp_video_file::samples::{CAMERA, PLACE, Recipe};

const T: Duration = Duration::from_secs(5);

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

fn holds(bytes: &[u8], words: &str) -> bool {
    bytes.windows(words.len()).any(|w| w == words.as_bytes())
}

/// What `reader` gets of the file at `path`, sent by `sender`, and what they save of it.
async fn arrives(
    env: &Env,
    sender: &ClientHandle,
    reader: &ClientHandle,
    path: PathBuf,
    approved: &[StuckFile],
) -> Vec<u8> {
    let ch = env.s.a_general;
    let sent = sender.upload_attachments(ch, &[path], approved).await;
    let sent = sent.unwrap().remove(0);
    let own = std::fs::read(sender.attachment_file(&sent).await.unwrap()).unwrap();
    let message = sender.send_message_with(ch, "look", vec![sent.clone()]);
    message.await.unwrap();
    assert!(eventually(T, || async { reader.attachment_file(&sent).await.is_ok() }).await);
    let got = std::fs::read(reader.attachment_file(&sent).await.unwrap()).unwrap();
    assert_eq!(own, got, "you keep what you sent, not what you had");
    assert_eq!(sent.size, got.len() as u64);
    got
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_video_in_a_message_goes_without_its_notes(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    for (name, recipe) in [("beach.mov", Recipe::PHONE), ("boat.mp4", Recipe::MP4)] {
        let video = recipe.video();
        let path = file(&env, name, &video);
        let got = arrives(&env, &alice, &bob, path.clone(), &[]).await;
        assert!(!holds(&got, PLACE), "{name} arrived with its place");
        assert!(!holds(&got, CAMERA), "{name} arrived with its camera");
        assert!(holds(&got, "[picture x]") && holds(&got, "[sound x]"));
        assert_eq!(std::fs::read(&path).unwrap(), video, "your own file stays");
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_video_whose_notes_stay_goes_only_once_you_say_so(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    let codec = *b"apcn";
    let studio = Recipe {
        codec,
        ..Recipe::MP4
    };
    let studio = studio.video();
    let files = [
        file(&env, "beach.mp4", &Recipe::MP4.video()),
        file(&env, "studio.mov", &studio),
        file(&env, "screen.webm", b"\x1A\x45\xDF\xA3 and more"),
        file(&env, "cut.mp4", &Recipe::PHONE.video()[..600]),
    ];
    let refused = alice.upload_attachments(env.s.a_general, &files, &[]);
    let ClientError::NotesStay { files: stay } = refused.await.unwrap_err() else {
        panic!("it isn't what was asked about");
    };
    assert!(stay.iter().map(|f| &f.path).eq(&files[1..]), "{stay:?}");
    let count = sqlx::query_scalar("SELECT count(*) FROM attachments");
    let uploads: i64 = count.fetch_one(&pool).await.unwrap();
    assert_eq!(uploads, 0, "nothing left this device");

    let got = arrives(&env, &alice, &bob, files[1].clone(), &stay[..1]).await;
    assert_eq!(got, studio, "as it is, as they said");

    // Another video was put in its place since: that's not the one they were asked about.
    std::fs::write(&files[1], [&studio[..], b" and more"].concat()).unwrap();
    let again = alice.upload_attachments(env.s.a_general, &files[1..2], &stay);
    let again = again.await.unwrap_err();
    assert!(matches!(again, ClientError::NotesStay { .. }), "{again:?}");
}

/// A song in the same kind of file keeps its title and cover. One that says where it was
/// recorded is asked about.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sound_alone_goes_as_it_is_unless_it_names_a_place(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (online(&env, "alice").await, online(&env, "bob").await);
    let mut song = Recipe::SONG.video();
    let path = file(&env, "song.m4a", &song);
    assert_eq!(arrives(&env, &alice, &bob, path, &[]).await, song);

    let title = song.windows(4).position(|w| w == b"titl").unwrap();
    song[title..title + 4].copy_from_slice(b"\xA9xyz");
    let memo = [file(&env, "memo.m4a", &song)];
    let refused = alice.upload_attachments(env.s.a_general, &memo, &[]);
    let refused = refused.await.unwrap_err();
    assert!(
        matches!(refused, ClientError::NotesStay { .. }),
        "{refused:?}"
    );
}
