//! Pictures are kept without their hidden notes, whichever app sent them, and those stored
//! before that can be cleaned.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::StatusCode;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::ProfileImageId;
use yapp_picture_notes::samples::{KINDS, PLACE, plain, png_chunk, with_notes};
use yapp_picture_notes::{Kind, without_notes};
use yapp_protocol::http::{CustomEmojiDto, ProfileDto, StickerDto};
use yapp_server::app::Config;
use yapp_server::picture_notes::{Tally, clean_stored};
use yapp_server::storage::ObjectStore;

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

    async fn clean(&self, look_only: bool) -> anyhow::Result<Tally> {
        clean_stored(
            &self.c.pool,
            &ObjectStore::local(self.dir.path()),
            look_only,
        )
        .await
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
        // Once its clean copy is stored and waits for its owner's row.
        let waiting = "SELECT count(*) FROM pg_stat_activity \
                       WHERE datname = current_database() AND wait_event_type = 'Lock'";
        while sqlx::query_scalar::<_, i64>(waiting)
            .fetch_one(&b.c.pool)
            .await
            .unwrap()
            == 0
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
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
