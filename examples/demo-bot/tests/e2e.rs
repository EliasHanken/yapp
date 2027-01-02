//! The demo bot end to end, against the real server and a Postgres test database: its
//! manifest (the file beside the crate) is registered and installed, the bot runs on the
//! SDK's gateway client, and people use it through the HTTP API, as the app does.
//!
//! - `/roll 2d6` gets an answer in the channel with **Roll again** and **Only me**; Roll
//!   again rolls once more, as whoever pressed it, changing that message in place.
//! - `/standup` posts a card and sets the Details widget; **Check in** on either adds the
//!   person and redraws both.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::macros::datetime;
use yapp_bot::{BotToken, Client};
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::http::{HistoryResponse, LoginResponse, MessageDto};
use yapp_protocol::interactions::ComponentDto;
use yapp_protocol::widgets::{WidgetDto, WidgetNode, WidgetsResponse};
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::testing::{Seeded, seed_basic_with_hash, server_pool};

const PW: &str = "pw-demo-bot-e2e";
const MANIFEST: &str = include_str!("../yapp-app.toml");

struct World {
    srv: RunningServer,
    http: reqwest::Client,
    s: Seeded,
    installation: yapp_domain::InstallationId,
    clock: Clock,
}

/// The bot's clock, which stands still until the test moves it.
#[derive(Clone)]
struct Clock(Arc<AtomicI64>);

impl Clock {
    fn at(now: OffsetDateTime) -> Clock {
        Clock(Arc::new(AtomicI64::new(now.unix_timestamp())))
    }

    fn set(&self, now: OffsetDateTime) {
        self.0.store(now.unix_timestamp(), Ordering::SeqCst);
    }

    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(self.0.load(Ordering::SeqCst)).unwrap()
    }
}

