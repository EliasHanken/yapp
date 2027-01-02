//! A bot that answers (#1079): the server makes it with a command of its own. Its maker tries it
//! alone, and until they let everyone use it nobody else can use it, or find out its command.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW};
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::http::{AuditAction, HistoryResponse};
use yapp_protocol::interactions::{CommandsResponse, InteractResponse};
use yapp_protocol::making::{MadeBotDto, MadeBotResponse, TradeCodeResponse};
use yapp_protocol::version::FEATURES;
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

/// Alice owns the workspace and makes the bot, bob is an admin there.
struct Bots {
    c: Ctx,
    alice: String,
    bob: String,
}

/// Plants, which answers `/soak`: its name doesn't give its command away.
struct Plants {
    id: InstallationId,
    bot: UserId,
    token: String,
}

impl Bots {
    async fn new(pool: PgPool) -> Bots {
        let config = Config {
            bot_limits: Budget {
                channel_writes_per_second: 100,
                ..Budget::default()
            },
            changes: (1_000, Duration::from_secs(60)),
            ..Config::default()
        };
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let b = Bots { c, alice, bob };
        b.role(b.c.s.bob, "admin").await;
        b
    }

    async fn role(&self, user: UserId, role: &str) {
        let sql = "UPDATE memberships SET role = $2 WHERE user_id = $1";
        self.sql(sql, user.as_uuid(), role).await;
    }

    async fn sql(&self, sql: &'static str, id: Uuid, word: &str) {
        let done = sqlx::query(sql).bind(id).bind(word);
        assert_eq!(done.execute(&self.c.pool).await.unwrap().rows_affected(), 1);
    }

    async fn make(&self, token: &str, channel: ChannelId, mut body: Value) -> Response {
        body["proof"] = json!({ "password": PW });
        let path = format!("/v1/channels/{channel}/bots/make");
        self.c.post_json(token, &path, &body).await
    }

    async fn made(&self, channel: ChannelId, body: Value) -> MadeBotResponse {
        let r = self.make(&self.alice, channel, body).await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
        r.json().await.unwrap()
    }

    /// Alice makes Plants in `channel`, and links her computer.
    async fn plants(&self, channel: ChannelId) -> Plants {
        let body = json!({ "name": "Plants", "command": "soak", "writes": true });
        let made = self.made(channel, body).await;
        assert_eq!(made.command, "soak");
        let body = json!({ "code": made.link.code, "computer": "ADA-LAPTOP" });
        let ask = self.c.http.post(self.c.url("/v1/app-links")).json(&body);
        let traded: TradeCodeResponse = ask.send().await.unwrap().json().await.unwrap();
        let app = self.c.installation(&self.alice, made.installation_id).await;
        Plants {
            id: made.installation_id,
            bot: app.bot.id,
            token: traded.token,
        }
    }

    async fn look(&self, token: &str, id: InstallationId) -> Response {
        let path = format!("/v1/installations/{id}/bot");
        self.c.get(token, &path).await
    }

    async fn open(&self, token: &str, id: InstallationId) -> StatusCode {
        let path = format!("/v1/installations/{id}/open");
        self.c.post_json(token, &path, &json!({})).await.status()
    }

    async fn commands(&self, token: &str, channel: ChannelId) -> Vec<String> {
        let path = format!("/v1/channels/{channel}/commands");
        let r = self.c.get(token, &path).await;
        let list: CommandsResponse = r.json().await.unwrap();
        list.commands.into_iter().map(|c| c.name).collect()
    }

    async fn soak(&self, token: &str, channel: ChannelId, id: InstallationId) -> Response {
        self.write(token, channel, id, "soak").await
    }

    async fn write(
        &self,
        token: &str,
        channel: ChannelId,
        id: InstallationId,
        name: &str,
    ) -> Response {
        let path = format!("/v1/channels/{channel}/interactions");
        let body = json!({ "type": "command", "installation_id": id, "name": name,
            "text": "the basil" });
        self.c.post_json(token, &path, &body).await
    }

