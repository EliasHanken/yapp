//! Exporting your data (`account.v1`, beta slice 7). It needs your password, once a
//! day; the zip is built in the background, holds only what you can read now and never
//! a secret, downloads only with your own session, and is gone after 7 days.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Ctx, PW, error_code, next_matching};
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId, UserId};
use yapp_protocol::account::{AccountExportResponse, ExportDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AttachmentDto, MessageDto, OpenDirectResponse};
use yapp_server::account::export::ExportConfig;
use yapp_server::app::Config;

const ACCOUNT: &str = "account.v1";

/// A server whose exports go to their own folder, swept often.
fn config(dir: &std::path::Path) -> Config {
    Config {
        exports: ExportConfig {
            dir: dir.to_owned(),
            every: Duration::from_millis(50),
            sweep_every: Duration::from_millis(100),
            ..ExportConfig::default()
        },
        ..Config::default()
    }
}

/// The zip's entries by name.
type Zip = BTreeMap<String, Vec<u8>>;

impl Ctx {
    async fn ask_export(&self, token: &str, password: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/export"))
            .bearer_auth(token)
            .header("yapp-features", ACCOUNT)
            .json(&json!({ "password": password }))
            .send()
            .await
            .unwrap()
    }

    async fn export_state(&self, token: &str) -> Option<ExportDto> {
        let r = self
            .http
            .get(self.url("/v1/account/export"))
            .bearer_auth(token)
            .header("yapp-features", ACCOUNT)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<AccountExportResponse>().await.unwrap().export
    }

    async fn download_export(&self, token: &str) -> reqwest::Response {
        self.http
            .get(self.url("/v1/account/export/download"))
            .bearer_auth(token)
            .header("yapp-features", ACCOUNT)
            .send()
            .await
            .unwrap()
    }

