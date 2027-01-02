//! Who watches a share, in the app (`voice.company.v1`): the server is told before the
//! picture is received, everyone in the call hears it, and it goes with the watching.

use super::*;
use yapp_client_core::call::TileSize;
use yapp_domain::SessionId;
use yapp_protocol::company::{VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::version::VOICE_COMPANY;

const WATCHING: &str = "/v1/voice/watching";

/// Alice shares in a call with bob, who comes to the server by `via` and names
/// `features`.
struct Shown {
    env: Env,
    /// Goes on while the server starts anew.
    media: Arc<FakeMediaServer>,
    proxy: FaultProxy,
    on_alice: Arc<FakeEngine>,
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
    let (on_alice, on_bob) = (Arc::<FakeEngine>::default(), Arc::<FakeEngine>::default());
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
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
        on_alice,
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

    /// Another room.
    async fn studio(&self) -> ChannelId {
        let (ws, kind) = (self.env.s.ws_a, ChannelKind::Public);
        let made = (self.alice).create_channel(ws, "studio", kind, ChannelMedium::Voice);
        made.await.unwrap()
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
    // In the same room again, before a word on who watches there.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seats = call.alice.voice_in(call.lounge);
    call.bob.pretend_in_voice(call.lounge, seats);
    assert_eq!(call.bob.share_watchers(a), None, "what was so then");
}

/// What bob shows large goes to the app that shares, by the server, and is told anew after it
/// changed. One in a small window asks as an app from before that.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_shares_hears_how_large_somebody_shows_it(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    let bob_shows = |width, height| {
        let size = TileSize { width, height };
        call.bob.show_their_shares([(a.into(), size)]);
    };
    let told = || call.on_alice.calls.lock().unwrap()[0].up_to.clone();
    bob_shows(800, 450);
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);
    assert_eq!(told(), Vec::<u32>::new(), "as before");

    bob_shows(2560, 1400);
    assert!(eventually(T, || async { told() == [1440] }).await);
    assert!(call.receives(), "it goes on");
    bob_shows(800, 450);
    assert!(eventually(T, || async { told() == [1440, 1080] }).await);
    bob_shows(2560, 1400);
    assert!(eventually(T, || async { told().len() == 3 }).await);
    call.bob.unwatch_share(a);
    assert!(eventually(T, || async { told() == [1440, 1080, 1440, 1080] }).await);
}

/// What bob's line can't carry he no longer asks for, so that alice sends a smaller picture if
/// nobody else needs the large one. Opened again, he tries anew.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_large_share_that_keeps_stopping_is_asked_for_smaller(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, size) = (
        call.a(),
        TileSize {
            width: 2560,
            height: 1400,
        },
    );
    let told = || call.on_alice.calls.lock().unwrap()[0].up_to.clone();
    call.bob.show_their_shares([(a.into(), size)]);
    call.bob.watch_share(a);
    assert!(eventually(T, || async { told() == [1440] }).await);
    assert!(call.comes_to_receive(true).await);

    let mut events = call.bob.events();
    let frames = {
        let calls = call.on_bob.calls.lock().unwrap();
        calls[0].watching.values().next().unwrap().clone()
    };
    let comes = |width, height| {
        let picture = Picture::Native(Arc::new(()));
        frames.send(ShareFrame {
            width,
            height,
            picture,
        });
    };
    for _ in 0..3 {
        comes(2560, 1440);
        frames.stopped();
    }
    assert!(eventually(T, || async { told() == [1440, 1080] }).await);
    comes(1920, 1080);
    comes(1920, 1080);
    let mut said = 0;
    while let Ok(event) = events.try_recv() {
        said += u32::from(
            matches!(event, ClientEvent::ShareMadeSmaller { share } if share == a.into()),
        );
    }
    assert_eq!(said, 1);
    assert!(call.receives(), "it goes on");

    call.bob.unwatch_share(a);
    assert!(call.comes_to_receive(false).await);
    call.bob.watch_share(a);
    assert!(eventually(T, || async { told() == [1440, 1080, 1440] }).await);
}

