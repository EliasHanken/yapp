//! Voice messages (`voice_messages.v1`): the server reads the recording itself, refuses
//! what isn't one, and then treats it as any other file. The packets here only look like
//! Opus's: the server has no codec.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId};
use yapp_ogg_opus::Writer;
use yapp_protocol::http::{AttachmentDto, HistoryResponse, MessageDto, OpenDirectResponse};
use yapp_protocol::reports::ReportsResponse;
use yapp_protocol::voice_messages::{FILE_NAME, MAX_BYTES};
use yapp_server::account::export::ExportConfig;
use yapp_server::app::Config;

const WAVE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const RATE: u64 = 48_000;
/// The encoder's delay, as libopus has it.
const DELAY: u16 = 312;

/// A recording of `samples`, in packets of 20 ms and `size` bytes.
fn recording_of(samples: u64, size: usize) -> Vec<u8> {
    let mut packet = vec![0; size];
    packet[0] = 31 << 3;
    let mut file = Writer::new(DELAY);
    for _ in 0..(samples + u64::from(DELAY)).div_ceil(960) {
        file.push(&packet).unwrap();
    }
    file.finish(samples).unwrap()
}

fn recording(samples: u64) -> Vec<u8> {
    recording_of(samples, 80)
}

/// Two seconds of `packet`, two frames of 20 ms, in a file right in all else. `Writer`
/// wouldn't take a broken one, so it goes in afterwards and the checksums with it.
fn recording_with(packet: [u8; 4]) -> Vec<u8> {
    const GOOD: [u8; 4] = [31 << 3 | 3, 2, 0xA5, 0x5A];
    let mut file = Writer::new(DELAY);
    for _ in 0..50 {
        file.push(&GOOD).unwrap();
    }
    let mut bytes = file.finish(2 * RATE - u64::from(DELAY)).unwrap();
    while let Some(at) = bytes.windows(4).position(|four| four == GOOD) {
        bytes[at..at + 4].copy_from_slice(&packet);
    }
    let mut start = 0;
    while start < bytes.len() {
        let segments = usize::from(bytes[start + 26]);
        let table = &bytes[start + 27..][..segments];
        let body: usize = table.iter().copied().map(usize::from).sum();
        let page = &mut bytes[start..][..27 + segments + body];
        page[22..26].fill(0);
        let sum = page.iter().fold(0_u32, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte) << 24, |crc, _| {
                crc << 1 ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        start += page.len();
    }
    bytes
}

impl Ctx {
    async fn send_voice(
        &self,
        token: &str,
        ch: ChannelId,
        waveform: &str,
        bytes: Vec<u8>,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", "darn.exe"), ("voice", waveform)])
            .bearer_auth(token)
            .body(bytes)
            .send()
            .await
            .unwrap()
    }

    /// Two and a half seconds, uploaded to `ch` and not sent yet.
    async fn voice(&self, token: &str, ch: ChannelId) -> AttachmentDto {
        let r = self
            .send_voice(token, ch, WAVE, recording(RATE * 5 / 2))
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn say_with(
        &self,
        token: &str,
        ch: ChannelId,
        text: &str,
        files: &[AttachmentId],
    ) -> reqwest::Response {
        let body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": text,
            "attachment_ids": files,
        });
        self.post(token, ch, body).await
    }

    async fn said_with(
        &self,
        token: &str,
        ch: ChannelId,
        text: &str,
        files: &[AttachmentId],
    ) -> MessageDto {
        let r = self.say_with(token, ch, text, files).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn status_of(&self, token: &str, file: AttachmentId) -> StatusCode {
        self.get(token, &format!("/v1/attachments/{file}"))
            .await
            .status()
    }

    async fn kept_rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM attachments")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// The files anywhere under `dir`.
fn files_under(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .map(|e| e.unwrap().path())
        .map(|p| if p.is_dir() { files_under(&p) } else { 1 })
        .sum()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_voice_message_reaches_the_channel_with_the_length_the_server_found(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let bytes = recording(RATE * 5 / 2);
    let r = c.send_voice(&alice, ch, WAVE, bytes.clone()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let answer: Value = r.json().await.unwrap();
    assert_eq!(
        answer["voice"],
        json!({ "duration_ms": 2500, "waveform": WAVE })
    );
    let file: AttachmentDto = serde_json::from_value(answer).unwrap();
    assert_eq!(file.name, FILE_NAME, "the server names it");
    assert_eq!(file.size, bytes.len() as u64);
    assert_eq!(file.image, None);

    let sent = c.said_with(&alice, ch, "listen", &[file.id]).await;
    assert_eq!(sent.attachments, vec![file.clone()]);
    let page = c.get(&bob, &format!("/v1/channels/{ch}/messages")).await;
    let page: HistoryResponse = page.json().await.unwrap();
    assert_eq!(
        page.messages.last().unwrap().attachments,
        vec![file.clone()]
    );

    // Downloaded as any file: never shown or played by a browser that opens it.
    let r = c.get(&bob, &format!("/v1/attachments/{}", file.id)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let header = |name: &str| r.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "application/octet-stream");
    assert!(
        header("content-disposition").starts_with("attachment; filename=\"Voice message.ogg\"")
    );
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(r.bytes().await.unwrap(), bytes);
}

/// The same bytes without a waveform are a file like any other, with its own name.
#[sqlx::test(migrations = "./migrations")]
async fn a_recording_sent_as_a_file_stays_a_file(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .http
        .post(c.url(&format!("/v1/channels/{}/attachments", c.s.a_general)))
        .query(&[("name", "song.ogg")])
        .bearer_auth(&alice)
        .body(recording(RATE))
        .send()
        .await
        .unwrap();
    let answer: Value = r.json().await.unwrap();
    assert_eq!(answer["name"], "song.ogg");
    assert_eq!(answer.get("voice"), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_is_no_voice_message_is_refused_and_not_kept(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let good = recording(RATE);
    let five_minutes = 300 * RATE;

    let mut damaged = good.clone();
    damaged[200] ^= 1;
    for (bytes, what) in [
        (Vec::new(), "nothing"),
        (b"<html><script>alert(1)</script></html>".to_vec(), "a page"),
        (b"\x89PNG\r\n\x1a\n".to_vec(), "a picture"),
        (good[..good.len() - 1].to_vec(), "cut short"),
        (damaged, "a bit changed"),
        ([good.clone(), good.clone()].concat(), "two in one"),
        (recording(five_minutes + 1), "over five minutes"),
    ] {
        let r = c.send_voice(&alice, ch, WAVE, bytes).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
        assert_eq!(error_code(r).await, "invalid_request", "{what}");
    }
    for waveform in [
        "",
        "0",
        &WAVE[1..],
        &WAVE.to_uppercase(),
        &WAVE.replace('0', "é"),
    ] {
        let r = c.send_voice(&alice, ch, waveform, good.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{waveform:?}");
    }
    // Half a minute, but far too large for it.
    let large = recording_of(30 * RATE, 1_276);
    assert!(large.len() as u64 > MAX_BYTES);
    let r = c.send_voice(&alice, ch, WAVE, large).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);

    assert_eq!(c.kept_rows().await, 0);
    assert_eq!(files_under(dir.path()), 0);

    let r = c
        .send_voice(&alice, ch, WAVE, recording(five_minutes))
        .await;
    let longest: AttachmentDto = r.json().await.unwrap();
    assert_eq!(longest.voice.unwrap().duration_ms, 300_000);
    assert!(longest.size < MAX_BYTES);
    assert_eq!((c.kept_rows().await, files_under(dir.path())), (1, 1));
}

/// Whole files, right in everything but the frames inside their packets: no app could
/// play them.
#[sqlx::test(migrations = "./migrations")]
async fn packets_no_app_can_play_are_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    // Two frames alike in three bytes, and one that ends after its packet.
    for bad in [[31 << 3 | 1, 1, 2, 3], [31 << 3 | 2, 200, 1, 1]] {
        let r = c
            .send_voice(&alice, c.s.a_general, WAVE, recording_with(bad))
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert_eq!(c.kept_rows().await, 0);
    // Built the same way with frames that fit, it passes.
    let fine = recording_with([31 << 3 | 3, 2, 1, 1]);
    let r = c.send_voice(&alice, c.s.a_general, WAVE, fine).await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

/// The server's own limit on files holds for voice messages too when it's smaller.
#[sqlx::test(migrations = "./migrations")]
async fn a_smaller_limit_on_files_holds_for_voice_messages(pool: PgPool) {
    let config = Config {
        max_attachment_bytes: 5_000,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let r = c
        .send_voice(&alice, c.s.a_general, WAVE, recording(3 * RATE))
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_carries_one_voice_message(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let (one, two) = (c.voice(&alice, ch).await, c.voice(&alice, ch).await);
    let r = c.say_with(&alice, ch, "", &[one.id, two.id]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Neither was used up by that.
    c.said_with(&alice, ch, "", &[one.id]).await;
    c.said_with(&alice, ch, "", &[two.id]).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_read_the_channel_hear_it_and_only_once_sent(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let r = c.send_voice(&carol, ch, WAVE, recording(RATE)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "she can't post there");

    let file = c.voice(&alice, ch).await;
    assert_eq!(c.status_of(&bob, file.id).await, StatusCode::NOT_FOUND);
    c.said_with(&alice, ch, "", &[file.id]).await;
    assert_eq!(c.status_of(&bob, file.id).await, StatusCode::OK);
    assert_eq!(c.status_of(&carol, file.id).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn blocks_and_time_outs_stop_voice_messages(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let file = c.voice(&bob, dm).await;
    let r = c
        .http
        .put(c.url(&format!("/v1/account/blocks/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let r = c.say_with(&bob, dm, "", &[file.id]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let file = c.voice(&bob, c.s.a_general).await;
    sqlx::query(
        "INSERT INTO member_timeouts (workspace_id, user_id, until) \
         VALUES ($1, $2, now() + interval '1 hour')",
    )
    .bind(c.s.ws_a.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.say_with(&bob, c.s.a_general, "", &[file.id]).await;
    assert_eq!(error_code(r).await, "timed_out");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_or_unsent_voice_message_is_gone(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let file = c.voice(&alice, ch).await;
    let sent = c.said_with(&alice, ch, "", &[file.id]).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", sent.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.json::<MessageDto>().await.unwrap().attachments.is_empty());
    assert_eq!(c.status_of(&alice, file.id).await, StatusCode::NOT_FOUND);

    let unsent = c.voice(&alice, ch).await;
    sqlx::query("UPDATE attachments SET created_at = now() - interval '25 hours'")
        .execute(&c.pool)
        .await
        .unwrap();
    let swept = yapp_server::attachments::sweep_unsent(c.srv.state()).await;
    assert_eq!(swept.unwrap(), 1);
    assert_eq!(c.status_of(&alice, unsent.id).await, StatusCode::NOT_FOUND);
    assert_eq!(files_under(dir.path()), 0);
}

/// The filter can't hear: it reads the text beside it. The name says nothing, as the
/// server gives it. As with any file, a message it would hold is blocked instead.
#[sqlx::test(migrations = "./migrations")]
async fn the_word_filter_reads_the_text_beside_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let rule = json!({ "pattern": "darn", "action": "hold" });
    let r = c
        .post_json(&alice, &format!("/v1/workspaces/{ws}/word-filter"), &rule)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let file = c.voice(&bob, ch).await;
    let r = c.say_with(&bob, ch, "darn", &[file.id]).await;
    assert_eq!(error_code(r).await, "filtered");
    c.said_with(&bob, ch, "fine", &[file.id]).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn it_is_not_forwarded_and_a_report_keeps_its_name_and_size(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let file = c.voice(&bob, ch).await;
    let sent = c.said_with(&bob, ch, "", &[file.id]).await;
    let copy = json!({
        "client_message_id": ClientMessageId::new(), "channel_id": ch, "message_id": sent.id,
    });
    let r = c
        .post_json(&bob, &format!("/v1/channels/{ch}/forwards"), &copy)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    let report = json!({
        "message": { "channel_id": ch, "message_id": sent.id }, "reason": "harassment",
    });
    let r = c.post_json(&alice, "/v1/reports", &report).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .get(&alice, &format!("/v1/workspaces/{}/reports", c.s.ws_a))
        .await;
    let queue: ReportsResponse = r.json().await.unwrap();
    let kept = &queue.groups[0].snapshot.as_ref().unwrap().files;
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].name.as_str(), kept[0].size),
        (FILE_NAME, file.size)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_has_your_voice_messages(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        exports: ExportConfig {
            dir: dir.path().to_owned(),
            every: Duration::from_millis(50),
            ..ExportConfig::default()
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let file = c.voice(&alice, c.s.a_general).await;
    c.said_with(&alice, c.s.a_general, "", &[file.id]).await;

    let account = |method, path: &str| {
        c.http
            .request(method, c.url(path))
            .bearer_auth(&alice)
            .header("yapp-features", "account.v1")
    };
    let r = account(reqwest::Method::POST, "/v1/account/export")
        .json(&json!({ "password": PW }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let zip = loop {
        let r = account(reqwest::Method::GET, "/v1/account/export/download")
            .send()
            .await
            .unwrap();
        if r.status() == StatusCode::OK {
            break r.bytes().await.unwrap();
        }
        assert!(tokio::time::Instant::now() < deadline, "not ready in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    let copy = names.iter().find(|n| n.ends_with(".ogg"));
    let copy = zip.by_name(copy.expect("the recording")).unwrap().size();
    assert_eq!(copy, file.size);
    let messages: Value = serde_json::from_reader(zip.by_name("messages.json").unwrap()).unwrap();
    assert!(messages.to_string().contains(WAVE), "{messages}");
}
