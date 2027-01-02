//! Lines that come live, from the client to a real server (`lines.live.v1`): they come while a
//! sheet is followed, those who watch see each other, and whoever loses it has nothing left.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, PW, back_online, cut_off, eventually, http};
use yapp_client_core::live_lines::{FollowState, Following, LinesPlace, LiveRow};
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientHandle, ConnectionState};

const T: Duration = support::PATIENCE;

/// #general with a panel that has a live sheet; alice looks after it, bob reads it.
struct Room {
    env: Env,
    alice: String,
    bot: String,
    log: LinesPlace,
}

async fn asks(env: &Env, token: &str, how: Method, path: &str, body: Value) -> (StatusCode, Value) {
    let ask = http().request(how, format!("http://{}{path}", env.addr));
    let r = ask.bearer_auth(token).json(&body).send().await.unwrap();
    (r.status(), r.json().await.unwrap_or(Value::Null))
}

async fn done(env: &Env, token: &str, how: Method, path: &str, body: Value) -> Value {
    let (status, answer) = asks(env, token, how, path, body).await;
    assert!(status.is_success(), "{path}: {status} {answer}");
    answer
}

impl Room {
    async fn new(pool: PgPool) -> Room {
        let env = Env::new(pool).await;
        sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
            .execute(&env.pool)
            .await
            .unwrap();
        let login = json!({ "username": "alice", "password": PW });
        let login = done(&env, "", Method::POST, "/v1/sessions", login).await;
        let alice = login["token"].as_str().unwrap().to_owned();
        let manifest = "manifest = 1\nid = \"com.example.game\"\nname = \"Game night\"\n\
                        version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"widgets\"]\n\
                        [[widgets]]\nid = \"server\"\nslot = \"channel.panel\"\n\
                        title = \"Server\"\n";
        let app = json!({ "manifest": manifest });
        let app = done(&env, &alice, Method::POST, "/v1/apps", app).await;
        let install = json!({
            "app_id": app["app"]["id"], "version": "1.0.0", "scopes": ["widgets"], "proof": { "password": support::PW }
        });
        let path = format!("/v1/workspaces/{}/apps", env.s.ws_a);
        let installed = done(&env, &alice, Method::POST, &path, install).await;
        let bot = installed["token"].as_str().unwrap().to_owned();
        let channel = env.s.a_general;
        let owner = env.client("alice").await;
        online(&owner).await;
        let could = owner.available_panels(channel).await.unwrap();
        let panel = PanelKey {
            installation: could.panels[0].installation_id,
            panel: "server".into(),
        };
        owner.try_panel(channel, &panel).await.unwrap();
        owner.show_panel(channel, &panel).await.unwrap();
        owner.shutdown().await;
        let log = LinesPlace {
            channel,
            panel,
            sheet: "log".into(),
        };
        let room = Room {
            env,
            alice,
            bot,
            log,
        };
        room.shows(&["log"]).await;
        room
    }

    fn of_the_bot(&self) -> String {
        format!("/v1/bot/channels/{}/panels/server", self.log.channel)
    }

    /// The panel's page has these live sheets.
    async fn shows(&self, sheets: &[&str]) {
        let live = |id: &&str| json!({ "id": id, "title": "Game log", "live": true });
        let sheets: Vec<Value> = sheets.iter().map(live).collect();
        let page = json!({ "content": [{ "type": "lines", "sheets": sheets }] });
        // It may change a page every other second, and asking too soon counts too.
        let path = self.of_the_bot();
        let put = async || asks(&self.env, &self.bot, Method::PUT, &path, page.clone()).await;
        let (mut status, _) = put().await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            (status, _) = put().await;
        }
        assert!(status.is_success(), "{status}");
    }

    async fn writes(&self, body: Value) -> StatusCode {
        let path = format!("{}/lines/log", self.of_the_bot());
        let (status, _) = asks(&self.env, &self.bot, Method::POST, &path, body).await;
        status
    }

    async fn wrote(&self, body: Value) {
        // It may send twice a second.
        let sent = || async {
            let status = self.writes(body.clone()).await;
            assert!(status.is_success() || status == StatusCode::TOO_MANY_REQUESTS);
            status.is_success()
        };
        assert!(eventually(T, sent).await);
    }

    /// Alice opens the log to everyone, or closes it.
    async fn opens(&self, everyone: bool) {
        let LinesPlace { channel, panel, .. } = &self.log;
        let at = panel.installation;
        let path = format!("/v1/channels/{channel}/panels/{at}/server/lines/log");
        let ask = http()
            .put(format!("http://{}{path}", self.env.addr))
            .header(yapp_protocol::version::FEATURES_HEADER, "lines.live.v1")
            .bearer_auth(&self.alice)
            .json(&json!({ "everyone": everyone }));
        let status = ask.send().await.unwrap().status();
        assert!(status.is_success(), "{status}");
    }
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn rows(log: &Following) -> Vec<String> {
    let rows = log.now().rows.into_iter();
    rows.map(|row| match row {
        LiveRow::Line(line) => line.words(),
        LiveRow::Skipped(n) => format!("·{n}"),
    })
    .collect()
}

async fn goes(log: &Following, state: FollowState) {
    let came = eventually(T, || async { log.now().state == state }).await;
    assert!(came, "never {state:?}: {:?}", log.now().state);
}