/// Bob can't know that alice stopped, and his app goes on receiving what she shares: so he is
/// named for that too, and nobody reads that nobody watches.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_lost_the_server_stays_named_for_what_is_shared_next(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    let since = || {
        let seats = call.alice.voice_in(call.lounge);
        let hers = seats.into_iter().find(|seat| seat.user_id == a);
        hers.and_then(|seat| seat.sharing).map(|share| share.since)
    };
    let first = since();
    cut_off(&call.proxy, &call.bob).await;
    call.alice.stop_screen_share().await;
    call.alice.share_screen(WINDOW).await.unwrap();
    let another = || async { since().is_some() && since() != first };
    assert!(eventually(T, another).await, "another share");
    // Whatever was to follow on that has come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(call.receives(), "he does watch");
    assert_eq!(call.alice.share_watchers(a).as_deref(), Some(&[b][..]));

    // Back, he hasn't opened this one.
    call.proxy.set_accepting(true);
    back_online(&[&call.bob]).await;
    assert!(call.comes_to_receive(false).await && call.seen_by(&[]).await);
}

/// Out of the room and in again, to the same share: the server is told again before it's
/// received, and in the other room nobody is said to watch.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_another_room_the_server_is_told_again_first(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    let studio = call.studio().await;
    call.proxy.hold_gateway(true);
    join(&call.bob, studio).await;
    let nobody = || async { call.alice.share_watchers(a).as_deref() == Some(&[]) };
    assert!(eventually(T, nobody).await, "he left");
    // He's in before he hears who watches there.
    assert_eq!(call.bob.share_watchers(a), None);
    call.proxy.hold_gateway(false);
    assert!(eventually(T, || async { call.bob.company_known() }).await);
    assert_eq!(call.bob.share_watchers(a).as_deref(), Some(&[][..]));

    join(&call.bob, call.lounge).await;
    assert!(call.bob_sees_it().await && call.seen_by(&[]).await);
    let last = call.on_bob.placed() - 1;
    let receives = || call.on_bob.watches(last, a);
    assert!(last > 0 && !receives(), "a call of its own");
    call.proxy.set_holding_downstream(true);
    call.bob.watch_share(a);
    let named = || async { call.alice.share_watchers(a).as_deref() == Some(&[b]) };
    assert!(eventually(T, named).await, "said");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!receives(), "not before the server has answered");
    call.proxy.set_holding_downstream(false);
    assert!(eventually(T, || async { receives() }).await);
}

/// In another room and back before the gateway has said any of it: who watched when he left says
/// nothing of now, and he receives nothing before the server was told anew.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn back_in_the_room_what_was_said_of_it_before_is_over(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);
    let studio = call.studio().await;

    call.proxy.hold_gateway(true);
    join(&call.bob, studio).await;
    join(&call.bob, call.lounge).await;
    let nobody = || async { call.alice.share_watchers(a).as_deref() == Some(&[]) };
    assert!(eventually(T, nobody).await, "he left");
    let receives = || call.on_bob.watches(call.on_bob.placed() - 1, a);
    call.bob.watch_share(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!receives() || !nobody().await, "he watches unseen");
    assert_eq!(call.bob.share_watchers(a), None, "what was so then");

    call.proxy.hold_gateway(false);
    assert!(call.seen_by(&[b]).await);
    assert!(eventually(T, || async { receives() }).await);
}

impl Shown {
    /// Bob watches, and is out of the lounge and in again by `out_and_in`; nothing he did there
    /// before counts. `held`: the gateway has said none of it yet.
    async fn nothing_is_left_of_before(&self, held: bool) {
        let (a, b) = (self.a(), self.b());
        assert!(eventually(T, || async { self.on_bob.placed() == 2 }).await);
        let nobody = || async { self.alice.share_watchers(a).as_deref() == Some(&[]) };
        assert!(eventually(T, nobody).await, "he left");
        if !held {
            assert!(self.bob_sees_it().await && self.seen_by(&[]).await);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let receives = || self.on_bob.watches(1, a);
        assert!(!receives(), "he hasn't opened it");
        assert!(self.bob.watched_shares().is_empty());
        let told = || self.proxy.asked_for(&format!("PUT {WATCHING}"));
        assert_eq!(told(), 1, "nor does the server hear so");
        if held {
            assert_eq!(self.bob.share_watchers(a), None, "what was so then");
            self.bob.watch_share(a);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!receives(), "the server wasn't told in this stay");
            self.proxy.hold_gateway(false);
        } else {
            self.bob.watch_share(a);
        }
        assert!(self.seen_by(&[b]).await);
        assert!(eventually(T, || async { receives() }).await);
        assert_eq!((told(), self.on_bob.placed()), (2, 2));
    }
}

