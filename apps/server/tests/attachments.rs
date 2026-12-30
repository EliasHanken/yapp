//! Attachments over HTTP (M1 slice 7): upload, attach to a message, download.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::task::Poll;
use std::time::{Duration, Instant};

use axum::body::Body;
use futures_util::StreamExt as _;
use reqwest::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId};
use yapp_protocol::http::{
    AttachmentDto, HistoryResponse, ImageInfo, MessageDto, OpenDirectResponse,
};
use yapp_protocol::voice_messages::Waveform;
use yapp_server::app::Config;
use yapp_server::attachments::{self, Upload};

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

impl Ctx {
    async fn upload(
        &self,
        token: &str,
        ch: ChannelId,
        name: &str,
        bytes: &[u8],
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(bytes.to_vec())
            .send()
            .await
            .unwrap()
    }

    async fn uploaded(
        &self,
        token: &str,
        ch: ChannelId,
        name: &str,
        bytes: &[u8],
    ) -> AttachmentDto {
        let r = self.upload(token, ch, name, bytes).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn download(&self, token: &str, id: AttachmentId) -> reqwest::Response {
        self.http
            .get(self.url(&format!("/v1/attachments/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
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
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
    }
}

fn header(r: &reqwest::Response, name: &str) -> String {
    r.headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default()
}

#[sqlx::test(migrations = "./migrations")]
async fn an_image_sent_with_a_message_reaches_the_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let cat = c.uploaded(&alice, ch, "cat.png", PNG).await;
    assert_eq!(cat.name, "cat.png");
    assert_eq!(cat.size, PNG.len() as u64);
    assert_eq!(cat.content_type, "image/png");
    assert_eq!(
        cat.image,
        Some(ImageInfo {
            width: 1,
            height: 1
        })
    );

    let r = c.say_with(&alice, ch, "look", &[cat.id]).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.attachments, vec![cat.clone()]);

    let h: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(h.messages.last().unwrap().attachments, vec![cat.clone()]);
    let r = c.download(&bob, cat.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(header(&r, "content-type"), "image/png");
    assert!(header(&r, "content-disposition").starts_with("inline"));
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert_eq!(r.bytes().await.unwrap().as_ref(), PNG);
}

#[sqlx::test(migrations = "./migrations")]
async fn anything_but_a_real_image_downloads_as_a_file(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let page = b"<html><script>alert(1)</script></html>";
    let fake = c.uploaded(&alice, c.s.a_general, "évil.png", page).await;
    assert_eq!(
        fake.content_type, "application/octet-stream",
        "the bytes decide, not the name"
    );
    assert_eq!(fake.image, None);
    c.say_with(&alice, c.s.a_general, "", &[fake.id]).await;

    let r = c.download(&alice, fake.id).await;
    assert_eq!(header(&r, "content-type"), "application/octet-stream");
    assert_eq!(
        header(&r, "content-disposition"),
        "attachment; filename=\"_vil.png\"; filename*=UTF-8''%C3%A9vil.png"
    );
    assert!(header(&r, "content-security-policy").contains("sandbox"));
}

/// Pictures are measured in one place for all the ways in.
#[sqlx::test(migrations = "./migrations")]
async fn a_damaged_picture_is_only_a_file(pool: PgPool) {
    use yapp_picture_notes::Kind;
    use yapp_picture_notes::samples::{cut_off, moving_webp_with_notes, plain};
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    for bad in [Kind::WebP, Kind::Gif].map(cut_off) {
        let file = c.uploaded(&alice, ch, "a.webp", &bad).await;
        assert_eq!(file.content_type, "application/octet-stream");
        assert_eq!(file.image, None);
    }
    let gif = c.uploaded(&alice, ch, "a.gif", plain(Kind::Gif)).await;
    assert_eq!(gif.content_type, "image/gif");
    for good in [plain(Kind::WebP), &moving_webp_with_notes()] {
        let photo = c.uploaded(&alice, ch, "a.webp", good).await;
        assert_eq!(photo.content_type, "image/webp");
        assert_eq!(photo.image.map(|i| (i.width, i.height)), Some((6, 4)));
    }
    for (method, path) in [
        (Method::PUT, "/v1/account/avatar".to_owned()),
        (Method::PUT, "/v1/account/banner".to_owned()),
        (Method::POST, "/v1/account/stickers?name=Odd".to_owned()),
        (Method::PUT, format!("/v1/workspaces/{ws}/emoji/odd")),
    ] {
        let sent = |bytes: Vec<u8>| {
            let request = c.http.request(method.clone(), c.url(&path));
            request.bearer_auth(&alice).body(bytes).send()
        };
        for bad in [Kind::WebP, Kind::Gif].map(cut_off) {
            let refused = sent(bad).await.unwrap();
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{path}");
            let said = refused.text().await.unwrap();
            assert!(said.contains("this one is damaged"), "{path}: {said}");
        }
        let taken = sent(plain(Kind::WebP).to_vec()).await.unwrap();
        assert!(taken.status().is_success(), "{path}: {}", taken.status());
    }
    let request = c.http.put(c.url("/v1/account/avatar")).bearer_auth(&alice);
    let other = request.body("<svg xmlns='http://www.w3.org/2000/svg'/>");
    let said = other.send().await.unwrap().text().await.unwrap();
    assert!(said.contains("must be a PNG, JPEG, GIF or WebP"), "{said}");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_people_who_can_read_the_channel_get_its_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "notes.txt", b"secret plans").await;
    assert_eq!(
        c.download(&bob, file.id).await.status(),
        StatusCode::NOT_FOUND,
        "not sent yet: only the uploader sees it"
    );
    assert_eq!(c.download(&alice, file.id).await.status(), StatusCode::OK);
    c.say_with(&alice, ch, "plans", &[file.id]).await;
    assert_eq!(c.download(&bob, file.id).await.status(), StatusCode::OK);
    assert_eq!(
        c.download(&carol, file.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.upload(&carol, ch, "x.txt", b"x").await.status(),
        StatusCode::NOT_FOUND,
        "no uploads where you can't post"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_upload_goes_once_into_its_own_channel_by_its_uploader(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "a.txt", b"a").await;
    assert_eq!(
        c.say_with(&bob, ch, "mine now", &[file.id]).await.status(),
        StatusCode::BAD_REQUEST
    );
    let dm: OpenDirectResponse = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        c.say_with(&alice, dm.direct.id, "elsewhere", &[file.id])
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.say_with(&alice, ch, "", &[file.id]).await.status(),
        StatusCode::CREATED,
        "a file alone is a message"
    );
    assert_eq!(
        c.say_with(&alice, ch, "again", &[file.id]).await.status(),
        StatusCode::BAD_REQUEST,
        "used once"
    );
    let mut many = Vec::new();
    for i in 0..11 {
        many.push(c.uploaded(&alice, ch, &format!("{i}.txt"), b"x").await.id);
    }
    assert_eq!(
        c.say_with(&alice, ch, "lots", &many).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.say_with(&alice, ch, "  ", &[]).await.status(),
        StatusCode::BAD_REQUEST,
        "no text and no files is nothing"
    );
}

/// A GIF with a `w`×`h` canvas and `frames` tiny frames: small on disk, but clients
/// decode every frame at the canvas size.
fn gif(w: u16, h: u16, frames: usize) -> Vec<u8> {
    let mut b = b"GIF89a".to_vec();
    b.extend(w.to_le_bytes());
    b.extend(h.to_le_bytes());
    b.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    for _ in 0..frames {
        b.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4C, 0x01, 0]);
    }
    b.push(0x3B);
    b
}

#[sqlx::test(migrations = "./migrations")]
async fn animations_too_big_to_decode_download_as_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ok = c
        .uploaded(&alice, c.s.a_general, "ok.gif", &gif(2000, 2000, 2))
        .await;
    assert_eq!(ok.content_type, "image/gif", "8 MP of frames is fine");
    let bomb = c
        .uploaded(&alice, c.s.a_general, "bomb.gif", &gif(2000, 2000, 20))
        .await;
    assert_eq!(
        bomb.content_type, "application/octet-stream",
        "80 MP of frames is not"
    );
    assert_eq!(bomb.image, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn too_big_uploads_are_refused_and_not_kept(pool: PgPool) {
    let config = Config {
        max_attachment_bytes: 1000,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let r = c
        .upload(&alice, c.s.a_general, "big.bin", &[7u8; 2000])
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_message_deletes_its_files(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let file = c.uploaded(&alice, ch, "oops.png", PNG).await;
    let sent: MessageDto = c
        .say_with(&alice, ch, "", &[file.id])
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", sent.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    let tombstone: MessageDto = r.json().await.unwrap();
    assert!(tombstone.attachments.is_empty());
    assert_eq!(
        c.download(&alice, file.id).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn uploads_never_sent_are_swept_after_a_day(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let stale = c.uploaded(&alice, ch, "draft.txt", b"draft").await;
    let fresh = c.uploaded(&alice, ch, "new.txt", b"new").await;
    sqlx::query("UPDATE attachments SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(stale.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let swept = yapp_server::attachments::sweep_unsent(c.srv.state())
        .await
        .unwrap();
    assert_eq!(swept, 1);
    assert_eq!(
        c.download(&alice, stale.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(c.download(&alice, fresh.id).await.status(), StatusCode::OK);
}

/// Files sent with a reply in a thread (threads slice 4) are on the reply, there for
/// whoever can read the channel, and refused to whoever can't.
#[sqlx::test(migrations = "./migrations")]
async fn files_attach_to_a_thread_reply(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let root: MessageDto = c
        .say_with(&bob, ch, "the slides?", &[])
        .await
        .json()
        .await
        .unwrap();
    let cat = c.uploaded(&alice, ch, "cat.png", PNG).await;
    let body = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "here",
        "attachment_ids": [cat.id],
        "thread_root": root.id,
    });
    let r = c
        .post_json(&alice, &format!("/v1/channels/{ch}/messages"), &body)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.thread_root, Some(root.id));
    assert_eq!(sent.attachments, vec![cat.clone()]);

    let page: yapp_protocol::http::ThreadPageResponse = c
        .get(
            &bob,
            &format!("/v1/channels/{ch}/threads/{}/messages", root.id),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].attachments, vec![cat.clone()]);
    let got = c.download(&bob, cat.id).await;
    assert_eq!(got.status(), StatusCode::OK);
    assert_eq!(got.bytes().await.unwrap().as_ref(), PNG);

    // Carol isn't in workspace A, so the channel and its threads aren't hers to read.
    let refused = c.download(&carol, cat.id).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
}

/// Whoever hangs up while their upload is put away, at whatever moment: a stored file
/// always has its row, as nothing else would ever find and delete it.
#[sqlx::test(migrations = "./migrations")]
async fn an_upload_given_up_at_any_moment_leaves_no_file_without_its_row(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, ch) = (c.s.alice, c.s.a_general);
    let upload = |what: Upload<'static>, body: Body| {
        let state = c.srv.state().clone();
        async move { attachments::upload(&state, alice, ch, what, body).await }
    };
    let file = Upload::File("notes.txt");
    let incoming = dir.path().join("incoming");
    let objects = dir.path().join("objects");

    // Half of it came.
    let half = futures_util::stream::iter([Ok::<_, std::io::Error>("half")])
        .chain(futures_util::stream::pending());
    let under_way = tokio::spawn(upload(file, Body::from_stream(half)));
    until("it's being taken in", || !files_under(&incoming).is_empty()).await;
    under_way.abort();
    assert!(under_way.await.unwrap_err().is_cancelled());
    // Its file is made on a thread of its own: one still at that removes it when it's done.
    until("it's gone again", || files_under(&incoming).is_empty()).await;
    assert_eq!(files_under(&objects).len(), 0);

    // It's stored, and its row can't be written yet.
    let mut lock = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE attachments IN SHARE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let under_way = tokio::spawn(upload(file, Body::from("notes")));
    until("it's stored", || !files_under(&objects).is_empty()).await;
    under_way.abort();
    assert!(under_way.await.unwrap_err().is_cancelled());
    assert_eq!(files_under(&objects).len(), 1, "not without its row");
    lock.commit().await.unwrap();
    assert_eq!(until_each_has_its_row(&c, dir.path()).await, 1);

    // And wherever else it waits, however often that is on this machine: each round gives
    // up one step later than the last, until one is let finish.
    for (what, taken) in [(file, true), (Upload::Voice(Waveform::FLAT), false)] {
        let mut given_up = 0;
        let answer = loop {
            let work = upload(what, Body::from("not a recording"));
            match give_up_after(given_up, work).await {
                Some(answer) => break answer,
                None => given_up += 1,
            }
        };
        assert_eq!(answer.is_ok(), taken, "{what:?}");
    }
    // What was under way when its uploader left ends by itself, on a busy machine later.
    tokio::time::sleep(Duration::from_secs(1)).await;
    until("the last one is gone", || files_under(&incoming).is_empty()).await;
    until_each_has_its_row(&c, dir.path()).await;
}

/// Long enough for a busy machine.
const PATIENCE: Duration = Duration::from_secs(30);

async fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "never: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Goes on with `work` until it has waited `steps` times, then drops it once what it
/// waits for has happened.
async fn give_up_after<T>(steps: usize, work: impl Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut waited = 0;
    let done = std::future::poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(done) => Poll::Ready(Some(done)),
        Poll::Pending if waited == steps => Poll::Ready(None),
        Poll::Pending => {
            waited += 1;
            Poll::Pending
        }
    })
    .await;
    if done.is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    done
}

/// Until each stored file has its row, and each row its file: how many there are.
async fn until_each_has_its_row(c: &Ctx, dir: &Path) -> usize {
    let start = Instant::now();
    loop {
        let (files, rows) = files_and_rows(c, dir).await;
        if files == rows {
            return files.len();
        }
        assert!(start.elapsed() < PATIENCE, "files {files:?}, rows {rows:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The names of the stored files, and of the rows about them.
async fn files_and_rows(c: &Ctx, dir: &Path) -> (Vec<String>, Vec<String>) {
    let mut rows: Vec<String> = sqlx::query_scalar("SELECT id::text FROM attachments")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    rows.sort();
    (files_under(&dir.join("objects")), rows)
}

/// The names of the files anywhere under `dir`, in order.
fn files_under(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            names.extend(files_under(&path));
        } else {
            names.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    names.sort();
    names
}

/// Sends the head of an upload of `length` bytes to `path`, without them.
async fn begin_upload(c: &Ctx, token: &str, path: &str, length: usize) -> TcpStream {
    let mut stream = TcpStream::connect(c.srv.addr).await.unwrap();
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: yapp\r\nAuthorization: Bearer {token}\r\n\
         Content-Length: {length}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

/// The status of the next answer on `stream`, and that answer's end read.
async fn answer(stream: &mut BufReader<TcpStream>) -> u16 {
    let (mut status, mut length) = (0, 0);
    loop {
        let mut line = String::new();
        let read = stream.read_line(&mut line).await.expect("an answer");
        assert!(read > 0, "closed without an answer");
        let line = line.trim_end().to_ascii_lowercase();
        if let Some(rest) = line.strip_prefix("http/1.1 ") {
            status = rest[..3].parse().unwrap();
        } else if let Some(rest) = line.strip_prefix("content-length: ") {
            length = rest.parse().unwrap();
        } else if line.is_empty() {
            break;
        }
    }
    stream.read_exact(&mut vec![0; length]).await.unwrap();
    status
}

/// Refused before the server read all of it: what was sent is read out all the same, so
/// the connection isn't reset with the answer on it. That it still works is the proof.
#[sqlx::test(migrations = "./migrations")]
async fn who_sent_a_refused_upload_hears_why(pool: PgPool) {
    let config = Config {
        max_attachment_bytes: 1_000_000,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let (ours, not_ours) = (c.s.a_general, c.s.b_general);
    let to = |ch: ChannelId, more: &str| format!("/v1/channels/{ch}/attachments?name=a{more}");
    for (path, length, status) in [
        (to(ours, ""), 2_000_000, 413),
        (to(ours, "&voice=0"), 900_000, 400),
        (to(not_ours, ""), 900_000, 404),
    ] {
        let mut stream = begin_upload(&c, &alice, &path, length).await;
        let sent = stream.write_all(&vec![7; length]).await;
        assert!(sent.is_ok(), "{path}: {sent:?}");
        let mut stream = BufReader::new(stream);
        assert_eq!(answer(&mut stream).await, status, "{path}");
        let next = b"GET /healthz HTTP/1.1\r\nHost: yapp\r\n\r\n";
        stream.write_all(next).await.unwrap();
        assert_eq!(answer(&mut stream).await, 200, "{path}: the next request");
    }
}

/// Only so much is read out, and only for so long: nobody holds a connection that way.
#[sqlx::test(migrations = "./migrations")]
async fn a_refused_upload_is_not_waited_for_without_end(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let path = format!("/v1/channels/{}/attachments?name=a", c.s.a_general);
    let at_once = Duration::from_secs(4);
    for (token, length, within, status) in [
        // Far too large to read out, and someone we don't know.
        (alice.as_str(), 1 << 40, at_once, 413),
        ("nobody", 1_000, at_once, 401),
    ] {
        let mut stream = BufReader::new(begin_upload(&c, token, &path, length).await);
        let answered = tokio::time::timeout(within, answer(&mut stream)).await;
        assert_eq!(answered.expect("at once"), status);
    }
    // One who then sends nothing.
    let path = format!("{path}&voice=0");
    let mut stream = BufReader::new(begin_upload(&c, &alice, &path, 1_000).await);
    let answered = tokio::time::timeout(PATIENCE, answer(&mut stream)).await;
    assert_eq!(answered.expect("in the end"), 400);
}
