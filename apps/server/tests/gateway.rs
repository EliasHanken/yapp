#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use sqlx::PgPool;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{ChannelId, ClientMessageId, MessageBody, Seq};
use yapp_protocol::gateway::{ClientFrame, Hello, Ready, ServerFrame, close};
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::create_session;
use yapp_server::messaging::post_message;
use yapp_server::testing::{Seeded, seed_basic, server_pool};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Ctx {
    srv: Option<RunningServer>,
    pool: PgPool,
    s: Seeded,
}

/// The product's own time to say hello (5 s) stays. It was 300 ms here, and a busy machine
/// took longer between a test's connecting and its hello: the server closed with
/// HELLO_TIMEOUT, which on Windows arrives as a connection reset and no close code.
fn test_config() -> Config {
    Config {
        sends_per_user: (100_000, Duration::from_secs(1)),
        ..Config::default()
    }
}

impl Ctx {
    async fn new(pool: PgPool) -> Ctx {
        Self::with_config(pool, test_config()).await
    }
    async fn with_config(pool: PgPool, config: Config) -> Ctx {
        let pool = server_pool(&pool);
        let s = seed_basic(&pool).await;
        let srv = spawn(
            AppState::with_config(pool.clone(), config),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        Ctx {
            srv: Some(srv),
            pool,
            s,
        }
    }
    fn srv(&self) -> &RunningServer {
        self.srv.as_ref().unwrap()
    }
    fn ws_url(&self) -> String {
        format!("ws://{}/v1/gateway", self.srv().addr)
    }
    async fn token(&self, user: yapp_domain::UserId) -> String {
        create_session(&self.pool, user, None).await.unwrap().0
    }
    async fn connect_raw(&self) -> Ws {
        tokio_tungstenite::connect_async(self.ws_url())
            .await
            .unwrap()
            .0
    }
    /// Connect, say hello, and consume `ready`.
    async fn connect(&self, user: yapp_domain::UserId, resume: BTreeMap<ChannelId, Seq>) -> Ws {
        self.connect_with(user, resume, BTreeMap::new()).await
    }
    /// As [`connect`](Self::connect), also naming the revision each channel is caught up to.
    async fn connect_with(
        &self,
        user: yapp_domain::UserId,
        resume: BTreeMap<ChannelId, Seq>,
        revisions: BTreeMap<ChannelId, u64>,
    ) -> Ws {
        // The session first, so no database write comes between connecting and hello.
        let token = self.token(user).await;
        let mut ws = self.connect_raw().await;
        let hello = ClientFrame::Hello(Hello {
            protocol: 1,
            token,
            features: vec!["resume.v1".into()],
            resume,
            revisions,
        });
        ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
        assert_eq!(ready(&mut ws).await.features, vec!["resume.v1".to_string()]);
        ws
    }
    /// Say hello as `token`, caught up with `ch` but for every edit in it.
    async fn hello_missing_edits(&self, ws: &mut Ws, token: String, ch: ChannelId, latest: i64) {
        let hello = ClientFrame::Hello(Hello {
            protocol: 1,
            token,
            features: vec![],
            resume: BTreeMap::from([(ch, Seq::try_from(latest).unwrap())]),
            revisions: BTreeMap::new(),
        });
        ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
    }
    /// `count` messages in `ch`, each edited to `body` since, in order.
    async fn edited_messages(&self, ch: ChannelId, count: i64, body: &str) {
        for i in 0..count {
            self.post(self.s.alice, ch, &format!("m{i}")).await;
        }
        sqlx::query(
            "UPDATE messages SET rev = seq, edited_at = now(), body = $2 WHERE channel_id = $1",
        )
        .bind(ch.as_uuid())
        .bind(body)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query("UPDATE channels SET last_rev = last_seq WHERE id = $1")
            .bind(ch.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }
    async fn post(&self, user: yapp_domain::UserId, ch: ChannelId, text: &str) -> Seq {
        let out = post_message(
            &self.pool,
            user,
            ch,
            ClientMessageId::new(),
            MessageBody::parse(text).unwrap(),
        )
        .await
        .unwrap();
        out.message().unwrap().seq.expect("a channel message")
    }
    /// Post through the HTTP API so the hub publishes.
    async fn post_http(&self, token: &str, ch: ChannelId, text: &str) -> reqwest::StatusCode {
        support::http()
            .post(format!(
                "http://{}/v1/channels/{ch}/messages",
                self.srv().addr
            ))
            .bearer_auth(token)
            .json(&json!({"client_message_id": ClientMessageId::new(), "body": text}))
            .send()
            .await
            .unwrap()
            .status()
    }
}

/// Next decoded server frame, or None on timeout / close.
async fn next_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

/// The server's `ready`, which must be the first frame. It waits long enough for a busy
/// machine, and a failure says what came instead: another frame, a close code, a reset
/// connection or nothing.
async fn ready(ws: &mut Ws) -> Ready {
    let came = tokio::time::timeout(Duration::from_secs(10), ws.next()).await;
    if let Ok(Some(Ok(Message::Text(t)))) = &came
        && let Ok(Some(ServerFrame::Ready(ready))) = ServerFrame::decode(t)
    {
        return ready;
    }
    panic!("expected ready, got {came:?}");
}

/// Read until the socket closes; return the close code.
async fn close_code(ws: &mut Ws, wait: Duration) -> Option<u16> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(Message::Close(Some(f))))) => return Some(u16::from(f.code)),
            Ok(Some(Ok(Message::Close(None)))) | Ok(None) | Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(_))) => continue,
            Err(_) => panic!("socket did not close within {wait:?}"),
        }
    }
}