    /// `token`'s person writes to Plants in the general channel, which says `body` to all.
    async fn answered(&self, token: &str, plants: &Plants, body: &str) {
        let r = self.soak(token, self.c.s.a_general, plants.id).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let asked: InteractResponse = r.json().await.unwrap();
        let path = format!("/v1/bot/interactions/{}/answer", asked.interaction_id);
        let body = json!({ "body": body });
        let r = self.c.post_json(&plants.token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
    }

    /// What bob reads in the general channel, newest first.
    async fn chat(&self) -> Vec<String> {
        let path = format!("/v1/channels/{}/messages", self.c.s.a_general);
        let r = self.c.get(&self.bob, &path).await;
        let history: HistoryResponse = r.json().await.unwrap();
        history.messages.into_iter().map(|m| m.body).collect()
    }

    /// Every list that has the people, the bots or the apps in it, as `token` gets them.
    async fn lists(&self, token: &str, channel: ChannelId) -> Vec<(String, String)> {
        let ws = self.c.s.ws_a;
        let mut lists = Vec::new();
        for path in [
            format!("/v1/channels/{channel}/commands"),
            format!("/v1/channels/{channel}/members"),
            format!("/v1/channels/{channel}/widgets"),
            format!("/v1/channels/{channel}/panels"),
            format!("/v1/channels/{channel}/access"),
            format!("/v1/workspaces/{ws}/apps/summary"),
            format!("/v1/workspaces/{ws}/members"),
            "/v1/people".to_owned(),
        ] {
            let ask = self.c.http.get(self.c.url(&path)).bearer_auth(token);
            let ask = ask.header("yapp-features", FEATURES.join(","));
            let r = ask.send().await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{path}");
            lists.push((path, r.text().await.unwrap()));
        }
        lists
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_makes_a_bot_with_a_command(pool: PgPool) {
    let b = Bots::new(pool).await;
    let general = b.c.s.a_general;
    let made = b.made(general, json!({ "name": " Who's in? " })).await;
    assert_eq!(made.command, "who-s-in");
    let app = b.c.installation(&b.alice, made.installation_id).await;
    assert_eq!(app.scopes, ["commands"], "it can't read the chat");
    assert_eq!(app.made_by, Some(b.c.s.alice));
    let body = json!({ "name": "Бегуны", "command": "run", "writes": true });
    let made = b.made(general, body).await;
    let app = b.c.installation(&b.alice, made.installation_id).await;
    assert_eq!(app.scopes, ["commands", "messages:write"]);

    for (body, why) in [
        (json!({ "name": "Бегуны" }), "say what people type"),
        (json!({ "name": "Plants", "command": "So ak" }), "1 to 32"),
        (json!({ "name": "Plants", "command": "" }), "1 to 32"),
        (json!({ "name": "Official news" }), "for YAPP's own"),
    ] {
        let r = b.make(&b.alice, general, body.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
        let said = r.text().await.unwrap();
        assert!(said.contains(why), "{said}");
    }
    b.role(b.c.s.bob, "member").await;
    let r = b.make(&b.bob, general, json!({ "name": "Plants" })).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

/// Bob is an admin, and in the private channel too: neither shows Bob more than anyone.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_finds_a_bot_thats_being_tried(pool: PgPool) {
    let b = Bots::new(pool).await;
    let s = b.c.s;
    let add = format!("/v1/channels/{}/members/{}", s.a_private, s.bob);
    let add = b.c.http.put(b.c.url(&add)).bearer_auth(&b.alice).send();
    assert!(add.await.unwrap().status().is_success());
    let plants = b.plants(s.a_private).await;
    let bot = plants.bot.to_string();

    for channel in [s.a_general, s.a_private] {
        assert_eq!(b.commands(&b.alice, channel).await, ["soak"]);
        for (path, list) in b.lists(&b.bob, channel).await {
            assert!(
                !list.contains("soak") && !list.contains(&bot),
                "{path}: {list}"
            );
        }
        // The same words as for a command, and a bot, that nobody has.
        let refused = b.soak(&b.bob, channel, plants.id).await;
        assert_eq!(refused.status(), StatusCode::NOT_FOUND);
        let refused = refused.text().await.unwrap();
        for (id, name) in [(plants.id, "nothing"), (InstallationId::new(), "soak")] {
            let r = b.write(&b.bob, channel, id, name).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
            assert_eq!(r.text().await.unwrap(), refused);
        }
    }
    let hers = b.lists(&b.alice, s.a_private).await;
    let sees = |what: &str| hers.iter().filter(|(_, list)| list.contains(what)).count();
    assert_eq!((sees("soak"), sees(&bot)), (2, 6), "its maker sees it");

    // An admin sees that it's there, and can end it, but not what its command is.
    let apps = b.c.installation(&b.bob, plants.id).await;
    let shown = serde_json::to_string(&apps).unwrap();
    assert!(
        shown.contains("Plants") && !shown.contains("soak"),
        "{shown}"
    );
    let log = b.c.audit(&b.bob, s.ws_a).await;
    let installed = |(did, what): &(AuditAction, String)| {
        *did == AuditAction::AppInstalled && what.starts_with("Plants")
    };
    assert!(log.iter().any(installed), "{log:?}");
    assert!(!format!("{log:?}").contains("soak"), "{log:?}");
    assert_eq!(
        b.look(&b.bob, plants.id).await.status(),
        StatusCode::NOT_FOUND
    );
    let path = format!("/v1/installations/{}/disable", plants.id);
    let r = b.c.post_json(&b.bob, &path, &json!({})).await;
    let shown = r.text().await.unwrap();
    assert!(!shown.contains("soak"), "{shown}");
}

/// By another bot: what it's told of who's here, and what somebody can name to it.
#[sqlx::test(migrations = "./migrations")]
async fn other_bots_dont_hear_of_one_thats_being_tried(pool: PgPool) {
    let b = Bots::new(pool).await;
    let general = b.c.s.a_general;
    let give = "[[commands]]\nname = \"give\"\ndescription = \"Give\"\n\
                [[commands.options]]\nname = \"to\"\nkind = \"person\"\nrequired = true\n";
    let scopes = ["commands", "members:read"];
    let other = b.c.bot_app(&b.alice, "com.example.give", &scopes, give);
    let other = other.await;
    let plants = b.plants(general).await;
    let app = b.c.installation(&b.alice, plants.id).await;
    let path = format!("/v1/channels/{general}/interactions");
    let to = json!({ "type": "command", "installation_id": other.installation.id,
        "name": "give", "text": format!("@{}", app.bot.username) });
    let give = async |token: &str| b.c.post_json(token, &path, &to).await.status();
    let told = async || {
        let r = b.c.get(&other.token, "/v1/bot/members").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.text().await.unwrap().contains(&plants.bot.to_string())
    };
    assert_eq!(give(&b.alice).await, StatusCode::ACCEPTED);
    assert_eq!(give(&b.bob).await, StatusCode::BAD_REQUEST);
    assert!(!told().await);
    assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
    assert_eq!(give(&b.bob).await, StatusCode::ACCEPTED);
    assert!(told().await);
}

/// Its maker's tries stay between the two of them, and it says nothing by itself.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_thats_being_tried_says_nothing_to_others(pool: PgPool) {
    let b = Bots::new(pool).await;
    let general = b.c.s.a_general;
    let plants = b.plants(general).await;
    b.answered(&b.alice, &plants, "Watered the basil").await;
    assert_eq!(b.chat().await, Vec::<String>::new());

    let said = format!("/v1/channels/{general}/messages");
    let hello = json!({ "client_message_id": Uuid::now_v7(), "body": "Hello" });
    let hello = b.c.post_json(&b.bob, &said, &hello).await;
    let hello: Value = hello.json().await.unwrap();
    let id = hello["message"]["id"].as_str().or(hello["id"].as_str());
    let of_bot = format!("/v1/bot/channels/{general}/messages");
    let post = json!({ "client_message_id": Uuid::now_v7(), "body": "I'm here" });
    let r = b.c.post_json(&plants.token, &of_bot, &post).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let edit =
        b.c.http
            .patch(b.c.url(&format!("{of_bot}/{}", id.unwrap())));
    let edit = edit
        .bearer_auth(&plants.token)
        .json(&json!({ "body": "Bye" }));
    assert!(!edit.send().await.unwrap().status().is_success());
    assert_eq!(b.chat().await, ["Hello"]);

    // Once it's open the same post is fine.
    assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
    let r = b.c.post_json(&plants.token, &of_bot, &post).await;
    assert!(r.status().is_success());
    assert_eq!(b.chat().await.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn its_maker_alone_lets_everyone_use_it(pool: PgPool) {
    let b = Bots::new(pool).await;
    let general = b.c.s.a_general;
    let plants = b.plants(general).await;
    let look = async || -> MadeBotDto { b.look(&b.alice, plants.id).await.json().await.unwrap() };
    let before = look().await;
    assert_eq!((before.command.as_str(), before.trying), ("soak", true));
    assert_eq!(b.open(&b.bob, plants.id).await, StatusCode::NOT_FOUND);
    assert!(look().await.trying);

    for _ in 0..2 {
        assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
    }
    let now = look().await;
    assert!(!now.trying);
    let log = b.c.audit(&b.bob, b.c.s.ws_a).await;
    let opened = (AuditAction::AppEnabled, "Plants".to_owned());
    assert_eq!(log.iter().filter(|entry| **entry == opened).count(), 1);
    assert_eq!(b.commands(&b.bob, general).await, ["soak"]);
    let bot = plants.bot.to_string();
    let theirs = b.lists(&b.bob, general).await;
    assert_eq!(theirs.iter().filter(|(_, l)| l.contains(&bot)).count(), 5);
    let shown: InstallationDto = b.c.installation(&b.bob, plants.id).await;
    assert_eq!(shown.manifest["commands"][0]["name"], "soak");

    // Bob asked: the others' names in it are only names.
    let said = "@bob told @alice and @here: watered";
    b.answered(&b.bob, &plants, said).await;
    assert_eq!(b.chat().await, ["@bob told alice and here: watered"]);
    // It was there just now.
    assert!(look().await.heard_at.is_some());
}

/// It's asked at every use, whoever uses it, before and after everyone may.
#[sqlx::test(migrations = "./migrations")]
async fn it_answers_while_its_maker_may_have_it_here(pool: PgPool) {
    let b = Bots::new(pool).await;
    let s = b.c.s;
    // Bob makes it, for alice owns the workspace and can't lose it.
    let r = b.make(&b.bob, s.a_general, json!({ "name": "Soak" })).await;
    let made: MadeBotResponse = r.json().await.unwrap();
    let id = made.installation_id;
    let works = async |token: &str| {
        let listed = b.commands(token, s.a_general).await == ["soak"];
        let summary = format!("/v1/workspaces/{}/apps/summary", s.ws_a);
        let apps: Value = b.c.get(token, &summary).await.json().await.unwrap();
        let named = apps["apps"][0]["commands"][0]["name"] == "soak";
        let used = b.soak(token, s.a_general, id).await.status();
        assert_eq!(
            (listed, listed),
            (named, used == StatusCode::ACCEPTED),
            "{used}"
        );
        listed
    };
    let barred = "UPDATE users SET apps_barred_at = $2::timestamptz WHERE id = $1";
    let allowed = "UPDATE users SET apps_barred_at = NULL WHERE id = $1 AND $2 = ''";
    for open in [false, true] {
        if open {
            assert_eq!(b.open(&b.bob, id).await, StatusCode::NO_CONTENT);
        }
        assert_eq!((works(&b.bob).await, works(&b.alice).await), (true, open));

        b.role(s.bob, "member").await;
        assert!(!works(&b.bob).await && !works(&b.alice).await);
        assert_eq!(b.open(&b.bob, id).await, StatusCode::FORBIDDEN);
        b.role(s.bob, "admin").await;
        assert!(works(&b.bob).await);

        b.sql(barred, s.bob.as_uuid(), "2026-12-31").await;
        assert!(!works(&b.bob).await && !works(&b.alice).await);
        assert_eq!(b.open(&b.bob, id).await, StatusCode::FORBIDDEN);
        b.sql(allowed, s.bob.as_uuid(), "").await;
        assert!(works(&b.bob).await);
    }
    let gone = "DELETE FROM memberships WHERE user_id = $1 AND $2 = ''";
    b.sql(gone, s.bob.as_uuid(), "").await;
    assert!(!works(&b.alice).await, "its maker left");
}

/// Whoever holds its token is sent its maker's tries, and answers them.
#[sqlx::test(migrations = "./migrations")]
async fn only_its_maker_gets_a_token_while_its_being_tried(pool: PgPool) {
    let b = Bots::new(pool).await;
    let plants = b.plants(b.c.s.a_general).await;
    let new_token = format!("/v1/installations/{}/token", plants.id);
    let proof = json!({ "proof": { "password": PW } });
    let r = b.c.post_json(&b.bob, &new_token, &proof).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let said = r.text().await.unwrap();
    assert!(
        said.contains("whoever made") && !said.contains("soak"),
        "{said}"
    );
    // The one its maker has goes on, for nothing was changed.
    assert_eq!(b.c.bot_me(&plants.token).await.status(), StatusCode::OK);
    let path = format!("/v1/installations/{}/link", plants.id);
    let r = b.c.post_json(&b.bob, &path, &proof).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let r = b.c.post_json(&b.alice, &new_token, &proof).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
    let r = b.c.post_json(&b.bob, &new_token, &proof).await;
    assert_eq!(r.status(), StatusCode::OK, "as for any app");
}

/// What was asked before goes unanswered, and what waits isn't sent.
#[sqlx::test(migrations = "./migrations")]
async fn it_stops_once_its_maker_may_no_longer_have_it(pool: PgPool) {
    let b = Bots::new(pool).await;
    let (s, general) = (b.c.s, b.c.s.a_general);
    let body = json!({ "name": "Soak", "writes": true });
    let r = b.make(&b.bob, general, body).await;
    let made: MadeBotResponse = r.json().await.unwrap();
    let id = made.installation_id;
    let body = json!({ "code": made.link.code, "computer": "ADA-LAPTOP" });
    let ask = b.c.http.post(b.c.url("/v1/app-links")).json(&body);
    let traded: TradeCodeResponse = ask.send().await.unwrap().json().await.unwrap();
    let token = traded.token;
    assert_eq!(b.open(&b.bob, id).await, StatusCode::NO_CONTENT);

    let of_bot = format!("/v1/bot/channels/{general}/messages");
    let post = |body: &str| json!({ "client_message_id": Uuid::now_v7(), "body": body });
    let r = b.c.post_json(&token, &of_bot, &post("Here")).await;
    let here: Value = r.json().await.unwrap();
    let here = format!("{of_bot}/{}", here["id"].as_str().unwrap());
    let r = b.soak(&b.alice, general, id).await;
    let asked: InteractResponse = r.json().await.unwrap();
    let answer = format!("/v1/bot/interactions/{}/answer", asked.interaction_id);

    b.role(s.bob, "member").await;
    for body in [
        json!({ "later": true }),
        json!({}),
        json!({ "body": "Still here", "ephemeral": true }),
        json!({ "body": "Still here" }),
    ] {
        let r = b.c.post_json(&token, &answer, &body).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{body}");
    }
    let r = b.c.post_json(&token, &of_bot, &post("Still here")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let edit = b.c.http.patch(b.c.url(&here)).bearer_auth(&token);
    let edit = edit.json(&json!({ "body": "Still here" })).send().await;
    assert_eq!(edit.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(b.chat().await, ["Here"]);

    // It connects only now, and what alice asked for was waiting.
    let mut ws = bot_ws::gateway(&b.c, &token).await;
    let sent = bot_ws::next(&mut ws, Duration::from_secs(2)).await;
    assert!(sent.is_none(), "{sent:?}");
    b.role(s.bob, "admin").await;
    let r = b.soak(&b.alice, general, id).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    bot_ws::event(&mut ws).await;
}

/// By its id, which somebody may have from elsewhere.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_thats_being_tried_is_nobody_by_its_id(pool: PgPool) {
    let b = Bots::new(pool).await;
    let plants = b.plants(b.c.s.a_general).await;
    let look = async |token: &str, user: UserId| {
        let r = b.c.get(token, &format!("/v1/users/{user}/profile")).await;
        (r.status(), r.text().await.unwrap())
    };
    let block = async |user: UserId| {
        let url = b.c.url(&format!("/v1/account/blocks/{user}"));
        let r = b.c.http.put(url).bearer_auth(&b.bob).send().await.unwrap();
        r.status()
    };
    let nobody = UserId::new();
    assert_eq!(look(&b.bob, plants.bot).await, look(&b.bob, nobody).await);
    assert_eq!(block(plants.bot).await, block(nobody).await);
    assert_eq!(look(&b.alice, plants.bot).await.0, StatusCode::OK);
    assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
    assert_eq!(look(&b.bob, plants.bot).await.0, StatusCode::OK);
    assert!(block(plants.bot).await.is_success());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_thats_switched_off_isnt_opened(pool: PgPool) {
    let b = Bots::new(pool).await;
    let plants = b.plants(b.c.s.a_general).await;
    let turn = async |to: &str| {
        let path = format!("/v1/installations/{}/{to}", plants.id);
        let r = b.c.post_json(&b.bob, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    turn("disable").await;
    let path = format!("/v1/installations/{}/open", plants.id);
    let r = b.c.post_json(&b.alice, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.text().await.unwrap().contains("switched off"));
    let log = b.c.audit(&b.bob, b.c.s.ws_a).await;
    let opened = |(did, _): &(AuditAction, String)| *did == AuditAction::AppEnabled;
    assert!(!log.iter().any(opened), "{log:?}");
    let look: MadeBotDto = b.look(&b.alice, plants.id).await.json().await.unwrap();
    assert!(look.trying);
    turn("enable").await;
    assert_eq!(b.open(&b.alice, plants.id).await, StatusCode::NO_CONTENT);
}

/// Both need the maker and the bot: neither may hold one of them and wait for the other.
#[sqlx::test(migrations = "./migrations")]
async fn opening_and_a_new_code_at_once_both_work(pool: PgPool) {
    let b = Bots::new(pool).await;
    let plants = b.plants(b.c.s.a_general).await;
    let sql = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = b.c.hold(sql, &[plants.id.as_uuid()]).await;
    let path = format!("/v1/installations/{}/link", plants.id);
    let proof = json!({ "proof": { "password": PW } });
    let code = b.c.post_json(&b.alice, &path, &proof);
    let (opened, code) = (b.c)
        .one_behind_the_other(held, b.open(&b.alice, plants.id), code)
        .await;
    assert_eq!(opened, StatusCode::NO_CONTENT);
    assert_eq!(code.status(), StatusCode::OK);
}
