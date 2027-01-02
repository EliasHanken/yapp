//! A terminal shared in a call, app to app (docs/plans/2026-12-22-terminal-sharing.md): what
//! `yapp-term` tells reaches those who watch and nobody else, only after the yes, and is
//! gone from every screen after a stop.
//!
//! The media server is a fake that passes packets on as LiveKit does: to whom they're
//! addressed, and only from someone who may send data. `yapp-term` is played by its end of
//! the channel. crates/media-livekit/tests/terminal.rs goes through a real LiveKit.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../../../apps/server/tests/support/media.rs"]
mod media;
#[path = "support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use media::FakeMedia;
use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, cut_off, eventually};
use url::Url;
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, Call, CallControls, CallEngine, CallError, CallEvent, CallEvents,
    CallState, ChosenDevice, Connected, DeviceKind, DeviceSelection, MeasuredStats, MediaPass,
    PacketLine, PersonVolumes, ShareSupport, TerminalStop, TerminalWatch, YourTerminal,
};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Role, Standing, UserId};
use yapp_protocol::http::{MediaEngine, MediaGrantDto};
use yapp_protocol::version::{TERMINAL_WATCHING, app_features};
use yapp_terminal::local::{App, Listener, Tell, Told, Why};
use yapp_terminal::wire::{Look, Row, Run, Update};
use yapp_terminal::{State, View};

const T: Duration = support::PATIENCE;
/// Longer than anything takes here that would come.
const QUIET: Duration = Duration::from_millis(400);

/// A packet that someone's app sent: by whom, to whom, and what.
type Sent = (UserId, Vec<String>, Vec<u8>);

/// The media room.
struct Room {
    media: Arc<FakeMedia>,
    id: Mutex<Option<ChannelId>>,
    calls: Mutex<HashMap<UserId, CallEvents>>,
    sent: Mutex<Vec<Sent>>,
    /// Packets don't leave the sharer's app.
    stuck: AtomicBool,
    /// The next packet is lost on the way.
    lose: AtomicBool,
}

impl Room {
    fn pass(&self, from: UserId, to: Vec<String>, packet: Vec<u8>) {
        // Held to the end: what's in `sent` is with everyone before the next [`Self::report`].
        let calls = self.calls.lock().unwrap();
        self.sent
            .lock()
            .unwrap()
            .push((from, to.clone(), packet.clone()));
        let room = self.id.lock().unwrap().unwrap();
        let lost = self.lose.swap(false, Ordering::SeqCst);
        if lost || self.media.may_send_data(from, room) != Some(true) {
            return;
        }
        let packet = Arc::new(packet);
        for (user, events) in calls.iter() {
            // LiveKit takes no addressees for everyone.
            if to.is_empty() || to.contains(&user.to_string()) {
                events.send(CallEvent::Packet {
                    from: from.to_string(),
                    packet: packet.clone(),
                });
            }
        }
    }

    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    fn report(&self, user: UserId, event: CallEvent) {
        self.calls.lock().unwrap()[&user].send(event);
    }
}

struct Engine {
    user: UserId,
    room: Arc<Room>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Engine").field(&self.user).finish()
    }
}

impl CallEngine for Engine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn share_support(&self) -> ShareSupport {
        ShareSupport::unavailable("not here")
    }

    fn connect(
        &self,
        pass: MediaPass,
        _: CallControls,
        _: PersonVolumes,
        _: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        Box::pin(async move {
            let grant = MediaGrantDto {
                engine: MediaEngine::LiveKit,
                url: pass.url,
                token: pass.token,
                room: String::new(),
                sources: Vec::new(),
                share_max_kbps: None,
                expires_at: time::OffsetDateTime::now_utc(),
            };
            assert!(self.room.media.enter(&grant));
            self.room.calls.lock().unwrap().insert(self.user, events);
            let call = FakeCall {
                user: self.user,
                room: self.room.clone(),
            };
            Ok(Connected {
                call: Box::new(call),
                input: Ok(()),
                output: Ok(()),
            })
        })
    }
}

#[derive(Clone)]
struct FakeCall {
    user: UserId,
    room: Arc<Room>,
}

impl Call for FakeCall {
    fn apply(&self, _: CallControls) {}

    fn use_device(
        &self,
        _: DeviceKind,
        _: Option<ChosenDevice>,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        Box::pin(async { Ok(()) })
    }

    fn stats(&self) -> BoxFuture<'static, Result<MeasuredStats, CallError>> {
        Box::pin(async { Ok(MeasuredStats::default()) })
    }

    fn packets(&self) -> Option<Arc<dyn PacketLine>> {
        Some(Arc::new(self.clone()))
    }

    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()> {
        self.room.calls.lock().unwrap().remove(&self.user);
        Box::pin(async {})
    }
}

impl PacketLine for FakeCall {
    fn send(&self, packet: Vec<u8>, to: Vec<String>) -> BoxFuture<'static, Result<(), CallError>> {
        let call = self.clone();
        Box::pin(async move {
            while call.room.stuck.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            call.room.pass(call.user, to, packet);
            Ok(())
        })
    }
}

/// `yapp-term` in someone's terminal.
struct Helper {
    app: App,
    n: u64,
    _listener: Arc<Listener>,
}