fn seqs(frames: &[ServerFrame]) -> Vec<i64> {
    frames
        .iter()
        .filter_map(|f| match f {
            ServerFrame::MessageCreated { message } => Some(message.seq.unwrap().get()),
            _ => None,
        })
        .collect()
}

async fn drain(ws: &mut Ws, wait: Duration) -> Vec<ServerFrame> {
    let mut out = Vec::new();
    while let Some(f) = next_frame(ws, wait).await {
        out.push(f);
    }
    out
}

#[sqlx::test(migrations = "./migrations")]
async fn hello_timeout_closes_4005(pool: PgPool) {
    let config = Config {
        hello_timeout: Duration::from_millis(300),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let mut ws = c.connect_raw().await;
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::HELLO_TIMEOUT)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn bad_token_closes_4000(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut ws = c.connect_raw().await;
    let hello = json!({"t": "hello", "d": {"protocol": 1, "token": "yapp_s_nope", "features": [], "resume": {}}});
    ws.send(Message::text(hello.to_string())).await.unwrap();
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::AUTH_FAILED)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn unsupported_protocol_closes_4001(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let token = c.token(c.s.alice).await;
    let mut ws = c.connect_raw().await;
    let hello =
        json!({"t": "hello", "d": {"protocol": 99, "token": token, "features": [], "resume": {}}});
    ws.send(Message::text(hello.to_string())).await.unwrap();
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::UNSUPPORTED_PROTOCOL)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn garbage_and_second_hello_close_4002(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut ws = c.connect_raw().await;
    ws.send(Message::text("{not json")).await.unwrap();
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::BAD_FRAME)
    );
    let mut ws = c.connect(c.s.bob, BTreeMap::new()).await;
    let again =
        json!({"t": "hello", "d": {"protocol": 1, "token": "x", "features": [], "resume": {}}});
    ws.send(Message::text(again.to_string())).await.unwrap();
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::BAD_FRAME)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn live_message_reaches_other_member_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut bob = c.connect(c.s.bob, BTreeMap::new()).await;
    let alice_token = c.token(c.s.alice).await;
    assert_eq!(
        c.post_http(&alice_token, c.s.a_general, "hi bob").await,
        reqwest::StatusCode::CREATED
    );
    let frames = drain(&mut bob, Duration::from_millis(500)).await;
    assert_eq!(seqs(&frames), vec![1]);
    match &frames[0] {
        ServerFrame::MessageCreated { message } => {
            assert_eq!(message.body, "hi bob");
            assert_eq!(message.author.id, c.s.alice);
        }
        f => panic!("unexpected {f:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn non_member_never_receives_foreign_channel_events(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut carol = c.connect(c.s.carol, BTreeMap::new()).await;
    let mut bob = c.connect(c.s.bob, BTreeMap::new()).await;
    let alice_token = c.token(c.s.alice).await;
    c.post_http(&alice_token, c.s.a_general, "for ws_a").await;
    c.post_http(&alice_token, c.s.a_private, "for alice only")
        .await;
    assert!(
        drain(&mut carol, Duration::from_millis(500))
            .await
            .is_empty()
    );
    let bob_frames = drain(&mut bob, Duration::from_millis(500)).await;
    assert_eq!(bob_frames.len(), 1, "bob gets #general only, not #private");
}

#[sqlx::test(migrations = "./migrations")]
async fn resume_replays_only_missing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    for i in 1..=10 {
        c.post(c.s.alice, c.s.a_general, &format!("m{i}")).await;
    }
    let mut resume = BTreeMap::new();
    resume.insert(c.s.a_general, Seq::try_from(3).unwrap());
    let mut bob = c.connect(c.s.bob, resume).await;
    let frames = drain(&mut bob, Duration::from_millis(500)).await;
    assert_eq!(seqs(&frames), (4..=10).collect::<Vec<_>>());
}

