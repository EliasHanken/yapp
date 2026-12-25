//! Panels on the server (`panels.v1`, docs/plans/2026-12-23-app-panels.md): who may add, try,
//! show and take one out; who sees its page and may press its buttons; and what a bot may
//! send, and how often. Each route is asked by someone who must be refused.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/hooks.rs"]
mod hooks;
mod lines;
mod live;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use bot_ws::{ack, event, gateway};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code, next_matching};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::apps::{BotSelfDto, InstallAppResponse};
use yapp_protocol::events::Event;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, ErrorBody, MessageDto};
use yapp_protocol::interactions::{BotAnswerResponse, InteractResponse, InteractionAction};
use yapp_protocol::panels::*;
use yapp_protocol::widgets::WidgetsResponse;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;
use yapp_server::testing::{add_channel_member, insert_channel};

const SCOPES: [&str; 1] = ["widgets"];
const TWO: &str = "[[widgets]]\nid = \"scores\"\nslot = \"channel.panel\"\ntitle = \"Scores\"\n\
                   [[widgets]]\nid = \"poll\"\nslot = \"channel.details\"\ntitle = \"Poll\"\n";

fn quick() -> Config {
    Config {
        delivery: DeliveryConfig {
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
        bot_limits: Budget {
            writes_per_minute: 10_000,
            reads_per_minute: 10_000,
            channel_writes_per_second: 10_000,
            panel_requests_per_minute: 10_000,
            panel_changes_per_minute: 10_000,
            panel_change_every: Duration::ZERO,
            lines_per_second: 10_000,
            sheet_lines_per_second: 10_000,
            ..Budget::default()
        },
        panel_told_every: Duration::ZERO,
        ..Config::default()
    }
}

fn page() -> Value {
    json!({ "content": [
        { "type": "heading", "text": "This month" },
        { "type": "rows", "rows": [
            { "id": "ada", "title": "Ada", "value": "14",
              "button": { "custom_id": "cheer", "label": "Cheer" } },
            { "id": "bo", "title": "Bo", "value": "9" }
        ] },
        { "type": "button", "custom_id": "again", "label": "Play again" }
    ] })
}

fn saying(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

/// A workspace with an app that has a panel, `scores`, and a widget, `poll`.
struct Game {
    c: Ctx,
    /// The workspace's owner.
    alice: String,
    /// A member.
    bob: String,
    app: InstallAppResponse,
}

impl Game {
    async fn new(pool: PgPool) -> Game {
        Game::with(pool, quick()).await
    }

    /// Its bot may post, too.
    async fn posting(pool: PgPool) -> Game {
        let c = Ctx::with_config(pool, quick()).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let scopes = ["widgets", "messages:write"];
        let app = c.bot_app(&alice, "com.example.game", &scopes, TWO).await;
        Game { c, alice, bob, app }
    }

    async fn with(pool: PgPool, config: Config) -> Game {
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let app = c.bot_app(&alice, "com.example.game", &SCOPES, TWO).await;
        Game { c, alice, bob, app }
    }

    /// Where it is for people, in the general channel; and `rest` after it.
    fn path(&self, rest: &str) -> String {
        self.path_in(self.c.s.a_general, rest)
    }

    fn path_in(&self, channel: ChannelId, rest: &str) -> String {
        let app = self.app.installation.id;
        format!("/v1/channels/{channel}/panels/{app}/scores{rest}")
    }

    async fn ask(&self, token: &str, method: Method, path: &str, body: Option<Value>) -> Response {
        let ask = self.c.http.request(method, self.c.url(path));
        let ask = ask.bearer_auth(token);
        let ask = match body {
            Some(body) => ask.json(&body),
            None => ask,
        };
        ask.send().await.unwrap()
    }

    async fn add_in(&self, token: &str, channel: ChannelId, panel: &str, state: &str) -> Response {
        let body = json!({ "installation_id": self.app.installation.id, "panel_id": panel,
                           "state": state });
        let path = format!("/v1/channels/{channel}/panels");
        self.ask(token, Method::POST, &path, Some(body)).await
    }

    /// Alice puts it in the general channel.
    async fn added(&self, state: &str) -> PanelDto {
        let r = self
            .add_in(&self.alice, self.c.s.a_general, "scores", state)
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn show(&self, token: &str) -> Response {
        let body = json!({ "state": "shown" });
        self.ask(token, Method::PATCH, &self.path(""), Some(body))
            .await
    }

    async fn remove(&self, token: &str) -> StatusCode {
        self.ask(token, Method::DELETE, &self.path(""), None)
            .await
            .status()
    }

    async fn list(&self, token: &str) -> Vec<PanelDto> {
        let path = format!("/v1/channels/{}/panels", self.c.s.a_general);
        let r = self.c.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<PanelsResponse>().await.unwrap().panels
    }

    async fn look(&self, token: &str) -> StatusCode {
        self.c.get(token, &self.path("")).await.status()
    }

    async fn page(&self, token: &str, rest: &str) -> PanelAnswer {
        let r = self.c.get(token, &self.path(rest)).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    fn bot_path(&self, channel: ChannelId, panel: &str) -> String {
        format!("/v1/bot/channels/{channel}/panels/{panel}")
    }

    async fn send(&self, page: &Value) -> Response {
        let path = self.bot_path(self.c.s.a_general, "scores");
        self.ask(&self.app.token, Method::PUT, &path, Some(page.clone()))
            .await
    }

    async fn sent(&self, page: &Value) -> SetPanelResponse {
        let r = self.send(page).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn clear(&self) -> Response {
        let path = self.bot_path(self.c.s.a_general, "scores");
        self.ask(&self.app.token, Method::DELETE, &path, None).await
    }

    async fn bots_list(&self) -> Vec<BotPanelDto> {
        let r = self.c.get(&self.app.token, "/v1/bot/panels").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<BotPanelsResponse>().await.unwrap().panels
    }

    async fn press(&self, token: &str, custom_id: &str, row: Option<&str>) -> Response {
        let mut body = json!({ "type": "widget_button", "custom_id": custom_id,
            "installation_id": self.app.installation.id, "widget_id": "scores" });
        if let Some(row) = row {
            body["row"] = row.into();
        }
        let path = format!("/v1/channels/{}/interactions", self.c.s.a_general);
        self.c.post_json(token, &path, &body).await
    }

    async fn answer(&self, press: Response, body: Value) -> Response {
        assert_eq!(press.status(), StatusCode::ACCEPTED);
        let id = press
            .json::<InteractResponse>()
            .await
            .unwrap()
            .interaction_id;
        let path = format!("/v1/bot/interactions/{id}/answer");
        self.c.post_json(&self.app.token, &path, &body).await
    }

    /// Its bot can't read the general channel any more.
    async fn keep_the_bot_out(&self) {
        self.keep_out(self.app.installation.bot.id).await;
    }

    /// `who` can't read the general channel any more, and nothing told anyone.
    async fn keep_out(&self, who: UserId) {
        sqlx::query("INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)")
            .bind(self.c.s.a_general.as_uuid())
            .bind(who.as_uuid())
            .execute(&self.c.pool)
            .await
            .unwrap();
    }

    /// Another version of the app, with these `widgets`, approved at once.
    async fn upgrade(&self, version: &str, widgets: &str) {
        let toml = app_support::manifest_for("com.example.game", version, &SCOPES, widgets);
        let r = (self.c)
            .upload(&self.alice, self.app.installation.app_id, &toml)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
    }
}

fn rev(answer: &PanelAnswer) -> u64 {
    match answer {
        PanelAnswer::Page { rev, .. }
        | PanelAnswer::Unchanged { rev, .. }
        | PanelAnswer::Nothing { rev } => *rev,
        PanelAnswer::Unknown => panic!("an answer we know"),
    }
}

// ---- From adding it to taking it out ----

#[sqlx::test(migrations = "./migrations")]
async fn a_panel_is_added_filled_read_and_taken_out(pool: PgPool) {
    let g = Game::new(pool).await;
    assert!(g.list(&g.bob).await.is_empty());
    assert_eq!(g.send(&page()).await.status(), StatusCode::NOT_FOUND);

    let added = g.added("shown").await;
    assert_eq!(
        (added.title.as_str(), added.state, added.why),
        ("Scores", PanelState::Shown, None)
    );
    assert_eq!(added.added_by, Some(g.c.s.alice));
    assert_eq!(g.list(&g.bob).await, std::slice::from_ref(&added));
    assert_eq!(
        g.page(&g.bob, "").await,
        PanelAnswer::Nothing { rev: added.rev }
    );
    let bots = g.bots_list().await;
    assert_eq!(bots.len(), 1);
    assert_eq!(
        (bots[0].channel_id, bots[0].panel_id.as_str(), bots[0].rev),
        (g.c.s.a_general, "scores", added.rev)
    );

    let sent = g.sent(&page()).await;
    assert!(sent.changed && sent.rev > added.rev && sent.mended.is_empty());
    let PanelAnswer::Page { rev, content, .. } = g.page(&g.bob, "").await else {
        panic!("a page")
    };
    assert_eq!((rev, content.len()), (sent.rev, 3));
    assert!(matches!(
        g.page(&g.bob, &format!("?rev={rev}")).await,
        PanelAnswer::Unchanged { rev: same, .. } if same == rev
    ));
    assert!(matches!(
        g.page(&g.bob, &format!("?rev={}", rev - 1)).await,
        PanelAnswer::Page { .. }
    ));
    let r = g.c.get(&g.bob, &g.path("?rev=old")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    assert_eq!(g.remove(&g.alice).await, StatusCode::NO_CONTENT);
    assert!(g.list(&g.alice).await.is_empty());
    assert_eq!(g.look(&g.bob).await, StatusCode::NOT_FOUND);
    assert_eq!(g.remove(&g.alice).await, StatusCode::NOT_FOUND);
    assert_eq!(g.send(&page()).await.status(), StatusCode::NOT_FOUND);
    assert!(g.bots_list().await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn words_are_mended_and_a_page_that_cant_be_shown_says_why(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let sent = g
        .sent(&json!({ "content": [{ "type": "heading", "text": "Thurs\u{200b}day" }] }))
        .await;
    assert_eq!(sent.mended[0].at, "content[0].text");

    let r = g
        .send(&json!({ "content": [
            { "type": "table" },
            { "type": "rows", "rows": [{ "id": "a", "title": "A", "colour": "good" }] }
        ] }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let told = r.json::<ErrorBody>().await.unwrap().error;
    assert_eq!(told.message, "2 things on this page need a change");
    let places: Vec<&str> = told.problems.iter().map(|p| p.at.as_str()).collect();
    assert_eq!(places, ["content[0].type", "content[1].rows[0].colour"]);
    assert_eq!(told.problems[1].fix, "Did you mean `tone`?");
    // What was there stays.
    assert_eq!(rev(&g.page(&g.bob, "").await), sent.rev);
    // Not even JSON.
    let path = g.bot_path(g.c.s.a_general, "scores");
    let r = (g.c.http.put(g.c.url(&path)).bearer_auth(&g.app.token))
        .header("content-type", "application/json")
        .body("{ content")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// The same page again is noted, not a change; and a `rev` is never seen twice.
#[sqlx::test(migrations = "./migrations")]
async fn the_same_page_is_no_change_and_no_rev_comes_back(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut seen = vec![g.added("shown").await.rev];
    seen.push(g.sent(&page()).await.rev);
    let again = g.sent(&page()).await;
    assert!(!again.changed);
    assert_eq!(Some(&again.rev), seen.last());
    // It's the page that counts, not how it was written.
    let mut spaced = page();
    spaced["content"][0]["text"] = json!("  This month ");
    assert!(!g.sent(&spaced).await.changed);

    let cleared: ClearPanelResponse = g.clear().await.json().await.unwrap();
    assert_eq!(
        g.page(&g.bob, "").await,
        PanelAnswer::Nothing { rev: cleared.rev }
    );
    assert_eq!(g.list(&g.bob).await.len(), 1, "the tab stays");
    let nothing: ClearPanelResponse = g.clear().await.json().await.unwrap();
    assert_eq!(nothing.rev, cleared.rev, "nothing to clear");
    seen.push(cleared.rev);
    seen.push(g.sent(&page()).await.rev);
    g.remove(&g.alice).await;
    seen.push(g.added("shown").await.rev);
    assert!(seen.is_sorted_by(|a, b| a < b), "{seen:?}");
}

/// `sent_at` is written every ten seconds at most, and when `fresh_for` changes.
#[sqlx::test(migrations = "./migrations")]
async fn the_same_page_is_noted_now_and_then(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let ago = async |seconds: i32| {
        sqlx::query("UPDATE app_panels SET sent_at = now() - make_interval(secs => $1)")
            .bind(f64::from(seconds))
            .execute(&g.c.pool)
            .await
            .unwrap();
    };
    let age = async || {
        sqlx::query_scalar::<_, f64>(
            "SELECT extract(epoch FROM now() - sent_at)::float8 FROM app_panels",
        )
        .fetch_one(&g.c.pool)
        .await
        .unwrap()
    };
    ago(5).await;
    g.sent(&page()).await;
    assert!(age().await >= 5.0);
    let mut fresh = page();
    fresh["fresh_for"] = json!(180);
    assert!(!g.sent(&fresh).await.changed);
    assert!(age().await < 5.0);
    ago(11).await;
    g.sent(&fresh).await;
    assert!(age().await < 5.0);
}

// ---- Who may ----

/// Every route, by those who must be refused.
#[sqlx::test(migrations = "./migrations")]
async fn each_route_refuses_those_it_isnt_for(pool: PgPool) {
    let g = Game::new(pool).await;
    let carol = g.c.login("carol").await;
    g.added("shown").await;
    g.sent(&page()).await;
    let general = g.c.s.a_general;
    let list = format!("/v1/channels/{general}/panels");
    let add = json!({ "installation_id": g.app.installation.id, "panel_id": "scores",
                      "state": "shown" });
    let shown = json!({ "state": "shown" });
    // Carol isn't in the workspace; Bob reads the channel and manages nothing.
    let no = StatusCode::NOT_FOUND;
    let not_his = StatusCode::FORBIDDEN;
    let fine = StatusCode::OK;
    for (method, path, body, carols, bobs) in [
        (Method::GET, list.clone(), None, no, fine),
        (Method::GET, format!("{list}/available"), None, no, not_his),
        (Method::POST, list.clone(), Some(add), no, not_his),
        (Method::GET, g.path(""), None, no, fine),
        (Method::PATCH, g.path(""), Some(shown), no, not_his),
        (Method::DELETE, g.path(""), None, no, not_his),
    ] {
        for (who, token, expected) in [("carol", &carol, carols), ("bob", &g.bob, bobs)] {
            let r = g.ask(token, method.clone(), &path, body.clone()).await;
            assert_eq!(r.status(), expected, "{who}: {method} {path}");
        }
        // A bot's token isn't a person's.
        let r = g
            .ask(&g.app.token, method.clone(), &path, body.clone())
            .await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "bot: {method} {path}");
    }
    let press = g.press(&carol, "again", None).await;
    assert_eq!(press.status(), StatusCode::NOT_FOUND);

    // Another app's bot, a person, and a bot without the scope.
    let other = (g.c)
        .bot_app(&g.alice, "com.example.other", &SCOPES, TWO)
        .await;
    let plain = (g.c)
        .bot_app(&g.alice, "com.example.plain", &["messages:write"], "")
        .await;
    let path = g.bot_path(general, "scores");
    for (method, body) in [(Method::PUT, Some(page())), (Method::DELETE, None)] {
        for (token, expected) in [
            (&other.token, StatusCode::NOT_FOUND),
            (&g.alice, StatusCode::UNAUTHORIZED),
            (&plain.token, StatusCode::FORBIDDEN),
        ] {
            let r = g.ask(token, method.clone(), &path, body.clone()).await;
            assert_eq!(r.status(), expected, "{method}");
        }
    }
    let r = g.c.get(&plain.token, "/v1/bot/panels").await;
    assert_eq!(error_code(r).await, "missing_scope");
    let r = g.c.get(&other.token, "/v1/bot/panels").await;
    assert!(
        (r.json::<BotPanelsResponse>().await.unwrap().panels).is_empty(),
        "only its own"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_trial_is_seen_by_the_one_trying(pool: PgPool) {
    let g = Game::new(pool).await;
    let (_, cleo) = g.c.joined("cleo", g.c.s.ws_a, "admin").await;
    assert_eq!(g.added("trying").await.state, PanelState::Trying);
    g.sent(&page()).await;

    assert!(matches!(
        g.page(&g.alice, "").await,
        PanelAnswer::Page { .. }
    ));
    let pressed = g.press(&g.alice, "again", None).await;
    assert_eq!(pressed.status(), StatusCode::ACCEPTED);
    // Another who manages channels knows of it, and doesn't see it.
    assert_eq!(g.list(&cleo).await.len(), 1);
    assert!(g.list(&g.bob).await.is_empty());
    for other in [&cleo, &g.bob] {
        assert_eq!(g.look(other).await, StatusCode::NOT_FOUND);
        assert_eq!(
            g.press(other, "again", None).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(g.show(&cleo).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(g.show(&g.bob).await.status(), StatusCode::FORBIDDEN);
    // Bob isn't told that there's one.
    assert_eq!(g.remove(&g.bob).await, StatusCode::NOT_FOUND);

    let shown: PanelDto = g.show(&g.alice).await.json().await.unwrap();
    assert_eq!(shown.state, PanelState::Shown);
    assert_eq!(g.show(&g.alice).await.status(), StatusCode::OK, "twice");
    assert!(matches!(g.page(&g.bob, "").await, PanelAnswer::Page { .. }));
    let back = g
        .ask(
            &g.alice,
            Method::PATCH,
            &g.path(""),
            Some(json!({ "state": "trying" })),
        )
        .await;
    assert_eq!(back.status(), StatusCode::BAD_REQUEST);
    // Any manager may take out what's shown, and what someone tries.
    assert_eq!(g.remove(&cleo).await, StatusCode::NO_CONTENT);
    g.added("trying").await;
    assert_eq!(g.remove(&cleo).await, StatusCode::NO_CONTENT);
}

/// Someone who lost the right between trying and showing may only take it out.
#[sqlx::test(migrations = "./migrations")]
async fn who_lost_the_right_cant_show_what_they_try(pool: PgPool) {
    let g = Game::new(pool).await;
    let (id, cleo) = g.c.joined("cleo", g.c.s.ws_a, "admin").await;
    let r = g.add_in(&cleo, g.c.s.a_general, "scores", "trying").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    // Lost while the request waits its turn.
    let shown = g.c.demoted_meanwhile(g.c.s.ws_a, id, g.show(&cleo)).await;
    assert_eq!(shown.status(), StatusCode::FORBIDDEN);
    assert!(g.list(&g.bob).await.is_empty());
    assert_eq!(g.list(&cleo).await.len(), 1);
    assert_eq!(g.remove(&cleo).await, StatusCode::NO_CONTENT);

    // And adding, the same.
    let (id, dana) = g.c.joined("dana", g.c.s.ws_a, "admin").await;
    let adding = g.add_in(&dana, g.c.s.a_general, "scores", "shown");
    let added = g.c.demoted_meanwhile(g.c.s.ws_a, id, adding).await;
    assert_eq!(added.status(), StatusCode::FORBIDDEN);
    assert!(g.list(&g.alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn what_can_be_added_and_where(pool: PgPool) {
    let g = Game::new(pool).await;
    let available = async |channel: ChannelId| {
        let path = format!("/v1/channels/{channel}/panels/available");
        let r = g.c.get(&g.alice, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<AvailablePanelsResponse>().await.unwrap()
    };
    let offered = available(g.c.s.a_general).await;
    assert_eq!((offered.panels.len(), offered.left), (1, 5), "not the poll");
    assert_eq!(offered.panels[0].title, "Scores");
    assert!(offered.panels[0].bot_reads);

    let refused = async |channel: ChannelId, panel: &str| {
        let r = g.add_in(&g.alice, channel, panel, "shown").await;
        r.status()
    };
    assert_eq!(
        refused(g.c.s.a_general, "poll").await,
        StatusCode::NOT_FOUND,
        "a widget"
    );
    assert_eq!(
        refused(g.c.s.a_general, "chart").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        refused(g.c.s.b_general, "scores").await,
        StatusCode::NOT_FOUND
    );
    // A private channel the bot isn't in.
    let private = g.c.s.a_private;
    assert!(!available(private).await.panels[0].bot_reads);
    assert_eq!(refused(private, "scores").await, StatusCode::CONFLICT);
    add_channel_member(&g.c.pool, private, g.app.installation.bot.id).await;
    assert_eq!(refused(private, "scores").await, StatusCode::CREATED);
    // Only in text channels.
    for medium in ["voice", "forum"] {
        let other = insert_channel(&g.c.pool, g.c.s.ws_a, medium, "public").await;
        sqlx::query("UPDATE channels SET medium = $2 WHERE id = $1")
            .bind(other.as_uuid())
            .bind(medium)
            .execute(&g.c.pool)
            .await
            .unwrap();
        assert_eq!(refused(other, "scores").await, StatusCode::BAD_REQUEST);
    }

    g.added("trying").await;
    let left = available(g.c.s.a_general).await;
    assert_eq!((left.panels.len(), left.left), (0, 4), "there already");
    assert_eq!(
        refused(g.c.s.a_general, "scores").await,
        StatusCode::CONFLICT
    );
}

/// A manifest holds five; another app's makes the sixth.
#[sqlx::test(migrations = "./migrations")]
async fn a_channel_holds_five_and_two_cant_both_be_the_fifth(pool: PgPool) {
    let g = Game::new(pool).await;
    let five: String = (0..5)
        .map(|i| {
            format!("[[widgets]]\nid = \"p{i}\"\nslot = \"channel.panel\"\ntitle = \"P{i}\"\n")
        })
        .collect();
    g.upgrade("1.1.0", &five).await;
    let general = g.c.s.a_general;
    for (i, state) in ["shown", "trying", "shown", "shown"].iter().enumerate() {
        let r = g.add_in(&g.alice, general, &format!("p{i}"), state).await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    let other = (g.c)
        .bot_app(&g.alice, "com.example.other", &SCOPES, TWO)
        .await;
    let theirs = json!({ "installation_id": other.installation.id, "panel_id": "scores",
                         "state": "shown" });
    let path = format!("/v1/channels/{general}/panels");
    let held = (g.c)
        .hold(
            "SELECT 1 FROM workspaces WHERE id = ANY($1) FOR NO KEY UPDATE",
            &[g.c.s.ws_a.as_uuid()],
        )
        .await;
    let (one, two) = (g.c)
        .one_behind_the_other(
            held,
            g.add_in(&g.alice, general, "p4", "shown"),
            g.c.post_json(&g.alice, &path, &theirs),
        )
        .await;
    assert_eq!(one.status(), StatusCode::CREATED);
    assert_eq!(two.status(), StatusCode::CONFLICT);
    let why = two.json::<ErrorBody>().await.unwrap().error.message;
    assert!(why.contains("5 panels"), "{why}");
    assert_eq!(g.list(&g.alice).await.len(), 5);
}

/// Nor is one with a character no panel's id has, which the database wouldn't take.
#[sqlx::test(migrations = "./migrations")]
async fn an_id_no_panel_has_isnt_there(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let general = g.c.s.a_general;
    let shown = json!({ "state": "shown" });
    for id in ["%00", "scores%00", "Scores", "%C3%A5"] {
        let path = g.path("").replace("/scores", &format!("/{id}"));
        for (method, body) in [
            (Method::GET, None),
            (Method::PATCH, Some(shown.clone())),
            (Method::DELETE, None),
        ] {
            let r = g.ask(&g.alice, method.clone(), &path, body).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{method} {id}");
        }
        let path = g.bot_path(general, id);
        for (method, body) in [(Method::PUT, Some(page())), (Method::DELETE, None)] {
            let r = g.ask(&g.app.token, method.clone(), &path, body).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "bot: {method} {id}");
        }
    }
    let r = g.add_in(&g.alice, general, "\0", "shown").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let press = json!({ "type": "widget_button", "custom_id": "again", "widget_id": "\0",
                        "installation_id": g.app.installation.id });
    let path = format!("/v1/channels/{general}/interactions");
    let r = g.c.post_json(&g.bob, &path, &press).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// Bob, who may not, is told so without waiting for whoever changes something: waiting for
/// the workspace would hold up the next one.
#[sqlx::test(migrations = "./migrations")]
async fn who_may_not_take_one_out_holds_nobody_up(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let held = (g.c)
        .hold(
            "SELECT id FROM workspaces WHERE id = ANY($1) FOR UPDATE",
            &[g.c.s.ws_a.as_uuid()],
        )
        .await;
    let refused = tokio::time::timeout(Duration::from_secs(3), g.remove(&g.bob)).await;
    assert_eq!(refused.expect("at once"), StatusCode::FORBIDDEN);
    held.rollback().await.unwrap();
}

// ---- Two things at once ----

/// An upload holds the app, then where it's installed. Whoever adds or presses meanwhile
/// waits for the app first too, or both would wait for each other.
#[sqlx::test(migrations = "./migrations")]
async fn adding_and_pressing_wait_for_an_upload(pool: PgPool) {
    let g = Game::new(pool).await;
    let app = [g.app.installation.app_id.as_uuid()];
    let meanwhile = async |first: &mut sqlx::PgTransaction<'static>| {
        g.c.someone_waits().await;
        sqlx::query("SELECT 1 FROM app_installations FOR UPDATE")
            .execute(&mut **first)
            .await
            .expect("no deadlock");
    };
    let upload = "SELECT id FROM apps WHERE id = ANY($1) FOR UPDATE";
    let mut held = g.c.hold(upload, &app).await;
    let (added, ()) = tokio::join!(g.added("shown"), async {
        meanwhile(&mut held).await;
        held.commit().await.unwrap();
    });
    assert_eq!(added.state, PanelState::Shown);
    g.sent(&page()).await;
    let mut held = g.c.hold(upload, &app).await;
    let (pressed, ()) = tokio::join!(g.press(&g.bob, "again", None), async {
        meanwhile(&mut held).await;
        held.commit().await.unwrap();
    });
    assert_eq!(pressed.status(), StatusCode::ACCEPTED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_panel_of_an_app_uninstalled_meanwhile_isnt_there(pool: PgPool) {
    let g = Game::new(pool).await;
    let gone = "DELETE FROM app_installations WHERE id = ANY($1) RETURNING id";
    let held = (g.c).hold(gone, &[g.app.installation.id.as_uuid()]).await;
    let (added, ()) =
        g.c.overtaken(
            held,
            g.add_in(&g.alice, g.c.s.a_general, "scores", "shown"),
            async {},
        )
        .await;
    assert_eq!(added.status(), StatusCode::NOT_FOUND);
}

// ---- When its app stops, or its bot leaves ----

#[sqlx::test(migrations = "./migrations")]
async fn a_panel_that_isnt_running_is_only_there_to_be_taken_out(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let gone = async |why: PanelGone| {
        assert!(g.list(&g.bob).await.is_empty(), "{why:?}");
        for token in [&g.alice, &g.bob] {
            assert_eq!(g.look(token).await, StatusCode::NOT_FOUND, "{why:?}");
            let press = g.press(token, "again", None).await;
            assert_eq!(press.status(), StatusCode::NOT_FOUND, "{why:?}");
        }
        let managers = g.list(&g.alice).await;
        assert_eq!(managers.len(), 1);
        assert_eq!(
            (managers[0].why, managers[0].title.is_empty()),
            (Some(why), false)
        );
        assert_eq!(g.remove(&g.bob).await, StatusCode::NOT_FOUND, "{why:?}");
    };
    let id = g.app.installation.id;

    g.c.act(&g.alice, id, "disable").await;
    gone(PanelGone::Stopped).await;
    assert_eq!(error_code(g.send(&page()).await).await, "app_disabled");
    g.c.act(&g.alice, id, "enable").await;
    assert!(matches!(g.page(&g.bob, "").await, PanelAnswer::Page { .. }));

    g.c.set_killed(&g.alice, g.app.installation.app_id, true)
        .await;
    gone(PanelGone::Stopped).await;
    g.c.set_killed(&g.alice, g.app.installation.app_id, false)
        .await;

    g.keep_the_bot_out().await;
    gone(PanelGone::BotLeft).await;
    assert_eq!(g.send(&page()).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(g.clear().await.status(), StatusCode::NOT_FOUND);
    assert!(g.bots_list().await.is_empty());
    sqlx::query("DELETE FROM channel_bans")
        .execute(&g.c.pool)
        .await
        .unwrap();

    // A version without the panel.
    let poll = "[[widgets]]\nid = \"poll\"\nslot = \"channel.details\"\ntitle = \"Poll\"\n";
    g.upgrade("1.1.0", poll).await;
    gone(PanelGone::Stopped).await;
    assert_eq!(g.send(&page()).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(g.remove(&g.alice).await, StatusCode::NO_CONTENT);
}

/// After a rollback, an older server reads manifests with things it doesn't know.
#[sqlx::test(migrations = "./migrations")]
async fn a_manifest_from_a_newer_server_keeps_the_panels_we_know(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    sqlx::query(
        "UPDATE app_versions SET manifest = replace(manifest, \
         '\"slot\":\"channel.details\"', '\"slot\":\"channel.side\"')",
    )
    .execute(&g.c.pool)
    .await
    .unwrap();
    assert_eq!(g.list(&g.bob).await.len(), 1);
    assert!(!g.sent(&page()).await.changed);
}

#[sqlx::test(migrations = "./migrations")]
async fn panels_go_with_their_channel_and_their_app(pool: PgPool) {
    let g = Game::new(pool).await;
    let count = async || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM app_panels")
            .fetch_one(&g.c.pool)
            .await
            .unwrap()
    };
    let lunch = insert_channel(&g.c.pool, g.c.s.ws_a, "lunch", "public").await;
    let r = g.add_in(&g.alice, lunch, "scores", "shown").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(lunch.as_uuid())
        .execute(&g.c.pool)
        .await
        .unwrap();
    assert_eq!(count().await, 0);
    g.added("shown").await;
    let path = format!("/v1/installations/{}", g.app.installation.id);
    let r = g.ask(&g.alice, Method::DELETE, &path, None).await;
    assert!(r.status().is_success());
    assert_eq!(count().await, 0);
}

// ---- Widgets and panels aren't each other ----

#[sqlx::test(migrations = "./migrations")]
async fn a_panels_id_is_no_widgets(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let general = g.c.s.a_general;
    let set = async |panel: &str| {
        let path = format!("/v1/bot/channels/{general}/widgets/{panel}");
        let body = json!({ "content": [{ "type": "divider" }] });
        let r = g.ask(&g.app.token, Method::PUT, &path, Some(body)).await;
        r.status()
    };
    assert_eq!(set("scores").await, StatusCode::NOT_FOUND);
    assert_eq!(set("poll").await, StatusCode::OK);
    let r = g
        .ask(
            &g.app.token,
            Method::PUT,
            &g.bot_path(general, "poll"),
            Some(page()),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A widget that became a panel in a later version isn't shown in Details.
    let both = TWO.replace("channel.details", "channel.panel");
    g.upgrade("1.1.0", &both).await;
    let path = format!("/v1/channels/{general}/widgets");
    let widgets: WidgetsResponse = g.c.get(&g.bob, &path).await.json().await.unwrap();
    assert!(widgets.widgets.is_empty());
}

/// It grows with its own panel alone: a bot can't tell from it how busy the server is.
#[sqlx::test(migrations = "./migrations")]
async fn a_rev_says_nothing_of_other_panels(pool: PgPool) {
    let g = Game::new(pool).await;
    let since_1970 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = u64::try_from(since_1970.unwrap().as_millis()).unwrap();
    let rev = g.added("shown").await.rev;
    assert!(rev.abs_diff(now) < 60_000, "{rev} at {now}");
    assert!(rev < 1 << 53, "whole in JavaScript too");
    // Ahead of the clock, it still grows.
    sqlx::query("UPDATE app_panels SET rev = rev + 1000000")
        .execute(&g.c.pool)
        .await
        .unwrap();
    assert_eq!(g.sent(&page()).await.rev, rev + 1_000_001);
}

// ---- Presses ----

#[sqlx::test(migrations = "./migrations")]
async fn a_press_reaches_the_bot_with_its_row(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let mut bot = gateway(&g.c, &g.app.token).await;
    let mut next = async || loop {
        let e = event(&mut bot).await;
        ack(&mut bot, e.delivery_id).await;
        if let Event::Interaction(data) = e.event {
            return data.action;
        }
    };
    let pressed = |custom_id: &str, row: Option<&str>| InteractionAction::WidgetButton {
        widget_id: "scores".into(),
        custom_id: custom_id.into(),
        row: row.map(str::to_owned),
        private_only: false,
    };
    for (custom_id, row) in [("cheer", Some("ada")), ("again", None)] {
        let r = g.press(&g.bob, custom_id, row).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        assert_eq!(next().await, pressed(custom_id, row));
    }
    // Not there: a row without a button, no such row, a button on the wrong side of a row.
    for (custom_id, row) in [
        ("cheer", Some("bo")),
        ("cheer", Some("eve")),
        ("cheer", None),
        ("again", Some("ada")),
        ("other", None),
    ] {
        let r = g.press(&g.bob, custom_id, row).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{custom_id} {row:?}");
    }
    // The newest page counts.
    g.sent(&saying("Closed")).await;
    let r = g.press(&g.bob, "again", None).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// Someone in time-out reads along; they don't press.
#[sqlx::test(migrations = "./migrations")]
async fn who_may_not_act_may_not_press(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let timed_out = (g.c).time_out(&g.alice, g.c.s.ws_a, g.c.s.bob, 10).await;
    assert!(timed_out.is_success());
    let r = g.press(&g.bob, "again", None).await;
    assert_eq!(error_code(r).await, "timed_out");
    assert_eq!(g.look(&g.bob).await, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_may_take_the_one_who_pressed_to_its_message(pool: PgPool) {
    let g = Game::posting(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let mut bobs = g.c.gateway(&g.bob).await;

    // Only with a message everyone sees.
    for body in [
        json!({ "take_there": true }),
        json!({ "body": "Here", "ephemeral": true, "take_there": true }),
    ] {
        let press = g.press(&g.bob, "again", None).await;
        let r = g.answer(press, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    let press = g.press(&g.bob, "again", None).await;
    let r = g
        .answer(press, json!({ "body": "Who's in?", "take_there": true }))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let taken = next_matching(&mut bobs, "an answer", |f| match f {
        ServerFrame::InteractionAnswered { take_there, .. } => Some(take_there),
        _ => None,
    })
    .await;
    let path = format!("/v1/channels/{}/messages?limit=1", g.c.s.a_general);
    let page: Value = g.c.get(&g.bob, &path).await.json().await.unwrap();
    let last: MessageDto = serde_json::from_value(page["messages"][0].clone()).unwrap();
    assert_eq!(last.body, "Who's in?");
    assert_eq!(taken, Some(last.id));

    // Kept out since the press, Bob starts nothing there any more.
    let press = g.press(&g.bob, "again", None).await;
    g.keep_out(g.c.s.bob).await;
    let r = g
        .answer(press, json!({ "body": "Where's Bob?", "take_there": true }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "private_only");
}

/// Whoever may look at a channel but not use commands there gets nothing said in it by a
/// press either: the bot hears so with the press, and is refused if that changed since.
#[sqlx::test(migrations = "./migrations")]
async fn a_press_says_no_more_in_the_channel_than_a_command_would(pool: PgPool) {
    let g = Game::posting(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    let mut bot = gateway(&g.c, &g.app.token).await;
    let mut heard = async || loop {
        let e = event(&mut bot).await;
        ack(&mut bot, e.delivery_id).await;
        if let Event::Interaction(data) = e.event
            && let InteractionAction::WidgetButton { private_only, .. } = data.action
        {
            return private_only;
        }
    };
    let messages = async || {
        let path = format!("/v1/channels/{}/messages", g.c.s.a_general);
        let all: Value = g.c.get(&g.alice, &path).await.json().await.unwrap();
        all["messages"].as_array().unwrap().len()
    };
    let quiz = json!({ "body": "A quiz!" });
    let only_some = "UPDATE channels SET limited = '{commands}'";
    let everyone = "UPDATE channels SET limited = '{}'";
    let sql = async |sql: &'static str| {
        sqlx::query(sql).execute(&g.c.pool).await.unwrap();
    };

    // Not any more when the answer comes.
    let press = g.press(&g.bob, "again", None).await;
    assert!(!heard().await);
    sql(only_some).await;
    let r = g.answer(press, quiz.clone()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "private_only");
    assert_eq!(messages().await, 0);

    // The bot knows it from the press, and can say it to Bob alone.
    let press = g.press(&g.bob, "again", None).await;
    assert!(heard().await);
    let mut bobs = g.c.gateway(&g.bob).await;
    let r = g.answer(press, json!({ "body": "Not here", "ephemeral": true }));
    assert_eq!(r.await.status(), StatusCode::OK);
    let told = next_matching(&mut bobs, "a private answer", |f| match f {
        ServerFrame::EphemeralMessage(m) => Some(m.message.body),
        _ => None,
    });
    assert_eq!(told.await, "Not here");

    // An owner may all the same, and Bob once everyone may.
    let press = g.press(&g.alice, "again", None).await;
    assert!(!heard().await);
    assert_eq!(g.answer(press, quiz.clone()).await.status(), StatusCode::OK);
    let press = g.press(&g.bob, "again", None).await;
    assert!(heard().await);
    sql(everyone).await;
    assert_eq!(g.answer(press, quiz).await.status(), StatusCode::OK);
    assert_eq!(messages().await, 2);
}

/// While it's tried, nobody else hears of the panel: what its bot says to everyone comes to
/// the one who pressed, and isn't kept.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_in_a_trial_comes_to_the_one_trying_alone(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let scopes = ["widgets", "messages:write", "commands"];
    let app = c.bot_app(&alice, "com.example.game", &scopes, TWO).await;
    let g = Game { c, alice, bob, app };
    g.added("trying").await;
    g.sent(&page()).await;
    let mut alices = g.c.gateway(&g.alice).await;
    let press = g.press(&g.alice, "again", None).await;
    let button = json!({ "type": "button", "custom_id": "me", "label": "Me" });
    let said = json!({ "body": "Who's in?", "take_there": true, "components": [button] });
    let r = g.answer(press, said).await;
    assert_eq!(r.status(), StatusCode::OK);
    let answer: BotAnswerResponse = r.json().await.unwrap();
    assert_eq!(answer.message, None);
    let heard = next_matching(&mut alices, "the answer", |f| match f {
        ServerFrame::EphemeralMessage(m) => Some(m.message.body),
        ServerFrame::MessageCreated { .. } => panic!("everyone's"),
        _ => None,
    });
    assert_eq!(heard.await, "Who's in?");
    let taken = next_matching(&mut alices, "taken", |f| match f {
        ServerFrame::InteractionAnswered { take_there, .. } => Some(take_there),
        _ => None,
    });
    assert_eq!(taken.await, None);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(&g.c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);

    // Shown, it's said to everyone.
    g.show(&g.alice).await;
    let press = g.press(&g.alice, "again", None).await;
    let r = g.answer(press, json!({ "body": "Who's in?" })).await;
    let answer: BotAnswerResponse = r.json().await.unwrap();
    assert!(answer.message.is_some());
}

// ---- What the bot hears, and what's logged ----

#[sqlx::test(migrations = "./migrations")]
async fn the_bot_hears_where_its_panel_is(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut bot = gateway(&g.c, &g.app.token).await;
    let mut next = async || {
        let e = event(&mut bot).await;
        ack(&mut bot, e.delivery_id).await;
        e.event
    };
    let there = PanelEventData {
        channel_id: g.c.s.a_general,
        panel_id: "scores".into(),
    };
    g.added("trying").await;
    assert_eq!(next().await, Event::PanelAdded(there.clone()));
    g.show(&g.alice).await;
    g.remove(&g.alice).await;
    assert_eq!(next().await, Event::PanelRemoved(there));
    // Where the bot can't see, it hears nothing: the list is what's true.
    let private = g.c.s.a_private;
    let there = |channel_id| PanelEventData {
        channel_id,
        panel_id: "scores".into(),
    };
    add_channel_member(&g.c.pool, private, g.app.installation.bot.id).await;
    g.add_in(&g.alice, private, "scores", "shown").await;
    assert_eq!(next().await, Event::PanelAdded(there(private)));
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(private.as_uuid())
        .bind(g.app.installation.bot.id.as_uuid())
        .execute(&g.c.pool)
        .await
        .unwrap();
    let path = g.path_in(private, "");
    let r = g.ask(&g.alice, Method::DELETE, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    g.added("shown").await;
    assert_eq!(next().await, Event::PanelAdded(there(g.c.s.a_general)));
}

/// Checked again just before it goes out: a queued event isn't for a bot that left since.
#[sqlx::test(migrations = "./migrations")]
async fn a_queued_event_waits_for_no_bot_that_left(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let queued = async || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM app_events WHERE type LIKE 'panel.%'")
            .fetch_one(&g.c.pool)
            .await
            .unwrap()
    };
    assert_eq!(queued().await, 1);
    g.keep_the_bot_out().await;
    let _bot = gateway(&g.c, &g.app.token).await;
    assert!(support::comes_true(async || queued().await == 0).await);
    // The log's line is written just after the event is gone.
    let dropped = async || {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app_log WHERE what = 'panel.added' AND outcome = 'dropped'",
        )
        .fetch_one(&g.c.pool)
        .await
        .unwrap()
    };
    assert!(support::comes_true(async || dropped().await == 1).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn adding_showing_and_removing_are_logged_where_the_channel_is_read(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("trying").await;
    g.sent(&page()).await;
    g.show(&g.alice).await;
    g.remove(&g.alice).await;
    let log = g.c.audit(&g.alice, g.c.s.ws_a).await;
    let panels: Vec<(AuditAction, String)> = log
        .into_iter()
        .filter(|(action, _)| {
            matches!(
                action,
                AuditAction::PanelAdded | AuditAction::PanelShown | AuditAction::PanelRemoved
            )
        })
        .collect();
    assert_eq!(
        panels,
        [
            (AuditAction::PanelRemoved, "Scores in #general".to_owned()),
            (AuditAction::PanelShown, "Scores in #general".to_owned()),
            (
                AuditAction::PanelAdded,
                "Scores in #general, to try".to_owned()
            ),
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_can_ask_whether_there_are_panels(pool: PgPool) {
    let g = Game::new(pool).await;
    let me: BotSelfDto = g.c.bot_me(&g.app.token).await.json().await.unwrap();
    assert!(me.features.contains(&"panels.v1".to_owned()));
}

// ---- Limits ----

fn limited(limits: Budget) -> Config {
    Config {
        bot_limits: limits,
        ..quick()
    }
}

/// Refused pages count too, and before anything is read.
#[sqlx::test(migrations = "./migrations")]
async fn sixty_pages_a_minute_refused_ones_too(pool: PgPool) {
    let limits = Budget {
        panel_requests_per_minute: Budget::default().panel_requests_per_minute,
        ..quick().bot_limits
    };
    let g = Game::with(pool, limited(limits)).await;
    g.added("shown").await;
    for _ in 0..60 {
        assert_eq!(g.send(&json!({})).await.status(), StatusCode::BAD_REQUEST);
    }
    let r = g.send(&json!({})).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    assert_eq!(g.clear().await.status(), StatusCode::TOO_MANY_REQUESTS);
    // Its other writes, and reads, are counted apart.
    assert_eq!(g.bots_list().await.len(), 1);
}

/// Another time it holds for is no new page, but counted as a change: else a bot that sends
/// another each time would have every page written.
#[sqlx::test(migrations = "./migrations")]
async fn another_time_it_holds_for_counts_as_a_change(pool: PgPool) {
    let limits = Budget {
        panel_changes_per_minute: 3,
        ..quick().bot_limits
    };
    let g = Game::with(pool, limited(limits)).await;
    g.added("shown").await;
    let holding = |seconds: u32| {
        let mut page = page();
        page["fresh_for"] = seconds.into();
        page
    };
    let rev = g.sent(&holding(60)).await.rev;
    for seconds in [61, 62] {
        let again = g.sent(&holding(seconds)).await;
        assert_eq!((again.changed, again.rev), (false, rev));
    }
    assert!(!g.sent(&holding(62)).await.changed, "as it was: no change");
    let r = g.send(&holding(63)).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// A manifest is up to 64 KB. A bot whose five panels are in 500 channels gets its list
/// anyway, its manifest read once: once for each would be 2,500 times.
#[sqlx::test(migrations = "./migrations")]
async fn a_bots_long_list_reads_its_manifest_once(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut toml = String::new();
    for n in 0..5 {
        toml.push_str(&format!(
            "[[widgets]]\nid = \"p{n}\"\nslot = \"channel.panel\"\ntitle = \"Panel {n}\"\n"
        ));
    }
    let choices: Vec<String> = (0..25).map(|n| format!("\"{n:0>12}\"")).collect();
    for command in 0..25 {
        toml.push_str(&format!(
            "[[commands]]\nname = \"c{command}\"\ndescription = \"Something\"\n"
        ));
        for option in 0..2 {
            toml.push_str(&format!(
                "[[commands.options]]\nname = \"o{option}\"\nkind = \"choice\"\n\
                 choices = [{}]\n",
                choices.join(",")
            ));
        }
    }
    let scopes = ["widgets", "commands"];
    let big =
        g.c.bot_app(&g.alice, "com.example.big", &scopes, &toml)
            .await;
    let bytes: i32 = sqlx::query_scalar("SELECT max(octet_length(manifest)) FROM app_versions")
        .fetch_one(&g.c.pool)
        .await
        .unwrap();
    assert!(bytes > 15_000, "{bytes}");
    for sql in [
        "INSERT INTO channels (id, workspace_id, name, kind) \
         SELECT gen_random_uuid(), i.workspace_id, 'many-' || n, 'public' \
         FROM app_installations i, generate_series(1, 500) n WHERE i.id = $1",
        "INSERT INTO app_panels (installation_id, panel_id, channel_id) \
         SELECT $1, 'p' || n, c.id FROM channels c, generate_series(0, 4) n \
         WHERE c.name LIKE 'many-%'",
    ] {
        sqlx::query(sql)
            .bind(big.installation.id.as_uuid())
            .execute(&g.c.pool)
            .await
            .unwrap();
    }
    let asked = std::time::Instant::now();
    let r = g.c.get(&big.token, "/v1/bot/panels").await;
    assert_eq!(r.status(), StatusCode::OK);
    let panels = r.json::<BotPanelsResponse>().await.unwrap().panels;
    assert_eq!(panels.len(), 2_500);
    let took = asked.elapsed();
    println!("2,500 panels of a manifest of {bytes} bytes in {took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

/// Two seconds between changes; the same page again is none.
#[sqlx::test(migrations = "./migrations")]
async fn a_panel_changes_every_two_seconds_at_most(pool: PgPool) {
    let limits = Budget {
        panel_change_every: Duration::from_secs(60),
        ..quick().bot_limits
    };
    let g = Game::with(pool, limited(limits)).await;
    g.added("shown").await;
    let first = g.sent(&saying("1")).await;
    let r = g.send(&saying("2")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((50..=60).contains(&wait), "{wait}");
    assert_eq!(g.clear().await.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(!g.sent(&saying("1")).await.changed);
    assert_eq!(rev(&g.page(&g.bob, "").await), first.rev);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_days_pages_weigh_so_much_at_most(pool: PgPool) {
    let limits = Budget {
        panel_bytes_per_day: 100,
        ..quick().bot_limits
    };
    let g = Game::with(pool, limited(limits)).await;
    g.added("shown").await;
    let page = |c: &str| saying(&c.repeat(40));
    g.sent(&page("a")).await;
    for _ in 0..5 {
        assert!(!g.sent(&page("a")).await.changed);
    }
    let r = g.send(&page("b")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        g.clear().await.status(),
        StatusCode::OK,
        "nothing weighs nothing"
    );
}