impl Helper {
    /// Runs it, and gives `whose` app the terminal.
    async fn offered_to(whose: &ClientHandle) -> Helper {
        let data = tempfile::tempdir().unwrap();
        let (app, terminal, listener) = tokio::task::spawn_blocking(move || {
            let listener = Listener::bind(data.path()).unwrap();
            let app = App::connect(data.path()).unwrap();
            (app, listener.accept().unwrap(), listener)
        })
        .await
        .unwrap();
        whose.offer_terminal(terminal);
        Helper {
            app,
            n: 0,
            _listener: Arc::new(listener),
        }
    }

    /// What the app tells next.
    async fn told(&self) -> Option<Tell> {
        let app = self.app.handle().unwrap();
        let next = tokio::task::spawn_blocking(move || app.next().ok().flatten());
        tokio::time::timeout(T, next).await.expect("told").unwrap()
    }

    /// The first line of its screen is `text` now: a whole screen for everyone, or for
    /// those who need one.
    fn shows(&mut self, text: &str, told: fn(Vec<u8>) -> Told) {
        self.n += 1;
        for packet in screen(self.n, text) {
            let _ = self.app.send(&told(packet));
        }
    }

    /// Only the first line changed.
    fn changes(&mut self, text: &str) {
        self.n += 1;
        let rows = Update::Rows {
            epoch: 1,
            n: self.n,
            part: [1, 1],
            cursor: None,
            shift: 0,
            skipped: 0,
            scrolled: Vec::new(),
            lines: vec![(0, line(text))],
        };
        for packet in rows.packets() {
            let _ = self.app.send(&Told::Update(packet));
        }
    }

    async fn hears(&self, what: Tell) {
        while self.told().await.expect("the app is there") != what {}
    }

    async fn is_hung_up_on(&self) {
        while self.told().await.is_some() {}
    }
}

fn line(text: &str) -> Row {
    Row {
        runs: vec![Run {
            text: text.into(),
            look: Look::default(),
        }],
        wraps: false,
    }
}

fn screen(n: u64, text: &str) -> Vec<Vec<u8>> {
    let screen = Update::Screen {
        epoch: 1,
        n,
        part: [1, 1],
        size: [80, 24],
        cursor: None,
        lines: vec![(0, line(text))],
        past: Vec::new(),
    };
    screen.packets()
}

/// Alice and bob in a call, through a media server that passes packets on.
struct World {
    env: Env,
    room: Arc<Room>,
    lounge: ChannelId,
    alice: ClientHandle,
    bob: ClientHandle,
    /// Between alice's app and the server, and bob's.
    proxies: [FaultProxy; 2],
}

fn config(media: &Arc<FakeMedia>) -> yapp_server::app::Config {
    yapp_server::app::Config {
        media: Some(media.clone()),
        voice_recheck: Duration::from_secs(3600),
        media_reconcile: Duration::from_secs(3600),
        ..support::server_config()
    }
}

impl World {
    async fn new(pool: PgPool) -> World {
        World::with_bob_naming(pool, app_features()).await
    }

    /// Bob's app and the server agree on no more than `features`.
    async fn with_bob_naming(pool: PgPool, features: Vec<&'static str>) -> World {
        let media = FakeMedia::new();
        let env = Env::with_config(pool, config(&media)).await;
        let room = Arc::new(Room {
            media,
            id: Mutex::default(),
            calls: Mutex::default(),
            sent: Mutex::default(),
            stuck: AtomicBool::default(),
            lose: AtomicBool::default(),
        });
        let proxies = [
            FaultProxy::start(env.addr).await,
            FaultProxy::start(env.addr).await,
        ];
        let alice = device(
            &env,
            &room,
            &proxies[0],
            "alice",
            env.s.alice,
            app_features(),
        )
        .await;
        let bob = device(&env, &room, &proxies[1], "bob", env.s.bob, features).await;
        let lounge = alice
            .create_channel(
                env.s.ws_a,
                "lounge",
                ChannelKind::Public,
                ChannelMedium::Voice,
            )
            .await
            .unwrap();
        *room.id.lock().unwrap() = Some(lounge);
        for c in [&alice, &bob] {
            let joined = || async { c.join_voice(lounge).await.is_ok() };
            assert!(eventually(T, joined).await, "joined");
            let up = || async { c.call_state() == CallState::Connected };
            assert!(eventually(T, up).await, "the call is up");
        }
        World {
            env,
            room,
            lounge,
            alice,
            bob,
            proxies,
        }
    }

    /// Alice shares a terminal that shows `text`.
    async fn sharing(&self, text: &str) -> Helper {
        let mut helper = Helper::offered_to(&self.alice).await;
        helper.hears(Tell::Welcome).await;
        self.is(YourTerminal::Asking).await;
        self.alice.share_terminal();
        helper.hears(Tell::Share).await;
        helper.shows(text, Told::Update);
        helper
    }

    /// Bob watches it, and sees `text`. Nothing more is on its way to him: he may have had
    /// the terminal's first screen before the one he asked for.
    async fn watched(&self, helper: &mut Helper, text: &str) {
        self.bob_can_watch().await;
        self.bob.watch_terminal(self.env.s.alice);
        helper.hears(Tell::Fresh).await;
        helper.shows(text, Told::Fresh);
        let (bob, asked_for) = (self.env.s.bob.to_string(), screen(helper.n, text));
        let came = || async {
            let sent = self.room.sent();
            (sent.iter()).any(|(_, to, packet)| to.contains(&bob) && asked_for.contains(packet))
        };
        assert!(eventually(T, came).await, "the screen he asked for");
        assert!(self.bob_sees(text).await);
    }

