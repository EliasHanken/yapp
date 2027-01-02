//! A bot that asks for a yes (`asks.v1`), for the tests of that. Included with `#[path]`, next to
//! `support/apps.rs` and `support/peace.rs`, whose helpers it uses.
#![allow(dead_code)]

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::apps::{BotSelfDto, InstallAppResponse};
use yapp_protocol::asks::{AskDto, AskMade, AskState};
use yapp_protocol::http::{HistoryResponse, MessageDto};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

use super::app_support::{manifest_for, names_all};
use super::support::Ctx;

pub const APP: &str = "com.example.shop";
pub const SCOPES: [&str; 3] = ["asks", "commands", "messages:write"];
pub const MORE: &str = "[[commands]]\nname = \"order\"\ndescription = \"Order\"\n\
                    [[actions]]\nid = \"order\"\ntitle = \"Send an order\"\n";
/// What nobody finds but whoever reads the channel.
pub const SECRET: &str = "forty blue mugs";

/// Alice's community, with bob, a member, and ada, an admin for long; and a bot that may ask.
pub struct Shop {
    pub c: Ctx,
    pub channel: ChannelId,
    pub alice: String,
    pub bob: String,
    pub ada: String,
    pub ada_id: UserId,
    pub app: InstallAppResponse,
}

/// An ask that was made, and what a yes to it is for.
pub struct Asked {
    pub made: AskMade,
    pub id: String,
    pub seen: String,
}

impl Shop {
    /// On a server where bots may ask.
    pub async fn new(pool: PgPool) -> Shop {
        Shop::on(pool, true).await
    }

    /// As [`Self::config`] says.
    pub async fn on(pool: PgPool, asks: bool) -> Shop {
        let c = Ctx::with_config(pool, Self::config(asks)).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let (ada_id, ada) = c.joined("ada", c.s.ws_a, "admin").await;
        let app = c.bot_app(&alice, APP, &SCOPES, MORE).await;
        let shop = Shop {
            channel: c.s.a_general,
            c,
            alice,
            bob,
            ada,
            ada_id,
            app,
        };
        shop.since(ada_id, "2 days").await;
        shop
    }

    /// A server where bots may ask or not, and more often than anywhere else.
    pub fn config(asks: bool) -> Config {
        let bot_limits = Budget {
            channel_writes_per_second: 1_000,
            writes_per_minute: 1_000,
            ..Budget::default()
        };
        Config {
            bot_limits,
            asks,
            ..Config::default()
        }
    }

    /// Whether the bot is told that it can ask.
    pub async fn is_told(&self) -> bool {
        let me: BotSelfDto = self.c.bot_me(&self.app.token).await.json().await.unwrap();
        me.features.iter().any(|f| f == "asks.v1")
    }

    pub async fn sql(&self, sql: &'static str, id: Uuid) {
        let done = sqlx::query(sql).bind(id).execute(&self.c.pool).await;
        assert!(done.unwrap().rows_affected() > 0, "{sql}");
    }

    /// `who` has had their role for that long.
    pub async fn since(&self, who: UserId, long: &str) {
        let sql = "UPDATE memberships SET role_since = now() - $2::interval WHERE user_id = $1";
        let set = sqlx::query(sql).bind(who.as_uuid()).bind(long);
        set.execute(&self.c.pool).await.unwrap();
    }

    pub fn words() -> Value {
        json!({
            "client_ask_id": Uuid::now_v7(), "action": "order", "title": "Send this order?",
            "to": "the pottery", "exactly": { "type": "text", "text": SECRET },
            "yes": "send it", "undo": { "can": "no" },
        })
    }

    pub async fn ask_in(&self, channel: ChannelId, words: &Value) -> Response {
        let path = format!("/v1/bot/channels/{channel}/asks");
        self.c.post_json(&self.app.token, &path, words).await
    }

    pub async fn asks(&self) -> Asked {
        let r = self.ask_in(self.channel, &Self::words()).await;
        assert_eq!(
            r.status(),
            StatusCode::CREATED,
            "{}",
            r.text().await.unwrap()
        );
        asked(r).await
    }

    pub async fn takes_back(&self, ask: &Asked) -> StatusCode {
        let path = self.c.url(&format!("/v1/bot/asks/{}", ask.id));
        let r = self
            .c
            .http
            .request(Method::DELETE, path)
            .bearer_auth(&self.app.token);
        r.json(&json!({ "says": "they wrote first" }))
            .send()
            .await
            .unwrap()
            .status()
    }

    /// The message, as bob reads it.
    pub async fn message(&self, id: MessageId) -> MessageDto {
        let path = format!("/v1/channels/{}/messages", self.channel);
        let page: HistoryResponse = self.c.get(&self.bob, &path).await.json().await.unwrap();
        page.messages
            .into_iter()
            .find(|m| m.id == id)
            .expect("in the channel")
    }

    pub async fn now(&self, ask: &Asked) -> AskDto {
        *self.message(ask.made.message_id).await.ask.expect("an ask")
    }

    pub async fn state(&self, ask: &Asked) -> AskState {
        self.now(ask).await.state
    }

    /// The state that's written down, whatever the clock says.
    pub async fn written(&self, ask: &Asked) -> String {
        sqlx::query_scalar("SELECT state FROM app_asks WHERE id = $1")
            .bind(ask.id.parse::<Uuid>().unwrap())
            .fetch_one(&self.c.pool)
            .await
            .unwrap()
    }

    /// Somebody makes a new token for the bot, and it goes on with that.
    pub async fn new_token(&mut self) {
        let r = self
            .c
            .act(&self.alice, self.app.installation.id, "token")
            .await;
        assert!(r.status().is_success());
        let made: Value = r.json().await.unwrap();
        self.app.token = made["token"].as_str().unwrap().to_owned();
    }

    /// The app again, after [`Self::uninstalls`].
    pub async fn installs_again(&mut self) {
        let (ws, app) = (self.c.s.ws_a, self.app.installation.app_id);
        let seen = names_all(&manifest_for(APP, "1.0.0", &SCOPES, MORE));
        let r = self.c.install_as(&self.alice, ws, app, seen).await;
        assert_eq!(r.status(), StatusCode::OK);
        self.app = r.json().await.unwrap();
    }

    pub async fn uninstalls(&self) {
        let path = format!("/v1/installations/{}", self.app.installation.id);
        let r = self.c.delete(&self.alice, &path).await;
        assert!(r.status().is_success());
    }
}

pub async fn asked(r: Response) -> Asked {
    let made: AskMade = r.json().await.unwrap();
    let card = made.card.known().expect("a card we can read");
    Asked {
        id: card.ask_id.to_string(),
        // As the app and the bot kit make it: the server says it to nobody before the yes.
        seen: card.fingerprint().unwrap().to_string(),
        made,
    }
}
