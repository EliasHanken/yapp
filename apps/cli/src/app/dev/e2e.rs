//! `app dev` against a real server (the sqlx test harness, as client-core's tests run
//! it): the pass-through's lines, a caught answer, real edits, deletes and acks passing
//! through, and the forwarder carrying a real interaction to a webhook bot and back
//! (or not acking it when the bot fails).

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use panel_helper::{Output, http};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use url::Url;
use yapp_bot::webhook::{WebhookRequest, WebhookVerifier};
use yapp_bot::{Bot, BotToken, Client, Message, WebhookSecret};
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::bot::BotMemberDto;
use yapp_protocol::events::Event;
use yapp_protocol::http::HistoryResponse;
use yapp_protocol::interactions::InteractionAction;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, seed_basic_with_hash, server_pool};

use super::caught::{Place, Replays};
use super::forwarder::{self, Forwarder};
use super::passthrough::PassThrough;
use super::replay;

const PW: &str = "pw-app-dev-123";
const T: Duration = Duration::from_secs(10);

/// `/hello`, as the templates have it, before `[[commands]]`'s table.
const MANIFEST: &str = "manifest = 1\nid = \"com.example.hello\"\nname = \"Hello\"\n\
                        version = \"1.0.0\"\nhost_api = \"^1\"\n\
                        scopes = [\"commands\", \"messages:write\"]\n\
                        [[commands]]\nname = \"hello\"\ndescription = \"Say hello\"\n";

struct Env {
    srv: Option<RunningServer>,
    pool: PgPool,
    s: Seeded,
    http: reqwest::Client,
    alice: String,
    installed: InstallAppResponse,
    secret: WebhookSecret,
}

impl Env {
    /// A server, and alice's hello app installed in her workspace.
    async fn new(pool: PgPool) -> Env {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        // A command is dropped after 3 s, which a computer that stalls can take between two steps.
        let mut config = Config::default();
        config.delivery.interaction_timeout = Duration::from_secs(120);
        let state = AppState::with_config(server_pool(&pool), config);
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let origin = Url::parse(&format!("http://{}", srv.addr)).unwrap();
        let http = http::client(T).unwrap();
        sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
            .execute(&pool)
            .await
            .unwrap();
        let alice = login(&http, &origin, "alice").await;
        let manifest = json!({ "manifest": MANIFEST });
        let registered: RegisterAppResponse =
            serde_json::from_value(post(&http, &origin, &alice, "/v1/apps", manifest).await)
                .unwrap();
        let install = json!({
            "app_id": registered.app.id,
            "version": "1.0.0",
            "scopes": ["commands", "messages:write"], "proof": { "password": PW }
        });
        let path = format!("/v1/workspaces/{}/apps", s.ws_a);
        let installed =
            serde_json::from_value(post(&http, &origin, &alice, &path, install).await).unwrap();
        Env {
            srv: Some(srv),
            pool,
            s,
            http,
            alice,
            installed,
            secret: WebhookSecret::new(registered.webhook_secret.clone()).unwrap(),
        }
    }

    fn origin(&self) -> Url {
        Url::parse(&format!("http://{}", self.srv.as_ref().unwrap().addr)).unwrap()
    }

    fn token(&self) -> BotToken {
        BotToken::new(self.installed.token.clone()).unwrap()
    }

    async fn login(&self, username: &str) -> String {
        login(&self.http, &self.origin(), username).await
    }

    async fn post(&self, session: &str, path: &str, body: Value) -> Value {
        post(&self.http, &self.origin(), session, path, body).await
    }

    /// What's in #general, as alice sees it.
    async fn general(&self) -> Vec<String> {
        let url = self
            .origin()
            .join(&format!(
                "/v1/channels/{}/messages?limit=50",
                self.s.a_general
            ))
            .unwrap();
        let r = self
            .http
            .get(url)
            .bearer_auth(&self.alice)
            .send()
            .await
            .unwrap();
        let page: HistoryResponse = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        page.messages.into_iter().map(|m| m.body).collect()
    }

    async fn stop(mut self) {
        if let Some(srv) = self.srv.take() {
            srv.shutdown().await.unwrap();
        }
    }
}

async fn login(http: &reqwest::Client, origin: &Url, username: &str) -> String {
    let body = json!({ "username": username, "password": PW });
    let r = post(http, origin, "", "/v1/sessions", body).await;
    r["token"].as_str().unwrap().to_owned()
}

async fn post(
    http: &reqwest::Client,
    origin: &Url,
    session: &str,
    path: &str,
    body: Value,
) -> Value {
    let r = http
        .post(origin.join(path).unwrap())
        .bearer_auth(session)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{path}: {}", r.status());
    serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null)
}

