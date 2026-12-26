//! Who watches a share, in the app (`voice.company.v1`): the server is told before the
//! picture is received, everyone in the call hears it, and it goes with the watching.

use super::*;
use yapp_domain::SessionId;
use yapp_protocol::version::VOICE_COMPANY;

/// Alice shares in a call with bob, who comes to the server by `via` and names
/// `features`.
struct Shown {
    env: Env,
    /// Goes on while the server starts anew.
    media: Arc<FakeMediaServer>,
    proxy: FaultProxy,
    on_bob: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
}

async fn shown(pool: PgPool, features: Vec<&'static str>) -> Shown {
    let media = Arc::default();
    let env = Env::with_config(pool, config(&media)).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let on_bob = Arc::new(FakeEngine::default());
    let alice = device(&env, env.origin(), "alice", "alice", &Arc::default()).await;
    let config = ClientConfig {
        call_engine: Some(on_bob.clone()),
        features,
        ..env.config(via, "bob")
    };
    let bob = ClientHandle::login(config, "bob", support::PW, None)
        .await
        .unwrap();
    back_online(&[&bob]).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    let shown = Shown {
        env,
        media,
        proxy,
        on_bob,
        alice,
        bob,
        lounge,
    };
    assert!(shown.bob_sees_it().await);
    shown
}

impl Shown {
    fn a(&self) -> UserId {
        self.env.s.alice
    }

    fn b(&self) -> UserId {
        self.env.s.bob
    }

    async fn bob_sees_it(&self) -> bool {
        shows(&self.bob, self.lounge, self.a(), Some(ShareKind::Window)).await
    }

    fn receives(&self) -> bool {
        self.on_bob.watches(0, self.a())
    }

    async fn comes_to_receive(&self, on: bool) -> bool {
        eventually(T, || async { self.receives() == on }).await
    }