impl World {
    /// A seeded server; alice registers the demo bot and installs it into `ws_a`; the bot
    /// runs on the gateway.
    async fn new(pool: PgPool) -> (World, String) {
        // Shown only when a test fails.
        let _ = tracing_subscriber::fmt()
            .with_env_filter("yapp_bot=debug,yapp_demo_bot=debug,yapp_server=warn")
            .with_test_writer()
            .try_init();
        let hash = yapp_server::auth::hash_password(PW).unwrap();
        let s = seed_basic_with_hash(&pool, &hash).await;
        let config = Config {
            delivery: DeliveryConfig {
                poll: Duration::from_millis(50),
                ..DeliveryConfig::default()
            },
            ..Config::default()
        };
        let srv = spawn(
            AppState::with_config(server_pool(&pool), config),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        // Registering apps is for instance admins.
        let alice = yapp_domain::Username::parse("alice").unwrap();
        assert!(
            yapp_server::invites::set_instance_admin(&pool, &alice, true)
                .await
                .unwrap()
        );
        let mut w = World {
            srv,
            http: http(),
            s,
            installation: yapp_domain::InstallationId::new(),
            clock: Clock::at(datetime!(2026-12-16 09:00 UTC)),
        };
        let alice = w.login("alice").await;

        let r = w
            .post(&alice, "/v1/apps", json!({ "manifest": MANIFEST }))
            .await;
        assert_eq!(r.status(), StatusCode::OK, "register");
        let app: RegisterAppResponse = r.json().await.unwrap();
        let manifest = yapp_app_manifest::Manifest::from_toml(MANIFEST).unwrap();
        let scopes: Vec<String> = manifest.scopes().iter().map(|s| s.to_string()).collect();
        let r = w
            .post(
                &alice,
                &format!("/v1/workspaces/{}/apps", w.s.ws_a),
                json!({ "app_id": app.app.id, "version": manifest.version().to_string(), "scopes": scopes, "proof": { "password": PW } }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK, "install");
        let installed: InstallAppResponse = r.json().await.unwrap();
        w.installation = installed.installation.id;

        let client = Client::new(
            &format!("http://{}", w.srv.addr),
            BotToken::new(installed.token).unwrap(),
        )
        .unwrap();
        let clock = w.clock.clone();
        let bot = yapp_demo_bot::bot_with_clock(client, move || clock.now());
        tokio::spawn(yapp_bot::gateway::run(
            Arc::new(bot),
            yapp_bot::gateway::Options {
                min_backoff: Duration::from_millis(20),
                ..Default::default()
            },
        ));
        (w, alice)
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.srv.addr, path)
    }

    async fn login(&self, user: &str) -> String {
        let r = self
            .http
            .post(self.url("/v1/sessions"))
            .json(&json!({ "username": user, "password": PW }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<LoginResponse>().await.unwrap().token
    }

    async fn post(&self, token: &str, path: &str, body: Value) -> reqwest::Response {
        self.http
            .post(self.url(path))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, token: &str, path: &str) -> T {
        let r = self
            .http
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.json().await.unwrap()
    }

    /// Use the app in `ws_a`'s #general, as `token`'s person.
    async fn interact(&self, token: &str, body: Value) {
        let path = format!("/v1/channels/{}/interactions", self.s.a_general);
        let r = self.post(token, &path, body).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
    }

    async fn command(&self, token: &str, name: &str, text: &str) {
        let body = json!({ "type": "command", "installation_id": self.installation,
                           "name": name, "text": text });
        self.interact(token, body).await;
    }

    async fn bot_messages(&self, token: &str) -> Vec<MessageDto> {
        let path = format!("/v1/channels/{}/messages?limit=50", self.s.a_general);
        let page: HistoryResponse = self.get(token, &path).await;
        page.messages
            .into_iter()
            .filter(|m| m.author.username == "demo-bot")
            .collect()
    }

    async fn standup(&self, token: &str) -> Option<WidgetDto> {
        let path = format!("/v1/channels/{}/widgets", self.s.a_general);
        let r: WidgetsResponse = self.get(token, &path).await;
        r.widgets.into_iter().find(|w| w.widget_id == "standup")
    }
}

fn http() -> reqwest::Client {
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(yapp_server::tls::crypto_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .build()
        .unwrap()
}

/// Ask until `check` says yes, for up to `within`.
async fn eventually<T, F, Fut>(within: Duration, mut check: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if let Some(found) = check().await {
            return Some(found);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn button_ids(m: &MessageDto) -> Vec<&str> {
    m.components
        .iter()
        .filter_map(|c| match c {
            ComponentDto::Button(b) => Some(b.custom_id.as_str()),
            _ => None,
        })
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_demo_bot_answers_roll_in_the_channel_with_its_buttons(pool: PgPool) {
    let (w, alice) = World::new(pool).await;

    // The bot may still be connecting: an interaction it never saw expires in 3 s, so
    // try again until it answers.
    let mut answer = None;
    for _ in 0..4 {
        w.command(&alice, "roll", "2d6").await;
        answer = eventually(Duration::from_secs(4), || async {
            w.bot_messages(&alice).await.into_iter().next()
        })
        .await;
        if answer.is_some() {
            break;
        }
    }
    let answer = answer.expect("the bot answered /roll 2d6");
    assert!(
        answer.body.starts_with("Alice rolled 2d6: "),
        "{}",
        answer.body
    );
    let again_id = button_ids(&answer)[0].to_owned();
    assert!(again_id.starts_with("roll-again:2d6/1/"), "{again_id}");
    assert_eq!(button_ids(&answer)[1], "roll-me:2d6");

    // Roll again, as bob: the same message now shows bob's roll, with a quiet line of
    // the one before, and nothing new is posted.
    let bob = w.login("bob").await;
    let posted = w.bot_messages(&alice).await.len();
    let body = json!({ "type": "button", "message_id": answer.id, "custom_id": again_id });
    w.interact(&bob, body).await;
    let again = eventually(Duration::from_secs(4), || async {
        w.bot_messages(&alice)
            .await
            .into_iter()
            .find(|m| m.id == answer.id && m.body.starts_with("Bob rolled 2d6: "))
    })
    .await
    .expect("Roll again rolled for bob in place");
    assert_eq!(
        w.bot_messages(&alice).await.len(),
        posted,
        "nothing new posted"
    );
    let note = again.components.iter().find_map(|c| match c {
        ComponentDto::Note(n) => Some(n.text.clone()),
        _ => None,
    });
    let first_total = again_id.rsplit('/').next().unwrap().to_owned();
    assert_eq!(
        note,
        Some(format!("Rolled 2 times · earlier {first_total}"))
    );
    assert!(button_ids(&again)[0].starts_with("roll-again:2d6/2/"));

    // Not dice: only the person hears about it, nothing new in the channel.
    let before = w.bot_messages(&alice).await.len();
    w.command(&alice, "roll", "lots").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(w.bot_messages(&alice).await.len(), before);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_standup_widget_updates_after_check_in(pool: PgPool) {
    let (w, alice) = World::new(pool).await;

    let mut opened = None;
    for _ in 0..4 {
        w.command(&alice, "standup", "").await;
        opened = eventually(Duration::from_secs(4), || w.standup(&alice)).await;
        if opened.is_some() {
            break;
        }
    }
    let opened = opened.expect("/standup set the widget");
    assert_eq!(opened.title, "Standup");
    assert!(
        matches!(&opened.content[0], WidgetNode::Heading { text } if text.starts_with("Standup · ")),
        "{:?}",
        opened.content
    );
    assert_eq!(
        opened.content[1],
        WidgetNode::text("Nobody has checked in yet.")
    );
    // alice and bob are people; the bot doesn't count.
    assert!(matches!(
        opened.content[2],
        WidgetNode::Progress {
            value: 0,
            max: 2,
            ..
        }
    ));
    let said = announcement(&w, &alice).await;
    assert_eq!(
        said.body,
        "Alice opened today's standup: 0 of 2 checked in."
    );
    assert_eq!(button_ids(&said), ["check-in"]);
    assert_eq!(people_on_card(&said), []);

    let bob = w.login("bob").await;
    let check_in = json!({ "type": "widget_button", "installation_id": w.installation,
                           "widget_id": "standup", "custom_id": "check-in" });
    w.interact(&bob, check_in.clone()).await;
    let updated = eventually(Duration::from_secs(4), || async {
        w.standup(&alice).await.filter(|s| s.rev > opened.rev)
    })
    .await
    .expect("the widget was redrawn after Check in");
    assert_eq!(
        updated.content[1],
        WidgetNode::List {
            items: vec![WidgetNode::text("Bob")]
        }
    );
    assert_eq!(
        updated.content[2],
        WidgetNode::Progress {
            label: Some("1 of 2 checked in".into()),
            value: 1,
            max: 2
        }
    );

    // The message's card changed in place too.
    let now = eventually(Duration::from_secs(4), || async {
        let m = announcement(&w, &alice).await;
        (m.body != said.body).then_some(m)
    })
    .await
    .expect("the message was redrawn after Check in");
    assert_eq!((now.id, now.seq), (said.id, said.seq));
    assert_eq!(now.body, "Alice opened today's standup: 1 of 2 checked in.");
    assert_eq!(people_on_card(&now), [w.s.bob]);

    // Checking in twice changes nothing.
    w.interact(&bob, check_in).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(w.standup(&alice).await.unwrap().rev, updated.rev);

    // The button on the message does the same as the widget's.
    let press = json!({ "type": "button", "message_id": said.id, "custom_id": "check-in" });
    w.interact(&alice, press).await;
    let both = eventually(Duration::from_secs(6), || async {
        let m = announcement(&w, &alice).await;
        (people_on_card(&m).len() == 2).then_some(m)
    })
    .await
    .expect("alice is on the card");
    assert_eq!(people_on_card(&both), [w.s.bob, w.s.alice]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_standup_goes_on_after_its_message_is_deleted(pool: PgPool) {
    let (w, alice) = World::new(pool).await;
    let mut opened = None;
    for _ in 0..4 {
        w.command(&alice, "standup", "").await;
        opened = eventually(Duration::from_secs(4), || w.standup(&alice)).await;
        if opened.is_some() {
            break;
        }
    }
    let opened = opened.expect("/standup set the widget");
    let said = announcement(&w, &alice).await;
    let path = format!("/v1/channels/{}/messages/{}", w.s.a_general, said.id);
    let r = (w.http.delete(w.url(&path)).bearer_auth(&alice).send().await).unwrap();
    assert!(r.status().is_success(), "{}", r.status());

    let bob = w.login("bob").await;
    let check_in = json!({ "type": "widget_button", "installation_id": w.installation,
                           "widget_id": "standup", "custom_id": "check-in" });
    w.interact(&bob, check_in).await;
    let updated = eventually(Duration::from_secs(4), || async {
        w.standup(&alice).await.filter(|s| s.rev > opened.rev)
    })
    .await
    .expect("the widget still follows the board");
    let bob_in = WidgetNode::text("Bob");
    assert_eq!(
        updated.content[1],
        WidgetNode::List {
            items: vec![bob_in]
        }
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_check_in_after_midnight_counts_on_the_standup_it_was_pressed_on(pool: PgPool) {
    let (w, alice) = World::new(pool).await;
    w.clock.set(datetime!(2026-12-16 23:59:58 UTC));
    let mut opened = None;
    for _ in 0..4 {
        w.command(&alice, "standup", "").await;
        opened = eventually(Duration::from_secs(4), || w.standup(&alice)).await;
        if opened.is_some() {
            break;
        }
    }
    let opened = opened.expect("/standup set the widget");
    let said = announcement(&w, &alice).await;

    w.clock.set(datetime!(2026-12-17 00:00:01 UTC));
    let bob = w.login("bob").await;
    let press = json!({ "type": "button", "message_id": said.id, "custom_id": "check-in" });
    w.interact(&bob, press).await;
    let updated = eventually(Duration::from_secs(4), || async {
        w.standup(&alice).await.filter(|s| s.rev > opened.rev)
    })
    .await
    .expect("the widget was redrawn after Check in");
    assert_eq!(
        updated.content[0], opened.content[0],
        "still the same day's"
    );
    let now = announcement(&w, &alice).await;
    assert_eq!(now.id, said.id);
    assert_eq!(now.body, "Alice opened today's standup: 1 of 2 checked in.");
    assert_eq!(people_on_card(&now), [w.s.bob]);
}

/// The message `/standup` posted.
async fn announcement(w: &World, token: &str) -> MessageDto {
    (w.bot_messages(token).await.into_iter())
        .find(|m| m.body.starts_with("Alice opened today's standup"))
        .expect("said so in the channel")
}

/// The people on `m`'s card, in order.
fn people_on_card(m: &MessageDto) -> Vec<yapp_domain::UserId> {
    let card = m.components.iter().find_map(|c| match c {
        ComponentDto::Card(card) => Some(&card.content),
        _ => None,
    });
    (card.expect("a card").iter())
        .filter_map(|node| match node {
            WidgetNode::People { ids, .. } => Some(ids.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reminder_with_typed_options_is_posted_when_due(pool: PgPool) {
    let (w, alice) = World::new(pool).await;
    let mut posted = None;
    for _ in 0..4 {
        // Two seconds ahead, as the person's app sends a time it read.
        let at = OffsetDateTime::now_utc() + time::Duration::seconds(2);
        let at = at
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let body = json!({
            "type": "command",
            "installation_id": w.installation,
            "name": "remind",
            "options": [
                { "name": "who", "value": "@bob" },
                { "name": "when", "value": at },
                { "name": "what", "value": "stretch" },
            ],
        });
        w.interact(&alice, body).await;
        posted = eventually(Duration::from_secs(6), || async {
            (w.bot_messages(&alice).await.into_iter())
                .find(|m| m.body.starts_with("@bob, Alice asked me to remind you"))
        })
        .await;
        if posted.is_some() {
            break;
        }
    }
    let posted = posted.expect("the reminder was posted");
    assert_eq!(posted.body, "@bob, Alice asked me to remind you: stretch");
}