    async fn alices_session(&self) -> yapp_domain::SessionId {
        let of_alice = "SELECT id FROM sessions WHERE user_id = $1";
        let session: uuid::Uuid = sqlx::query_scalar(of_alice)
            .bind(self.env.s.alice.as_uuid())
            .fetch_one(&self.env.pool)
            .await
            .unwrap();
        yapp_domain::SessionId::from_uuid(session)
    }

    /// A request of Alice's to share gets through that her app gave up on.
    fn a_late_request_begins(&self, session: yapp_domain::SessionId) {
        let (hub, alice) = (&self.env.hub, self.env.s.alice);
        let now = time::OffsetDateTime::now_utc();
        let turn = hub.terminal_turn();
        let share = hub.begin_terminal(alice, session, self.lounge, turn, now);
        assert!(hub.terminal_confirmed(alice, share.unwrap().id));
    }

    async fn bob_can_watch(&self) {
        let shown = || async { self.shown_to_bob() };
        assert!(eventually(T, shown).await, "bob is told that she shares");
    }

    fn shown_to_bob(&self) -> bool {
        let seats = self.bob.voice_in(self.lounge);
        let alice = seats.iter().find(|s| s.user_id == self.env.s.alice);
        alice.is_some_and(|s| s.terminal.is_some())
    }

    fn on_bobs_screen(&self) -> Option<String> {
        self.bob.with_terminal(self.env.s.alice, |view| {
            view.screen().first().map(Row::text).unwrap_or_default()
        })
    }

    /// It's on his screen, live or not.
    async fn bob_has(&self, text: &str) {
        let has = || async { self.on_bobs_screen().as_deref() == Some(text) };
        assert!(eventually(T, has).await, "{text:?} is on his screen");
    }

    async fn bob_sees(&self, text: &str) -> bool {
        eventually(T, || async {
            self.on_bobs_screen().as_deref() == Some(text)
                && self.bob.terminal_watch(self.env.s.alice) == Some(TerminalWatch::Live)
        })
        .await
    }

    /// Alice's own terminal is on her screen like that.
    async fn alice_sees(&self, text: &str) -> bool {
        let me = self.env.s.alice;
        eventually(T, || async {
            let first = |view: &View| view.screen().first().map(Row::text);
            self.alice.with_terminal(me, first).flatten().as_deref() == Some(text)
                && self.alice.terminal_watch(me) == Some(TerminalWatch::Live)
        })
        .await
    }

    /// Alice's app says so of her terminal.
    async fn is(&self, state: YourTerminal) {
        is_for(&self.alice, state).await;
    }

    /// Bob's connection to the media server drops and comes back, or is replaced: `lost`.
    async fn bobs_call_drops(&self, lost: bool) {
        if lost {
            let ended = CallEvent::Ended(yapp_client_core::call::CallEnd::Lost);
            self.bobs_call_is_gone(ended).await;
        } else {
            self.bobs_call_is_gone(CallEvent::Reconnecting).await;
            self.room.report(self.env.s.bob, CallEvent::Reconnected);
        }
    }

    /// Bob's call says so of its connection.
    async fn bobs_call_is_gone(&self, event: CallEvent) {
        self.room.report(self.env.s.bob, event);
        let old = || async { self.bobs_screen_is_old() };
        assert!(eventually(T, old).await, "his screen isn't said to be live");
    }

    fn bobs_screen_is_old(&self) -> bool {
        self.bob.terminal_watch(self.env.s.alice) == Some(TerminalWatch::CatchingUp)
    }

    async fn bob_has_nothing(&self) {
        let gone = || async { self.on_bobs_screen().is_none() };
        assert!(eventually(T, gone).await, "his screen is gone");
    }

    /// What bob's app would show after all that was sent to him.
    fn left_with_bob(&self) -> View {
        let mut view = View::default();
        let bob = self.env.s.bob.to_string();
        for (_, to, packet) in self.room.sent() {
            if to.contains(&bob) {
                view.take(&packet);
            }
        }
        view
    }
}

/// `whose` app says so of their terminal.
async fn is_for(whose: &ClientHandle, state: YourTerminal) {
    let so = || async { whose.your_terminal() == state };
    let now = || whose.your_terminal();
    assert!(eventually(T, so).await, "{state:?}, not {:?}", now());
}