/// An [`Output`] that keeps its lines, and the lines so far.
fn lines() -> (Output, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    (Arc::new(move |l| sink.lock().unwrap().push(l)), lines)
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + T;
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn said(lines: &Mutex<Vec<String>>, needle: &str) -> bool {
    lines.lock().unwrap().iter().any(|l| l.contains(needle))
}

/// The bot of the templates: `/hello` answered in the channel with a button.
fn hello_bot(client: Client) -> Bot {
    Bot::new(client).command("hello", |i| async move {
        let name = i.user().display_name.clone();
        i.reply(Message::text(format!("Hello, {name}!")).button("wave", "Wave back"))
            .await?;
        Ok(())
    })
}

/// Replays as alice, to the env's bot.
async fn context(env: &Env) -> replay::Context {
    let bot = Client::new(env.origin().as_str(), env.token()).unwrap();
    replay::Context {
        bot: bot.me().await.unwrap(),
        me: BotMemberDto {
            id: env.s.alice,
            username: "alice".into(),
            display_name: "Alice".into(),
            avatar: None,
            bot: false,
        },
    }
}

fn hello() -> InteractionAction {
    InteractionAction::Command {
        name: "hello".into(),
        text: String::new(),
        options: Vec::new(),
    }
}

fn general(env: &Env) -> Place<'static> {
    Place {
        channel: env.s.a_general,
        name: "#general",
    }
}

#[tokio::test]
async fn the_pass_through_binds_this_machine_only() {
    let (out, _) = lines();
    let replays = Replays::new(yapp_domain::UserId::new(), Arc::clone(&out));
    let upstream = Url::parse("http://127.0.0.1:9").unwrap();
    let pass = PassThrough::start(upstream, replays, out).await.unwrap();
    assert_eq!(pass.addr().ip(), Ipv4Addr::LOCALHOST);
    assert_eq!(pass.url().host_str(), Some("127.0.0.1"));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn every_call_passes_on_with_one_line_and_no_secret(pool: PgPool) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let replays = Replays::new(env.installed.installation.bot.id, Arc::clone(&out));
    let pass = PassThrough::start(env.origin(), replays, out)
        .await
        .unwrap();
    let bot = Client::new(pass.url().as_str(), env.token()).unwrap();

    let me = bot.me().await.unwrap();
    assert_eq!(me.installation_id, env.installed.installation.id);
    let body = "a body that must never be printed 7f3a";
    bot.post(env.s.a_general, Message::text(body))
        .await
        .unwrap();
    assert!(
        env.general().await.iter().any(|b| b == body),
        "passed on unchanged"
    );
    let refused = bot.members().await.unwrap_err();
    assert!(refused.to_string().contains("MissingScope"), "{refused}");
    let wrong = Client::new(
        pass.url().as_str(),
        BotToken::new("yapp_b_Zx9-not-a-real-token").unwrap(),
    )
    .unwrap();
    assert!(wrong.me().await.is_err());

    let all = lines.lock().unwrap().clone();
    assert_eq!(
        all,
        [
            "[api] GET /v1/bot/me 200",
            "[api] POST /v1/bot/channels/:id/messages 201",
            "[api] GET /v1/bot/members 403 missing_scope",
            "[api] GET /v1/bot/me 401 unauthorized",
        ]
    );
    let joined = all.join("\n");
    for secret in [
        env.installed.token.as_str(),
        &env.installed.token[7..],
        "Zx9",
        "yapp_b_",
        body,
        "Bearer",
        &env.s.a_general.to_string(),
    ] {
        assert!(!joined.contains(secret), "{secret:?} in {joined}");
    }
    env.stop().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_replayed_command_through_the_gateway_is_answered_and_caught(pool: PgPool) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let replays = Replays::new(env.installed.installation.bot.id, Arc::clone(&out));
    let pass = PassThrough::start(env.origin(), Arc::clone(&replays), out)
        .await
        .unwrap();
    // A Rust bot, as `app dev` runs it: its YAPP_SERVER is the pass-through.
    let bot = hello_bot(Client::new(pass.url().as_str(), env.token()).unwrap());
    let running = tokio::spawn(bot.run());
    eventually("the bot's gateway opens", || {
        said(&lines, "[api] GET /v1/bot/gateway 101")
    })
    .await;

    let event = replay::interaction(
        &context(&env).await,
        env.s.a_general,
        hello(),
        OffsetDateTime::now_utc(),
    );
    let Event::Interaction(d) = &event.event else {
        unreachable!()
    };
    replays.replayed(d.interaction_id, general(&env), "/hello", d.expires_at);
    // The relay may still be registering just after the 101.
    let mut sent = pass.gateway().inject(event.clone());
    for _ in 0..40 {
        if sent.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        sent = pass.gateway().inject(event.clone());
    }
    sent.unwrap();

    eventually("the answer is caught", || {
        said(
            &lines,
            "caught: to /hello, the bot would post in #general: Hello, Alice! [Wave back: wave]",
        )
    })
    .await;
    eventually("the bot's ack stays here", || {
        said(&lines, "the bot handled the interaction event")
    })
    .await;
    assert!(said(
        &lines,
        "[api] POST /v1/bot/interactions/:id/answer 200 (caught, not sent)"
    ));
    assert!(
        !env.general().await.iter().any(|b| b.starts_with("Hello")),
        "never reached the server"
    );
    running.abort();
    env.stop().await;
}