    /// Ask for an export and wait until it's ready.
    async fn exported(&self, token: &str) -> Zip {
        let r = self.ask_export(token, PW).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match self.export_state(token).await {
                Some(ExportDto::Ready { .. }) => break,
                Some(ExportDto::Building { .. }) => {}
                other => panic!("not building or ready: {other:?}"),
            }
            assert!(tokio::time::Instant::now() < deadline, "not ready in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let r = self.download_export(token).await;
        assert_eq!(r.status(), StatusCode::OK);
        unzip(&r.bytes().await.unwrap())
    }

    async fn say_in(&self, token: &str, ch: ChannelId, body: &str) -> MessageDto {
        self.say_with(token, ch, body, &[]).await
    }

    async fn say_with(
        &self,
        token: &str,
        ch: ChannelId,
        body: &str,
        files: &[AttachmentId],
    ) -> MessageDto {
        let r = self
            .post(
                token,
                ch,
                json!({"body": body, "client_message_id": ClientMessageId::new(),
                       "attachment_ids": files}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn attach(&self, token: &str, ch: ChannelId, name: &str, bytes: &[u8]) -> AttachmentDto {
        let r = self
            .http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(bytes.to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn dm(&self, token: &str, with: &[UserId]) -> ChannelId {
        let r = self
            .post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    async fn sql(&self, sql: &'static str, user: UserId) {
        sqlx::query(sql)
            .bind(user.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn unzip(bytes: &[u8]) -> Zip {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = Zip::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        out.insert(String::from_utf8_lossy(entry.name_raw()).into_owned(), data);
    }
    out
}

fn json_of(zip: &Zip, name: &str) -> Value {
    serde_json::from_slice(zip.get(name).unwrap_or_else(|| panic!("{name} in the zip"))).unwrap()
}

/// Every byte of the zip, as text where it is text, for looking for what must not be
/// there.
fn all_text(zip: &Zip) -> String {
    zip.iter()
        .map(|(name, data)| format!("{name}\n{}\n", String::from_utf8_lossy(data)))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn exporting_needs_your_password(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;

    let r = c.ask_export(&bob, "not it").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "wrong_password");
    assert_eq!(c.export_state(&bob).await, None, "nothing was started");

    // An app without account.v1 doesn't know the route.
    let r = c
        .http
        .post(c.url("/v1/account/export"))
        .bearer_auth(&bob)
        .json(&json!({ "password": PW }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Nor a request with a field it doesn't know.
    let r = c
        .http
        .post(c.url("/v1/account/export"))
        .bearer_auth(&bob)
        .header("yapp-features", ACCOUNT)
        .json(&json!({ "password": PW, "everyone": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Guessing is limited like changing the password.
    let mut limited = false;
    for _ in 0..20 {
        let r = c.ask_export(&bob, "guess").await;
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
    }
    assert!(limited, "guesses are limited");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_your_data(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let file = c
        .attach(&bob, c.s.a_general, "notes.txt", b"bob's notes")
        .await;
    let said = c
        .say_with(&bob, c.s.a_general, "hello everyone", &[file.id])
        .await;
    c.say_in(&alice, c.s.a_general, "alice in general").await;
    c.say_in(&alice, c.s.a_general, "@bob your turn").await;
    // A game's program knows both by a number.
    let app = c.bot_app(&alice, "com.example.game", &["games"], "").await;
    let mut numbers: Vec<uuid::Uuid> = Vec::new();
    for user in [c.s.bob, c.s.alice] {
        let known = "INSERT INTO game_players (installation_id, user_id) VALUES ($1, $2) \
                     RETURNING id";
        let known = sqlx::query_scalar(known).bind(app.installation.id.as_uuid());
        let known = known.bind(user.as_uuid()).fetch_one(&c.pool).await;
        numbers.push(known.unwrap());
    }
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.say_in(&bob, dm, "hi alice").await;
    c.say_in(&alice, dm, "hi bob, from alice").await;
    let r = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{}/messages/{}/saved",
            c.s.a_general, said.id
        )))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());

    let r = c
        .http
        .patch(c.url("/v1/account/profile"))
        .bearer_auth(&bob)
        .json(&json!({
            "status_text": "Exporting",
            "local_time": true,
            "utc_offset_minutes": 60,
            "colour": "slate",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    // Who can message him (DM safety), and a request from carol waiting on him.
    let r = c
        .http
        .put(c.url("/v1/account/dm-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "dm_requests.v1")
        .json(&json!({ "from": "requests" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Who his calls may connect to directly.
    let r = c
        .http
        .put(c.url("/v1/account/direct-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "calls.direct.v1")
        .json(&json!({ "connections": "friends" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Nobody talks to him aside.
    let r = c
        .http
        .put(c.url("/v1/account/aside-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "voice.aside.v1")
        .json(&json!({ "reachable": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    yapp_server::testing::add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    let carol = c.login("carol").await;
    let request = c.dm(&carol, &[c.s.bob]).await;
    c.say_in(&carol, request, "hi bob, from carol").await;

    // A role of his, and one nobody gave him.
    for (name, his) in [("Helper", true), ("Other", false)] {
        let path = format!("/v1/workspaces/{}/roles", c.s.ws_a);
        let ask = |method, path: String| {
            c.http
                .request(method, c.url(&path))
                .bearer_auth(&alice)
                .header("yapp-features", "roles.v1")
        };
        let made = ask(reqwest::Method::POST, path)
            .json(&json!({ "name": name }))
            .send()
            .await
            .unwrap();
        assert_eq!(made.status(), StatusCode::CREATED);
        let role: serde_json::Value = made.json().await.unwrap();
        let hand = format!(
            "/v1/workspaces/{}/members/{}/roles/{}",
            c.s.ws_a,
            c.s.bob,
            role["id"].as_str().unwrap()
        );
        if his {
            let given = ask(reqwest::Method::PUT, hand).send().await.unwrap();
            assert_eq!(given.status(), StatusCode::NO_CONTENT);
        }
    }

    let zip = c.exported(&bob).await;
    let account = json_of(&zip, "account.json");
    assert_eq!(account["format"], "yapp-export-1");
    assert_eq!(
        account["account"]["workspaces"],
        json!([{ "workspace": "Workspace A", "role": "member", "roles": ["Helper"] }])
    );
    assert_eq!(account["account"]["username"], "bob");
    assert_eq!(account["account"]["dm_from"], "requests");
    assert_eq!(account["account"]["direct_connections"], "friends");
    assert_eq!(account["account"]["aside_reachable"], false);
    assert_eq!(
        account["account"]["message_requests"],
        json!([{ "conversation_id": request, "state": "pending", "with": ["carol"] }])
    );
    // The profile's extras (profile_extras.v1) are his data too.
    assert_eq!(account["account"]["status_text"], "Exporting");
    assert_eq!(account["account"]["local_time"], true);
    assert_eq!(account["account"]["utc_offset_minutes"], 60);
    assert_eq!(account["account"]["colour"], "slate");

    let messages = json_of(&zip, "messages.json");
    let text = messages.to_string();
    assert!(text.contains("hello everyone"), "his own message");
    assert!(
        text.contains("hi alice") && text.contains("hi bob, from alice"),
        "both sides of his conversation"
    );
    assert!(
        !text.contains("alice in general"),
        "not others' messages in channels"
    );

    let files: Vec<_> = zip.keys().filter(|n| n.starts_with("files/")).collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(zip[files[0]], b"bob's notes");
    assert!(files[0].ends_with("notes.txt"));

    let md: Vec<_> = zip.keys().filter(|n| n.starts_with("markdown/")).collect();
    assert_eq!(md.len(), 2, "one per channel and conversation: {md:?}");
    assert!(
        json_of(&zip, "saved.json")
            .to_string()
            .contains("hello everyone")
    );
    let inbox = &json_of(&zip, "inbox.json")["inbox"];
    assert_eq!(inbox[0]["kind"], "mention");
    assert_eq!(inbox[0]["author"], "alice");
    assert!(
        !all_text(&zip).contains("your turn"),
        "which message needs him, not its words"
    );
    let players = json_of(&zip, "game_players.json");
    let players = players.as_array().or(players["game_players"].as_array());
    let [player] = &players.unwrap()[..] else {
        panic!("one, and it's his")
    };
    assert_eq!(player["number"], numbers[0].to_string());
    assert_eq!(player["app"], "Poll");
    for name in [
        "scheduled.json",
        "reminders.json",
        "apps.json",
        "ai_tokens.json",
        "passkeys.json",
        "events.json",
        "files.json",
        "README.md",
    ] {
        assert!(zip.contains_key(name), "{name}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_nothing_you_could_not_read(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    // Bob was in the private channel and wrote there, then left it.
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(c.s.a_private.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.say_in(&bob, c.s.a_private, "said in private").await;
    c.say_in(&alice, c.s.a_private, "@bob in private").await;
    c.sql("DELETE FROM channel_members WHERE user_id = $1", c.s.bob)
        .await;
    // Alice and Carol's conversation isn't his.
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let theirs = c.dm(&alice, &[c.s.carol]).await;
    c.say_in(&carol, theirs, "between alice and carol").await;
    // He wrote in Workspace B, then left it.
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(c.s.ws_b.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.say_in(&bob, c.s.b_general, "said in workspace b").await;
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(c.s.ws_b.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.say_in(&bob, c.s.a_general, "still readable").await;

    let zip = c.exported(&bob).await;
    let text = all_text(&zip);
    assert!(text.contains("still readable"));
    for gone in [
        "said in private",
        "between alice and carol",
        "said in workspace b",
        "Workspace B",
    ] {
        assert!(!text.contains(gone), "{gone:?} is in the export");
    }
    assert_eq!(
        json_of(&zip, "inbox.json")["inbox"],
        json!([]),
        "nor that something there needed him"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_never_holds_a_secret(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    c.say_in(&bob, c.s.a_general, "nothing secret").await;
    let zip = c.exported(&bob).await;
    let text = all_text(&zip);

    let secrets: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT u.password_hash, s.token_hash FROM users u JOIN sessions s ON s.user_id = u.id \
         WHERE u.id = $1",
    )
    .bind(c.s.bob.as_uuid())
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert!(!secrets.is_empty());
    for (password_hash, token_hash) in secrets {
        assert!(!text.contains(&password_hash), "the password hash");
        let hex: String = token_hash.iter().map(|b| format!("{b:02x}")).collect();
        assert!(!text.to_lowercase().contains(&hex), "a session's hash");
    }
    assert!(!text.contains(&bob), "the session token");
    assert!(!text.contains(PW), "the password");
    for word in ["password", "token", "secret", "recovery_code"] {
        let in_json = zip
            .iter()
            .filter(|(n, _)| n.ends_with(".json"))
            .any(|(_, d)| String::from_utf8_lossy(d).contains(&format!("\"{word}")));
        assert!(!in_json, "a field named {word}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn export_is_one_a_day(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    c.exported(&bob).await;

    let r = c.ask_export(&bob, PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["limit"], "export");
    assert!(retry > 23 * 3600 && retry <= 24 * 3600, "{retry}");

    // A failed one doesn't count.
    c.sql(
        "UPDATE account_exports SET state = 'failed', size = NULL, ready_at = NULL, \
         expires_at = NULL WHERE user_id = $1",
        c.s.bob,
    )
    .await;
    assert_eq!(c.ask_export(&bob, PW).await.status(), StatusCode::ACCEPTED);
    // And a day later, another.
    c.sql(
        "UPDATE account_exports SET requested_at = now() - interval '25 hours' WHERE user_id = $1",
        c.s.bob,
    )
    .await;
    assert_eq!(c.ask_export(&bob, PW).await.status(), StatusCode::ACCEPTED);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_download_needs_your_session_and_expires(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.exported(&bob).await;

    // Another person gets nothing of his: there is no export of hers.
    assert_eq!(
        c.download_export(&alice).await.status(),
        StatusCode::NOT_FOUND
    );
    let r = c
        .http
        .get(c.url("/v1/account/export/download"))
        .header("yapp-features", ACCOUNT)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "no session, no file");

    let r = c.download_export(&bob).await;
    assert_eq!(r.headers()["content-type"], "application/zip");
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(r.headers()["cache-control"], "no-store");

    // After 7 days it's gone, file and all.
    let files = || std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(files(), 1);
    c.sql(
        "UPDATE account_exports SET expires_at = now() - interval '1 second' WHERE user_id = $1",
        c.s.bob,
    )
    .await;
    assert_eq!(
        c.download_export(&bob).await.status(),
        StatusCode::NOT_FOUND
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while files() > 0 {
        assert!(tokio::time::Instant::now() < deadline, "the file stays");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(c.export_state(&bob).await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn your_devices_hear_when_it_is_ready(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    let mut speaks = c.gateway_with(&bob, &["resume.v1", ACCOUNT]).await;
    let mut older = c.gateway_with(&bob, &["resume.v1"]).await;
    assert_eq!(c.ask_export(&bob, PW).await.status(), StatusCode::ACCEPTED);
    let ready = next_matching(&mut speaks, "account.export", |f| match f {
        ServerFrame::AccountExport(e) => Some(e),
        _ => None,
    })
    .await;
    assert!(matches!(ready, ExportDto::Ready { size, .. } if size > 0));
    // The older app is never sent a frame it doesn't know.
    let quiet = tokio::time::timeout(
        Duration::from_millis(300),
        next_matching(&mut older, "account.export", |f| {
            matches!(f, ServerFrame::AccountExport(_)).then_some(())
        }),
    )
    .await;
    assert!(quiet.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn names_in_the_zip_stay_inside_it(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    sqlx::query("UPDATE workspaces SET name = '../../../etc' WHERE id = $1")
        .bind(c.s.ws_a.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE channels SET name = '..\\..\\boot.ini' WHERE id = $1")
        .bind(c.s.a_general.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let file = c.attach(&bob, c.s.a_general, "x.txt", b"inside").await;
    sqlx::query("UPDATE attachments SET name = '/../../.ssh/authorized_keys' WHERE id = $1")
        .bind(file.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.say_with(&bob, c.s.a_general, "with a file", &[file.id])
        .await;

    let zip = c.exported(&bob).await;
    for name in zip.keys() {
        assert!(!name.starts_with('/') && !name.contains('\\'), "{name}");
        assert!(
            name.split('/')
                .all(|part| !part.is_empty() && part != ".." && part != "."),
            "{name}"
        );
    }
    assert!(zip.values().any(|d| d == b"inside"));
}

#[sqlx::test(migrations = "./migrations")]
async fn files_past_the_cap_are_listed_not_included(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config(dir.path());
    config.exports.files_cap = 10;
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    let small = c.attach(&bob, c.s.a_general, "small.txt", b"12345").await;
    let big = c
        .attach(&bob, c.s.a_general, "big.txt", b"0123456789ab")
        .await;
    c.say_with(&bob, c.s.a_general, "files", &[small.id, big.id])
        .await;

    let zip = c.exported(&bob).await;
    assert!(
        zip.keys()
            .any(|n| n.starts_with("files/") && n.ends_with("small.txt"))
    );
    assert!(
        !zip.keys()
            .any(|n| n.starts_with("files/") && n.ends_with("big.txt"))
    );
    let listed = json_of(&zip, "files.json").to_string();
    assert!(
        listed.contains("big.txt"),
        "the one left out is listed: {listed}"
    );
    let readme = String::from_utf8(zip["README.md"].clone()).unwrap();
    assert!(readme.contains("big.txt"), "and named in the README");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_your_ai_tokens_but_never_one_itself(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(
        pool,
        Config {
            mcp: true,
            ..config(dir.path())
        },
    )
    .await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{}/ai-tools", c.s.ws_a)))
        .bearer_auth(&alice)
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let made: Value = c
        .post_json(
            &bob,
            "/v1/account/ai-tokens",
            &json!({ "workspace_id": c.s.ws_a, "name": "Claude at home", "password": PW }),
        )
        .await
        .json()
        .await
        .unwrap();
    let secret = made["secret"].as_str().unwrap().to_owned();
    // A call its AI tool made, and one older than Recent use keeps.
    for (tool, search, age) in [
        ("search_messages", "venue", "1 hour"),
        ("about", "", "8 days"),
    ] {
        sqlx::query(
            "INSERT INTO access_token_calls (id, token_id, tool, result_count, search, ok, at) \
             VALUES ($1, $2, $3, 2, NULLIF($4, ''), true, now() - $5::interval)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(
            made["token"]["id"]
                .as_str()
                .unwrap()
                .parse::<uuid::Uuid>()
                .unwrap(),
        )
        .bind(tool)
        .bind(search)
        .bind(age)
        .execute(&c.pool)
        .await
        .unwrap();
    }
    let zip = c.exported(&bob).await;
    let tokens = json_of(&zip, "ai_tokens.json");
    let tokens = tokens["ai_tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["name"], "Claude at home");
    assert_eq!(tokens[0]["workspace"], "Workspace A");
    assert_eq!(tokens[0]["scopes"], json!(["channels:read"]));
    assert_eq!(tokens[0]["revoked_at"], Value::Null);
    // With its Recent use: the last 7 days.
    let used = tokens[0]["recent_use"].as_array().unwrap();
    assert_eq!(used.len(), 1);
    assert_eq!(used[0]["tool"], "search_messages");
    assert_eq!(used[0]["search"], "venue");
    assert_eq!(used[0]["result_count"], 2);
    let text = all_text(&zip);
    assert!(
        !text.contains(&secret["yapp_mcp_".len()..]),
        "never the token"
    );
    assert!(!text.contains("token_hash"));
}

/// Write down that an export was started this many times and never finished.
async fn died(c: &Ctx, times: i16) {
    sqlx::query("INSERT INTO account_exports (id, user_id, attempts) VALUES ($1, $2, $3)")
        .bind(uuid::Uuid::now_v7())
        .bind(c.s.bob.as_uuid())
        .bind(times)
        .execute(&c.pool)
        .await
        .unwrap();
}

/// Wait until bob's export is no longer being built.
async fn ended(c: &Ctx, token: &str) -> ExportDto {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match c.export_state(token).await {
            Some(ExportDto::Building { .. }) => {}
            Some(e) => return e,
            None => panic!("no export"),
        }
        assert!(tokio::time::Instant::now() < deadline, "still building");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_that_keeps_dying_fails_instead_of_starting_again(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    died(&c, 3).await;
    assert!(matches!(ended(&c, &bob).await, ExportDto::Failed { .. }));
    // Asked for anew, it starts from nothing.
    assert_eq!(c.ask_export(&bob, PW).await.status(), StatusCode::ACCEPTED);
    assert!(matches!(ended(&c, &bob).await, ExportDto::Ready { .. }));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_a_restart_ended_is_built_again(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    died(&c, 1).await;
    assert!(matches!(ended(&c, &bob).await, ExportDto::Ready { .. }));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_build_is_counted_before_it_starts(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE messages IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    assert_eq!(c.ask_export(&bob, PW).await.status(), StatusCode::ACCEPTED);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let started: i16 = sqlx::query_scalar("SELECT attempts FROM account_exports")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        if started == 1 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "not counted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    held.rollback().await.unwrap();
    assert!(matches!(ended(&c, &bob).await, ExportDto::Ready { .. }));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_long_conversation_is_whole_and_in_order(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let bob = c.login("bob").await;
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body, created_at) \
         SELECT gen_random_uuid(), $1, n, $2, gen_random_uuid(), 'said ' || n, \
             now() - make_interval(secs => 1000 - n) FROM generate_series(1, 437) n",
    )
    .bind(c.s.a_general.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO message_reactions (message_id, user_id, emoji) SELECT id, $1, '👍' FROM messages",
    )
    .bind(c.s.alice.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let zip = c.exported(&bob).await;
    let messages = json_of(&zip, "messages.json");
    assert_eq!(messages["format"], "yapp-export-1");
    assert!(messages["made_at"].is_string());
    let conversations = messages["conversations"].as_array().unwrap();
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0]["kind"], "channel");
    let said = conversations[0]["messages"].as_array().unwrap();
    assert_eq!(said.len(), 437);
    for (i, m) in said.iter().enumerate() {
        assert_eq!(m["body"], format!("said {}", i + 1));
        assert_eq!(m["reactions"][0]["emoji"], "👍");
    }
    let md = zip
        .iter()
        .find(|(n, _)| n.starts_with("markdown/"))
        .unwrap()
        .1;
    let md = String::from_utf8(md.clone()).unwrap();
    let lines: Vec<&str> = md.lines().filter(|l| l.starts_with("said ")).collect();
    assert_eq!(lines.len(), 437);
    assert_eq!(lines[436], "said 437");
}

#[sqlx::test(migrations = "./migrations")]
async fn it_has_what_you_answered_bots_and_not_what_they_wrote(pool: sqlx::PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, config(dir.path())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let asks = c.say_in(&alice, c.s.a_general, "Asks for a yes").await;
    c.answered_ask(asks.id, c.s.bob).await;
    let answers = |zip: &Zip| json_of(zip, "answers_to_bots.json")["answers_to_bots"].clone();
    let yours = answers(&c.exported(&bob).await);
    assert_eq!(yours.as_array().map(Vec::len), Some(1), "{yours}");
    assert_eq!(yours[0]["action"], "Send an order");
    assert_eq!(
        (&yours[0]["answer"], &yours[0]["says"]),
        (&json!("no"), &json!("Go on"))
    );
    assert!(!yours.to_string().contains("mugs"), "{yours}");
    assert_eq!(answers(&c.exported(&alice).await), json!([]));
}