async fn device(
    env: &Env,
    room: &Arc<Room>,
    proxy: &FaultProxy,
    name: &str,
    user: UserId,
    features: Vec<&'static str>,
) -> ClientHandle {
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Engine {
        user,
        room: room.clone(),
    };
    let config = ClientConfig {
        call_engine: Some(Arc::new(engine)),
        features,
        ..env.config(origin, name)
    };
    let c = ClientHandle::login(config, name, support::PW, None)
        .await
        .unwrap();
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
    c
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_terminal_is_seen_after_a_yes_by_whoever_watches_until_the_stop(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = Helper::offered_to(&w.alice).await;
    helper.hears(Tell::Welcome).await;
    w.is(YourTerminal::Asking).await;
    helper.shows("before the yes", Told::Update);
    tokio::time::sleep(QUIET).await;
    assert!(!w.shown_to_bob(), "she hasn't said yes");

    w.alice.share_terminal();
    helper.hears(Tell::Share).await;
    w.is(YourTerminal::On { watchers: vec![] }).await;
    helper.shows("$ ls", Told::Update);
    w.bob_can_watch().await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(w.room.sent(), [], "nobody watches: nothing is sent");
    assert_eq!(w.bob.terminal_watch(w.env.s.alice), None, "by itself");

    w.watched(&mut helper, "$ ls").await;
    let watchers = vec![w.env.s.bob];
    w.is(YourTerminal::On { watchers }).await;
    helper.changes("$ ls -la");
    assert!(w.bob_sees("$ ls -la").await);

    w.alice.stop_terminal();
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    w.bob_has_nothing().await;
    assert!(!w.shown_to_bob());
    helper.is_hung_up_on().await;
    let left = w.left_with_bob();
    assert_eq!(left.state(), State::Ended, "told by her app too");
    assert!(left.screen().iter().all(|r| r.text().is_empty()));
    let everyone = |(_, to, _): &Sent| *to == [w.env.s.bob.to_string()];
    assert!(w.room.sent().iter().all(everyone), "to bob and nobody else");
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_own_terminal_is_shown_to_you_as_it_goes_out_until_the_stop(pool: PgPool) {
    let mut w = World::new(pool).await;
    let me = w.env.s.alice;
    let mut helper = Helper::offered_to(&w.alice).await;
    helper.hears(Tell::Welcome).await;
    w.is(YourTerminal::Asking).await;
    assert_eq!(w.alice.terminal_watch(me), None, "before the yes");

    w.alice.share_terminal();
    helper.hears(Tell::Share).await;
    helper.shows("$ ls", Told::Update);
    assert!(w.alice_sees("$ ls").await, "with nobody watching too");
    assert_eq!(w.room.sent(), [], "and it goes to nobody for that");
    assert!(w.alice.watched_terminals().is_empty(), "it isn't watched");

    w.watched(&mut helper, "$ ls").await;
    helper.changes("$ ls -la");
    assert!(w.bob_sees("$ ls -la").await);
    assert!(w.alice_sees("$ ls -la").await);
    let screen = |c: &ClientHandle| c.with_terminal(me, |view| view.screen().to_vec());
    assert_eq!(screen(&w.alice), screen(&w.bob), "just what he sees");

    // One goes missing between her terminal and her app.
    helper.n += 1;
    helper.changes("$ ls -lah");
    helper.hears(Tell::Fresh).await;
    helper.shows("$ ls -lah", Told::Fresh);
    assert!(w.alice_sees("$ ls -lah").await);

    w.alice.stop_terminal();
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    assert_eq!(w.alice.terminal_watch(me), None);
    assert!(screen(&w.alice).is_none(), "nothing of it is kept");
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_no_and_a_shell_that_ends_before_the_answer_share_nothing(pool: PgPool) {
    let mut w = World::new(pool).await;
    let helper = Helper::offered_to(&w.alice).await;
    w.is(YourTerminal::Asking).await;
    let second = Helper::offered_to(&w.alice).await;
    let why = Why::AlreadySharing;
    assert_eq!(second.told().await, Some(Tell::Refused { why }));
    w.alice.stop_terminal();
    w.is(YourTerminal::Off).await;
    helper.is_hung_up_on().await;

    let gone = Helper::offered_to(&w.alice).await;
    w.is(YourTerminal::Asking).await;
    gone.app.hang_up();
    w.is(YourTerminal::Off).await;
    assert!(!w.shown_to_bob());

    w.alice.leave_voice().await.unwrap();
    let late = Helper::offered_to(&w.alice).await;
    let why = Why::NoCall;
    assert_eq!(late.told().await, Some(Tell::Refused { why }));
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_shell_that_ends_and_leaving_the_call_end_the_share(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("$ make").await;
    w.watched(&mut helper, "$ make").await;
    helper.app.hang_up();
    w.is(YourTerminal::Stopped(TerminalStop::ShellEnded)).await;
    w.bob_has_nothing().await;

    let mut helper = w.sharing("$ top").await;
    w.watched(&mut helper, "$ top").await;
    w.alice.leave_voice().await.unwrap();
    w.is(YourTerminal::Stopped(TerminalStop::Left)).await;
    w.bob_has_nothing().await;
    helper.is_hung_up_on().await;
    w.env.stop_server().await;
}

/// Out and in again so fast that nothing saw it: he hasn't opened it in this stay.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_terminal_watched_before_you_left_isnt_open_when_youre_back(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("$ top").await;
    w.watched(&mut helper, "$ top").await;
    let seats = w.bob.voice_in(w.lounge);
    // Nothing else runs between the two.
    w.bob
        .pretend_in_voice(yapp_domain::ChannelId::new(), vec![]);
    w.bob.pretend_in_voice(w.lounge, seats);
    let nobody = yapp_protocol::company::VoiceCompanyDto::none(w.lounge);
    w.bob.pretend_company(nobody);
    w.bob_has_nothing().await;
    assert!(w.shown_to_bob());
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_lost_packet_is_made_up_for_with_a_fresh_screen(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.room.lose.store(true, Ordering::SeqCst);
    helper.changes("two");
    let lost = || async { !w.room.lose.load(Ordering::SeqCst) };
    assert!(eventually(T, lost).await);
    helper.changes("three");
    let behind = || async { w.bobs_screen_is_old() };
    assert!(eventually(T, behind).await);
    assert_eq!(w.on_bobs_screen().as_deref(), Some("one"), "until then");
    helper.hears(Tell::Fresh).await;
    helper.shows("four", Told::Fresh);
    assert!(w.bob_sees("four").await);
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn packets_count_only_from_someone_who_shares(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("hers").await;
    w.watched(&mut helper, "hers").await;
    // Someone in the room who may still send, as with an old token, and shares nothing.
    let from = UserId::new().to_string();
    let packet = Arc::new(screen(9, "forged").remove(0));
    w.room
        .report(w.env.s.bob, CallEvent::Packet { from, packet });
    // And bob sends to alice, who shares and watches nobody.
    let from = w.env.s.bob.to_string();
    let packet = Arc::new(screen(9, "forged").remove(0));
    w.room
        .report(w.env.s.alice, CallEvent::Packet { from, packet });
    tokio::time::sleep(QUIET).await;
    assert_eq!(w.on_bobs_screen().as_deref(), Some("hers"));
    assert!(w.alice.watched_terminals().is_empty());

    // What isn't a screen closes hers, for good.
    let from = w.env.s.alice.to_string();
    let packet = Arc::new(b"not a screen".to_vec());
    w.room
        .report(w.env.s.bob, CallEvent::Packet { from, packet });
    let closed =
        || async { w.bob.terminal_watch(w.env.s.alice) == Some(TerminalWatch::Unreadable) };
    assert!(eventually(T, closed).await);
    let off = || async { w.alice.your_terminal() == YourTerminal::On { watchers: vec![] } };
    assert!(eventually(T, off).await, "and nothing more is sent to him");
    assert_eq!(w.on_bobs_screen().as_deref(), Some(""), "nothing is kept");
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_viewer_who_loses_the_server_is_left_with_nothing(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("secret").await;
    w.watched(&mut helper, "secret").await;
    cut_off(&w.proxies[1], &w.bob).await;
    let at_once = tokio::time::timeout(Duration::from_secs(1), w.bob_has_nothing());
    at_once.await.expect("as soon as his app knows");
    w.is(YourTerminal::On { watchers: vec![] }).await;
    let before = w.room.sent().len();
    helper.changes("more");
    tokio::time::sleep(QUIET).await;
    assert_eq!(w.room.sent().len(), before, "and gets nothing more");
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sharer_who_loses_the_server_sends_nothing_more(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    cut_off(&w.proxies[0], &w.alice).await;
    w.is(YourTerminal::Stopped(TerminalStop::ServerLost)).await;
    let before = w.room.sent().len();
    helper.changes("two");
    tokio::time::sleep(QUIET).await;
    assert_eq!(w.room.sent().len(), before);
    w.bob_has_nothing().await;
    w.env.stop_server().await;
}

/// The server restarts under it (`voice.reclaim.v1`). The call goes on, but the terminal
/// doesn't: nobody can say meanwhile who may see it. Both are told, and sharing it again is
/// hers to do.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restart_of_the_server_ends_the_share_and_not_the_call(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let (alice, bob) = (w.env.s.alice, w.env.s.bob);
    w.env.stop_server().await;
    w.is(YourTerminal::Stopped(TerminalStop::ServerLost)).await;
    w.bob_has_nothing().await;
    helper.is_hung_up_on().await;
    let before = w.room.sent().len();

    w.env.start_server_with(config(&w.room.media)).await;
    let back = || async {
        let seat = |user| w.env.hub.voice_channel_of(user) == Some(w.lounge);
        seat(alice) && seat(bob) && w.alice.voice_known() && w.bob.voice_known()
    };
    assert!(eventually(support::BACK_ONLINE, back).await);
    let calls = [w.alice.call_state(), w.bob.call_state()];
    assert_eq!(calls, [CallState::Connected, CallState::Connected]);
    let taken_back = || async { w.room.media.may_send_data(alice, w.lounge) == Some(false) };
    assert!(eventually(T, taken_back).await);
    tokio::time::sleep(QUIET).await;
    assert!(!w.shown_to_bob() && w.bob.watched_terminals().is_empty());
    assert_eq!(w.room.sent().len(), before, "nothing more was sent");
    w.is(YourTerminal::Stopped(TerminalStop::ServerLost)).await;

    let mut helper = w.sharing("two").await;
    w.watched(&mut helper, "two").await;
    w.env.stop_server().await;
}

/// The media server was connected to anew: it doesn't know that she may send until ours
/// has said so again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_connection_to_the_call_shares_on_with_a_fresh_screen(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.room.media.leave(w.env.s.alice, w.lounge);
    w.room.report(
        w.env.s.alice,
        CallEvent::Ended(yapp_client_core::call::CallEnd::Lost),
    );
    helper.hears(Tell::Fresh).await;
    helper.shows("two", Told::Fresh);
    assert!(w.bob_sees("two").await);
    let watchers = vec![w.env.s.bob];
    w.is(YourTerminal::On { watchers }).await;
    w.env.stop_server().await;
}

/// A packet that the network doesn't take is given up, and nobody has to notice that by
/// themselves: a still screen would stay wrong.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_packet_that_doesnt_get_out_is_made_up_for(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.room.stuck.store(true, Ordering::SeqCst);
    helper.changes("two");
    // Longer than a packet may take.
    tokio::time::sleep(Duration::from_secs(2)).await;
    w.room.stuck.store(false, Ordering::SeqCst);
    helper.hears(Tell::Fresh).await;
    helper.shows("two", Told::Fresh);
    assert!(w.bob_sees("two").await);
    w.env.stop_server().await;
}

/// On a slow network the blank screen of a stop waits for one packet, not for all that was
/// printed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_overtakes_what_waits_for_a_slow_network(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let before = w.room.sent().len();
    w.room.stuck.store(true, Ordering::SeqCst);
    for i in 0..5 {
        helper.changes(&format!("line {i}"));
    }
    tokio::time::sleep(QUIET).await;
    w.alice.stop_terminal();
    w.is(YourTerminal::Stopping).await;
    w.room.stuck.store(false, Ordering::SeqCst);
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    let sent: Vec<String> = (w.room.sent().drain(before..))
        .map(|(_, _, packet)| String::from_utf8(packet).unwrap())
        .collect();
    let old = sent.iter().filter(|p| p.contains("line ")).count();
    assert_eq!(old, 1, "the one under way: {sent:?}");
    assert_eq!(w.left_with_bob().state(), State::Ended);
    w.env.stop_server().await;
}

/// Watching begins only by asking for it, ends when asked, and says so when she doesn't show
/// it to him.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn watching_starts_and_stops_when_asked(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.bob.unwatch_terminal(w.env.s.alice);
    assert_eq!(w.on_bobs_screen(), None, "at once");
    w.is(YourTerminal::On { watchers: vec![] }).await;
    w.watched(&mut helper, "two").await;
    w.alice.block(w.env.s.bob).await.unwrap();
    w.is(YourTerminal::On { watchers: vec![] }).await;
    w.bob_has_nothing().await;
    w.bob.watch_terminal(w.env.s.alice);
    let refused = || async { w.bob.terminal_watch(w.env.s.alice) == Some(TerminalWatch::Refused) };
    assert!(eventually(T, refused).await);
    w.env.stop_server().await;
}

/// A proxy in front of the server keeps the addresses that are asked for, beside where from.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_address_says_whose_terminal_you_watch(pool: PgPool) {
    let mut w = World::new(pool).await;
    let asked = watched_and_stopped(&mut w).await;
    for who in [w.env.s.alice, w.env.s.bob] {
        let named = asked.iter().find(|a| a.contains(&who.to_string()));
        assert_eq!(named, None);
    }
    for method in ["PUT", "DELETE"] {
        let told = format!("{method} /v1/voice/terminal/watching");
        assert!(asked.contains(&told), "{told} in {asked:?}");
    }
    w.env.stop_server().await;
}

/// As on a server from before `terminal.watching.v1`: it has only the old addresses.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_the_server_knows_only_the_old_addresses_a_terminal_is_watched_as_before(
    pool: PgPool,
) {
    let mut before = app_features();
    before.retain(|f| *f != TERMINAL_WATCHING);
    let mut w = World::with_bob_naming(pool, before).await;
    let asked = watched_and_stopped(&mut w).await;
    for method in ["PUT", "DELETE"] {
        let told = format!("{method} /v1/voice/terminal/{}/watch", w.env.s.alice);
        assert!(asked.contains(&told), "{told} in {asked:?}");
    }
    let new = asked.iter().find(|a| a.ends_with("/terminal/watching"));
    assert_eq!(new, None);
    w.env.stop_server().await;
}