async fn reads(log: &Following, lines: &[&str]) {
    let came = eventually(T, || async { rows(log) == lines }).await;
    assert!(came, "never {lines:?}: {:?}", rows(log));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn lines_come_while_a_sheet_is_followed_and_those_who_watch_are_named(pool: PgPool) {
    let room = Room::new(pool).await;
    let owner = room.env.client("alice").await;
    let bob = room.env.client("bob").await;
    online(&owner).await;
    online(&bob).await;
    let line = |words: &str| json!({ "lines": [words] });
    assert_eq!(
        room.writes(line("x")).await,
        StatusCode::CONFLICT,
        "nobody looks"
    );

    let hers = owner.follow_lines(room.log.clone());
    let his = bob.follow_lines(room.log.clone());
    goes(&hers, FollowState::Live).await;
    goes(&his, FollowState::NotForYou).await;
    room.wrote(json!({ "start": true, "lines": ["one", "two"] }))
        .await;
    room.wrote(json!({ "skipped": 40, "lines": ["three"] }))
        .await;
    reads(&hers, &["one", "two", "·40", "three"]).await;
    assert_eq!(hers.now().watching, [owner.user_id()]);
    assert!(rows(&his).is_empty() && his.now().watching.is_empty());

    // She opens it: what was there stays hers, what comes is for both.
    let now = owner.open_lines(&room.log, true).await.unwrap();
    assert_eq!(now.open_sheets, ["log"]);
    goes(&his, FollowState::Live).await;
    room.wrote(line("four")).await;
    reads(&his, &["four"]).await;
    reads(&hers, &["one", "two", "·40", "three", "four"]).await;
    let both = |log: &Following| log.now().watching.len() == 2;
    assert!(eventually(T, || async { both(&hers) && both(&his) }).await);

    // Closed: nothing is left with him.
    owner.open_lines(&room.log, false).await.unwrap();
    goes(&his, FollowState::NotForYou).await;
    assert!(rows(&his).is_empty() && his.now().watching.is_empty());
    assert!(eventually(T, || async { hers.now().watching.len() == 1 }).await);
    assert!(bob.open_lines(&room.log, true).await.is_err());

    // The last one turns away: the bot hears it at once.
    drop(hers);
    let nobody = || async { room.writes(line("five")).await == StatusCode::CONFLICT };
    assert!(eventually(T, nobody).await);
}

/// Another part of the app that shows the same sheet isn't cut off as one lets go, nor is who
/// turns back at once.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turning_away_and_back_goes_on(pool: PgPool) {
    let room = Room::new(pool).await;
    let owner = room.env.client("alice").await;
    online(&owner).await;
    let (one, two) = (
        owner.follow_lines(room.log.clone()),
        owner.follow_lines(room.log.clone()),
    );
    goes(&one, FollowState::Live).await;
    goes(&two, FollowState::Live).await;
    drop(one);
    room.wrote(json!({ "start": true, "lines": ["one"] })).await;
    reads(&two, &["one"]).await;
    drop(two);
    let back = owner.follow_lines(room.log.clone());
    reads(&back, &["one"]).await;
    room.wrote(json!({ "lines": ["two"] })).await;
    reads(&back, &["one", "two"]).await;
}

/// What came while the connection was gone is fetched, and only that is new.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_lost_connection_catches_up(pool: PgPool) {
    let room = Room::new(pool).await;
    let proxy = support::proxy::FaultProxy::start(room.env.addr).await;
    let owner = room.env.client_via(&proxy, "alice").await;
    online(&owner).await;
    let log = owner.follow_lines(room.log.clone());
    goes(&log, FollowState::Live).await;
    room.wrote(json!({ "start": true, "lines": ["one"] })).await;
    reads(&log, &["one"]).await;
    let run = log.now().run;

    cut_off(&proxy, &owner).await;
    goes(&log, FollowState::Asking).await;
    assert_eq!(rows(&log), ["one"], "still there to read");
    room.wrote(json!({ "lines": ["two", "three"] })).await;
    proxy.set_accepting(true);
    back_online(&[&owner]).await;
    reads(&log, &["one", "two", "three"]).await;
    goes(&log, FollowState::Live).await;
    assert_eq!(log.now().run, run);
}

/// Bob is thrown out of the community: it ends before the next line. The sheet going does too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_ends_when_access_does(pool: PgPool) {
    let room = Room::new(pool).await;
    room.opens(true).await;
    let (owner, bob) = (room.env.client("alice").await, room.env.client("bob").await);
    online(&owner).await;
    online(&bob).await;
    let his = bob.follow_lines(room.log.clone());
    let hers = owner.follow_lines(room.log.clone());
    goes(&his, FollowState::Live).await;
    goes(&hers, FollowState::Live).await;
    room.wrote(json!({ "start": true, "lines": ["one"] })).await;
    reads(&his, &["one"]).await;
    let path = format!(
        "/v1/workspaces/{}/members/{}",
        room.env.s.ws_a,
        bob.user_id()
    );
    done(&room.env, &room.alice, Method::DELETE, &path, Value::Null).await;
    room.wrote(json!({ "lines": ["for those still here"] }))
        .await;
    reads(&hers, &["one", "for those still here"]).await;
    goes(&his, FollowState::Gone).await;
    assert!(rows(&his).is_empty() && his.now().watching.is_empty());

    room.shows(&["other"]).await;
    goes(&hers, FollowState::Gone).await;
    assert!(rows(&hers).is_empty());
}

/// A bot may call a sheet `..`. That's one of its own names, never a way to the panel itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sheets_name_is_never_a_way_elsewhere(pool: PgPool) {
    let room = Room::new(pool).await;
    room.shows(&["a/../..", "log"]).await;
    let owner = room.env.client("alice").await;
    online(&owner).await;
    let at = |sheet: &str| LinesPlace {
        sheet: sheet.into(),
        ..room.log.clone()
    };
    let odd = owner.follow_lines(at("a/../.."));
    goes(&odd, FollowState::Live).await;
    let up = owner.follow_lines(at(".."));
    goes(&up, FollowState::Gone).await;
    drop((odd, up));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(owner.panels(room.log.channel).await.unwrap().len(), 1);
}