/// The other room's call hadn't even connected: he left the lounge all the same.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_glance_into_another_room_ends_what_you_watched(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    call.bob.watch_share(call.a());
    assert!(call.seen_by(&[call.b()]).await && call.comes_to_receive(true).await);
    let studio = call.studio().await;

    call.proxy.hold_gateway(true);
    let _held = call.on_bob.hold_connecting();
    join(&call.bob, studio).await;
    assert!(call.on_bob.comes_to_connect().await);
    join(&call.bob, call.lounge).await;
    call.nothing_is_left_of_before(true).await;
}

/// Out and in again while the call from before still hangs up.
async fn out_and_in_again(pool: PgPool, held: bool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    call.bob.watch_share(call.a());
    assert!(call.seen_by(&[call.b()]).await && call.comes_to_receive(true).await);

    call.proxy.hold_gateway(held);
    let over = call.on_bob.hold_hanging_up();
    call.bob.leave_voice().await.unwrap();
    assert!(call.on_bob.comes_to_hang_up().await);
    join(&call.bob, call.lounge).await;
    if held {
        assert_eq!(call.bob.share_watchers(call.a()), None, "what was so then");
    }
    over.send(()).unwrap();
    call.nothing_is_left_of_before(held).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn out_and_in_again_ends_what_you_watched(pool: PgPool) {
    out_and_in_again(pool, false).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn out_and_in_again_before_the_gateway_says_so_ends_what_you_watched(pool: PgPool) {
    out_and_in_again(pool, true).await;
}

/// Opened again before the app has looked at the new stay: what the server was told in the one
/// before doesn't count.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn opened_again_at_once_the_server_is_told_again_first(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    call.proxy.hold_gateway(true);
    let over = call.on_bob.hold_hanging_up();
    call.bob.leave_voice().await.unwrap();
    assert!(call.on_bob.comes_to_hang_up().await);
    join(&call.bob, call.lounge).await;
    call.bob.watch_share(a);
    over.send(()).unwrap();
    assert!(eventually(T, || async { call.on_bob.placed() == 2 }).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let receives = || call.on_bob.watches(1, a);
    assert!(!receives(), "the server wasn't told in this stay");
    assert!(
        call.bob.watched_shares().contains(&a.into()),
        "it's to come"
    );
    call.proxy.hold_gateway(false);
    assert!(call.seen_by(&[b]).await);
    assert!(eventually(T, || async { receives() }).await);
}

/// However his name came there, he's named for what he opens only once he has said so.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_name_already_there_doesnt_stand_for_telling(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    assert!(call.seen_by(&[]).await);
    call.proxy.set_holding_downstream(true);
    let mut list = VoiceCompanyDto::none(call.lounge);
    list.shares.push(WatchedShareDto {
        user_id: a,
        watchers: vec![b],
        up_to: None,
    });
    call.bob.pretend_company(list);
    call.bob.watch_share(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!call.receives(), "the server hasn't answered");
    call.proxy.set_holding_downstream(false);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);
}

/// Out and in again so fast that the app's call never saw it: it's another stay all the same.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stay_the_call_never_saw_end_is_over_too(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);
    let studio = call.studio().await;
    let seats = call.bob.voice_in(call.lounge);
    // Nothing else runs between the two.
    call.bob.pretend_in_voice(studio, vec![]);
    call.bob.pretend_in_voice(call.lounge, seats);
    call.bob.pretend_company(VoiceCompanyDto::none(call.lounge));
    assert!(eventually(T, || async { call.on_bob.placed() == 2 }).await);
    assert!(call.on_bob.with(0, |c| c.hung_up));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!call.on_bob.watches(1, a));
    assert!(call.bob.watched_shares().is_empty());
}

/// A list still on its way from before comes ahead of the word on the new seat, which has a list
/// of its own after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_list_from_before_your_seat_isnt_of_now(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.proxy.hold_gateway(true);
    join(&call.bob, call.studio().await).await;
    join(&call.bob, call.lounge).await;
    let mut list = VoiceCompanyDto::none(call.lounge);
    list.shares.push(WatchedShareDto {
        user_id: a,
        watchers: vec![b],
        up_to: None,
    });
    call.bob.pretend_company(list.clone());
    assert_eq!(call.bob.share_watchers(a), None);
    let seat = ServerFrame::VoiceSeat {
        channel_id: Some(call.lounge),
    };
    call.bob.pretend_server_says(seat).await;
    assert_eq!(call.bob.share_watchers(a), None, "it was of before");
    list.shares[0].watchers.clear();
    call.bob.pretend_company(list);
    assert_eq!(call.bob.share_watchers(a).as_deref(), Some(&[][..]));
}