/// Bob watches alice's terminal and stops: the addresses his app asked for meanwhile.
async fn watched_and_stopped(w: &mut World) -> Vec<String> {
    let mut helper = w.sharing("one").await;
    let before = w.proxies[1].addresses().len();
    w.watched(&mut helper, "one").await;
    w.is(YourTerminal::On {
        watchers: vec![w.env.s.bob],
    })
    .await;
    w.bob.unwatch_terminal(w.env.s.alice);
    w.is(YourTerminal::On { watchers: vec![] }).await;
    w.proxies[1].addresses().split_off(before)
}

/// Between a new connection to the call and the server's word nothing leaves: the media
/// server might still take it, and nobody has said who may see it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_is_sent_until_the_server_says_go_on(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let before = w.room.sent().len();
    let answer = &w.room.media.answer;
    answer.hold_next();
    w.room.report(w.env.s.alice, CallEvent::Reconnecting);
    w.room.report(w.env.s.alice, CallEvent::Reconnected);
    answer.reached().await;
    helper.changes("meanwhile");
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        w.room.sent().len(),
        before,
        "she may send, but wasn't told so"
    );
    answer.let_go();
    helper.hears(Tell::Fresh).await;
    helper.shows("two", Told::Fresh);
    assert!(w.bob_sees("two").await);
    w.env.stop_server().await;
}