/// A webhook bot, as the TypeScript and Python templates are: checks each webhook with
/// the app's secret, and answers through the pass-through.
async fn webhook_bot(bot: Bot, secret: WebhookSecret) -> u16 {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let bot = Arc::new(bot);
    let verifier = Arc::new(WebhookVerifier::new(secret));
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (bot, verifier) = (Arc::clone(&bot), Arc::clone(&verifier));
            tokio::spawn(async move {
                let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                    let (bot, verifier) = (Arc::clone(&bot), Arc::clone(&verifier));
                    async move {
                        let (parts, body) = req.into_parts();
                        let body = body.collect().await.unwrap().to_bytes();
                        let header =
                            |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
                        let request = WebhookRequest::from_headers(header, &body);
                        let status = bot.handle_webhook(&verifier, &request).await;
                        let mut answer = Response::new(Full::new(Bytes::new()));
                        *answer.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
                        Ok::<_, std::convert::Infallible>(answer)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    port
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_real_interaction_reaches_a_webhook_bot_signed_and_is_acked(pool: PgPool) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let replays = Replays::new(env.installed.installation.bot.id, Arc::clone(&out));
    let pass = PassThrough::start(env.origin(), Arc::clone(&replays), Arc::clone(&out))
        .await
        .unwrap();
    let bot = hello_bot(Client::new(pass.url().as_str(), env.token()).unwrap());
    let port = webhook_bot(bot, env.secret.clone()).await;
    let forwarder = Arc::new(Forwarder::new(port, env.secret.clone()).unwrap());
    let gateway = tokio::spawn(forwarder::run(
        env.origin(),
        env.token(),
        Arc::clone(&forwarder),
        out,
    ));

    // bob uses /hello in #general, as the app would; the gateway may still be opening.
    let bob = env.login("bob").await;
    let path = format!("/v1/channels/{}/interactions", env.s.a_general);
    let (mut asked, mut answered) = (0, false);
    for _ in 0..5 {
        let use_hello = json!({
            "type": "command",
            "installation_id": env.installed.installation.id,
            "name": "hello",
            "text": "",
        });
        env.post(&bob, &path, use_hello).await;
        asked += 1;
        tokio::time::sleep(Duration::from_secs(1)).await;
        if env.general().await.iter().any(|b| b == "Hello, Bob!") {
            answered = true;
            break;
        }
    }
    assert!(
        answered,
        "the bot answered through the forwarder: {:?}",
        lines.lock().unwrap()
    );
    assert!(said(&lines, "[event] interaction: the bot answered 200"));
    assert!(said(
        &lines,
        "[api] POST /v1/bot/interactions/:id/answer 200"
    ));
    // Acked: the server forgets a delivered event.
    let pool = env.pool.clone();
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let (left,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM app_events WHERE dead_at IS NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        if left == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{left} events never acked"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // A replayed /hello goes to the same bot by webhook; its answer is caught.
    let event = replay::interaction(
        &context(&env).await,
        env.s.a_general,
        hello(),
        OffsetDateTime::now_utc(),
    );
    let Event::Interaction(d) = &event.event else {
        unreachable!()
    };
    replays.replayed(d.interaction_id, general(&env), "/hello", d.expires_at);
    assert_eq!(forwarder.forward(&event).await, Ok(200));
    assert!(said(
        &lines,
        "caught: to /hello, the bot would post in #general: Hello, Alice!"
    ));
    // Only bob's real ones: on a slow computer bob asked more than once, and each is
    // answered at most once.
    let posted = env.general().await;
    let to_bob = posted.iter().filter(|b| *b == "Hello, Bob!").count();
    assert!((1..=asked).contains(&to_bob), "asked {asked}: {posted:?}");
    assert!(!posted.iter().any(|b| b == "Hello, Alice!"), "{posted:?}");
    gateway.abort();
    env.stop().await;
}

/// The interaction events the server still holds for a bot (not acked, not dead).
async fn unacked(pool: &PgPool) -> i64 {
    let (left,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM app_events WHERE dead_at IS NULL AND type = 'interaction'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    left
}

/// bob uses `/hello` in #general until `done` (the gateway may still be opening).
async fn bob_uses_hello_until(env: &Env, done: impl Fn() -> bool) {
    let bob = env.login("bob").await;
    let path = format!("/v1/channels/{}/interactions", env.s.a_general);
    for _ in 0..5 {
        let use_hello = json!({
            "type": "command",
            "installation_id": env.installed.installation.id,
            "name": "hello",
            "text": "",
        });
        env.post(&bob, &path, use_hello).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    panic!("bob's /hello never got through");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_real_events_ack_goes_through_the_relay_to_the_server(pool: PgPool) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let replays = Replays::new(env.installed.installation.bot.id, Arc::clone(&out));
    let pass = PassThrough::start(env.origin(), replays, out)
        .await
        .unwrap();
    let bot = hello_bot(Client::new(pass.url().as_str(), env.token()).unwrap());
    let running = tokio::spawn(bot.run());
    eventually("the bot's gateway opens", || {
        said(&lines, "[api] GET /v1/bot/gateway 101")
    })
    .await;

    bob_uses_hello_until(&env, || {
        said(&lines, "[api] POST /v1/bot/interactions/:id/answer 200")
    })
    .await;
    assert!(env.general().await.iter().any(|b| b == "Hello, Bob!"));
    let deadline = tokio::time::Instant::now() + T;
    while unacked(&env.pool).await > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the ack never arrived"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !said(&lines, "[replay]"),
        "a real event is never taken for a replay"
    );
    running.abort();
    env.stop().await;
}

/// A webhook bot that answers every webhook with `status`, after `delay`.
async fn failing_webhook_bot(status: u16, delay: Duration) -> u16 {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let service =
                    hyper::service::service_fn(move |_req: Request<Incoming>| async move {
                        tokio::time::sleep(delay).await;
                        let mut answer = Response::new(Full::new(Bytes::new()));
                        *answer.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
                        Ok::<_, std::convert::Infallible>(answer)
                    });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    port
}

async fn an_event_the_webhook_bot_fails_stays_unacked(
    pool: PgPool,
    forwarder: impl FnOnce(&Env, u16) -> Forwarder,
    status: u16,
    delay: Duration,
    line: &str,
) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let port = failing_webhook_bot(status, delay).await;
    let forwarder = Arc::new(forwarder(&env, port));
    let gateway = tokio::spawn(forwarder::run(env.origin(), env.token(), forwarder, out));

    bob_uses_hello_until(&env, || said(&lines, line)).await;
    // Had the bot taken it, its ack would be in long before this.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(unacked(&env.pool).await >= 1, "{:?}", lines.lock().unwrap());
    gateway.abort();
    env.stop().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_event_the_webhook_bot_refuses_stays_unacked(pool: PgPool) {
    an_event_the_webhook_bot_fails_stays_unacked(
        pool,
        |env, port| Forwarder::new(port, env.secret.clone()).unwrap(),
        500,
        Duration::ZERO,
        "[event] interaction: the bot answered 500",
    )
    .await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_event_the_webhook_bot_is_too_slow_for_stays_unacked(pool: PgPool) {
    an_event_the_webhook_bot_fails_stays_unacked(
        pool,
        |env, port| {
            Forwarder::with_timeout(port, env.secret.clone(), Duration::from_millis(300)).unwrap()
        },
        200,
        Duration::from_secs(3),
        "the server will send it again",
    )
    .await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn editing_and_deleting_a_real_message_pass_through(pool: PgPool) {
    let env = Env::new(pool).await;
    let (out, lines) = lines();
    let replays = Replays::new(env.installed.installation.bot.id, Arc::clone(&out));
    let pass = PassThrough::start(env.origin(), replays, out)
        .await
        .unwrap();
    let bot = Client::new(pass.url().as_str(), env.token()).unwrap();

    let posted = bot
        .post(env.s.a_general, Message::text("first draft"))
        .await
        .unwrap();
    // The server allows an app one write a second in a channel.
    let pace = Duration::from_millis(1100);
    tokio::time::sleep(pace).await;
    bot.edit(env.s.a_general, posted.id, Message::text("second draft"))
        .await
        .unwrap();
    assert!(env.general().await.iter().any(|b| b == "second draft"));
    tokio::time::sleep(pace).await;
    bot.delete(env.s.a_general, posted.id).await.unwrap();
    assert!(!env.general().await.iter().any(|b| b.ends_with("draft")));

    let all = lines.lock().unwrap().clone();
    assert_eq!(all[0], "[api] POST /v1/bot/channels/:id/messages 201");
    assert_eq!(
        all[1],
        "[api] PATCH /v1/bot/channels/:id/messages/:message_id 200"
    );
    assert!(
        all[2].starts_with("[api] DELETE /v1/bot/channels/:id/messages/:message_id 20"),
        "{all:?}"
    );
    assert!(!all.join("\n").contains("caught"), "{all:?}");
    env.stop().await;
}
