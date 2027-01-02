//! Make your own (docs/plans/2026-12-23-app-panels.md, section 7, threat T121): the server makes
//! an app with one panel and no more rights than it needs, and a code links the computer that
//! runs it. A code is a token by another door, so most of this is about who mustn't get one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelId, GameId, InstallationId, UserId};
use yapp_protocol::apps::{
    InstallAppResponse, InstallationDto, ListAppsResponse, ListInstallationsResponse,
    WorkspaceAppsResponse,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::{AppLinkDto, LinkCodeDto, MadePanelResponse, TradeCodeResponse};
use yapp_protocol::panels::{BotPanelsResponse, PanelState, PanelsResponse};
use yapp_server::app::Config;
use yapp_server::apps::developers;
use yapp_server::apps::limits::Budget;

/// Alice owns the workspace, bob is an admin there.
struct Making {
    c: Ctx,
    alice: String,
    bob: String,
}

impl Making {
    async fn new(pool: PgPool) -> Making {
        let config = Config {
            bot_limits: Budget {
                channel_writes_per_second: 100,
                ..Budget::default()
            },
            link_codes_per_ip: (1_000, Duration::from_secs(60)),
            changes: (1_000, Duration::from_secs(60)),
            ..Config::default()
        };
        Making::with(pool, config).await
    }

    async fn with(pool: PgPool, config: Config) -> Making {
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let m = Making { c, alice, bob };
        m.role(m.c.s.bob, "admin").await;
        m
    }

    async fn role(&self, user: UserId, role: &str) {
        self.sql(
            "UPDATE memberships SET role = $2 WHERE user_id = $1",
            user,
            role,
        )
        .await;
    }

    async fn sql(&self, sql: &'static str, user: UserId, word: &str) {
        let done = sqlx::query(sql).bind(user.as_uuid()).bind(word);
        done.execute(&self.c.pool).await.unwrap();
    }

    async fn make(&self, token: &str, channel: ChannelId, body: Value) -> Response {
        let mut body = body;
        body["proof"] = json!({ "password": support::PW });
        let path = format!("/v1/channels/{channel}/panels/make");
        self.c.post_json(token, &path, &body).await
    }

    /// `token`'s person makes Thursday in the general channel.
    async fn thursday(&self, token: &str) -> MadePanelResponse {
        let general = self.c.s.a_general;
        let r = self
            .make(token, general, json!({ "name": "Thursday" }))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
        r.json().await.unwrap()
    }

    async fn trade(&self, code: &str) -> Response {
        self.trade_as(code, "ADA-LAPTOP").await
    }

    async fn trade_as(&self, code: &str, computer: &str) -> Response {
        let body = json!({ "code": code, "computer": computer });
        let ask = self.c.http.post(self.c.url("/v1/app-links")).json(&body);
        ask.send().await.unwrap()
    }

    async fn traded(&self, code: &str) -> TradeCodeResponse {
        let r = self.trade(code).await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
        r.json().await.unwrap()
    }

    /// The code gives nothing, and says no more than any other that doesn't.
    async fn refused(&self, code: &str) {
        let r = self.trade(code).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let body: Value = r.json().await.unwrap();
        assert_eq!(
            body,
            json!({ "error": { "code": "not_found", "message":
                "this code doesn't work. It works once, for 10 minutes: get a new one in YAPP" } })
        );
    }

    async fn new_code(&self, token: &str, id: InstallationId) -> Response {
        let path = format!("/v1/installations/{id}/link");
        self.c
            .post_json(
                token,
                &path,
                &json!({ "proof": { "password": support::PW } }),
            )
            .await
    }

    async fn link(&self, token: &str, id: InstallationId) -> AppLinkDto {
        let path = format!("/v1/installations/{id}/link");
        self.c.get(token, &path).await.json().await.unwrap()
    }

    async fn uninstall(&self, token: &str, id: InstallationId) -> Response {
        let url = self.c.url(&format!("/v1/installations/{id}"));
        let ask = self.c.http.delete(url).bearer_auth(token);
        ask.send().await.unwrap()
    }

    /// `maker` shares `app`, and carol installs it in her workspace: her token, and where.
    async fn elsewhere(&self, maker: &str, app: &InstallationDto) -> (String, InstallationId) {
        let shared = json!({ "shared": true });
        let r = self.c.patch_app(maker, app.app_id, shared).await;
        assert_eq!(r.status(), StatusCode::OK);
        let carol = self.c.login("carol").await;
        let r = (self.c)
            .install(&carol, self.c.s.ws_b, app.app_id, "1.0.0", &["widgets"])
            .await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
        let there: InstallAppResponse = r.json().await.unwrap();
        (carol, there.installation.id)
    }

    /// `games` are what they were shown.
    async fn lets_run(&self, token: &str, id: InstallationId, games: &[GameId]) -> Response {
        let path = format!("/v1/installations/{id}/games");
        let shown = json!({ "games": games });
        self.c.post_json(token, &path, &shown).await
    }

    async fn let_write(&self, token: &str, id: InstallationId) -> Response {
        let path = format!("/v1/installations/{id}/writes");
        self.c.post_json(token, &path, &json!({})).await
    }
}

// ---- Making ----

#[sqlx::test(migrations = "./migrations")]
async fn a_name_and_a_channel_make_an_app_you_try(pool: PgPool) {
    let m = Making::new(pool).await;
    let r = m
        .make(&m.alice, m.c.s.a_general, json!({ "name": " Thursday " }))
        .await;
    let text = r.text().await.unwrap();
    for secret in ["yapp_b_", "yapp_whsec_", "manifest", "alice.thursday"] {
        assert!(!text.contains(secret), "{text}");
    }
    let made: MadePanelResponse = serde_json::from_str(&text).unwrap();

    let app = m.c.installation(&m.alice, made.installation_id).await;
    assert_eq!(app.made_by, Some(m.c.s.alice));
    assert_eq!(app.scopes, ["widgets"], "no more than it needs");
    assert_eq!(app.bot.display_name, "Thursday");
    assert_eq!(app.manifest["id"], "alice.thursday");

    let list = format!("/v1/channels/{}/panels", m.c.s.a_general);
    let hers: PanelsResponse = m.c.get(&m.alice, &list).await.json().await.unwrap();
    let panel = &hers.panels[0];
    assert_eq!(panel.panel_id, made.panel_id);
    assert_eq!(
        (panel.title.as_str(), panel.state),
        ("Thursday", PanelState::Trying)
    );

    // Everyone sees the app, and only its maker that it's theirs to start.
    let summary = format!("/v1/workspaces/{}/apps/summary", m.c.s.ws_a);
    for (token, yours) in [(&m.alice, true), (&m.bob, false)] {
        let apps: WorkspaceAppsResponse = m.c.get(token, &summary).await.json().await.unwrap();
        assert_eq!(apps.apps[0].made_by_you, yours);
    }

    let mine: ListAppsResponse = m.c.get(&m.alice, "/v1/apps").await.json().await.unwrap();
    assert_eq!(mine.apps.len(), 1, "one of the apps they may have");
    assert!(!mine.apps[0].shared);
}

/// "Print room" keeps the tab "Printers". Both are names people read, so both follow the rules.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_may_have_another_name_than_its_tab(pool: PgPool) {
    let m = Making::new(pool).await;
    let general = m.c.s.a_general;
    let r = m
        .make(
            &m.alice,
            general,
            json!({ "name": "Printers", "bot": " Print room " }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
    let list = format!("/v1/channels/{general}/panels");
    let hers: PanelsResponse = m.c.get(&m.alice, &list).await.json().await.unwrap();
    let panel = &hers.panels[0];
    assert_eq!(
        (panel.title.as_str(), panel.bot.display_name.as_str()),
        ("Printers", "Print room")
    );

    for (name, bot) in [
        ("Printers", "Official news"),
        ("Official news", "Print room"),
        ("Printers", " "),
        (" ", "Print room"),
    ] {
        let r = m
            .make(&m.alice, general, json!({ "name": name, "bot": bot }))
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name:?} by {bot:?}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn it_writes_in_the_chat_only_if_asked(pool: PgPool) {
    let m = Making::new(pool).await;
    let body = json!({ "name": "Scores", "writes": true });
    let r = m.make(&m.alice, m.c.s.a_general, body).await;
    let made: MadePanelResponse = r.json().await.unwrap();
    let app = m.c.installation(&m.alice, made.installation_id).await;
    assert_eq!(app.scopes, ["messages:write", "widgets"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_channel_lets_its_bot_in(pool: PgPool) {
    let m = Making::new(pool).await;
    let private = m.c.s.a_private;
    let r = m.make(&m.alice, private, json!({ "name": "Team" })).await;
    let made: MadePanelResponse = r.json().await.unwrap();
    let there = m.link(&m.alice, made.installation_id).await.panel.unwrap();
    assert_eq!(there.channel_id, private);
    let token = m.traded(&made.link.code).await.token;
    let bots: BotPanelsResponse = (m.c.get(&token, "/v1/bot/panels").await)
        .json()
        .await
        .unwrap();
    assert_eq!(bots.panels.len(), 1);
    assert_eq!(bots.panels[0].state, PanelState::Trying);

    // Bob manages everything here, but isn't in that channel.
    let r = m.make(&m.bob, private, json!({ "name": "Team" })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_makes_nothing(pool: PgPool) {
    let m = Making::new(pool).await;
    let carol = m.c.login("carol").await;
    let general = m.c.s.a_general;
    let thursday = || json!({ "name": "Thursday" });

    let r = m.make(&carol, general, thursday()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    m.role(m.c.s.bob, "member").await;
    let r = m.make(&m.bob, general, thursday()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    m.role(m.c.s.bob, "admin").await;
    let bar = "UPDATE users SET apps_barred_at = $2::timestamptz WHERE id = $1";
    m.sql(bar, m.c.s.bob, "2026-12-25").await;
    let r = m.make(&m.bob, general, thursday()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    for (name, why) in [
        ("  ", "give it a name"),
        ("Official news", "for YAPP's own"),
        ("Chat", "pick another name"),
    ] {
        let r = m.make(&m.alice, general, json!({ "name": name })).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name}");
        let said = r.text().await.unwrap();
        assert!(said.contains(why), "{said}");
    }

    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM apps) + (SELECT count(*) FROM users WHERE kind = 'bot')",
    )
    .fetch_one(&m.c.pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "nothing half made");
}

/// Two at once: both are made, each under an id of its own.
#[sqlx::test(migrations = "./migrations")]
async fn two_by_one_name_at_once_are_two_apps(pool: PgPool) {
    let m = Making::new(pool).await;
    let sql = "SELECT 1 FROM workspaces WHERE id = ANY($1) FOR UPDATE";
    let held = m.c.hold(sql, &[m.c.s.ws_a.as_uuid()]).await;
    let one = m.thursday(&m.alice);
    let (one, other) =
        m.c.one_behind_the_other(held, one, m.thursday(&m.alice))
            .await;
    assert_ne!(one.installation_id, other.installation_id);
    let id = async |made: &MadePanelResponse| {
        let app = m.c.installation(&m.alice, made.installation_id).await;
        app.manifest["id"].as_str().unwrap().to_owned()
    };
    let mut ids = [id(&one).await, id(&other).await];
    ids.sort();
    assert_eq!(ids, ["alice.thursday", "alice.thursday-2"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_that_starts_no_id_gets_one_too(pool: PgPool) {
    let m = Making::new(pool).await;
    m.sql(
        "UPDATE users SET username = $2 WHERE id = $1",
        m.c.s.alice,
        "ada_l",
    )
    .await;
    let made = m.thursday(&m.alice).await;
    let app = m.c.installation(&m.alice, made.installation_id).await;
    let id = app.manifest["id"].as_str().unwrap();
    assert!(id.starts_with("made-") && id.ends_with(".thursday"), "{id}");
}

#[sqlx::test(migrations = "./migrations")]
async fn it_counts_as_one_of_their_apps(pool: PgPool) {
    let m = Making::new(pool).await;
    for channel in 0..developers::MAX_APPS {
        let ws = m.c.s.ws_a;
        let name = format!("more-{channel}");
        let there = yapp_server::testing::insert_channel(&m.c.pool, ws, &name, "public").await;
        let r = m.make(&m.alice, there, json!({ "name": "One more" })).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
    let r = m
        .make(&m.alice, m.c.s.a_general, json!({ "name": "One more" }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(r.text().await.unwrap().contains("at most 5 apps"));
}

/// Nobody else has it any more, so it's gone, and there's room for another.
#[sqlx::test(migrations = "./migrations")]
async fn uninstalled_everywhere_its_gone_and_makes_room(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let app = m.c.installation(&m.alice, made.installation_id).await;
    let carol = m.elsewhere(&m.alice, &app).await;
    let left = async || {
        let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM apps WHERE made");
        left.fetch_one(&m.c.pool).await.unwrap()
    };
    let r = m.uninstall(&m.bob, made.installation_id).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(left().await, 1, "the other workspace has it");
    let r = m.uninstall(&m.bob, carol.1).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(left().await, 1);
    let r = m.uninstall(&carol.0, carol.1).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(left().await, 0);
}

/// An app someone wrote themselves stays theirs, installed or not.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_with_a_manifest_of_its_own_stays(pool: PgPool) {
    let m = Making::new(pool).await;
    let app = m.c.registered(&m.alice).await.app.id;
    let there =
        m.c.installed(&m.alice, m.c.s.ws_a, app)
            .await
            .installation
            .id;
    let r = m.uninstall(&m.alice, there).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let mine: ListAppsResponse = m.c.get(&m.alice, "/v1/apps").await.json().await.unwrap();
    assert!(mine.apps.iter().any(|a| a.id == app));
}

/// Every name in another alphabet is the same few letters in an id and a username.
#[sqlx::test(migrations = "./migrations")]
async fn when_the_numbered_names_are_taken_there_is_another(pool: PgPool) {
    let m = Making::new(pool).await;
    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, kind) \
         SELECT gen_random_uuid(), 'thursday-bot' || CASE n WHEN 1 THEN '' ELSE '-' || n END, \
         'Thursday', '!', 'bot' FROM generate_series(1, 200) n",
    )
    .execute(&m.c.pool)
    .await
    .unwrap();
    let made = m.thursday(&m.alice).await;
    let app = m.c.installation(&m.alice, made.installation_id).await;
    assert!(
        app.bot.username.starts_with("thursday-bot-"),
        "{}",
        app.bot.username
    );
}

/// One waits for the other, and neither for ever: a code is for the person and then the app,
/// and what's done to an app is written down with who did it.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_code_and_switching_it_off_at_once_both_happen(pool: PgPool) {
    let m = Making::new(pool).await;
    let id = m.thursday(&m.alice).await.installation_id;
    let sql = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = m.c.hold(sql, &[id.as_uuid()]).await;
    let off = m.c.act(&m.alice, id, "disable");
    let code = m.new_code(&m.alice, id);
    let (off, code) = m.c.one_behind_the_other(held, off, code).await;
    assert_eq!(off.status(), StatusCode::OK);
    assert_eq!(code.status(), StatusCode::OK);
}

// ---- Linking a computer ----

#[sqlx::test(migrations = "./migrations")]
async fn a_code_works_once_and_says_whose_computer(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let waits = m.link(&m.alice, made.installation_id).await;
    assert_eq!(waits.code_runs_out_at, Some(made.link.runs_out_at));
    assert_eq!(waits.computer, None);

    let typed = made.link.code.to_lowercase().replace('-', " ");
    let got = m.traded(&typed).await;
    assert_eq!(got.installation_id, made.installation_id);
    assert_eq!((got.name.as_str(), got.maker), ("Thursday", m.c.s.alice));
    assert_eq!(m.c.bot_me(&got.token).await.status(), StatusCode::OK);

    let link = m.link(&m.alice, made.installation_id).await;
    assert_eq!(link.code_runs_out_at, None);
    let computer = link.computer.unwrap();
    assert_eq!(
        (computer.name.as_str(), computer.sent_a_page),
        ("ADA-LAPTOP", false)
    );
    let general = m.c.s.a_general;
    let path = format!("/v1/bot/channels/{general}/panels/{}", made.panel_id);
    let page = json!({ "content": [{ "type": "text", "text": "Hi" }] });
    let put = m.c.http.put(m.c.url(&path)).bearer_auth(&got.token);
    let sent = put.json(&page).send().await.unwrap();
    assert_eq!(sent.status(), StatusCode::OK);
    let link = m.link(&m.alice, made.installation_id).await;
    assert!(link.computer.unwrap().sent_a_page);

    // As from a shell's history.
    m.refused(&made.link.code).await;
    assert_eq!(m.c.bot_me(&got.token).await.status(), StatusCode::OK);
}

/// Whoever linked a computer and then said no to the bot there.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_gives_up_its_own_token(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let id = made.installation_id;
    let first = m.traded(&made.link.code).await.token;
    let give_up = async |token: String| {
        let ask = m.c.http.delete(m.c.url("/v1/bot/token"));
        ask.bearer_auth(token).send().await.unwrap().status()
    };
    // A person's session is no bot's token, and stays.
    assert_eq!(give_up(m.alice.clone()).await, StatusCode::UNAUTHORIZED);

    assert_eq!(give_up(first.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(m.c.bot_me(&first).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(m.link(&m.alice, id).await.computer, None);
    let log = m.c.audit(&m.alice, m.c.s.ws_a).await;
    let ended = (AuditAction::AppTokenEnded, "Thursday".to_owned());
    assert_eq!(log.iter().filter(|line| **line == ended).count(), 1);

    // It's only the token: linked anew it works, and the old one ends nothing any more.
    let code: LinkCodeDto = m.new_code(&m.alice, id).await.json().await.unwrap();
    let second = m.traded(&code.code).await.token;
    assert_eq!(give_up(first).await, StatusCode::UNAUTHORIZED);
    assert_eq!(m.c.bot_me(&second).await.status(), StatusCode::OK);
    assert!(m.link(&m.alice, id).await.computer.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn of_two_computers_with_one_code_only_one_is_linked(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let sql = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = m.c.hold(sql, &[made.installation_id.as_uuid()]).await;
    let code = &made.link.code;
    let another = m.trade_as(code, "ANOTHER");
    let (first, second) = m.c.one_behind_the_other(held, m.trade(code), another).await;
    let answers = [first.status(), second.status()];
    assert_eq!(answers, [StatusCode::OK, StatusCode::NOT_FOUND]);
    let link = m.link(&m.alice, made.installation_id).await;
    assert_eq!(link.computer.unwrap().name, "ADA-LAPTOP");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_code_ends_the_last_and_moves_it(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let old = m.traded(&made.link.code).await.token;
    let one: LinkCodeDto = (m.new_code(&m.alice, made.installation_id).await)
        .json()
        .await
        .unwrap();
    let two: LinkCodeDto = (m.new_code(&m.alice, made.installation_id).await)
        .json()
        .await
        .unwrap();
    m.refused(&one.code).await;
    assert_eq!(
        m.c.bot_me(&old).await.status(),
        StatusCode::OK,
        "goes on until it's used"
    );
    let new = m.trade_as(&two.code, "ADA-DESKTOP").await;
    assert_eq!(new.status(), StatusCode::OK);
    assert_eq!(m.c.bot_me(&old).await.status(), StatusCode::UNAUTHORIZED);
    let link = m.link(&m.alice, made.installation_id).await;
    assert_eq!(link.computer.unwrap().name, "ADA-DESKTOP");
}

#[sqlx::test(migrations = "./migrations")]
async fn no_code_that_gives_nothing_says_why(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.bob).await;
    let code = &made.link.code;
    m.refused("K7QM-4M2B").await;
    m.refused("nothing like one").await;
    m.refused("").await;

    // An admin no more between making it and using it.
    m.role(m.c.s.bob, "member").await;
    m.refused(code).await;
    m.role(m.c.s.bob, "admin").await;
    let bar = "UPDATE users SET apps_barred_at = $2::timestamptz WHERE id = $1";
    m.sql(bar, m.c.s.bob, "2026-12-25").await;
    m.refused(code).await;
    sqlx::query("UPDATE users SET apps_barred_at = NULL")
        .execute(&m.c.pool)
        .await
        .unwrap();
    // The bot was let into a channel bob can't read.
    let app = m.c.installation(&m.alice, made.installation_id).await;
    let private = m.c.s.a_private;
    yapp_server::testing::add_channel_member(&m.c.pool, private, app.bot.id).await;
    m.refused(code).await;
    sqlx::query("DELETE FROM channel_members WHERE user_id = $1")
        .bind(app.bot.id.as_uuid())
        .execute(&m.c.pool)
        .await
        .unwrap();
    // Run out.
    sqlx::query("UPDATE app_link_codes SET runs_out_at = now()")
        .execute(&m.c.pool)
        .await
        .unwrap();
    m.refused(code).await;
    let waits = m.link(&m.bob, made.installation_id).await;
    assert_eq!((waits.code_runs_out_at, waits.computer), (None, None));

    // None of it was used up by being refused.
    sqlx::query("UPDATE app_link_codes SET runs_out_at = now() + interval '1 minute'")
        .execute(&m.c.pool)
        .await
        .unwrap();
    m.traded(code).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_its_maker_links_it_and_sees_the_computer(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.bob).await;
    m.traded(&made.link.code).await;
    let id = made.installation_id;
    // Alice owns the workspace, and may give the bot a new token as ever.
    let r = m.new_code(&m.alice, id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let path = format!("/v1/installations/{id}/link");
    let r = m.c.get(&m.alice, &path).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    for path in ["audit", "apps", "apps/summary"] {
        let door = format!("/v1/workspaces/{}/{path}", m.c.s.ws_a);
        let text = m.c.get(&m.alice, &door).await.text().await.unwrap();
        assert!(text.contains("Thursday"), "{path}: {text}");
        assert!(!text.contains("ADA-LAPTOP"), "{path}: {text}");
    }
    let log = m.c.audit(&m.alice, m.c.s.ws_a).await;
    assert_eq!(log[0], (AuditAction::AppLinked, "Thursday".to_owned()));

    // Someone else has the token now: the computer isn't linked, and an open code is over.
    let code: LinkCodeDto = m.new_code(&m.bob, id).await.json().await.unwrap();
    let r = m.c.act(&m.alice, id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    let link = m.link(&m.bob, id).await;
    assert_eq!((link.computer, link.code_runs_out_at), (None, None));
    m.refused(&code.code).await;
}

/// An app someone registered with a manifest has a token of the usual kind.
#[sqlx::test(migrations = "./migrations")]
async fn only_an_app_the_server_made_has_codes(pool: PgPool) {
    let m = Making::new(pool).await;
    let app = (m.c)
        .bot_app(&m.alice, "com.example.own", &["widgets"], "")
        .await;
    let id = app.installation.id;
    assert_eq!(app.installation.made_by, None);
    let r = m.new_code(&m.alice, id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = m.let_write(&m.alice, id).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_computers_name_is_one_short_line(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let code = &made.link.code;
    for computer in ["", "  ", "A\nB", "A\u{202e}B", &"a".repeat(41)] {
        let r = m.trade_as(code, computer).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{computer:?}");
    }
    assert_eq!(
        m.trade_as(code, &"å".repeat(40)).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn guessing_and_asking_have_an_end(pool: PgPool) {
    let config = Config {
        link_codes_per_ip: (3, Duration::from_secs(600)),
        login_attempts: (1000, Duration::from_secs(60)),
        ..Config::default()
    };
    let m = Making::with(pool, config).await;
    let made = m.thursday(&m.alice).await;
    for _ in 0..3 {
        m.refused("K7QM-4M2B").await;
    }
    let r = m.trade(&made.link.code).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "right or wrong");
    assert!(r.headers().contains_key("retry-after"));

    for _ in 1..developers::LINK_CODES_PER_DAY {
        let r = m.new_code(&m.alice, made.installation_id).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
    let r = m.new_code(&m.alice, made.installation_id).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_copy_of_the_database_holds_no_code(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let kept: Vec<u8> = sqlx::query_scalar("SELECT code_hash FROM app_link_codes")
        .fetch_one(&m.c.pool)
        .await
        .unwrap();
    use sha2::Digest as _;
    let plain = made.link.code.replace('-', "");
    for guess in [plain.as_str(), &made.link.code] {
        assert_ne!(kept, sha2::Sha256::digest(guess).to_vec());
    }
}

// ---- Writing in the chat, later ----

#[sqlx::test(migrations = "./migrations")]
async fn whoever_manages_apps_can_let_it_write_later(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.bob).await;
    let id = made.installation_id;
    let token = m.traded(&made.link.code).await.token;
    let post = async || {
        let id = yapp_domain::ClientMessageId::new();
        let body = json!({ "client_message_id": id, "body": "Mira is in" });
        let path = format!("/v1/bot/channels/{}/messages", m.c.s.a_general);
        m.c.post_json(&token, &path, &body).await
    };
    let r = post().await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");

    let carol = m.c.login("carol").await;
    assert_eq!(
        m.let_write(&carol, id).await.status(),
        StatusCode::NOT_FOUND
    );
    let r = m.let_write(&m.alice, id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let app: InstallationDto = r.json().await.unwrap();
    assert_eq!(app.scopes, ["messages:write", "widgets"]);
    assert_eq!((app.version.as_str(), app.pending_upgrade), ("1.1.0", None));
    assert_eq!(
        post().await.status(),
        StatusCode::CREATED,
        "with the token it has"
    );

    // Asked again, nothing changes.
    let r = m.let_write(&m.bob, id).await;
    let app: InstallationDto = r.json().await.unwrap();
    assert_eq!(app.version, "1.1.0");
    let log = m.c.audit(&m.alice, m.c.s.ws_a).await;
    let upgrades = log.iter().filter(|(action, _)| {
        matches!(
            action,
            AuditAction::AppUpgraded
                | AuditAction::AppUpgradeRequested
                | AuditAction::AppUpgradeApproved
        )
    });
    assert_eq!(upgrades.count(), 1);
}

/// Which app is a game's program is for whoever runs the server to say, and what that app may do
/// for whoever manages apps here.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_manages_apps_can_let_it_run_the_game_that_names_it(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.bob).await;
    let id = made.installation_id;
    let r = m.lets_run(&m.alice, id, &[]).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "no game names it");
    let app = m.c.installation(&m.alice, id).await;
    assert!(app.games.is_empty());

    let pong = m.c.names(app.app_id, "Pong").await;
    let lantern = m.c.names(app.app_id, "Lantern").await;
    let both = [pong, lantern];
    let app = m.c.installation(&m.alice, id).await;
    let games: Vec<&str> = app.games.iter().map(|game| game.name.as_str()).collect();
    assert_eq!(games, ["Lantern", "Pong"]);
    assert_eq!(app.scopes, ["widgets"], "being named gives it nothing");

    let carol = m.c.login("carol").await;
    assert_eq!(
        m.lets_run(&carol, id, &both).await.status(),
        StatusCode::NOT_FOUND
    );
    m.role(m.c.s.bob, "member").await;
    let r = m.lets_run(&m.bob, id, &both).await;
    assert_eq!(
        r.status(),
        StatusCode::FORBIDDEN,
        "its maker, who manages nothing"
    );
    let r = m.lets_run(&m.alice, id, &both).await;
    assert_eq!(r.status(), StatusCode::OK);
    let app: InstallationDto = r.json().await.unwrap();
    assert_eq!(app.scopes, ["games", "widgets"]);
    assert_eq!((app.version.as_str(), app.pending_upgrade), ("1.1.0", None));
}

/// The card was read with Lantern, and a second game names the app before the press.
#[sqlx::test(migrations = "./migrations")]
async fn a_yes_counts_only_for_the_games_that_were_shown(pool: PgPool) {
    let m = Making::new(pool).await;
    let id = m.thursday(&m.alice).await.installation_id;
    let app = m.c.installation(&m.alice, id).await.app_id;
    let lantern = m.c.names(app, "Lantern").await;
    let pong = m.c.names(app, "Pong").await;
    for shown in [
        &[lantern][..],
        &[],
        &[lantern, lantern],
        &[lantern, pong, GameId::new()],
    ] {
        let r = m.lets_run(&m.alice, id, shown).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(r.text().await.unwrap().contains("look again at which"));
    }
    assert_eq!(m.c.installation(&m.alice, id).await.scopes, ["widgets"]);
    let r = m.lets_run(&m.alice, id, &[pong, lantern]).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// What it asks for is asked of everyone who has it, so that's for whoever made it.
#[sqlx::test(migrations = "./migrations")]
async fn elsewhere_nobody_changes_someone_elses_app(pool: PgPool) {
    let m = Making::new(pool).await;
    let made = m.thursday(&m.alice).await;
    let app = m.c.installation(&m.alice, made.installation_id).await;
    let game = m.c.names(app.app_id, "Lantern").await;
    let (carol, there) = m.elsewhere(&m.alice, &app).await;
    for (who, id) in [(&carol, there), (&m.bob, made.installation_id)] {
        let r = m.let_write(who, id).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(r.text().await.unwrap().contains("only whoever made it"));
        let r = m.lets_run(who, id, &[game]).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(r.text().await.unwrap().contains("only whoever made it"));
    }
    let r = m.let_write(&m.alice, made.installation_id).await;
    let app: InstallationDto = r.json().await.unwrap();
    assert_eq!(app.version, "1.1.0");
    let list: ListInstallationsResponse = (m.c)
        .get(&carol, &format!("/v1/workspaces/{}/apps", m.c.s.ws_b))
        .await
        .json()
        .await
        .unwrap();
    let theirs = &list.installations[0];
    assert_eq!(theirs.version, "1.0.0");
    assert!(theirs.pending_upgrade.is_some(), "someone there decides");
}