/// A moderator's time-out takes a share away and leaves its person in the call. Their app
/// hears that, and no new share comes of it later without a yes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_the_server_takes_away_is_over_and_doesnt_come_back(pool: PgPool) {
    let mut w = World::new(pool).await;
    let helper = Helper::offered_to(&w.bob).await;
    is_for(&w.bob, YourTerminal::Asking).await;
    w.bob.share_terminal();
    is_for(&w.bob, YourTerminal::On { watchers: vec![] }).await;
    let bob = w.env.s.bob;
    let shares = || {
        let shared = w.env.hub.terminals_shared();
        shared.iter().any(|(user, _)| *user == bob)
    };
    assert!(shares());

    w.alice.time_out(w.env.s.ws_a, bob, 60, "").await.unwrap();
    is_for(&w.bob, YourTerminal::Stopped(TerminalStop::TakenAway)).await;
    helper.is_hung_up_on().await;
    assert_eq!(w.bob.voice_here(), Some(w.lounge), "still in the call");

    w.alice.lift_timeout(w.env.s.ws_a, bob).await.unwrap();
    w.room.report(bob, CallEvent::Reconnecting);
    w.room.report(bob, CallEvent::Reconnected);
    tokio::time::sleep(QUIET).await;
    assert!(!shares(), "none without a yes");
    w.env.stop_server().await;
}

