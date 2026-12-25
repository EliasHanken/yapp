//! Videos that play in a message (`videos.v1`): the server says what an upload is, from
//! its container, and serves it as any other file. The pictures in these are only words:
//! the server has no codec.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::http::{AttachmentDto, HistoryResponse};
use yapp_protocol::videos::{VideoCodec, VideoDto};
use yapp_video_file::samples::{Recipe, Trim};

impl Ctx {
    async fn send_file(&self, token: &str, ch: ChannelId, bytes: Vec<u8>) -> Value {
        let r = self
            .http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", "beach.mov")])
            .bearer_auth(token)
            .body(bytes)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_video_says_how_long_and_large_it_is_and_stays_a_file(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let bytes = Recipe::PHONE.video();
    let file = c.send_file(&alice, ch, bytes.clone()).await;
    let expected = json!({
        "duration_ms": 2000, "width": 1080, "height": 1920, "codec": "hevc",
    });
    assert_eq!(file["video"], expected);
    let file: AttachmentDto = serde_json::from_value(file).unwrap();

    let body = json!({
        "client_message_id": ClientMessageId::new(), "body": "", "attachment_ids": [file.id],
    });
    assert_eq!(c.post(&alice, ch, body).await.status(), StatusCode::CREATED);
    let page = c.get(&bob, &format!("/v1/channels/{ch}/messages")).await;
    let page: HistoryResponse = page.json().await.unwrap();
    let read = &page.messages.last().unwrap().attachments[0];
    assert_eq!(read, &file);
    assert_eq!(
        read.video,
        Some(VideoDto {
            duration_ms: 2000,
            width: 1080,
            height: 1920,
            codec: VideoCodec::Hevc,
        })
    );

    // A browser that opens it saves it: it isn't played there, and nothing guesses.
    let r = c.get(&bob, &format!("/v1/attachments/{}", file.id)).await;
    let header = |name: &str| r.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "application/octet-stream");
    assert!(header("content-disposition").starts_with("attachment;"));
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(r.bytes().await.unwrap(), bytes, "as it came");
}

/// As a phone shortens one: a minute at 60 pictures a second is all still in there.
#[sqlx::test(migrations = "./migrations")]
async fn a_trimmed_video_says_how_long_the_rest_is(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let video = Recipe {
        sounds: 0,
        trim: Some(Trim {
            gaps: &[[3_600, 10]],
            delays: &[[3_600, 20]],
            plays: &[[3_600, 18_020]],
            starts: 60,
        }),
        ..Recipe::MP4
    };
    let file = c.send_file(&alice, c.s.a_general, video.video()).await;
    assert_eq!(file["video"]["duration_ms"], 6_000);
}

/// Not a reason to refuse it: it's sent and saved as any file.
#[sqlx::test(migrations = "./migrations")]
async fn what_cant_play_stays_a_plain_file(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let good = Recipe::MP4.video();
    let changed = |old: &[u8], new: &[u8]| {
        let mut bytes = good.clone();
        let at = bytes.windows(old.len()).position(|w| w == old).unwrap();
        bytes[at..at + new.len()].copy_from_slice(new);
        bytes
    };
    // The movie counts 600 to a second; at one, its 1200 are twenty minutes.
    let slow = changed(&600_u32.to_be_bytes(), &1_u32.to_be_bytes());
    let huge = Recipe {
        coded: (16_384, 16_384),
        ..Recipe::MP4
    };
    let huge = huge.video();
    for (what, bytes) in [
        ("an unknown codec", changed(b"avc1", b"apcn")),
        (
            "in another file",
            changed(b"url \0\0\0\x01", b"url \0\0\0\0"),
        ),
        ("cut off", good[..good.len() / 3].to_vec()),
        ("sound alone", changed(b"vide", b"text")),
        ("over ten minutes", slow),
        ("larger than it says", huge),
        ("only a name", b"not a video at all".to_vec()),
    ] {
        let file = c.send_file(&alice, c.s.a_general, bytes).await;
        assert_eq!(file.get("video"), None, "{what}");
        assert_eq!(file["content_type"], "application/octet-stream", "{what}");
    }
}