/// The seat was held for him, or is taken back: the same stay, in the same call.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_comes_back_to_their_seat_goes_on_watching(pool: PgPool) {
    let mut call = shown(pool, yapp_protocol::version::app_features()).await;
    let (a, b) = (call.a(), call.b());
    call.bob.watch_share(a);
    assert!(call.seen_by(&[b]).await && call.comes_to_receive(true).await);

    cut_off(&call.proxy, &call.bob).await;
    assert!(call.receives());
    call.proxy.set_accepting(true);
    back_online(&[&call.bob]).await;
    assert!(call.seen_by(&[b]).await && call.receives());

    let told = || call.proxy.asked_for(&format!("PUT {WATCHING}"));
    let before = told();
    call.env.stop_server().await;
    gone_offline(&[&call.alice, &call.bob]).await;
    call.env.start_server_with(config(&call.media)).await;
    let seen = || async { call.alice.share_watchers(a).as_deref() == Some(&[b]) };
    assert!(eventually(BACK, seen).await, "{}", call.bob.voice_debug());
    assert!(told() > before, "the server had forgotten");
    assert!(call.receives() && call.bob.watched_shares().contains(&a.into()));
    assert_eq!(call.on_bob.placed(), 1, "one call all along");
}

/// Whoever is named can be named: those this app doesn't know yet are looked up.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_names_of_those_who_watch_or_cant_say_are_looked_up(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let (pool, workspace) = (&call.env.pool, call.env.s.ws_a);
    // One after the other: looking up one brings everyone who is a member by then.
    for (username, watches) in [("nils", true), ("olga", false)] {
        let user = yapp_server::testing::insert_user(pool, username, "!").await;
        yapp_server::testing::add_member(pool, workspace, user, "member").await;
        assert!(call.alice.known_user(user).is_none());
        let mut said = VoiceCompanyDto::none(call.lounge);
        match watches {
            true => said.shares.push(WatchedShareDto {
                user_id: call.a(),
                watchers: vec![user],
                up_to: None,
            }),
            false => said.silent.push(user),
        }
        call.alice.pretend_company(said);
        let known = || async { call.alice.known_user(user).is_some() };
        assert!(eventually(T, known).await, "{username}");
    }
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
    assert_eq!(call.proxy.asked_for(WATCHING), 0);
    let silent = || async { call.alice.cant_say_they_watch() == [call.b()] };
    assert!(
        eventually(T, silent).await,
        "alice reads that bob's can't say"
    );
    assert_eq!(call.alice.share_watchers(a).as_deref(), Some(&[][..]));
}

/// A proxy in front of the server keeps the addresses that are asked for, beside where from.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_address_says_whose_share_you_watch(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let a = call.a();
    let before = call.proxy.addresses().len();
    call.bob.watch_share(a);
    assert!(call.seen_by(&[call.b()]).await && call.comes_to_receive(true).await);
    call.bob.unwatch_share(a);
    assert!(call.seen_by(&[]).await && call.comes_to_receive(false).await);
    let asked = call.proxy.addresses().split_off(before);
    for who in [a, call.b()] {
        let named = asked
            .iter()
            .find(|address| address.contains(&who.to_string()));
        assert_eq!(named, None);
    }
    for method in ["PUT", "DELETE"] {
        let told = |address: &&String| address.contains(&format!("{method} {WATCHING}"));
        assert_eq!(
            asked.iter().filter(told).count(),
            1,
            "{method} in {asked:?}"
        );
    }
}

/// Requests go over connections of their own and could pass each other: the next is sent only
/// once the last was answered.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_server_is_told_one_thing_at_a_time(pool: PgPool) {
    let call = shown(pool, yapp_protocol::version::app_features()).await;
    let a = call.a();
    let asked = || call.proxy.asked_for(WATCHING);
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
    hub.watch_share(
        b,
        SessionId::from_uuid(session),
        call.lounge,
        hub.request_turn(),
        (a, ShareSlot::First),
        None,
    )
    .unwrap();
    assert!(eventually(T, || async { call.proxy.asked_for(WATCHING) == 1 }).await);
    assert!(call.seen_by(&[]).await && !call.receives());
}