/// Her device shares another terminal than the one her app knows, as when a request got
/// through that it gave up on. Nobody may see a share that has no Stop.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_isnt_hers_any_more_ends_and_so_does_the_other(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let hub = w.env.hub.clone();
    let (alice, session) = (w.env.s.alice, w.alices_session().await);
    let id = hub.terminal_of(alice, session).unwrap();
    hub.end_terminal(alice, id);
    w.a_late_request_begins(session);

    w.is(YourTerminal::Stopped(TerminalStop::TakenAway)).await;
    assert_eq!(
        hub.terminal_of(alice, session),
        None,
        "the other is over too"
    );
    helper.is_hung_up_on().await;
    w.bob_has_nothing().await;
    w.env.stop_server().await;
}

/// She pressed Share and then Cancel, and the server hears of the stop first. Others would
/// see a terminal that never opens, and she'd have nothing to stop it with.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_that_comes_after_its_cancel_ends(pool: PgPool) {
    let mut w = World::new(pool).await;
    let (hub, alice) = (w.env.hub.clone(), w.env.s.alice);
    let session = w.alices_session().await;
    let over = || async { hub.terminal_of(alice, session).is_none() };

    let _helper = w.sharing("one").await;
    w.alice.stop_terminal();
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    w.a_late_request_begins(session);
    assert!(eventually(T, over).await, "nothing is shared here");

    // Being asked about another one shares nothing either, and the yes to it counts.
    let next = Helper::offered_to(&w.alice).await;
    w.is(YourTerminal::Asking).await;
    w.a_late_request_begins(session);
    assert!(eventually(T, over).await, "she hasn't said yes");
    w.alice.share_terminal();
    next.hears(Tell::Share).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        w.alice.your_terminal(),
        YourTerminal::On { watchers: vec![] }
    );
    assert!(!over().await);
    w.env.stop_server().await;
}

/// What changed while his connection to the call was gone never reached him, and nothing
/// would tell him before the next change.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_viewer_whose_call_dropped_gets_a_fresh_screen(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("0").await;
    w.watched(&mut helper, "0").await;
    for (lost, text) in [(false, "1"), (true, "2")] {
        w.bobs_call_drops(lost).await;
        helper.hears(Tell::Fresh).await;
        assert!(w.bobs_screen_is_old(), "until it's there");
        // He is back in the call.
        let there = || async { w.bob.call_state() == CallState::Connected };
        assert!(eventually(T, there).await);
        helper.shows(text, Told::Fresh);
        assert!(w.bob_sees(text).await);
    }
    w.env.stop_server().await;
}

/// Some packets still come after his call said that its connection is gone. They are shown,
/// but what follows them may not come.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_screen_is_live_while_the_calls_connection_is_gone(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.bobs_call_is_gone(CallEvent::Reconnecting).await;
    helper.shows("two", Told::Update);
    w.bob_has("two").await;
    assert!(w.bobs_screen_is_old(), "a whole screen came");
    helper.changes("three");
    w.bob_has("three").await;
    assert!(w.bobs_screen_is_old(), "a change came");

    w.room.report(w.env.s.bob, CallEvent::Reconnected);
    helper.hears(Tell::Fresh).await;
    helper.shows("four", Told::Fresh);
    assert!(w.bob_sees("four").await);
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_ends_the_share(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let signed_out = tokio::time::timeout(T, w.alice.clone().logout());
    signed_out.await.expect("nothing holds it up").unwrap();
    let now = w.alice.your_terminal();
    assert!(matches!(now, YourTerminal::Stopped(_)), "{now:?}");
    helper.is_hung_up_on().await;
    w.bob_has_nothing().await;
    assert!(w.env.hub.terminals_shared().is_empty());
    w.env.stop_server().await;
}

/// She stops, and the server is gone while his screen is being cleared: nobody can say
/// any more that he may still get something.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_leaves_without_the_server_while_screens_are_cleared(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    let before = w.room.sent().len();
    w.room.stuck.store(true, Ordering::SeqCst);
    helper.changes("under way");
    tokio::time::sleep(QUIET).await;
    w.alice.stop_terminal();
    w.is(YourTerminal::Stopping).await;
    cut_off(&w.proxies[0], &w.alice).await;
    w.room.stuck.store(false, Ordering::SeqCst);
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    let sent = w.room.sent();
    assert!(sent.len() <= before + 1, "at most what was under way");
    w.env.stop_server().await;
}