#[sqlx::test(migrations = "./migrations")]
async fn resume_far_behind_gets_channel_reset(pool: PgPool) {
    let c = Ctx::new(pool).await;
    for i in 1..=600 {
        c.post(c.s.alice, c.s.a_general, &format!("m{i}")).await;
    }
    let mut resume = BTreeMap::new();
    resume.insert(c.s.a_general, Seq::ZERO);
    let mut bob = c.connect(c.s.bob, resume).await;
    let frames = drain(&mut bob, Duration::from_millis(500)).await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(
        frames[0],
        ServerFrame::ChannelReset {
            channel_id: c.s.a_general,
            latest_seq: Seq::try_from(600).unwrap()
        }
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn resume_ahead_of_server_gets_channel_reset(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.post(c.s.alice, c.s.a_general, "only one").await;
    let mut resume = BTreeMap::new();
    resume.insert(c.s.a_general, Seq::try_from(50).unwrap());
    let mut bob = c.connect(c.s.bob, resume).await;
    let frames = drain(&mut bob, Duration::from_millis(500)).await;
    assert_eq!(
        frames,
        vec![ServerFrame::ChannelReset {
            channel_id: c.s.a_general,
            latest_seq: Seq::try_from(1).unwrap()
        }]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn resume_foreign_channel_gets_unavailable(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.post(c.s.alice, c.s.a_general, "secret").await;
    let missing = ChannelId::new();
    let mut resume = BTreeMap::new();
    resume.insert(c.s.a_general, Seq::ZERO);
    resume.insert(missing, Seq::ZERO);
    let mut carol = c.connect(c.s.carol, resume).await;
    let mut frames = drain(&mut carol, Duration::from_millis(500)).await;
    frames.sort_by_key(|f| format!("{f:?}"));
    let mut expected = vec![
        ServerFrame::ChannelUnavailable {
            channel_id: c.s.a_general,
        },
        ServerFrame::ChannelUnavailable {
            channel_id: missing,
        },
    ];
    expected.sort_by_key(|f| format!("{f:?}"));
    assert_eq!(frames, expected);
}

#[sqlx::test(migrations = "./migrations")]
async fn slow_consumer_is_disconnected_without_blocking_others(pool: PgPool) {
    let config = Config {
        gateway_queue: 8,
        // None in its backlog: it would answer one after the server has hung up, and a
        // reset then takes what it hasn't read, the reason for closing included.
        ping_interval: Duration::from_secs(3600),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let token = c.token(c.s.bob).await;

    // A client with a tiny receive buffer that never reads after `ready`.
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    socket.connect(&c.srv().addr.into()).unwrap();
    socket.set_nonblocking(true).unwrap();
    let stream = TcpStream::from_std(socket.into()).unwrap();
    let (mut slow, _) = tokio_tungstenite::client_async(c.ws_url(), MaybeTlsStream::Plain(stream))
        .await
        .unwrap();
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token,
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    slow.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ready(&mut slow).await;

    // A healthy reader collects concurrently.
    let fast = c.connect(c.s.alice, BTreeMap::new()).await;
    let reader = tokio::spawn(async move {
        let mut fast = fast;
        let mut got = Vec::new();
        while let Some(f) = next_frame(&mut fast, Duration::from_secs(2)).await {
            got.push(f);
        }
        seqs(&got)
    });

    let token = c.token(c.s.alice).await;
    let big = "x".repeat(3900);
    // Post until the server gives up on the slow client. How much that takes depends on
    // the kernel: Linux grows a socket's send buffer to a few MB before it pushes back.
    assert_eq!(c.srv().state().hub.connection_count(), 2);
    let mut posted = 0;
    while c.srv().state().hub.connection_count() > 1 {
        assert!(posted < 4000, "the slow client was never let go");
        posted += 1;
        let started = Instant::now();
        assert_eq!(
            c.post_http(&token, c.s.a_general, &format!("{posted} {big}"))
                .await,
            reqwest::StatusCode::CREATED
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "post {posted} took {:?}",
            started.elapsed()
        );
    }
    assert_eq!(reader.await.unwrap(), (1..=posted).collect::<Vec<_>>());
    // The slow client, once it reads, finds resync_required and close 4003 after its backlog.
    let mut saw_resync = false;
    let code = loop {
        match tokio::time::timeout(Duration::from_secs(5), slow.next())
            .await
            .expect("slow client stalled")
        {
            Some(Ok(Message::Text(t))) => {
                if matches!(
                    ServerFrame::decode(&t).unwrap(),
                    Some(ServerFrame::ResyncRequired {})
                ) {
                    saw_resync = true;
                }
            }
            Some(Ok(Message::Close(f))) => break f.map(|f| u16::from(f.code)),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => break None,
        }
    };
    assert_eq!(code, Some(close::RESYNC_REQUIRED));
    assert!(saw_resync);
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_closes_gateway_with_4004(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let token = c.token(c.s.bob).await;
    let mut ws = c.connect_raw().await;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.clone(),
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ready(&mut ws).await;
    let r = support::http()
        .delete(format!("http://{}/v1/sessions/current", c.srv().addr))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::SESSION_REVOKED)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn shutdown_closes_with_1012(pool: PgPool) {
    let mut c = Ctx::new(pool).await;
    let mut ws = c.connect(c.s.bob, BTreeMap::new()).await;
    let srv = c.srv.take().unwrap();
    let stopper = tokio::spawn(srv.shutdown());
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(u16::from(CloseCode::Restart))
    );
    stopper.await.unwrap().unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_closes_gateway_even_without_channels(pool: PgPool) {
    let c = Ctx::new(pool).await;
    // dana belongs to no workspace, so her connection subscribes to no channels.
    let dana = yapp_server::testing::insert_user(&c.pool, "dana", "!").await;
    let token = c.token(dana).await;
    let mut ws = c.connect_raw().await;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.clone(),
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ready(&mut ws).await;
    let r = support::http()
        .delete(format!("http://{}/v1/sessions/current", c.srv().addr))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(3)).await,
        Some(close::SESSION_REVOKED)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn session_expiry_closes_open_gateway(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (token, session) = create_session(&c.pool, c.s.bob, None).await.unwrap();
    sqlx::query(
        "UPDATE sessions SET expires_at = now() + interval '1500 milliseconds' WHERE id = $1",
    )
    .bind(session.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let mut ws = c.connect_raw().await;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token,
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ready(&mut ws).await;
    assert_eq!(
        close_code(&mut ws, Duration::from_secs(4)).await,
        Some(close::SESSION_REVOKED)
    );
}

#[test]
fn revoke_during_registration_window_is_honoured() {
    // A session revoked before its connection registers must be killed on register.
    use yapp_server::hub::{Hub, KillSwitch, Registration};
    let hub = Hub::new(4);
    let session = yapp_domain::SessionId::new();
    hub.revoke_session(session);
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let kill = KillSwitch::new();
    hub.register(Registration {
        conn: hub.next_conn_id(),
        user: yapp_domain::UserId::new(),
        session,
        channels: vec![],
        channels_as_of: std::time::Instant::now(),
        tx,
        kill: kill.clone(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: false,
        wants_typing: false,
        wants_directory: false,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
        wants_youtube_cards: false,
    });
    assert!(kill.is_killed());
}

#[test]
fn access_changed_after_reading_channels_resyncs_on_register() {
    // Channels read, then access changes, then the connection registers: it must resync.
    use yapp_server::hub::{Hub, KillSwitch, Registration};
    let hub = Hub::new(4);
    let user = yapp_domain::UserId::new();
    let register = |as_of| {
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let kill = KillSwitch::new();
        let session = yapp_domain::SessionId::new();
        hub.register(Registration {
            conn: hub.next_conn_id(),
            user,
            session,
            channels: vec![],
            channels_as_of: as_of,
            tx,
            kill: kill.clone(),
            chosen: Default::default(),
            presence_rev: 0,
            blocks: Default::default(),
            wants_presence: false,
            wants_voice: false,
            wants_typing: false,
            wants_directory: false,
            wants_calls: false,
            wants_threads: false,
            wants_thread_follows: false,
            wants_forums: false,
            wants_moderation: false,
            wants_reminders: false,
            wants_account: false,
            wants_profile_extras: false,
            wants_dm_requests: false,
            wants_voice_pings: false,
            wants_friends: false,
            wants_direct_calls: false,
            wants_inbox: false,
            wants_voice_host: false,
            wants_soundboard: false,
            wants_thrown: false,
            wants_terminals: false,
            wants_company: false,
            wants_asides: false,
            wants_passkeys: false,
            wants_events: false,
            wants_panels: false,
            wants_later: false,
            wants_games_together: false,
            wants_live_lines: false,
            wants_youtube_cards: false,
        });
        kill.is_killed()
    };
    let read_before = std::time::Instant::now();
    hub.access_changed(&[user]);
    assert!(register(read_before), "stale channel list");
    assert!(!register(std::time::Instant::now()), "fresh channel list");
}

#[sqlx::test(migrations = "./migrations")]
async fn database_error_during_handshake_is_retryable_not_auth_failure(pool: PgPool) {
    // Closing the pool waits for its connections, which on a busy machine can outlast the
    // time to say hello (#278). This test isn't about that timeout.
    let config = Config {
        hello_timeout: Duration::from_secs(10),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let token = c.token(c.s.bob).await;
    let mut ws = c.connect_raw().await;
    // The database becomes unavailable between connect and hello.
    c.pool.close().await;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token,
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    let code = close_code(&mut ws, Duration::from_secs(10)).await;
    assert_eq!(
        code,
        Some(close::SERVER_RESTART),
        "a valid token must not be reported as auth failure"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn blocked_non_reading_client_is_dropped(pool: PgPool) {
    // A queue too big to trigger slow-consumer eviction: only a bounded write can free
    // the task once the socket buffers are full.
    let config = Config {
        gateway_queue: 100_000,
        send_timeout: Duration::from_millis(500),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob_token = c.token(c.s.bob).await;
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    socket.connect(&c.srv().addr.into()).unwrap();
    socket.set_nonblocking(true).unwrap();
    let stream = TcpStream::from_std(socket.into()).unwrap();
    let (mut slow, _) = tokio_tungstenite::client_async(c.ws_url(), MaybeTlsStream::Plain(stream))
        .await
        .unwrap();
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: bob_token,
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    slow.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    ready(&mut slow).await;
    let deadline = Instant::now() + Duration::from_secs(2);
    while c.srv().state().hub.connection_count() != 1 {
        assert!(Instant::now() < deadline, "never registered");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // ~6.4 MB of frames: more than the 4 MiB macOS send buffer cap plus a 4 KiB receiver.
    let token = c.token(c.s.alice).await;
    let big = "🚀".repeat(3990);
    for i in 0..400 {
        assert_eq!(
            c.post_http(&token, c.s.a_general, &format!("{i} {big}"))
                .await,
            reqwest::StatusCode::CREATED
        );
    }
    // The client never reads again; the server must still end its task and socket.
    let deadline = Instant::now() + Duration::from_secs(5);
    while c.srv().state().open_gateway_tasks() > 0 {
        assert!(
            Instant::now() < deadline,
            "blocked gateway task was never dropped"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(slow);
}

#[sqlx::test(migrations = "./migrations")]
async fn replayed_post_is_still_delivered_live(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut bob = c.connect(c.s.bob, BTreeMap::new()).await;
    // The first attempt committed but its publish never ran (request cancelled after
    // commit); simulate with a repository post, which never publishes.
    let key = ClientMessageId::new();
    post_message(
        &c.pool,
        c.s.alice,
        c.s.a_general,
        key,
        MessageBody::parse("once").unwrap(),
    )
    .await
    .unwrap();
    let token = c.token(c.s.alice).await;
    let status = support::http()
        .post(format!(
            "http://{}/v1/channels/{}/messages",
            c.srv().addr,
            c.s.a_general
        ))
        .bearer_auth(&token)
        .json(&json!({"client_message_id": key, "body": "once"}))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, reqwest::StatusCode::OK, "replayed");
    match next_frame(&mut bob, Duration::from_secs(2)).await {
        Some(ServerFrame::MessageCreated { message }) => assert_eq!(message.client_message_id, key),
        other => panic!("bob got {other:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn fresh_cursor_on_long_channel_gets_reset_not_full_replay(pool: PgPool) {
    let c = Ctx::new(pool).await;
    for i in 0..150 {
        c.post(c.s.alice, c.s.a_general, &format!("m{i}")).await;
    }
    for i in 0..3 {
        c.post(c.s.alice, c.s.a_private, &format!("p{i}")).await;
    }
    let mut ws = c
        .connect(
            c.s.alice,
            BTreeMap::from([(c.s.a_general, Seq::ZERO), (c.s.a_private, Seq::ZERO)]),
        )
        .await;
    let frames = drain(&mut ws, Duration::from_millis(500)).await;
    let resets: Vec<_> = frames
        .iter()
        .filter_map(|f| match f {
            ServerFrame::ChannelReset {
                channel_id,
                latest_seq,
            } => Some((*channel_id, latest_seq.get())),
            _ => None,
        })
        .collect();
    assert_eq!(
        resets,
        vec![(c.s.a_general, 150)],
        "long channel: client adopts the latest page"
    );
    assert_eq!(
        seqs(&frames),
        vec![1, 2, 3],
        "short channel is still replayed"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn password_change_closes_the_other_sessions_gateways_with_4004(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let hash = yapp_server::auth::hash_password("old password 1").unwrap();
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let mut elsewhere = c.connect(c.s.bob, BTreeMap::new()).await;
    let here = c.token(c.s.bob).await;
    let r = support::http()
        .post(format!("http://{}/v1/account/password", c.srv().addr))
        .bearer_auth(&here)
        .json(&json!({"current_password": "old password 1", "new_password": "new password 22"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        close_code(&mut elsewhere, Duration::from_secs(3)).await,
        Some(close::SESSION_REVOKED)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_channel_makes_members_devices_resync_and_no_one_elses(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let mut bob = c.connect(c.s.bob, BTreeMap::new()).await;
    let mut carol = c.connect(c.s.carol, BTreeMap::new()).await;
    let alice = c.token(c.s.alice).await;
    let addr = c.srv.as_ref().unwrap().addr;
    let r = support::http()
        .post(format!("http://{addr}/v1/workspaces/{}/channels", c.s.ws_a))
        .bearer_auth(&alice)
        .json(&serde_json::json!({"name": "news", "kind": "public"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    assert_eq!(
        close_code(&mut bob, Duration::from_secs(3)).await,
        Some(close::RESYNC_REQUIRED),
        "bob's device refetches the channel list"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(300), carol.next())
            .await
            .is_err(),
        "carol is in another workspace: her connection carries on"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_reaches_connected_members_live(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.post(c.s.alice, c.s.a_general, "helo").await;
    let mut bob = c.connect(c.s.bob, BTreeMap::new()).await;
    let page = yapp_server::messaging::history(
        &c.pool,
        c.s.alice,
        c.s.a_general,
        yapp_server::messaging::Page::Latest,
        1,
    )
    .await
    .unwrap()
    .0;
    let token = c.token(c.s.alice).await;
    let r = support::http()
        .patch(format!(
            "http://{}/v1/channels/{}/messages/{}",
            c.srv().addr,
            c.s.a_general,
            page[0].id
        ))
        .bearer_auth(&token)
        .json(&json!({"body": "hello"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    match next_frame(&mut bob, Duration::from_secs(2)).await {
        Some(ServerFrame::MessageUpdated { message }) => {
            assert_eq!((message.body.as_str(), message.rev), ("hello", 1));
        }
        other => panic!("expected message.updated, got {other:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn reconnecting_catches_up_on_edits_and_deletes_since_last_time(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.post(c.s.alice, c.s.a_general, "m1").await;
    c.post(c.s.alice, c.s.a_general, "m2").await;
    let page = yapp_server::messaging::history(
        &c.pool,
        c.s.alice,
        c.s.a_general,
        yapp_server::messaging::Page::Latest,
        10,
    )
    .await
    .unwrap()
    .0;
    let body = MessageBody::parse("m1, edited").unwrap();
    yapp_server::messaging::edit_message(
        &c.pool,
        c.s.alice,
        c.s.a_general,
        page[0].id,
        yapp_server::messaging::Revision::text(Some(body)),
    )
    .await
    .unwrap();
    yapp_server::messaging::delete_message(&c.pool, c.s.alice, c.s.a_general, page[1].id)
        .await
        .unwrap();

    let caught_up = BTreeMap::from([(c.s.a_general, Seq::try_from(2).unwrap())]);
    let mut bob = c
        .connect_with(
            c.s.bob,
            caught_up.clone(),
            BTreeMap::from([(c.s.a_general, 0)]),
        )
        .await;
    let frames = drain(&mut bob, Duration::from_millis(500)).await;
    let summary: Vec<String> = frames
        .iter()
        .map(|f| match f {
            ServerFrame::MessageUpdated { message } if message.deleted => {
                format!("deleted {}", message.seq.unwrap().get())
            }
            ServerFrame::MessageUpdated { message } => format!("edited {}", message.body),
            ServerFrame::ChannelRevised { rev, .. } => format!("revised {rev}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(summary, ["edited m1, edited", "deleted 2", "revised 2"]);

    // Caught up: nothing to send.
    let mut bob = c
        .connect_with(c.s.bob, caught_up, BTreeMap::from([(c.s.a_general, 2)]))
        .await;
    assert!(drain(&mut bob, Duration::from_millis(300)).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_read_reaches_your_other_devices_and_no_one_else(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let ch = c.s.a_general;
    c.post(alice, ch, "m1").await;
    let mut laptop = c.connect(bob, BTreeMap::new()).await;
    let mut phone = c.connect(bob, BTreeMap::new()).await;
    let mut other = c.connect(alice, BTreeMap::new()).await;

    let status = support::http()
        .put(format!("http://{}/v1/channels/{ch}/read", c.srv().addr))
        .bearer_auth(c.token(bob).await)
        .json(&json!({ "seq": 1 }))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, reqwest::StatusCode::NO_CONTENT);
    for ws in [&mut laptop, &mut phone] {
        match next_frame(ws, Duration::from_secs(2)).await {
            Some(ServerFrame::ReadUpdated {
                channel_id,
                seq,
                exact: false,
            }) => {
                assert_eq!((channel_id, seq), (ch, Seq::try_from(1).unwrap()))
            }
            other => panic!("expected read.updated, got {other:?}"),
        }
    }
    assert!(
        next_frame(&mut other, Duration::from_millis(300))
            .await
            .is_none(),
        "someone else's reading is private"
    );
}

/// Mark unread reaches your other devices as an exact mark, so they move theirs back.
#[sqlx::test(migrations = "./migrations")]
async fn marking_unread_reaches_your_other_devices_as_an_exact_mark(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let ch = c.s.a_general;
    c.post(alice, ch, "m1").await;
    c.post(alice, ch, "m2").await;
    let token = c.token(bob).await;
    let put = |path: &'static str, body: serde_json::Value| {
        let token = token.clone();
        let url = format!("http://{}/v1/channels/{ch}/{path}", c.srv().addr);
        async move {
            support::http()
                .put(url)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(
        put("read", json!({ "seq": 2 })).await,
        reqwest::StatusCode::NO_CONTENT
    );
    let mut phone = c.connect(bob, BTreeMap::new()).await;
    let mut other = c.connect(alice, BTreeMap::new()).await;
    assert_eq!(
        put("unread", json!({ "from": 2 })).await,
        reqwest::StatusCode::NO_CONTENT
    );
    match next_frame(&mut phone, Duration::from_secs(2)).await {
        Some(ServerFrame::ReadUpdated {
            channel_id,
            seq,
            exact,
        }) => assert_eq!(
            (channel_id, seq, exact),
            (ch, Seq::try_from(1).unwrap(), true)
        ),
        other => panic!("expected read.updated, got {other:?}"),
    }
    assert!(
        next_frame(&mut other, Duration::from_millis(300))
            .await
            .is_none(),
        "someone else's reading is private"
    );
    assert_eq!(
        put("unread", json!({ "from": 2 })).await,
        reqwest::StatusCode::NO_CONTENT
    );
    assert!(
        next_frame(&mut phone, Duration::from_millis(300))
            .await
            .is_none(),
        "unchanged: nothing to tell"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_profile_change_reaches_people_who_share_something_and_no_one_else(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (c.s.alice, c.s.bob, c.s.carol);
    let mut own = c.connect(alice, BTreeMap::new()).await;
    let mut colleague = c.connect(bob, BTreeMap::new()).await;
    let mut stranger = c.connect(carol, BTreeMap::new()).await;

    let status = support::http()
        .patch(format!("http://{}/v1/account/profile", c.srv().addr))
        .bearer_auth(c.token(alice).await)
        .json(&json!({ "display_name": "Alice L." }))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, reqwest::StatusCode::OK);
    for ws in [&mut own, &mut colleague] {
        match next_frame(ws, Duration::from_secs(2)).await {
            Some(ServerFrame::UserUpdated { user }) => {
                assert_eq!((user.id, user.display_name.as_str()), (alice, "Alice L."))
            }
            other => panic!("expected user.updated, got {other:?}"),
        }
    }
    assert!(
        next_frame(&mut stranger, Duration::from_millis(300))
            .await
            .is_none(),
        "carol shares nothing with alice"
    );
}

#[test]
fn a_grant_older_than_a_loss_of_access_resyncs_instead_of_subscribing() {
    // Added (grant read before) → removed (loss, hub told first) → the grant reaches the
    // hub last: it must not subscribe the connection to the channel it no longer has.
    use yapp_server::hub::{Hub, KillSwitch, Registration};
    let hub = Hub::new(4);
    let user = yapp_domain::UserId::new();
    let channel = yapp_domain::ChannelId::new();
    let grant_as_of = std::time::Instant::now();
    hub.access_changed(&[user]); // the removal
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let kill = KillSwitch::new();
    hub.register(Registration {
        conn: hub.next_conn_id(),
        user,
        session: yapp_domain::SessionId::new(),
        channels: vec![],
        channels_as_of: std::time::Instant::now(), // reconnected after the removal
        tx,
        kill: kill.clone(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: false,
        wants_typing: false,
        wants_directory: true,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
        wants_youtube_cards: false,
    });
    assert!(!kill.is_killed());
    hub.access_grew(&[user], &[channel], grant_as_of);
    assert!(kill.is_killed(), "resyncs from the database instead");
    let stats = hub.publish(
        channel,
        &yapp_protocol::gateway::ServerFrame::ResyncRequired {},
    );
    assert_eq!(
        stats.delivered, 0,
        "not subscribed: nothing from the channel"
    );
    assert!(rx.try_recv().is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn ready_says_the_servers_version_and_nothing_about_its_build_host(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let token = c.token(c.s.alice).await;
    let mut ws = c.connect_raw().await;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token,
        features: vec![],
        resume: BTreeMap::new(),
        revisions: BTreeMap::new(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    let ready = ready(&mut ws).await;
    let version = ready.server_version.expect("the server says its version");
    assert!(
        version.starts_with(env!("CARGO_PKG_VERSION")),
        "the package version first: {version}"
    );
    // At most a short commit after it: no paths, host names or build machine details.
    assert!(version.len() <= 32, "short: {version}");
    assert!(
        version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " .-+()".contains(c)),
        "plain characters only: {version}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_account_at_its_limit_gets_no_more_connections_until_one_closes(pool: PgPool) {
    let config = Config {
        gateways_per_account: 2,
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let mut first = c.connect(c.s.bob, BTreeMap::new()).await;
    let mut second = c.connect(c.s.bob, BTreeMap::new()).await;
    // Said before the connection is refused: the new one gets nothing, not even `ready`.
    let mut third = c.connect_raw().await;
    let token = c.token(c.s.bob).await;
    c.hello_missing_edits(&mut third, token, c.s.a_general, 0)
        .await;
    assert_eq!(
        close_code(&mut third, Duration::from_secs(2)).await,
        Some(close::TOO_MANY_CONNECTIONS)
    );
    // The ones open stay, and nobody else is held to it.
    let alice = c.token(c.s.alice).await;
    c.connect(c.s.alice, BTreeMap::new()).await;
    c.post_http(&alice, c.s.a_general, "still here").await;
    for ws in [&mut first, &mut second] {
        assert!(matches!(
            next_frame(ws, Duration::from_secs(2)).await,
            Some(ServerFrame::MessageCreated { .. })
        ));
    }
    let open = c.srv().state().open_gateway_tasks();
    first.close(None).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while c.srv().state().open_gateway_tasks() >= open {
        assert!(Instant::now() < deadline, "never let go");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.connect(c.s.bob, BTreeMap::new()).await;
}

/// Open a gateway connection as the client at `address` behind a proxy; the status if
/// it's refused.
async fn connect_from(c: &Ctx, address: &str) -> Result<Ws, u16> {
    use tokio_tungstenite::tungstenite::{Error, client::IntoClientRequest};
    let mut request = c.ws_url().into_client_request().unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", address.parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Ok((ws, _)) => Ok(ws),
        Err(Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn one_address_has_only_so_many_connections_waiting_to_sign_in(pool: PgPool) {
    let config = Config {
        gateways_waiting_per_address: 2,
        hello_timeout: Duration::from_secs(60),
        trusted_proxies: yapp_server::client_addr::TrustedProxies::parse(&["127.0.0.1"]).unwrap(),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let mut signs_in = connect_from(&c, "198.51.100.7").await.unwrap();
    let _waits = connect_from(&c, "198.51.100.7").await.unwrap();
    assert_eq!(connect_from(&c, "198.51.100.7").await.err(), Some(429));
    connect_from(&c, "198.51.100.8")
        .await
        .expect("another address isn't held back");
    // Signed in, it no longer counts against its address.
    let token = c.token(c.s.bob).await;
    c.hello_missing_edits(&mut signs_in, token, c.s.a_general, 0)
        .await;
    assert!(matches!(
        next_frame(&mut signs_in, Duration::from_secs(5)).await,
        Some(ServerFrame::Ready(_))
    ));
    connect_from(&c, "198.51.100.7")
        .await
        .expect("a place is free again");
}

/// Read everything until the connection closes: how many edits came, and the close code.
async fn edits_until_closed(ws: &mut Ws) -> (usize, Option<u16>) {
    let mut edits = 0;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Some(ServerFrame::MessageUpdated { .. }) = ServerFrame::decode(&t).unwrap() {
                    edits += 1;
                }
            }
            Ok(Some(Ok(Message::Close(frame)))) => return (edits, frame.map(|f| f.code.into())),
            Ok(Some(Ok(_))) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_replay_stops_when_the_connection_must_end(pool: PgPool) {
    // More than the sockets' buffers hold (as in `blocked_non_reading_client_is_dropped`),
    // so the replay is under way for as long as the client reads nothing.
    const EDITS: i64 = 450;
    let config = Config {
        send_timeout: Duration::from_secs(60),
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let ch = c.s.a_general;
    c.edited_messages(ch, EDITS, &"🚀".repeat(3990)).await;
    let (revoked, session) = create_session(&c.pool, c.s.bob, None).await.unwrap();
    let removed = c.token(c.s.carol).await;
    let expiring = c.token(c.s.alice).await;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET expires_at = now() + interval '3 seconds' WHERE user_id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let mut clients = Vec::new();
    for (why, token, code) in [
        ("expired", expiring, close::SESSION_REVOKED),
        ("revoked", revoked, close::SESSION_REVOKED),
        ("removed", removed, close::RESYNC_REQUIRED),
    ] {
        let mut ws = c.connect_raw().await;
        c.hello_missing_edits(&mut ws, token, ch, EDITS).await;
        assert!(matches!(
            next_frame(&mut ws, Duration::from_secs(5)).await,
            Some(ServerFrame::Ready(_))
        ));
        clients.push((why, ws, code));
    }
    let hub = &c.srv().state().hub;
    let deadline = Instant::now() + Duration::from_secs(5);
    while hub.connection_count() > 2 {
        assert!(
            Instant::now() < deadline,
            "the expired session's replay went on"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    hub.revoke_session(session.id);
    c.srv().state().access_changed(&[c.s.carol]).await;
    let deadline = Instant::now() + Duration::from_secs(1);
    while hub.connection_count() > 0 {
        assert!(Instant::now() < deadline, "the replays went on");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for (why, mut ws, code) in clients {
        let (edits, closed) = edits_until_closed(&mut ws).await;
        assert_eq!(closed, Some(code), "{why}");
        assert!(edits < EDITS as usize, "{why}: every edit still came");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn missed_edits_come_a_bounded_number_a_connection_and_none_is_lost(pool: PgPool) {
    let config = Config {
        replay_reset_threshold: 5,
        ..test_config()
    };
    let c = Ctx::with_config(pool, config).await;
    let ch = c.s.a_general;
    c.edited_messages(ch, 12, "edited").await;
    let mut caught_up = 0;
    let mut seen = Vec::new();
    for (edits, closes) in [(5, true), (5, true), (2, false)] {
        let mut ws = c
            .connect_with(
                c.s.bob,
                BTreeMap::from([(ch, Seq::try_from(12).unwrap())]),
                BTreeMap::from([(ch, caught_up)]),
            )
            .await;
        let before = seen.len();
        loop {
            match next_frame(&mut ws, Duration::from_secs(2)).await {
                Some(ServerFrame::MessageUpdated { message }) => seen.push(message.rev),
                Some(ServerFrame::ChannelRevised { rev, .. }) => {
                    caught_up = rev;
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(seen.len() - before, edits);
        assert_eq!(caught_up, *seen.last().unwrap(), "says how far it got");
        // More to come: the app reconnects from there.
        let next = next_frame(&mut ws, Duration::from_millis(500)).await;
        assert_eq!(matches!(next, Some(ServerFrame::ResyncRequired {})), closes);
        if closes {
            let code = close_code(&mut ws, Duration::from_secs(2)).await;
            assert_eq!(code, Some(close::RESYNC_REQUIRED));
        }
    }
    assert_eq!(seen, (1..=12).collect::<Vec<u64>>());
}

#[sqlx::test(migrations = "./migrations")]
async fn each_page_of_a_replay_checks_access(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ch = c.s.a_general;
    c.edited_messages(ch, 1, "edited").await;
    let page = |who| yapp_server::messaging::changes(&c.pool, who, ch, 0, 1, 10);
    assert_eq!(page(c.s.bob).await.unwrap().0.len(), 1);
    let refused = page(c.s.carol).await;
    assert!(matches!(
        refused,
        Err(yapp_server::error::AppError::NotFound)
    ));
}