    /// Both apps come to say that `watchers` see alice's share.
    async fn seen_by(&self, watchers: &[UserId]) -> bool {
        let said = |c: &ClientHandle| c.share_watchers(self.a()).as_deref() == Some(watchers);
        eventually(T, || async { said(&self.alice) && said(&self.bob) }).await
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_picture_is_received_only_once_the_call_was_told_who_watches(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    assert!(call.alice.says_who_watches() && call.bob.says_who_watches());
    assert!(call.seen_by(&[]).await, "nobody yet");
    assert!(call.alice.cant_say_they_watch().is_empty());

    call.proxy.set_holding_downstream(true);
    call.bob.watch_share(a);
    let named = || async { call.alice.share_watchers(a).as_deref() == Some(&[b]) };
    assert!(eventually(T, named).await, "said");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!call.receives(), "not before the server has answered");
    call.proxy.set_holding_downstream(false);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    call.bob.unwatch_share(a);
    assert!(call.seen_by(&[]).await, "the name goes with it");
    assert!(!call.receives());
    // Opened and closed at once, it ends closed.
    call.bob.watch_share(a);
    call.bob.unwatch_share(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(call.seen_by(&[]).await && !call.receives());

    // The next share begins with nobody.
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);
    call.alice.stop_screen_share().await;
    call.alice.share_screen(WINDOW).await.unwrap();
    assert!(call.comes_to_receive(false).await);
    assert!(call.bob_sees_it().await && call.seen_by(&[]).await);
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    // None of it is held after the call.
    call.bob.leave_voice().await.unwrap();
    assert_eq!(call.bob.share_watchers(a), None);
    let alone = || async { call.alice.share_watchers(a).as_deref() == Some(&[]) };
    assert!(eventually(T, alone).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restarted_server_hears_again_who_watches(pool: PgPool) {
    let mut call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    call.env.stop_server().await;
    gone_offline(&[&call.alice, &call.bob]).await;
    assert_eq!(call.alice.share_watchers(a), None, "unknown meanwhile");
    assert!(call.receives(), "the picture goes on");
    call.env.start_server_with(config(&call.media)).await;
    let seen = || async { call.alice.share_watchers(a).as_deref() == Some(&[b]) };
    assert!(
        eventually(BACK, seen).await,
        "said again: {:?}, {}, {}",
        call.alice.share_watchers(a),
        call.alice.voice_debug(),
        call.bob.voice_debug()
    );
    assert!(call.receives());
}

/// Bob is held up on the way back and receives the picture all the while: nobody is named, and
/// neither alice nor whoever comes in then may take that for nobody.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_restart_nobody_named_isnt_nobody_watching(pool: PgPool) {
    let mut call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    call.proxy.set_accepting(false);
    call.env.stop_server().await;
    gone_offline(&[&call.alice, &call.bob]).await;
    call.env.start_server_with(config(&call.media)).await;
    let unnamed = |c: &ClientHandle| c.share_watchers(a).as_deref() == Some(&[]);
    assert!(eventually(BACK, || async { unnamed(&call.alice) }).await);
    assert!(call.receives(), "he does watch");
    assert!(call.alice.watchers_coming_back());

    let s = &call.env.s;
    yapp_server::testing::add_member(&call.env.pool, s.ws_a, s.carol, "member").await;
    let origin = call.env.origin();
    let carol = device(&call.env, origin, "carol", "carol", &Arc::default()).await;
    join(&carol, call.lounge).await;
    assert!(eventually(T, || async { unnamed(&carol) }).await);
    assert!(carol.watchers_coming_back());

    call.proxy.set_accepting(true);
    let named = |c: &ClientHandle| c.share_watchers(a).as_deref() == Some(&[b]);
    let back = || async { named(&call.alice) && named(&carol) };
    assert!(eventually(BACK, back).await, "{}", call.bob.voice_debug());

    // Everyone had their time, and the app hears that it's over.
    let mut events = call.alice.events();
    let over = async {
        while call.alice.watchers_coming_back() {
            while !matches!(events.recv().await, Ok(ClientEvent::VoiceChanged)) {}
        }
    };
    tokio::time::timeout(BACK, over).await.expect("told");
}

/// What was closed while the server couldn't be told is told once it can.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_closed_while_offline_loses_your_name_once_youre_back(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let a = call.a();
    call.bob.watch_share(a);
    assert!(call.seen_by(&[call.b()]).await && call.comes_to_receive(true).await);
    cut_off(&call.proxy, &call.bob).await;
    call.bob.unwatch_share(a);
    assert!(call.comes_to_receive(false).await);
    call.proxy.set_accepting(true);
    back_online(&[&call.bob]).await;
    assert!(call.seen_by(&[]).await);
    assert!(!call.receives());
}

/// As on a server from before this: the picture comes as ever, and nothing is claimed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_it_cant_be_said_a_share_opens_as_before(pool: PgPool) {
    let mut before = yapp_protocol::version::app_features();
    before.retain(|f| *f != VOICE_COMPANY);
    let call = shown(pool, before).await;
    let a = call.a();
    assert!(!call.bob.says_who_watches());
    call.bob.watch_share(a);
    assert!(call.comes_to_receive(true).await);
    assert_eq!(call.bob.share_watchers(a), None);
    assert_eq!(call.proxy.asked_for("/watch"), 0);
    let silent = || async { call.alice.cant_say_they_watch() == [call.b()] };
    assert!(
        eventually(T, silent).await,
        "alice reads that bob's can't say"
    );
    assert_eq!(call.alice.share_watchers(a).as_deref(), Some(&[][..]));
}

/// Requests go over connections of their own and could pass each other: the next is sent only
/// once the last was answered.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_server_is_told_one_thing_at_a_time(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let a = call.a();
    let asked = || call.proxy.asked_for("/watch");
    call.proxy.set_holding_downstream(true);
    call.bob.watch_share(a);
    assert!(eventually(T, || async { asked() == 1 }).await);
    call.bob.unwatch_share(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked(), 1, "the first isn't answered yet");
    call.proxy.set_holding_downstream(false);
    assert!(eventually(T, || async { asked() == 2 }).await);
    assert!(call.seen_by(&[]).await && !call.receives());
}

/// However it came there: your name isn't left on what you don't watch.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_name_you_didnt_leave_there_is_taken_back(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    let session = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
        .bind(b.as_uuid())
        .fetch_one(&call.env.pool)
        .await
        .unwrap();
    let hub = &call.env.hub;
    hub.watch_share(b, SessionId::from_uuid(session), hub.request_turn(), a)
        .unwrap();
    assert!(eventually(T, || async { call.proxy.asked_for("/watch") == 1 }).await);
    assert!(call.seen_by(&[]).await && !call.receives());
}