/// A packet is for the share it was sent in: one that is still on its way when another
/// begins, or there is none, isn't put on a screen.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_packet_counts_only_for_the_share_on_the_seat(pool: PgPool) {
    let mut w = World::new(pool).await;
    let alice = w.env.s.alice;
    // Whatever was to follow on his coming in has come.
    assert!(eventually(T, || async { w.bob.company_known() }).await);
    tokio::time::sleep(QUIET).await;
    // Bob's app hasn't let go yet of one that is over.
    w.bob.pretend_terminal(alice, screen(1, "one"));
    let from = alice.to_string();
    let late = Arc::new(screen(2, "late").remove(0));
    w.room
        .report(w.env.s.bob, CallEvent::Packet { from, packet: late });
    tokio::time::sleep(QUIET).await;
    assert_eq!(w.on_bobs_screen().as_deref(), Some("one"));
    w.env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_flood_closes_the_terminal(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    // Nothing wrong with any one of them.
    let long = "x".repeat(14_000);
    let packet = Arc::new(format!(r#"{{"t":"something new","is":"{long}"}}"#).into_bytes());
    let send = |times: usize| {
        for _ in 0..times {
            let (from, packet) = (w.env.s.alice.to_string(), packet.clone());
            w.room
                .report(w.env.s.bob, CallEvent::Packet { from, packet });
        }
    };
    send(100);
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        w.on_bobs_screen().as_deref(),
        Some("one"),
        "as much as fits"
    );
    send(400);
    let closed =
        || async { w.bob.terminal_watch(w.env.s.alice) == Some(TerminalWatch::Unreadable) };
    assert!(eventually(T, closed).await);
    w.env.stop_server().await;
}

/// As with a shared screen: what's really shared goes on, on a new connection to the call
/// too, and can be stopped. Nothing else begins.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_trying_out_a_role_your_terminal_goes_on_and_no_other_begins(pool: PgPool) {
    let mut w = World::new(pool).await;
    let mut helper = w.sharing("one").await;
    w.watched(&mut helper, "one").await;
    w.alice
        .try_out(w.env.s.ws_a, Standing::built_in(Role::Member), Vec::new());
    helper.changes("two");
    assert!(w.bob_sees("two").await);
    w.room.media.leave(w.env.s.alice, w.lounge);
    let lost = CallEvent::Ended(yapp_client_core::call::CallEnd::Lost);
    w.room.report(w.env.s.alice, lost);
    helper.hears(Tell::Fresh).await;
    helper.shows("three", Told::Fresh);
    assert!(w.bob_sees("three").await);

    w.alice.stop_terminal();
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;
    w.bob_has_nothing().await;
    let over = || async { !w.shown_to_bob() };
    assert!(eventually(T, over).await, "the server knows");

    let another = Helper::offered_to(&w.alice).await;
    let why = Why::TryingOut;
    assert_eq!(another.told().await, Some(Tell::Refused { why }));
    w.is(YourTerminal::Stopped(TerminalStop::You)).await;

    w.alice.stop_trying_out();
    let mut helper = w.sharing("four").await;
    w.watched(&mut helper, "four").await;
    w.env.stop_server().await;
}

/// The question is gone when the trial starts, and isn't back when it ends: a yes given to
/// it then would be to something else.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_terminal_that_asks_is_turned_away_when_you_try_out_a_role(pool: PgPool) {
    let mut w = World::new(pool).await;
    let helper = Helper::offered_to(&w.alice).await;
    helper.hears(Tell::Welcome).await;
    w.is(YourTerminal::Asking).await;
    w.alice
        .try_out(w.env.s.ws_a, Standing::built_in(Role::Member), Vec::new());
    w.alice.share_terminal();
    helper.is_hung_up_on().await;
    w.is(YourTerminal::Off).await;
    w.alice.stop_trying_out();
    w.alice.share_terminal();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.is(YourTerminal::Off).await;
    assert!(!w.shown_to_bob());
    w.env.stop_server().await;
}

/// Whoever shares sees who watches, so opening one is something you do. What you watch
/// already goes on, with a fresh screen when one is needed, and can be closed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_trying_out_a_role_no_terminal_is_opened_but_an_open_one_goes_on(pool: PgPool) {
    let mut w = World::new(pool).await;
    let alice = w.env.s.alice;
    let mut helper = w.sharing("one").await;
    w.bob_can_watch().await;
    let member = Standing::built_in(Role::Member);
    w.bob.try_out(w.env.s.ws_a, member, Vec::new());
    w.bob.watch_terminal(alice);
    assert!(w.bob.watched_terminals().is_empty());
    w.bob.stop_trying_out();

    w.watched(&mut helper, "one").await;
    w.bob.try_out(w.env.s.ws_a, member, Vec::new());
    w.bobs_call_drops(false).await;
    helper.hears(Tell::Fresh).await;
    helper.shows("two", Told::Fresh);
    assert!(w.bob_sees("two").await);
    w.bob.unwatch_terminal(alice);
    w.is(YourTerminal::On { watchers: vec![] }).await;
    w.env.stop_server().await;
}
