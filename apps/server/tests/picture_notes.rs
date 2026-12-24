//! Pictures are kept without their hidden notes, whichever app sent them, and those stored
//! before that can be cleaned.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::StatusCode;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use support::Ctx;
use yapp_domain::ProfileImageId;
use yapp_picture_notes::samples::{KINDS, PLACE, plain, png_chunk, with_notes};
use yapp_picture_notes::{Kind, without_notes};
use yapp_protocol::http::{CustomEmojiDto, ProfileDto, StickerDto};
use yapp_server::app::Config;
use yapp_server::picture_notes::{Tally, clean_stored};
use yapp_server::storage::{ObjectStore, Replacing};

fn names_the_place(bytes: &[u8]) -> bool {
    bytes.windows(PLACE.len()).any(|w| w == PLACE.as_bytes())
}

impl Ctx {
    async fn upload(&self, token: &str, path: &str, bytes: &[u8]) -> reqwest::Response {
        let url = self.url(path);
        let request = match path.contains("/stickers") {
            true => self.http.post(url),
            false => self.http.put(url),
        };
        let request = request.bearer_auth(token).body(bytes.to_vec());
        request.send().await.unwrap()
    }

    async fn bytes(&self, token: &str, path: &str) -> Vec<u8> {
        let r = self.get(token, path).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.bytes().await.unwrap().to_vec()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn profile_pictures_and_banners_are_kept_without_notes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for kind in KINDS {
        let photo = with_notes(kind);
        for which in ["avatar", "banner"] {
            let r = c
                .upload(&alice, &format!("/v1/account/{which}"), &photo)
                .await;
            assert_eq!(r.status(), StatusCode::OK, "{kind:?}");
            let me: ProfileDto = r.json().await.unwrap();
            let id = if which == "avatar" {
                me.user.avatar
            } else {
                me.banner
            };
            let kept = c
                .bytes(&alice, &format!("/v1/profile-images/{}", id.unwrap()))
                .await;
            assert!(!names_the_place(&kept), "{kind:?} {which}");
            assert_eq!(Some(kept), without_notes(&photo).unwrap(), "{kind:?}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn stickers_and_emoji_are_kept_without_notes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let photo = with_notes(Kind::Png);
    let r = c
        .upload(&alice, "/v1/account/stickers?name=Cove", &photo)
        .await;
    let sticker: StickerDto = r.json().await.unwrap();
    let kept = c
        .bytes(&alice, &format!("/v1/stickers/{}", sticker.id))
        .await;
    assert!(!names_the_place(&kept), "sticker");
    let path = format!("/v1/workspaces/{}/emoji/cove", c.s.ws_a);
    let emoji: CustomEmojiDto = c.upload(&alice, &path, &photo).await.json().await.unwrap();
    let kept = c
        .bytes(&alice, &format!("/v1/custom-emoji/{}", emoji.id))
        .await;
    assert!(!names_the_place(&kept), "emoji");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_that_cannot_be_cleaned_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (head, rest) = plain(Kind::Png).split_at(33);
    let part = png_chunk(b"PLac", PLACE.as_bytes());
    let odd = [head, &part, rest].concat();
    let r = c.upload(&alice, "/v1/account/avatar", &odd).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM profile_images")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

/// A server whose files are in a folder of its own, where Alice has a picture and a banner
/// and Bob a picture, all with notes as they were stored before, and Carol a clean one.
struct Before {
    c: Ctx,
    dir: tempfile::TempDir,
    alice: String,
}

impl Before {
    async fn new(pool: PgPool) -> Before {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            objects_dir: dir.path().to_owned(),
            ..Config::default()
        };
        let c = Ctx::with_config(pool, config).await;
        let alice = c.login("alice").await;
        let before = Before { c, dir, alice };
        let (c, alice) = (&before.c, before.alice.clone());
        let (bob, carol) = (c.login("bob").await, c.login("carol").await);
        for (who, which, had) in [
            (&alice, "avatar", Some(Kind::Jpeg)),
            (&alice, "banner", Some(Kind::WebP)),
            (&bob, "avatar", Some(Kind::Gif)),
            (&carol, "avatar", None),
        ] {
            let r = c
                .upload(
                    who,
                    &format!("/v1/account/{which}"),
                    plain(had.unwrap_or(Kind::Png)),
                )
                .await;
            let me: ProfileDto = r.json().await.unwrap();
            let id = if which == "avatar" {
                me.user.avatar
            } else {
                me.banner
            };
            if let Some(kind) = had {
                before.store(id.unwrap(), &with_notes(kind)).await;
            }
        }
        before
    }

    fn path(&self, id: ProfileImageId) -> PathBuf {
        let id = id.to_string();
        self.dir.path().join("objects").join(&id[..2]).join(id)
    }

    /// Have `bytes` stored as `id`, as a server that kept what came would.
    async fn store(&self, id: ProfileImageId, bytes: &[u8]) {
        std::fs::write(self.path(id), bytes).unwrap();
        sqlx::query("UPDATE profile_images SET size = $2 WHERE id = $1")
            .bind(id.as_uuid())
            .bind(bytes.len() as i64)
            .execute(&self.c.pool)
            .await
            .unwrap();
    }

    fn objects(&self) -> ObjectStore {
        ObjectStore::local(self.dir.path())
    }

    async fn clean(&self, look_only: bool) -> anyhow::Result<Tally> {
        clean_stored(&self.c.pool, &self.objects(), look_only, || false).await
    }

    /// Until a clean copy is stored and waits for its owner's row.
    async fn waits(&self) {
        let waiting = "SELECT count(*) FROM pg_stat_activity \
                       WHERE datname = current_database() AND wait_event_type = 'Lock'";
        while sqlx::query_scalar::<_, i64>(waiting)
            .fetch_one(&self.c.pool)
            .await
            .unwrap()
            == 0
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn alices(&self) -> (ProfileImageId, ProfileImageId) {
        let path = format!("/v1/users/{}/profile", self.c.s.alice);
        let r = self.c.get(&self.alice, &path).await;
        let me: ProfileDto = r.json().await.unwrap();
        (me.user.avatar.unwrap(), me.banner.unwrap())
    }

    async fn shown(&self, id: ProfileImageId) -> Vec<u8> {
        let path = format!("/v1/profile-images/{id}");
        self.c.bytes(&self.alice, &path).await
    }

    fn files(&self) -> usize {
        fn count(dir: &Path) -> usize {
            (std::fs::read_dir(dir).into_iter().flatten())
                .map(|e| e.unwrap().path())
                .map(|p| if p.is_dir() { count(&p) } else { 1 })
                .sum()
        }
        count(self.dir.path())
    }
}

fn tally(cleaned: usize, clean: usize) -> Tally {
    Tally {
        cleaned,
        clean,
        ..Tally::default()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn stored_pictures_are_cleaned_once(pool: PgPool) {
    let b = Before::new(pool).await;
    let (picture, banner) = b.alices().await;
    assert_eq!(b.clean(true).await.unwrap(), tally(3, 1), "only looked");
    assert_eq!(b.alices().await, (picture, banner));

    assert_eq!(b.clean(false).await.unwrap(), tally(3, 1));
    let (new_picture, new_banner) = b.alices().await;
    // Apps keep a picture by its id, so another id is what makes them fetch it.
    assert_ne!(new_picture, picture);
    assert_ne!(new_banner, banner);
    for (id, kind) in [(new_picture, Kind::Jpeg), (new_banner, Kind::WebP)] {
        let clean = without_notes(&with_notes(kind)).unwrap();
        assert_eq!(Some(b.shown(id).await), clean);
    }
    let old = format!("/v1/profile-images/{picture}");
    assert_eq!(
        b.c.get(&b.alice, &old).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(b.files(), 4, "the old files are gone");

    assert_eq!(b.clean(false).await.unwrap(), tally(0, 4), "nothing to do");
    assert_eq!(b.alices().await, (new_picture, new_banner));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_that_cannot_be_read_is_left_and_named(pool: PgPool) {
    let b = Before::new(pool).await;
    let (picture, banner) = b.alices().await;
    std::fs::remove_file(b.path(picture)).unwrap();
    b.store(banner, b"RIFF, or so it says").await;
    let tally = b.clean(false).await.unwrap();
    assert_eq!((tally.cleaned, tally.clean), (1, 1), "the others are done");
    let left: Vec<_> = tally.left.iter().map(|(id, _)| *id).collect();
    assert_eq!(left, [picture, banner]);
    assert_eq!(b.alices().await, (picture, banner));
}

/// As with a full disk: nothing new can be written.
#[sqlx::test(migrations = "./migrations")]
async fn when_nothing_can_be_written_everyone_keeps_their_picture(pool: PgPool) {
    let b = Before::new(pool).await;
    let had = b.alices().await;
    let incoming = b.dir.path().join("incoming");
    std::fs::remove_dir_all(&incoming).unwrap();
    std::fs::write(&incoming, b"in the way").unwrap();
    b.clean(false).await.unwrap_err();
    assert_eq!(b.alices().await, had);
    assert_eq!(b.shown(had.0).await, with_notes(Kind::Jpeg));
    std::fs::remove_file(&incoming).unwrap();
    assert_eq!(
        b.clean(false).await.unwrap(),
        tally(3, 1),
        "and then the rest"
    );
}

/// Its owner takes it off just as its clean copy is there: it stays off.
#[sqlx::test(migrations = "./migrations")]
async fn a_picture_removed_meanwhile_stays_removed(pool: PgPool) {
    let b = Before::new(pool).await;
    let files = b.files();
    let mut owner = b.c.pool.begin().await.unwrap();
    sqlx::query("UPDATE users SET avatar_id = NULL WHERE id = $1")
        .bind(b.c.s.alice.as_uuid())
        .execute(&mut *owner)
        .await
        .unwrap();
    let removed = async {
        b.waits().await;
        owner.commit().await.unwrap();
    };
    let (tally, ()) = tokio::join!(b.clean(false), removed);
    let tally = tally.unwrap();
    assert_eq!((tally.cleaned, tally.clean, tally.gone), (2, 1, 1));
    let picture: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT avatar_id FROM users WHERE id = $1")
            .bind(b.c.s.alice.as_uuid())
            .fetch_one(&b.c.pool)
            .await
            .unwrap();
    assert_eq!(picture, None);
    assert_eq!(b.files(), files, "no copy is left over");
}

/// Killed after the change was made and before the old file went, or before it was made:
/// the next run finds the file that's left.
#[sqlx::test(migrations = "./migrations")]
async fn a_run_that_was_cut_off_is_finished_by_the_next(pool: PgPool) {
    let b = Before::new(pool).await;
    let (picture, banner) = b.alices().await;
    let files = b.files();
    assert_eq!(b.clean(false).await.unwrap(), tally(3, 1));
    let (new_picture, new_banner) = b.alices().await;
    let copy = ProfileImageId::new();
    for (old, new, left) in [(picture, new_picture, picture), (new_banner, copy, copy)] {
        let these = Replacing {
            old: old.to_string(),
            new: new.to_string(),
        };
        b.objects().begin_replacing(&these).await.unwrap();
        std::fs::write(b.path(left), with_notes(Kind::Jpeg)).unwrap();
    }
    let looked = b.clean(true).await.unwrap();
    assert_eq!((looked.finished, looked.clean), (2, 4), "only looked");
    assert!(b.path(picture).exists());

    let done = b.clean(false).await.unwrap();
    assert_eq!((done.finished, done.clean), (2, 4));
    assert!(!b.path(picture).exists() && !b.path(copy).exists());
    assert_eq!(b.alices().await, (new_picture, new_banner));
    assert_eq!(b.files(), files, "nothing is left over");
    assert_ne!(new_banner, banner);
    assert_eq!(b.clean(false).await.unwrap(), tally(0, 4), "that's all");
}

/// Something is in the way of removing Alice's old file.
#[sqlx::test(migrations = "./migrations")]
async fn an_old_file_that_cannot_be_deleted_is_named_and_goes_next_time(pool: PgPool) {
    let b = Before::new(pool).await;
    let (picture, _) = b.alices().await;
    let files = b.files();
    let mut owner = b.c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(b.c.s.alice.as_uuid())
        .execute(&mut *owner)
        .await
        .unwrap();
    let path = b.path(picture);
    let in_the_way = async {
        b.waits().await;
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        owner.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(b.clean(false), in_the_way);
    let done = done.unwrap();
    assert_eq!((done.cleaned, done.clean), (3, 1), "the others are done");
    let undeleted: Vec<_> = done.undeleted.iter().map(|(file, _)| file).collect();
    assert_eq!(undeleted, [&picture.to_string()]);

    let again = b.clean(false).await.unwrap();
    assert_eq!((again.finished, again.undeleted.len()), (0, 1), "still");
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, with_notes(Kind::Jpeg)).unwrap();
    let again = b.clean(false).await.unwrap();
    assert_eq!((again.finished, again.undeleted.len()), (1, 0));
    assert_eq!(b.files(), files);
}

#[sqlx::test(migrations = "./migrations")]
async fn asked_to_stop_it_finishes_the_picture_at_hand(pool: PgPool) {
    let b = Before::new(pool).await;
    let files = b.files();
    let asked = std::cell::Cell::new(0);
    let stop = || asked.replace(asked.get() + 1) == 2;
    let done = clean_stored(&b.c.pool, &b.objects(), false, stop).await;
    let done = done.unwrap();
    assert_eq!((done.cleaned + done.clean, done.stopped), (2, true));
    assert_eq!(b.files(), files, "none is half done");
    let rest = b.clean(false).await.unwrap();
    assert_eq!(
        (done.cleaned + rest.cleaned, rest.clean),
        (3, 4 - rest.cleaned)
    );
}

/// The database makes the change, and the connection breaks before it says so.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_whose_answer_is_lost_keeps_the_new_picture(pool: PgPool) {
    let b = Before::new(pool).await;
    let files = b.files();
    let (host, port) = {
        let to = b.c.pool.connect_options();
        (to.get_host().to_owned(), to.get_port())
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = listener.local_addr().unwrap();
    let relay = tokio::spawn(losing_one_commit(listener, format!("{host}:{port}")));
    let options = (*b.c.pool.connect_options()).clone();
    let options = options.host("127.0.0.1").port(here.port());
    let through = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options);
    let through = through.await.unwrap();

    let done = clean_stored(&through, &b.objects(), false, || false).await;
    assert_eq!(done.unwrap(), tally(3, 1));
    let (picture, _) = b.alices().await;
    assert!(!names_the_place(&b.shown(picture).await), "it's there");
    assert_eq!(b.files(), files);
    through.close().await;
    relay.abort();
}

/// Pass everything on to `to`, but for the answer to the first COMMIT: then both ends of
/// that connection close.
async fn losing_one_commit(listener: tokio::net::TcpListener, to: String) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let lost = Arc::new(AtomicBool::new(false));
    while let Ok((mut app, _)) = listener.accept().await {
        let mut database = tokio::net::TcpStream::connect(&to).await.unwrap();
        let lost = lost.clone();
        tokio::spawn(async move {
            let (mut asked, mut answered) = (vec![0; 1 << 16], vec![0; 1 << 16]);
            loop {
                tokio::select! {
                    n = app.read(&mut asked) => {
                        let Ok(n @ 1..) = n else { return };
                        database.write_all(&asked[..n]).await.unwrap();
                        let commits = asked[..n].windows(7).any(|w| w == b"COMMIT\0");
                        if commits && !lost.swap(true, Ordering::Relaxed) {
                            // It has answered, so it's made.
                            let _ = database.read(&mut answered).await;
                            return;
                        }
                    }
                    n = database.read(&mut answered) => {
                        let Ok(n @ 1..) = n else { return };
                        if app.write_all(&answered[..n]).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }
}
