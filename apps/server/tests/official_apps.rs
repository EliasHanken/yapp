//! YAPP's official apps (docs/plans/2026-12-22-official-bots.md, ADR-0016's 2026-12-22
//! amendment): registered by the server alone, let in by a key that reaches nothing else,
//! and run by a process of their own. A bot made for tests stands in for a real one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::shared::app_support;
#[path = "support/own.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PATIENCE, PW, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message as Frame;
use yapp_domain::{InstallationId, MessageId, UserId};
use yapp_official_bots::probe::PROBE;
use yapp_official_bots::{CHESS, GAME_NIGHT, OfficialBot, SHIPPED, WHOS_IN};
use yapp_protocol::apps::{
    AppDto, BotTokenResponse, InstallAppResponse, InstallationDto, ListInstallationsResponse,
    WorkspaceAppDto, WorkspaceAppsResponse,
};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::AuditAction;
use yapp_protocol::inbox::InboxResponse;
use yapp_protocol::official::{OfficialAppsResponse, OfficialInstallationsResponse, StartKey};
use yapp_protocol::panels::PanelAnswer;
use yapp_protocol::version::{FEATURES, FEATURES_HEADER, OFFICIAL_APPS, PANELS};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::apps::official::OfficialBots;
use yapp_server::authz;
use yapp_server::games::operator::{self, NoUse};
use yapp_server::seed;
use yapp_server::storage::ObjectStore;

const BOTS: &[OfficialBot] = &[PROBE];
/// A server that carries the probe and writes its key in `dir`.
fn with_bots(dir: &Path) -> Config {
    carrying(PROBE.manifest, Some(dir.join("key")))
}

fn carrying(manifest: &str, key_file: Option<PathBuf>) -> Config {
    Config {
        official_bots: OfficialBots {
            on: true,
            key_file,
            carried: OfficialBots::carrying([manifest]).unwrap(),
            pages: Vec::new(),
        },
        ..Config::default()
    }
}

fn start_key(dir: &Path) -> StartKey {
    serde_json::from_slice(&std::fs::read(dir.join("key")).unwrap()).unwrap()
}

/// What the bots' process does, by hand.
struct Process {
    http: reqwest::Client,
    start: StartKey,
}

impl Process {
    fn new(c: &Ctx, dir: &Path) -> Process {
        Process {
            http: c.http.clone(),
            start: start_key(dir),
        }
    }

    async fn list(&self, rev: Option<&str>) -> OfficialInstallationsResponse {
        let query = rev.map(|r| format!("?rev={r}")).unwrap_or_default();
        let url = format!("http://{}/v1/app/installations{query}", self.start.server);
        let r = self.http.get(url).bearer_auth(&self.start.key).send();
        let r = r.await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn token(&self, installation: InstallationId) -> Result<String, StatusCode> {
        let url = format!(
            "http://{}/v1/app/installations/{installation}/token",
            self.start.server
        );
        let r = self.http.post(url).bearer_auth(&self.start.key).send();
        let r = r.await.unwrap();
        match r.status() {
            StatusCode::OK => Ok(r.json::<BotTokenResponse>().await.unwrap().token),
            refused => Err(refused),
        }
    }
}

impl Ctx {
    async fn official(&self, token: &str) -> OfficialAppsResponse {
        self.get_ok(token, "/v1/apps/official").await
    }

    /// Add the probe to `ws_a` as `token`, as an admin does with one click.
    async fn add_probe(&self, token: &str) -> InstallAppResponse {
        let apps = self.official(token).await.apps;
        let version = apps[0].manifest["version"].as_str().unwrap().to_owned();
        let scopes = ["commands", "messages:write"];
        // No password: nobody is handed a token.
        let body = json!({ "app_id": apps[0].id, "version": version, "scopes": scopes });
        let path = format!("/v1/workspaces/{}/apps", self.s.ws_a);
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// Who was handed `bot`'s token.
    async fn held_by(&self, bot: UserId) -> Option<UserId> {
        let sql = "SELECT token_holder FROM app_installations WHERE bot_id = $1";
        let holder: Option<uuid::Uuid> = sqlx::query_scalar(sql)
            .bind(bot.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap();
        holder.map(UserId::from_uuid)
    }

    async fn working_apps(&self, token: &str) -> Vec<WorkspaceAppDto> {
        let path = format!("/v1/workspaces/{}/apps/summary", self.s.ws_a);
        self.get_ok::<WorkspaceAppsResponse>(token, &path)
            .await
            .apps
    }

    async fn get_ok<T: serde::de::DeserializeOwned>(&self, token: &str, path: &str) -> T {
        let r = self.http.get(self.url(path)).bearer_auth(token).send();
        let r = r.await.unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.json().await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_adds_an_official_app_and_nobody_sees_a_token(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;

    let offered = c.official(&alice).await;
    assert!(!offered.running, "no process yet");
    let probe: &AppDto = &offered.apps[0];
    assert_eq!(probe.manifest["id"], "yapp.probe");
    assert_eq!(probe.developer, None);
    assert!(c.official(&bob).await.apps.is_empty(), "a member adds none");

    let added = c.add_probe(&alice).await;
    assert_eq!(added.token, "");
    assert!(added.installation.official);
    let tokens: i64 = sqlx::query_scalar("SELECT count(*) FROM bot_tokens")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(tokens, 0);
    // Nor by asking for a new one.
    let id = added.installation.id;
    let r = c
        .post_json(
            &alice,
            &format!("/v1/installations/{id}/token"),
            &json!({ "proof": { "password": PW } }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    // Every member can tell it from another bot with its name.
    let poll = c.bot_app(&alice, "com.example.poll", &[], "").await;
    let apps = c.working_apps(&bob).await;
    let official = |bot| apps.iter().find(|a| a.bot.id == bot).unwrap().official;
    assert!(official(added.installation.bot.id));
    assert!(!official(poll.installation.bot.id));
    let path = format!("/v1/workspaces/{}/apps", c.s.ws_a);
    let here: ListInstallationsResponse = c.get_ok(&alice, &path).await;
    let which = |i: &InstallationDto| (i.app_id == poll.installation.app_id, i.official);
    let mut which: Vec<_> = here.installations.iter().map(which).collect();
    which.sort_unstable();
    assert_eq!(which, [(false, true), (true, false)]);
}

/// What it wrote stays, and so does who wrote it: members learn the bots of official apps
/// that are switched off or gone, and of no other app.
#[sqlx::test(migrations = "./migrations")]
async fn a_removed_official_bot_is_still_known_as_one(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let known = async |token: &str, ws| -> Vec<UserId> {
        let path = format!("/v1/workspaces/{ws}/apps/summary");
        let said: Value = c.get_ok(token, &path).await;
        let bots = said.get("official_bots").cloned().unwrap_or(json!([]));
        serde_json::from_value(bots).unwrap()
    };
    let remove = async |id: InstallationId| {
        let url = c.url(&format!("/v1/installations/{id}"));
        let r = c.http.delete(url).bearer_auth(&alice).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    };

    let first = c.add_probe(&alice).await.installation;
    let poll = c.bot_app(&alice, "com.example.poll", &[], "").await;
    assert_eq!(known(&bob, c.s.ws_a).await, [first.bot.id]);
    let r = c.act(&alice, first.id, "disable").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(known(&bob, c.s.ws_a).await, [first.bot.id], "switched off");
    // One added before the table was there, as the migration fills it in.
    sqlx::query("DELETE FROM official_bots")
        .execute(&c.pool)
        .await
        .unwrap();
    let migration = include_str!("../migrations/0074_official_bots.sql");
    let fill_in = &migration[migration.find("INSERT").unwrap()..];
    sqlx::raw_sql(fill_in).execute(&c.pool).await.unwrap();
    remove(first.id).await;
    remove(poll.installation.id).await;
    assert_eq!(known(&bob, c.s.ws_a).await, [first.bot.id], "gone");

    let again = c.add_probe(&alice).await.installation;
    assert_ne!(again.bot.id, first.bot.id);
    remove(again.id).await;
    let both = known(&bob, c.s.ws_a).await;
    assert_eq!(both, [again.bot.id, first.bot.id], "the newest first");
    let carol = c.login("carol").await;
    assert!(
        known(&carol, c.s.ws_b).await.is_empty(),
        "another workspace"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_key_opens_only_the_processs_own_door(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let id = c.add_probe(&alice).await.installation.id;
    let start = start_key(dir.path());
    assert!(start.server.ip().is_loopback());
    assert!(start.key.starts_with("yapp_k_") && start.key.len() > 40);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let file = std::fs::metadata(dir.path().join("key")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }

    // On the server's own address, where a proxy sends everyone, there's no such route,
    // key or not.
    let process = format!("http://{}", start.server);
    let list = "/v1/app/installations".to_owned();
    let token = format!("/v1/app/installations/{id}/token");
    for path in [&list, &token] {
        for request in [c.http.get(c.url(path)), c.http.post(c.url(path))] {
            let r = request.bearer_auth(&start.key).send().await.unwrap();
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
    // Nor does the key work as anything else there, or on its own listener.
    for base in [c.url(""), process.clone()] {
        let r = c.http.get(format!("{base}/v1/bot/me"));
        let r = r.bearer_auth(&start.key).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    let r = c.http.get(c.url("/v1/account")).bearer_auth(&start.key);
    assert_eq!(r.send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // And its own door takes nothing but the key.
    let made = Process::new(&c, dir.path()).token(id).await.unwrap();
    for wrong in [
        "",
        "yapp_k_",
        &alice,
        &made,
        &start.key[..start.key.len() - 1],
    ] {
        let r = c.http.get(format!("{process}{list}")).bearer_auth(wrong);
        assert_eq!(r.send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
        let r = c.http.post(format!("{process}{token}")).bearer_auth(wrong);
        assert_eq!(r.send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }
    let r = c.http.get(format!("{process}{list}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    // Nothing people use is there.
    let r = c.http.get(format!("{process}/v1/account"));
    let r = r.bearer_auth(&alice).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_key_gets_tokens_for_running_official_apps_alone(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let theirs = c.bot_app(&alice, "com.example.poll", &[], "").await;
    let process = Process::new(&c, dir.path());

    // Someone else's app is neither listed nor opened, and its token stays as it was.
    let empty = process.list(None).await;
    assert!(empty.installations.is_empty());
    let r = process.token(theirs.installation.id).await;
    assert_eq!(r, Err(StatusCode::NOT_FOUND));
    let r = process.token(InstallationId::new()).await;
    assert_eq!(r, Err(StatusCode::NOT_FOUND));
    assert_eq!(c.bot_me(&theirs.token).await.status(), StatusCode::OK);

    // Waiting for a change ends when there is one.
    let (added, listed) = tokio::join!(
        c.add_probe(&alice),
        tokio::time::timeout(PATIENCE, process.list(Some(&empty.rev)))
    );
    let (id, listed) = (added.installation.id, listed.unwrap());
    assert_eq!(listed.installations.len(), 1);
    assert_eq!(listed.installations[0].id, id);
    assert_eq!(listed.installations[0].app, "yapp.probe");
    assert!(c.official(&alice).await.running);

    // A new token ends the one before.
    let first = process.token(id).await.unwrap();
    assert_eq!(c.bot_me(&first).await.status(), StatusCode::OK);
    let second = process.token(id).await.unwrap();
    assert_eq!(c.bot_me(&first).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(c.bot_me(&second).await.status(), StatusCode::OK);

    // Disabled, or killed: no list, no new token, and the one it has is refused.
    c.act(&alice, id, "disable").await;
    assert!(process.list(None).await.installations.is_empty());
    assert_eq!(process.token(id).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(c.bot_me(&second).await.status(), StatusCode::FORBIDDEN);
    c.act(&alice, id, "enable").await;
    c.set_killed(&alice, added.installation.app_id, true).await;
    assert!(process.list(None).await.installations.is_empty());
    assert_eq!(process.token(id).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(c.bot_me(&second).await.status(), StatusCode::FORBIDDEN);
    assert!(c.official(&alice).await.apps.is_empty(), "not offered");
    c.set_killed(&alice, added.installation.app_id, false).await;

    // Uninstalled: gone.
    let third = process.token(id).await.unwrap();
    let r = c.http.delete(c.url(&format!("/v1/installations/{id}")));
    let r = r.bearer_auth(&alice).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.bot_me(&third).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(process.token(id).await, Err(StatusCode::NOT_FOUND));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_restart_ends_every_token_and_the_key_from_before(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool.clone(), with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let id = c.add_probe(&alice).await.installation.id;
    let theirs = c.bot_app(&alice, "com.example.poll", &[], "").await;
    let before = Process::new(&c, dir.path());
    let token = before.token(id).await.unwrap();

    let c = c.restarted(with_bots(dir.path())).await;
    assert_eq!(c.bot_me(&token).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(c.bot_me(&theirs.token).await.status(), StatusCode::OK);
    let now = Process::new(&c, dir.path());
    assert_ne!(before.start, now.start);
    let url = format!("http://{}/v1/app/installations", now.start.server);
    let r = c.http.get(url).bearer_auth(&before.start.key).send().await;
    assert_eq!(r.unwrap().status(), StatusCode::UNAUTHORIZED);
    let token = now.token(id).await.unwrap();
    assert_eq!(c.bot_me(&token).await.status(), StatusCode::OK);
}

/// As a server upgraded under its old unit file starts, and one told to leave them out.
#[sqlx::test(migrations = "./migrations")]
async fn without_a_key_file_or_switched_off_the_server_runs_without_them(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let added = c.add_probe(&alice).await;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'admin')")
        .bind(c.s.ws_b.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let process = Process::new(&c, dir.path());
    let token = process.token(added.installation.id).await.unwrap();

    let old_unit = carrying(PROBE.manifest, None);
    let mut off = with_bots(dir.path());
    off.official_bots.on = false;
    let no_folder = carrying(PROBE.manifest, Some(dir.path().join("missing/key")));
    let nothing_carried = Config::default();
    let mut c = c;
    for config in [old_unit, off, no_folder, nothing_carried] {
        std::fs::remove_file(dir.path().join("key")).ok();
        c = c.restarted(config).await;
        let alice = c.login("alice").await;
        let offered = c.official(&alice).await;
        assert!(!offered.running && offered.apps.is_empty());
        assert!(!dir.path().join("key").exists());
        assert_eq!(c.bot_me(&token).await.status(), StatusCode::UNAUTHORIZED);
        // It's still there, not at work, and nobody can add another.
        assert!(c.working_apps(&alice).await.is_empty());
        let r = c
            .install(&alice, c.s.ws_b, added.installation.app_id, "1.0.0", &[])
            .await;
        assert_eq!(error_code(r).await, "app_paused");
    }

    // Back again, what was added works as before, and admins can see what happened.
    let c = c.restarted(with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    assert_eq!(c.working_apps(&alice).await.len(), 1);
    let process = Process::new(&c, dir.path());
    assert!(process.token(added.installation.id).await.is_ok());
    let log = c.audit(&alice, c.s.ws_a).await;
    let count = |what| log.iter().filter(|(action, _)| *action == what).count();
    let changes = (
        count(AuditAction::AppPaused),
        count(AuditAction::AppResumed),
    );
    assert_eq!(changes, (1, 1));
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_server_with_them_lists_the_feature(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let lists = |features: Vec<String>| features.iter().any(|f| f == OFFICIAL_APPS);
    assert!(lists(c.features().await));
    let mut off = Config::default();
    off.official_bots.on = false;
    let c = c.restarted(off).await;
    assert!(!lists(c.features().await));
}

/// Two processes would take each other's tokens for ever; one that starts again waits
/// for nobody.
#[sqlx::test(migrations = "./migrations")]
async fn only_one_process_runs_the_bots(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let start = start_key(dir.path());
    let ask = |http: reqwest::Client, rev: String| {
        let url = format!("http://{}/v1/app/installations{rev}", start.server);
        let request = http.get(url).bearer_auth(&start.key);
        async move { request.send().await.unwrap() }
    };
    let list: OfficialInstallationsResponse = ask(c.http.clone(), String::new())
        .await
        .json()
        .await
        .unwrap();
    let waits = format!("?rev={}", list.rev);
    // It tries again when refused, as the process does. Dropping its request closes the
    // connection, as a process's end does.
    let first = tokio::spawn({
        let (http, start, waits) = (c.http.clone(), start_key(dir.path()), waits.clone());
        async move {
            loop {
                let url = format!("http://{}/v1/app/installations{waits}", start.server);
                let _ = http.get(url).bearer_auth(&start.key).send().await;
            }
        }
    });
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let until = |wanted: StatusCode| {
        let (http, ask) = (c.http.clone(), &ask);
        async move {
            loop {
                let r = ask(http.clone(), String::new()).await;
                if r.status() == wanted {
                    return r;
                }
                assert!(tokio::time::Instant::now() < deadline, "never {wanted}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    let refused = until(StatusCode::CONFLICT).await;
    assert_eq!(error_code(refused).await, "conflict");
    let r = ask(c.http.clone(), waits).await;
    assert_eq!(
        r.status(),
        StatusCode::CONFLICT,
        "nor may it wait beside it"
    );

    first.abort();
    until(StatusCode::OK).await;
}

/// The database's own rule, whatever the code does.
#[sqlx::test(migrations = "./migrations")]
async fn an_official_app_has_no_developer_and_no_webhook(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    c.bot_app(&alice, "com.example.poll", &[], "").await;
    let theirs = "WHERE manifest_id = 'com.example.poll'";
    let ours = "WHERE official";
    for (set, app) in [
        ("developer_id = (SELECT id FROM users LIMIT 1)", ours),
        ("webhook_url = 'https://example.com/hook'", ours),
        ("manifest_id = 'com.example.probe'", ours),
        ("official = false", ours),
        ("official = true", theirs),
        ("official = true, developer_id = NULL", theirs),
        ("developer_id = NULL", theirs),
    ] {
        let sql = sqlx::AssertSqlSafe(format!("UPDATE apps SET {set} {app}"));
        let e = sqlx::query(sql).execute(&c.pool).await.expect_err(set);
        let broken = e.as_database_error().unwrap().constraint();
        assert_eq!(broken, Some("apps_official_whole"), "{set}");
    }
}

/// An official app's next version reaches workspaces as any app's does.
/// Nobody holds an official app's token, so keeping out whoever added it leaves its bot
/// alone: also for one added before that was kept track of.
#[sqlx::test(migrations = "./migrations")]
async fn an_official_bot_isnt_kept_out_with_whoever_added_it(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let own = c.bot_app(&alice, "com.example.own", &["messages:write"], "");
    let own = own.await.installation.bot.id;
    for sql in [
        "UPDATE memberships SET role = 'admin' WHERE user_id = $1 AND workspace_id = $2",
        "INSERT INTO channel_bans (channel_id, user_id) \
         SELECT id, $1 FROM channels WHERE workspace_id = $2 AND kind = 'public'",
    ] {
        let done = sqlx::query(sql).bind(c.s.bob.as_uuid());
        let done = done.bind(c.s.ws_a.as_uuid()).execute(&c.pool);
        done.await.unwrap();
    }
    let probe = c.add_probe(&bob).await.installation.bot.id;
    let added = c.held_by(probe).await;
    // The migration's fill-in, run again on installs from before it.
    sqlx::query("UPDATE app_installations SET token_holder = NULL")
        .execute(&c.pool)
        .await
        .unwrap();
    let migration = include_str!("../migrations/0075_channel_bans.sql");
    let fill_in = &migration[migration.find("UPDATE app_installations").unwrap()..];
    let fill_in = &fill_in[..=fill_in.find(';').unwrap()];
    sqlx::raw_sql(fill_in).execute(&c.pool).await.unwrap();
    assert_eq!([added, c.held_by(probe).await], [None, None]);
    assert_eq!(c.held_by(own).await, Some(c.s.alice));
    let mut conn = c.pool.acquire().await.unwrap();
    for (who, reads) in [(probe, true), (c.s.bob, false)] {
        let may = authz::can_read(&mut conn, who, c.s.a_general).await;
        assert_eq!(may.unwrap(), reads);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_newer_server_brings_a_newer_version(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let key = || Some(dir.path().join("key"));
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    c.add_probe(&alice).await;
    let version = |c: &Ctx| {
        let pool = c.pool.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(
                "SELECT v.version, l.version FROM app_installations i \
                 JOIN app_versions v ON v.id = i.version_id \
                 CROSS JOIN LATERAL (SELECT version FROM app_versions x \
                     WHERE x.app_id = i.app_id ORDER BY ordinal DESC LIMIT 1) l",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let is = |a: &str, b: &str| (a.to_owned(), b.to_owned());

    let same_scopes = PROBE.manifest.replace("1.0.0", "1.1.0");
    let c = c.restarted(carrying(&same_scopes, key())).await;
    assert_eq!(version(&c).await, is("1.1.0", "1.1.0"));
    // More asked for: it waits for an admin.
    let more = PROBE
        .manifest
        .replace("1.0.0", "1.2.0")
        .replace(r#"["commands","#, r#"["members:read", "commands","#);
    let c = c.restarted(carrying(&more, key())).await;
    assert_eq!(version(&c).await, is("1.1.0", "1.2.0"));
    // An older server again: nothing goes back.
    let c = c.restarted(with_bots(dir.path())).await;
    assert_eq!(version(&c).await, is("1.1.0", "1.2.0"));
}

/// The versions the probe is registered at, and the last one's description.
async fn versions(c: &Ctx) -> (i64, String) {
    sqlx::query_as(
        "SELECT count(*) OVER (), v.manifest::jsonb ->> 'description' FROM app_versions v \
         JOIN apps a ON a.id = v.app_id WHERE a.official ORDER BY v.ordinal DESC LIMIT 1",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap()
}

/// Admins approved what a version said: a server that says something else must say so with
/// a new version.
#[sqlx::test(migrations = "./migrations")]
async fn a_manifest_changed_without_a_new_version_is_left_out(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let before = versions(&c).await;
    assert_eq!(before.0, 1);
    let quietly = PROBE.manifest.replace("Counts how", "Reads how");
    assert_ne!(quietly, PROBE.manifest);
    let c = c
        .restarted(carrying(&quietly, Some(dir.path().join("key"))))
        .await;
    assert_eq!(versions(&c).await, before);
}

/// Killed for what it did, it gets no new version meanwhile, as no app does.
#[sqlx::test(migrations = "./migrations")]
async fn a_killed_official_app_takes_no_new_version(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let kill = "UPDATE apps SET killed_at = now() WHERE official";
    sqlx::query(kill).execute(&c.pool).await.unwrap();
    let newer = || {
        let manifest = PROBE.manifest.replace("1.0.0", "1.1.0");
        carrying(&manifest, Some(dir.path().join("key")))
    };
    let c = c.restarted(newer()).await;
    assert_eq!(versions(&c).await.0, 1);
    let lift = "UPDATE apps SET killed_at = NULL WHERE official";
    sqlx::query(lift).execute(&c.pool).await.unwrap();
    let c = c.restarted(newer()).await;
    assert_eq!(versions(&c).await.0, 2, "once it's back");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_gets_an_official_id_or_name(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = || {
        let named = PROBE.manifest.replace("\"Probe\"", "\"Who's in?\"");
        carrying(&named, Some(dir.path().join("key")))
    };
    let c = Ctx::with_config(pool, config()).await;
    let bob = c.login("bob").await;
    let alice = c.login("alice").await;
    c.make_instance_admin("alice").await;
    let manifest = |id: &str, name: &str| {
        app_support::manifest_for(id, "1.0.0", &[], "").replace("\"Poll\"", &format!("{name:?}"))
    };
    let register = |token: String, id: &'static str, name: &'static str| {
        let (c, body) = (&c, json!({ "manifest": manifest(id, name) }));
        async move { c.post_json(&token, "/v1/apps", &body).await }
    };

    // The ids are for no one, instance admins included.
    for id in ["yapp.probe", "yapp.other"] {
        for token in [&alice, &bob] {
            let r = register(token.clone(), id, "Mine").await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{id}");
            assert_eq!(error_code(r).await, "invalid_manifest");
        }
    }
    // The names are for no one but them, and nothing that reads like one.
    for (id, name) in [
        ("bob.gather", "Who's in?"),
        ("bob.gather", "Whо’s 1n"),
        ("bob.whos-in", "Gather"),
        ("bob.probe", "Gather"),
    ] {
        let r = register(bob.clone(), id, name).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{id} {name}");
    }
    let r = register(bob.clone(), "bob.gather", "Gather").await;
    assert_eq!(r.status(), StatusCode::OK);
    let app: Value = r.json().await.unwrap();
    let path = format!("/v1/apps/{}/versions", app["app"]["id"].as_str().unwrap());
    let renamed = manifest("bob.gather", "Who's in").replace("1.0.0", "1.0.1");
    let r = c
        .post_json(&bob, &path, &json!({ "manifest": renamed }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "nor by a new version");
    // A webhook's posts say Bot as well.
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    for (name, status) in [
        ("Who's in?", StatusCode::BAD_REQUEST),
        ("𝐖𝐡𝐨'𝐬 𝐢𝐧?", StatusCode::BAD_REQUEST),
        ("GitHub", StatusCode::CREATED),
    ] {
        let r = c
            .post_json(
                &alice,
                &path,
                &json!({ "name": name, "channel_id": c.s.a_general, "proof": { "password": PW } }),
            )
            .await;
        assert_eq!(r.status(), status, "{name}");
    }
}

/// From before the ids were kept back: it stays someone's own, and never becomes ours.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_had_the_id_first_is_never_made_official(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let theirs = c.bot_app(&alice, "com.example.poll", &[], "").await;
    sqlx::query("UPDATE apps SET manifest_id = 'yapp.probe'")
        .execute(&c.pool)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let newer = PROBE.manifest.replace("1.0.0", "9.0.0");
    let c = c
        .restarted(carrying(&newer, Some(dir.path().join("key"))))
        .await;
    assert!(c.official(&alice).await.apps.is_empty());
    let versions: i64 = sqlx::query_scalar("SELECT count(*) FROM app_versions")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(versions, 1, "nor does it get our version");
    assert!(!c.working_apps(&alice).await[0].official);
    assert_eq!(c.bot_me(&theirs.token).await.status(), StatusCode::OK);
    let r = Process::new(&c, dir.path())
        .token(theirs.installation.id)
        .await;
    assert_eq!(r, Err(StatusCode::NOT_FOUND));
}

/// The real process against the real server: added, it answers; it outlives a restart of
/// the server, and what it kept does too.
#[sqlx::test(migrations = "./migrations")]
async fn the_bots_process_runs_an_added_bot_through_a_restart(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("key");
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    // Before the server: it waits for it.
    let process =
        tokio::spawn(async move { yapp_official_bots::run(BOTS, &key_file, options).await });
    let c = Ctx::with_config(pool, with_bots(dir.path())).await;
    let alice = c.login("alice").await;
    let id = c.add_probe(&alice).await.installation.id;
    let first = c.probe(&alice, id).await;
    assert!(c.official(&alice).await.running);

    // Disabled and enabled again: back by itself.
    c.act(&alice, id, "disable").await;
    c.act(&alice, id, "enable").await;
    let second = c.probe(&alice, id).await;
    assert!(second > first);

    let c = c.restarted(with_bots(dir.path())).await;
    assert!(c.probe(&alice, id).await > second);
    process.abort();
}

/// "Who's in?", whole: the real bot, in the real process, against the real server.
#[sqlx::test(migrations = "./migrations")]
async fn whos_in_gathers_people_through_a_restart_and_pings_only_those_in(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = || carrying(WHOS_IN.manifest, Some(dir.path().join("key")));
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    let run = || {
        let (key_file, options) = (dir.path().join("key"), options.clone());
        tokio::spawn(async move { yapp_official_bots::run(SHIPPED, &key_file, options).await })
    };
    let process = run();
    let c = Ctx::with_config(pool, config()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let dave = c.join("dave").await;
    let app = &c.official(&alice).await.apps[0];
    let scopes = ["commands", "messages:write"];
    let r = c.install(&alice, c.s.ws_a, app.id, "1.0.0", &scopes).await;
    let added: InstallAppResponse = r.json().await.unwrap();

    // Asked, once the bot is there: the text says it all without the card.
    let ask = json!({ "type": "command", "installation_id": added.installation.id,
        "name": "whosin", "text": "Rocket League in 3 hours 3" });
    let asking = "Who's in for Rocket League? 1 of 3 in · ";
    let card = c.interact_until(&alice, &ask, asking).await;
    let press = |answer: &str| json!({ "type": "button", "message_id": card, "custom_id": answer });
    let mark = async |text: &str| c.until(async || c.said(text).await).await;

    // Dave might, Bob is in; Dave can't cancel it.
    c.interact(&dave, &press("maybe")).await;
    c.interact(&dave, &press("cancel")).await;
    c.interact(&bob, &press("in")).await;
    assert_eq!(mark("Who's in for Rocket League? 2 of 3 in").await, card);

    // The process dies, and the server restarts.
    process.abort();
    let c = c.restarted(config()).await;
    let process = run();
    let mark = async |text: &str| c.until(async || c.said(text).await).await;
    let on = "It's on: Rocket League. 3 of 3 in";
    assert_eq!(c.interact_until(&dave, &press("in"), on).await, card);
    let on = mark("It's on: Rocket League, in 3 hours.").await;
    assert_ne!(on, card);
    // It needed all three, once each; the card named them all the while and needed nobody.
    for token in [&alice, &bob, &dave] {
        assert_eq!(c.needed_by(token).await, [on]);
    }

    // Bob leaves the workspace, and Alice calls it off: only Dave hears of it.
    let r = c
        .http
        .delete(c.url(&format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob)));
    let r = r.bearer_auth(&alice).send().await.unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    c.interact(&alice, &press("cancel")).await;
    let off = mark("Rocket League is cancelled.").await;
    assert_eq!(c.body(off).await, "Rocket League is cancelled.\n@dave");
    assert_eq!(c.needed_by(&dave).await, [off, on]);
    let kept = "SELECT count(*) FROM bot_storage WHERE key LIKE 'game:%'";
    c.until(async || {
        let left: i64 = sqlx::query_scalar(kept).fetch_one(&c.pool).await.unwrap();
        (left == 0).then_some(())
    })
    .await;
    process.abort();
}

/// Somebody at a chess board, as their page says and hears it.
struct AtTheBoard {
    seat: u8,
    ws: support::Ws,
    _gateway: support::Ws,
    /// All moves so far, and the last word about the game.
    moves: Vec<String>,
    game: Value,
}

impl AtTheBoard {
    async fn sits(c: &Ctx, token: &str, game: yapp_domain::GameId) -> AtTheBoard {
        let features = ["games.together.v1", "games.table.v1", "games.program.v1"];
        let gateway = c.gateway_with(token, &features).await;
        let sits = c.http.put(c.url("/v1/games/seat")).bearer_auth(token);
        let sits = sits.header(FEATURES_HEADER, features.join(","));
        let at = json!({ "channel_id": c.s.a_general, "game_id": game });
        let r = sits.json(&at).send().await.unwrap();
        let status = r.status();
        let said: Value = r.json().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{said}");
        let url = format!("ws://{}/v1/games/table", c.srv.addr);
        let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        let hello = json!({ "protocol": 1, "token": token, "table": said["seat"]["table"] });
        ws.send(Frame::text(hello.to_string())).await.unwrap();
        let mut sits = AtTheBoard {
            seat: 0,
            ws,
            _gateway: gateway,
            moves: Vec::new(),
            game: Value::Null,
        };
        sits.asks(json!("hi")).await;
        sits
    }

    async fn asks(&mut self, m: Value) {
        let says = format!(r#"{{"say":{{"to":"program","m":{m}}}}}"#);
        self.ws.send(Frame::text(says)).await.unwrap();
    }

    /// Until the game is as `is` says.
    async fn until(&mut self, what: &str, is: impl Fn(&AtTheBoard) -> bool) {
        let hears = async {
            while !is(self) {
                let next = self.ws.next().await.expect("it ended").unwrap();
                let text = match next {
                    Frame::Text(text) => text,
                    Frame::Close(why) => panic!("{what}: closed with {why:?}"),
                    _ => continue,
                };
                for line in text.lines() {
                    let line: Value = serde_json::from_str(line).unwrap();
                    if let Some(me) = line["here"]["me"].as_u64() {
                        self.seat = u8::try_from(me).unwrap();
                    }
                    let game = &line["say"]["m"]["game"];
                    if game.is_null() {
                        continue;
                    }
                    assert_eq!(line["say"]["from"], "program");
                    if let Some(all) = game["moves"].as_array() {
                        let all = all.iter().map(|m| m.as_str().unwrap().to_owned());
                        self.moves = all.collect();
                    } else if game["ply"].as_u64() > Some(self.moves.len() as u64) {
                        self.moves.push(game["said"].as_str().unwrap().to_owned());
                    }
                    self.game = game.clone();
                }
            }
        };
        if tokio::time::timeout(2 * PATIENCE, hears).await.is_err() {
            panic!("{what}: {:?} {}", self.moves, self.game);
        }
    }
}

/// White or Black plays `typed`, and both see it.
async fn both_see(two: &mut [AtTheBoard; 2], typed: &str) {
    let ply = two[0].moves.len();
    let turn = two[0].game["turn"].clone();
    let mover = two.iter_mut().find(|one| one.game["you"] == turn).unwrap();
    mover
        .asks(json!({ "move": { "typed": typed, "ply": ply } }))
        .await;
    for one in two {
        one.until(typed, |one| one.moves.len() == ply + 1).await;
        assert_eq!(one.moves[ply], typed);
    }
}

/// Chess, whole: the game approved, the bot added, two people who sit down in one community,
/// and a game that outlives the bot and the server, until it's mate.
#[sqlx::test(migrations = "./migrations")]
async fn a_game_of_chess_goes_on_through_restarts_of_the_bot_and_the_server(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = || carrying(CHESS.manifest, Some(dir.path().join("key")));
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    let run = || {
        let (key_file, options) = (dir.path().join("key"), options.clone());
        tokio::spawn(async move { yapp_official_bots::run(SHIPPED, &key_file, options).await })
    };
    let c = Ctx::with_config(pool, config()).await;
    let process = run();
    let objects = tempfile::tempdir().unwrap();
    let store = ObjectStore::local(objects.path());
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/chess");
    let added = operator::add(&c.pool, &store, &folder, NoUse::Refuse)
        .await
        .unwrap();
    assert_eq!(added.program, Some(("yapp.chess".to_owned(), None)));
    assert!(operator::describe_added(&added).contains("comes with this server"));
    // Another page can't use the same bot. The same one again is a new version.
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("index.html"), "<!doctype html>").unwrap();
    let note = "name = \"Chess 2\"\nmaker = \"Somebody\"\nversion = \"1\"\nlicence = \"MIT\"\napp = \"yapp.chess\"\n";
    std::fs::write(other.path().join(operator::NOTE), note).unwrap();
    let refused = operator::add(&c.pool, &store, other.path(), NoUse::Refuse)
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("already runs Chess"),
        "{refused:#}"
    );
    let again = operator::add(&c.pool, &store, &folder, NoUse::Refuse)
        .await
        .unwrap();
    assert!(again.instead_of.is_some());
    let game: uuid::Uuid = sqlx::query_scalar("SELECT id FROM games")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let game = yapp_domain::GameId::from_uuid(game);

    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.official(&alice).await.apps[0].id;
    let r = c.install(&alice, c.s.ws_a, app, "1.0.0", &["games"]).await;
    assert_eq!(r.status(), StatusCode::OK);
    for token in [&alice, &bob] {
        let known = format!("/v1/workspaces/{}/apps/{app}/player", c.s.ws_a);
        let yes = c.http.put(c.url(&known)).bearer_auth(token);
        let yes = yes.header(FEATURES_HEADER, "games.program.v1");
        assert_eq!(yes.send().await.unwrap().status(), StatusCode::OK);
    }
    // How many half moves the bot has kept: two letters each.
    let kept = async |c: &Ctx, plies: usize| {
        c.until(async || {
            let sql = "SELECT value::jsonb #>> '{games,0,game,moves}' FROM bot_storage \
                 WHERE key = 'chess:live'";
            let moves: Option<Option<String>> = sqlx::query_scalar(sql)
                .fetch_optional(&c.pool)
                .await
                .unwrap();
            (moves.flatten()?.len() == 2 * plies).then_some(())
        })
        .await;
    };

    let mut two = [
        AtTheBoard::sits(&c, &alice, game).await,
        AtTheBoard::sits(&c, &bob, game).await,
    ];
    for one in &mut two {
        one.until("a game", |one| !one.game.is_null()).await;
    }
    let names = [json!(["Guest 1", "Guest 2"]), json!(["Guest 2", "Guest 1"])];
    assert!(names.contains(&two[0].game["names"]), "{}", two[0].game);
    both_see(&mut two, "f3").await;
    both_see(&mut two, "e5").await;
    kept(&c, 2).await;

    // The bot's process dies. Whoever plays stays where they are.
    process.abort();
    let _ = process.await;
    let process = run();
    for one in &mut two {
        one.game = Value::Null;
        one.moves.clear();
        one.until("after the bot", |one| one.moves == ["f3", "e5"])
            .await;
    }
    both_see(&mut two, "g4").await;
    kept(&c, 3).await;

    // The server restarts: other tables, the same two.
    drop(two);
    let c = c.restarted(config()).await;
    let mut two = [
        AtTheBoard::sits(&c, &bob, game).await,
        AtTheBoard::sits(&c, &alice, game).await,
    ];
    for one in &mut two {
        one.until("after the server", |one| one.moves == ["f3", "e5", "g4"])
            .await;
    }
    both_see(&mut two, "Qh4#").await;
    for one in &mut two {
        one.until("mate", |one| one.game["end"]["why"] == "mate")
            .await;
    }
    process.abort();
}

/// "Game night", whole: a duel through a restart to the scores, and a quiz that says
/// nothing of its answers, by the real bot against the real server.
#[sqlx::test(migrations = "./migrations")]
async fn a_game_night_goes_on_through_a_restart_and_pings_nobody(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = || carrying(GAME_NIGHT.manifest, Some(dir.path().join("key")));
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    let run = || {
        let (key_file, options) = (dir.path().join("key"), options.clone());
        tokio::spawn(async move { yapp_official_bots::run(SHIPPED, &key_file, options).await })
    };
    let process = run();
    let c = Ctx::with_config(pool, config()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let app = &c.official(&alice).await.apps[0];
    let scopes = ["commands", "messages:write", "widgets"];
    let r = c.install(&alice, c.s.ws_a, app.id, "1.2.0", &scopes).await;
    let added: InstallAppResponse = r.json().await.unwrap();
    let command = |name: &str| {
        json!({ "type": "command", "name": name,
        "installation_id": added.installation.id })
    };

    let duel = c
        .interact_until(&alice, &command("duel"), "Alice is up for a duel")
        .await;
    let press = |id: &str| json!({ "type": "button", "message_id": duel, "custom_id": id });
    let mark = async |c: &Ctx, text: &str| c.until(async || c.said(text).await).await;
    c.interact(&bob, &press("join")).await;
    // Bob begins; he has four in the bottom row after seven moves.
    let moves = [0, 0, 1, 1, 2, 2, 3];
    let drop = |turn: usize| press(&format!("drop:{turn}-{}", moves[turn]));
    let players = |turn: usize| [("Bob", &bob), ("Alice", &alice)][turn % 2];
    let turn_of = |turn: usize| match turn {
        0 => "Bob 🔵 against Alice 🔶. Bob's turn.".to_owned(),
        _ => format!(
            "Bob 🔵 against Alice 🔶. {} played {}. {}'s turn.",
            players(turn - 1).0,
            moves[turn - 1] + 1,
            players(turn).0
        ),
    };
    for turn in 0..4 {
        assert_eq!(mark(&c, &turn_of(turn)).await, duel);
        c.interact(players(turn).1, &drop(turn)).await;
    }
    mark(&c, &turn_of(4)).await;

    // The process dies, and the server restarts.
    process.abort();
    let c = c.restarted(config()).await;
    let process = run();
    c.interact_until(&bob, &drop(4), &turn_of(5)).await;
    for turn in 5..7 {
        mark(&c, &turn_of(turn)).await;
        c.interact(players(turn).1, &drop(turn)).await;
    }
    let won = "Bob 🔵 against Alice 🔶. Bob wins in 7 moves.";
    assert_eq!(mark(&c, won).await, duel);

    let month = "'s scores in this channel: 1 person so far.";
    c.interact_until_there(&alice, &command("scores"), async || {
        let page = c.page().await;
        page.iter().any(|(_, b)| b.ends_with(month)).then_some(())
    })
    .await;

    // A quiz, started at once: the first question is there, and its answer isn't.
    c.interact(&alice, &command("quiz")).await;
    let quiz = mark(&c, "Alice starts a quiz").await;
    let start = json!({ "type": "button", "message_id": quiz, "custom_id": "start" });
    c.interact(&alice, &start).await;
    assert_eq!(mark(&c, "Question 1 of 5: ").await, quiz);
    assert!(!c.body(quiz).await.contains("It's **"));
    let pick = json!({ "type": "button", "message_id": quiz, "custom_id": "answer:1-0-2" });
    c.interact(&alice, &pick).await;
    c.until(async || c.body(quiz).await.contains("It's **").then_some(()))
        .await;

    for token in [&alice, &bob] {
        assert!(c.needed_by(token).await.is_empty(), "nobody is pinged");
    }
    process.abort();
}

/// Scores asks for more than the version before, so an admin says yes first. Until then the
/// bot goes on as it did.
#[sqlx::test(migrations = "./migrations")]
async fn game_nights_scores_come_once_an_admin_says_yes(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let key = || Some(dir.path().join("key"));
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    let run = || {
        let (key_file, options) = (dir.path().join("key"), options.clone());
        tokio::spawn(async move { yapp_official_bots::run(SHIPPED, &key_file, options).await })
    };
    let (before, _) = GAME_NIGHT.manifest.split_once("[[widgets]]").unwrap();
    let before = before
        .replace("version = \"1.2.0\"", "version = \"1.1.0\"")
        .replace(", \"widgets\"]", "]");
    let c = Ctx::with_config(pool, carrying(&before, key())).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = &c.official(&alice).await.apps[0];
    let scopes = ["commands", "messages:write"];
    let r = c.install(&alice, c.s.ws_a, app.id, "1.1.0", &scopes).await;
    let added: InstallAppResponse = r.json().await.unwrap();
    let id = added.installation.id;

    // The server is upgraded, and the bots with it.
    let c = c.restarted(carrying(GAME_NIGHT.manifest, key())).await;
    let process = run();
    let duel = json!({ "type": "command", "name": "duel", "installation_id": id });
    let first = c
        .interact_until(&alice, &duel, "Alice is up for a duel")
        .await;
    let cancel = json!({ "type": "button", "message_id": first, "custom_id": "cancel" });
    c.interact(&alice, &cancel).await;
    c.until(async || c.said("Alice's duel is off").await).await;
    let panels = format!("/v1/channels/{}/panels", c.s.a_general);
    let add = async |c: &Ctx, state: &str| {
        let body = json!({ "installation_id": id, "panel_id": "scores", "state": state });
        c.post_json(&alice, &panels, &body).await.status()
    };
    assert!(!add(&c, "shown").await.is_success(), "not approved yet");

    let scopes = ["commands", "messages:write", "widgets"];
    let r = c.approve(&alice, id, "1.2.0", &scopes).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(add(&c, "trying").await.is_success());
    let scores = format!("{panels}/{id}/scores");
    let page = async |token: &str| {
        c.until(async || match c.get_ok(token, &scores).await {
            PanelAnswer::Page { content, .. } => Some(content),
            _ => None,
        })
        .await
    };
    let again = json!({ "type": "widget_button", "installation_id": id,
        "widget_id": "scores", "custom_id": "play:quiz" });
    assert!(yapp_app_content::tree::has_button(
        &page(&alice).await,
        "play:quiz"
    ));

    let asks = |who: &str| format!("{who} starts a quiz");
    // Trying it, "Start a quiz" is only shown to her, and there's no game.
    let mut ws = c.gateway_with(&alice, &[PANELS]).await;
    c.interact(&alice, &again).await;
    let told = |f| match f {
        ServerFrame::EphemeralMessage(message) => Some(message.message.body),
        _ => None,
    };
    let told = next_matching(&mut ws, "a private answer", told).await;
    assert!(told.starts_with(&asks("Alice")), "{told}");
    assert_eq!(c.said(&asks("Alice")).await, None);

    // Shown to everyone, it takes Bob to the game he starts.
    let show = c.http.patch(c.url(&scores)).bearer_auth(&alice);
    let show = show.header(FEATURES_HEADER, PANELS);
    let r = show.json(&json!({ "state": "shown" })).send().await;
    assert_eq!(r.unwrap().status(), StatusCode::OK);
    page(&bob).await;
    let mut ws = c.gateway_with(&bob, &[PANELS]).await;
    c.interact(&bob, &again).await;
    let there = next_matching(&mut ws, "where to go", |f| match f {
        ServerFrame::InteractionAnswered { take_there, .. } => take_there,
        _ => None,
    })
    .await;
    assert_eq!(c.said(&asks("Bob")).await, Some(there));

    // Where only some roles may use commands, the button is no way around that.
    let carol = c.login("carol").await;
    yapp_server::testing::add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    let limited = "UPDATE channels SET limited = '{commands}'";
    sqlx::query(limited).execute(&c.pool).await.unwrap();
    let mut ws = c.gateway_with(&carol, &[PANELS]).await;
    c.interact(&carol, &again).await;
    let told = next_matching(&mut ws, "a private answer", |f| match f {
        ServerFrame::EphemeralMessage(message) => Some(message.message.body),
        _ => None,
    });
    assert_eq!(told.await, yapp_bot::interaction::PRIVATE_ONLY);
    assert_eq!(c.said(&asks("Carol")).await, None);
    process.abort();
}

/// Results of a daily puzzle, pasted as they are: one card for both, also with the bots
/// killed in between, and the name in them reaches nobody.
#[sqlx::test(migrations = "./migrations")]
async fn daily_results_share_a_card_through_a_restart_and_ping_nobody(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let options = yapp_official_bots::Options {
        min_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(500),
    };
    let run = || {
        let (key_file, options) = (dir.path().join("key"), options.clone());
        tokio::spawn(async move { yapp_official_bots::run(SHIPPED, &key_file, options).await })
    };
    let process = run();
    let config = carrying(GAME_NIGHT.manifest, Some(dir.path().join("key")));
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let app = &c.official(&alice).await.apps[0];
    let scopes = ["commands", "messages:write", "widgets"];
    let r = c.install(&alice, c.s.ws_a, app.id, "1.2.0", &scopes).await;
    let added: InstallAppResponse = r.json().await.unwrap();
    let daily = |text: &str| {
        json!({ "type": "command", "name": "daily", "text": text,
        "installation_id": added.installation.id })
    };

    let pasted = "Look!\n\n**@bob** Somegame 1,234 4/6*\n\n⬛🟨⬛⬛🟩\n🟩🟩🟩🟩🟩";
    let one = "bob Somegame 1234: 1 person so far, best 4/6.";
    let card = c.interact_until(&alice, &daily(pasted), one).await;

    process.abort();
    let process = run();
    let two = "bob Somegame 1234: 2 people so far, best 3/6.";
    let pasted = "@bob Somegame 1\u{202f}234 3/6\n🟨🟩";
    assert_eq!(c.interact_until(&bob, &daily(pasted), two).await, card);

    let list = "Daily scores in this channel: bob Somegame 1234.";
    c.interact_until(&bob, &daily(""), list).await;
    for token in [&alice, &bob] {
        assert!(c.needed_by(token).await.is_empty(), "nobody is pinged");
    }

    // A moderator deletes the card: the next puzzle doesn't bring the game back. However slow
    // the server is, no card comes before the bot knows; it may hide the game only after that.
    let ch = c.s.a_general;
    let url = c.url(&format!("/v1/channels/{ch}/messages/{card}"));
    let r = c.http.delete(url).bearer_auth(&alice).send().await.unwrap();
    assert!(r.status().is_success());
    let next = daily("@bob Somegame 1235 3/6");
    c.interact_until_there(&bob, &next, async || {
        let shelf: String = sqlx::query_scalar("SELECT value FROM bot_storage WHERE key = 'daily'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        (!shelf.contains("\"hidden\":null")).then_some(())
    })
    .await;
    assert_eq!(c.said("bob Somegame 1235").await, None);
    process.abort();
}

impl Ctx {
    /// A new member of `ws_a`.
    async fn join(&self, name: &str) -> String {
        let hash = yapp_server::auth::hash_password(PW).unwrap();
        let id = seed::insert_user(&self.pool, name, name, &hash)
            .await
            .unwrap();
        seed::add_member(&self.pool, self.s.ws_a, id, "member")
            .await
            .unwrap();
        self.login(name).await
    }

    async fn interact(&self, token: &str, body: &Value) {
        let path = format!("/v1/channels/{}/interactions", self.s.a_general);
        let r = self.post_json(token, &path, body).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED, "{body}");
    }

    /// The same, again each time the bot was too late (it isn't back yet), until a message
    /// starts with `text`.
    async fn interact_until(&self, token: &str, body: &Value, text: &str) -> MessageId {
        self.interact_until_there(token, body, async || self.said(text).await)
            .await
    }

    /// The same, until `look` finds something.
    async fn interact_until_there<T>(
        &self,
        token: &str,
        body: &Value,
        look: impl AsyncFn() -> Option<T>,
    ) -> T {
        for _ in 0..8 {
            self.interact(token, body).await;
            // What the bot has to answer, and a card's turn after it.
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Some(found) = look().await {
                    return found;
                }
            }
        }
        panic!("the bot never answered: {:?}", self.page().await);
    }

    /// Try until there's an answer.
    async fn until<T>(&self, look: impl AsyncFn() -> Option<T>) -> T {
        let give_up = tokio::time::Instant::now() + PATIENCE;
        while tokio::time::Instant::now() < give_up {
            if let Some(found) = look().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        panic!("it never came: {:?}", self.page().await);
    }

    async fn page(&self) -> Vec<(MessageId, String)> {
        let rows: Vec<(uuid::Uuid, String)> =
            sqlx::query_as("SELECT id, body FROM messages WHERE channel_id = $1 ORDER BY id")
                .bind(self.s.a_general.as_uuid())
                .fetch_all(&self.pool)
                .await
                .unwrap();
        let rows = rows.into_iter();
        rows.map(|(id, body)| (MessageId::from_uuid(id), body))
            .collect()
    }

    /// The one message that starts with `text`.
    async fn said(&self, text: &str) -> Option<MessageId> {
        let page = self.page().await;
        let found: Vec<_> = page.iter().filter(|(_, b)| b.starts_with(text)).collect();
        assert!(found.len() < 2, "twice: {found:?}");
        found.first().map(|(id, _)| *id)
    }

    async fn body(&self, message: MessageId) -> String {
        let page = self.page().await;
        page.into_iter().find(|(id, _)| *id == message).unwrap().1
    }

    /// The messages that need `token`'s person, newest first.
    async fn needed_by(&self, token: &str) -> Vec<MessageId> {
        let r = self.http.get(self.url("/v1/inbox")).bearer_auth(token);
        let r = r.header(FEATURES_HEADER, FEATURES.join(",")).send().await;
        let inbox: InboxResponse = r.unwrap().json().await.unwrap();
        inbox.items.iter().map(|i| i.message.id).collect()
    }
}

impl Ctx {
    /// Use `/probe` until the bot answers (it may not be back yet, and then the use is
    /// lost), and say how many uses it has counted.
    async fn probe(&self, token: &str, installation: InstallationId) -> u32 {
        let url = self.url(&format!("/v1/channels/{}/interactions", self.s.a_general));
        let before = self.counted(token).await;
        let give_up = tokio::time::Instant::now() + PATIENCE;
        while tokio::time::Instant::now() < give_up {
            let body =
                json!({ "type": "command", "installation_id": installation, "name": "probe" });
            let r = self.http.post(&url).bearer_auth(token).json(&body).send();
            assert_eq!(r.await.unwrap().status(), StatusCode::ACCEPTED);
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let now = self.counted(token).await;
                if now > before {
                    return now;
                }
            }
        }
        panic!("the bot never answered");
    }

    /// The most uses the bot has said it counted.
    async fn counted(&self, token: &str) -> u32 {
        let path = format!("/v1/channels/{}/messages?limit=50", self.s.a_general);
        let page: Value = self.get_ok(token, &path).await;
        let said = page["messages"].as_array().unwrap().iter();
        said.filter_map(|m| {
            m["body"]
                .as_str()?
                .strip_prefix("Used ")?
                .split(' ')
                .next()?
                .parse()
                .ok()
        })
        .max()
        .unwrap_or(0)
    }

    /// The server again, on the same database, started as `config` says.
    async fn restarted(self, config: Config) -> Ctx {
        self.0.srv.shutdown().await.unwrap();
        let state = AppState::with_config(self.0.pool.clone(), config);
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        Ctx(crate::shared::support::Ctx { srv, ..self.0 })
    }

    /// What the server's `ready` lists to an app that speaks everything.
    async fn features(&self) -> Vec<String> {
        let token = self.login("alice").await;
        let url = format!("ws://{}/v1/gateway", self.srv.addr);
        let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        let hello = ClientFrame::Hello(Hello {
            protocol: 1,
            token,
            features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
            resume: Default::default(),
            revisions: Default::default(),
        });
        ws.send(Frame::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
        next_matching(&mut ws, "ready", |f| match f {
            ServerFrame::Ready(ready) => Some(ready.features),
            _ => None,
        })
        .await
    }
}

/// At each start of their process, for one: whoever held the token before may have asked.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_token_ends_what_an_official_bot_asked(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let asks = true;
    let config = Config {
        asks,
        ..with_bots(dir.path())
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let probe = c.add_probe(&alice).await.installation;
    // None of ours asks yet, so this one is made by another bot, and then the probe's.
    let action = "[[actions]]\nid = \"order\"\ntitle = \"Send an order\"\n";
    let scopes = ["asks", "messages:write"];
    let shop = c.bot_app(&alice, "com.example.shop", &scopes, action).await;
    let words = json!({
        "client_ask_id": uuid::Uuid::now_v7(), "action": "order", "title": "Send this order?",
        "to": "the pottery", "exactly": { "type": "text", "text": "forty blue mugs" },
        "yes": "send it", "undo": { "can": "no" },
    });
    let path = format!("/v1/bot/channels/{}/asks", c.s.a_general);
    let r = c.post_json(&shop.token, &path, &words).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    sqlx::query("UPDATE app_asks SET app_id = $1, installation_id = $2")
        .bind(probe.app_id.as_uuid())
        .bind(probe.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let token = Process::new(&c, dir.path()).token(probe.id).await;
    assert!(token.is_ok(), "{token:?}");
    let state: String = sqlx::query_scalar("SELECT state FROM app_asks")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(state, "stopped");
}
