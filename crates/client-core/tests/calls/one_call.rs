//! One call at a time over two servers in one app (#1248, slice 3), both real. They have the same
//! database, so bob, his rooms and everyone else have the same ids on both: what tells them apart
//! is only which server it is. Neither server may start, end or change the call on the other, nor
//! hear of it.

use yapp_client_core::call::OneCall;
use yapp_protocol::gateway::{RingDto, ServerFrame};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::voice_host::MoveOutcome;

use super::*;

const A: &str = "wss://media.a.example.test";
const B: &str = "wss://media.b.example.test";

/// One of the two servers, with bob's app and alice's there.
struct Side {
    env: Env,
    media: Arc<FakeMediaServer>,
    /// Between bob's app and the server.
    way: FaultProxy,
    bob: ClientHandle,
    alice: ClientHandle,
}

struct Two {
    a: Side,
    b: Side,
    /// Of bob's app, for both.
    engine: Arc<FakeEngine>,
    one_call: OneCall,
    lounge: ChannelId,
    studio: ChannelId,
}

fn with_media(media: &Arc<FakeMediaServer>) -> yapp_server::app::Config {
    yapp_server::app::Config {
        media: Some(media.clone()),
        voice_reclaim: Duration::from_secs(60),
        ..support::server_config()
    }
}

fn media_at(url: &'static str) -> Arc<FakeMediaServer> {
    Arc::new(FakeMediaServer {
        url: Mutex::new(Some(url)),
        ..FakeMediaServer::default()
    })
}

async fn two(pool: PgPool) -> Two {
    let (on_a, on_b) = (media_at(A), media_at(B));
    let a = Env::with_config(pool, with_media(&on_a)).await;
    let b = a.with_the_same_ids(with_media(&on_b)).await;
    let (engine, one_call) = (Arc::new(FakeEngine::default()), OneCall::default());
    // One data folder, as it's one app.
    let app = |way: &FaultProxy| ClientConfig {
        call_engine: Some(engine.clone()),
        one_call: Some(one_call.clone()),
        ..a.config(at(way), "app")
    };
    let way = FaultProxy::start(a.addr).await;
    let bob_on_a = signed_in(app(&way), "bob").await;
    let other_way = FaultProxy::start(b.addr).await;
    let bob_on_b = signed_in(app(&other_way), "bob").await;
    assert_eq!(bob_on_a.user().id, bob_on_b.user().id);
    let alice = a.client("alice").await;
    support::back_online(&[&alice]).await;
    let lounge = voice_channel(&a, &alice).await;
    let studio = voice_channel_called(&a, &alice, "studio").await;
    // The other server made the rooms, so this one tells of them to those who connect from here on.
    let alice_on_b = b.client("alice").await;
    support::back_online(&[&alice_on_b]).await;
    support::cut_off(&other_way, &bob_on_b).await;
    other_way.set_accepting(true);
    support::back_online(&[&bob_on_b]).await;
    let know = || async {
        [&bob_on_a, &bob_on_b, &alice_on_b].iter().all(|c| {
            let there = c.workspaces().unwrap();
            let there: HashSet<_> = there
                .iter()
                .flat_map(|w| &w.channels)
                .map(|c| c.id)
                .collect();
            there.contains(&lounge) && there.contains(&studio)
        })
    };
    assert!(eventually(T, know).await, "the rooms on both");
    Two {
        a: Side {
            env: a,
            media: on_a,
            way,
            bob: bob_on_a,
            alice,
        },
        b: Side {
            env: b,
            media: on_b,
            way: other_way,
            bob: bob_on_b,
            alice: alice_on_b,
        },
        engine,
        one_call,
        lounge,
        studio,
    }
}

fn at(way: &FaultProxy) -> Url {
    Url::parse(&format!("http://{}", way.addr())).unwrap()
}

fn join_request(room: ChannelId) -> String {
    format!("PUT /v1/channels/{room}/voice ")
}

const LEAVE: &str = "DELETE /v1/voice ";

/// What bob's app asked about calls and seats, as its server's log has it, but for how long the
/// way to it is, which goes on through a call.
fn asked_of_calls(side: &Side) -> Vec<String> {
    let about = |address: &String| {
        (address.contains("/voice") || address.contains("/call")) && !address.ends_with("/ping")
    };
    side.way.addresses().into_iter().filter(about).collect()
}

impl Side {
    /// Where this server has bob.
    fn seat(&self) -> Option<ChannelId> {
        self.env.hub.voice_channel_of(self.bob.user().id)
    }

    async fn comes_to_have_him_in(&self, room: Option<ChannelId>) -> bool {
        eventually(BACK_ONLINE, || async { self.seat() == room }).await
    }

    async fn restarts(&mut self) {
        self.env.stop_server().await;
        support::gone_offline(&[&self.bob]).await;
        self.starts().await;
    }

    async fn starts(&mut self) {
        self.env.start_server_with(with_media(&self.media)).await;
        support::back_online(&[&self.bob]).await;
        let known = || async { self.bob.voice_known() };
        assert!(eventually(BACK_ONLINE, known).await);
    }

    fn says(&self, frame: ServerFrame) {
        self.env.hub.send_to_user(self.bob.user().id, &frame);
    }
}

impl Two {
    /// The media servers of the calls that are up.
    fn up(&self) -> Vec<String> {
        let calls = self.engine.calls.lock().unwrap();
        let up = calls.iter().filter(|call| !call.hung_up);
        up.map(|call| call.pass.url.clone()).collect()
    }

    async fn joins(&self, side: &Side, room: ChannelId) {
        side.bob.join_voice(room).await.unwrap();
        assert!(state_becomes(&side.bob, CallState::Connected).await);
        assert_eq!(side.bob.voice_here(), Some(room));
    }

    /// Bob's call on A goes on as it began: the only one there ever was, in the lounge, with his
    /// microphone as open as it was.
    fn untouched(&self) {
        assert_eq!(self.up(), [A]);
        assert_eq!(self.engine.placed(), 1);
        assert_eq!(self.engine.call(0).unwrap().1, OPEN);
        assert_eq!(self.a.bob.voice_here(), Some(self.lounge));
        assert_eq!(self.a.seat(), Some(self.lounge));
        assert_eq!(self.a.bob.call_state(), CallState::Connected);
        assert!(self.a.bob.mic_open() && !self.b.bob.mic_open());
        assert_eq!(self.b.bob.voice_here(), None);
    }

    async fn over(mut self) {
        self.a.env.stop_server().await;
        self.b.env.stop_server().await;
    }
}

/// The room has the same id on both, and so has bob: it's another call all the same.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_on_one_server_leaves_the_call_on_the_other(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    assert_eq!(two.up(), [A]);
    assert!(asked_of_calls(&two.b).is_empty());

    two.joins(&two.b, two.lounge).await;
    assert_eq!(two.up(), [B]);
    assert_eq!(two.a.bob.voice_here(), None);
    assert!(two.a.comes_to_have_him_in(None).await, "its server knows");
    assert_eq!(two.b.seat(), Some(two.lounge));
    assert!(state_becomes(&two.a.bob, CallState::Idle).await);

    two.joins(&two.a, two.studio).await;
    assert_eq!(two.up(), [A]);
    assert!(two.b.comes_to_have_him_in(None).await);
    // All either server heard is what it hears of someone who joins and leaves.
    let (lounge, studio) = (join_request(two.lounge), join_request(two.studio));
    let (lounge, studio) = (lounge.trim_end(), studio.trim_end());
    assert_eq!(asked_of_calls(&two.b), [lounge, LEAVE.trim_end()]);
    assert_eq!(asked_of_calls(&two.a), [lounge, LEAVE.trim_end(), studio]);
    two.over().await;
}

/// Else the next server could tell by the wait between its answer and your call that there was
/// another.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_next_server_is_asked_once_the_last_call_has_hung_up(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.engine.hang_up_forever.store(true, Ordering::SeqCst);

    let joined = join_soon(&two.b.bob, two.lounge);
    let hanging_up = || async { two.engine.call(0).unwrap().2 };
    assert!(eventually(T, hanging_up).await);
    for _ in 0..10 {
        assert!(asked_of_calls(&two.b).is_empty(), "still hanging up");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    joined.await.unwrap().unwrap();
    assert!(state_becomes(&two.b.bob, CallState::Connected).await);
    assert_eq!(two.up(), [B], "a dead network there doesn't keep him out");
    two.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_cant_be_told_doesnt_hold_up_the_next_call(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.a.way.hold_requests(Some(LEAVE));

    two.joins(&two.b, two.lounge).await;
    assert_eq!(two.up(), [B]);
    assert_eq!(two.a.seat(), Some(two.lounge), "it hasn't heard yet");
    two.a.way.hold_requests(None);
    assert!(two.a.comes_to_have_him_in(None).await);
    assert_eq!((two.up(), two.a.bob.voice_here()), (vec![B.into()], None));
    two.over().await;
}

/// He couldn't join there anyway.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_where_youre_offline_leaves_your_call_alone(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.b.way.set_accepting(false);
    two.b.way.cut_all().await;
    support::gone_offline(&[&two.b.bob]).await;

    let joined = two.b.bob.join_voice(two.lounge).await;
    assert!(matches!(joined, Err(ClientError::Network(_))), "{joined:?}");
    two.untouched();
    two.over().await;
}

/// Going over to another server opens no microphone that was shut.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muted_there_you_are_muted_here(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.a.bob.set_self_mute(true).await.unwrap();
    goes_over_muted(two).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn deafened_there_you_are_muted_here(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.a.bob.set_self_deaf(true).await.unwrap();
    goes_over_muted(two).await;
}

async fn goes_over_muted(two: Two) {
    two.joins(&two.b, two.lounge).await;
    assert!(never_sent_but(&two.engine, 0));
    let muted = || async { seen_by(&two.b.alice, &two.b.bob, two.lounge) == Some((true, false)) };
    assert!(eventually(T, muted).await, "and the others there see it");
    two.b.bob.set_self_mute(false).await.unwrap();
    let open = || async { two.engine.call(1).unwrap().1.send };
    assert!(eventually(T, open).await, "a press opens it");
    two.over().await;
}

/// It refuses him, as when he may not join there, and lets him in at his next press.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_outlives_a_server_that_refuses_you(pool: PgPool) {
    let two = muted_on_a(pool).await;
    two.b_refuses().await;
    goes_over_muted(two).await;
}

/// Or he gives up before it has answered.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_outlives_a_join_you_gave_up(pool: PgPool) {
    let two = muted_on_a(pool).await;
    let join = join_request(two.lounge);
    two.b.way.hold_requests(Some(&join));
    let joined = join_soon(&two.b.bob, two.lounge);
    let asked = || async { two.b.way.asked_for(&join) == 1 };
    assert!(eventually(T, asked).await);
    let bob = two.b.bob.clone();
    let left = tokio::spawn(async move { bob.leave_voice().await });
    let out = || async { two.b.bob.voice_debug().contains("joining None") };
    assert!(eventually(T, out).await);
    assert!(two.b.way.cut_unanswered(&join).await);
    two.b.way.hold_requests(None);
    joined.await.unwrap().unwrap_err();
    left.await.unwrap().unwrap();
    assert!(two.b.comes_to_have_him_in(None).await);
    goes_over_muted(two).await;
}

/// The press that lifts it can come while he's in no call.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_thats_kept_is_over_once_you_unmute(pool: PgPool) {
    let two = muted_on_a(pool).await;
    two.b_refuses().await;
    two.b.bob.set_self_mute(false).await.unwrap();
    two.joins(&two.b, two.lounge).await;
    let open = || async { two.engine.call(1).unwrap().1.send };
    assert!(eventually(T, open).await);
    two.over().await;
}

/// Once he's come in muted it's B's own mute, and his phone can lift it too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_that_came_along_isnt_kept_beside_the_servers_own(pool: PgPool) {
    let two = muted_on_a(pool).await;
    two.joins(&two.b, two.lounge).await;
    let phone = two.b.env.client("bob").await;
    let there = || async { phone.voice_choice().self_mute };
    assert!(eventually(T, there).await);
    phone.set_self_mute(false).await.unwrap();
    let open = |i: usize| {
        let engine = two.engine.clone();
        move || {
            let open = engine.call(i).is_some_and(|call| call.1.send);
            async move { open }
        }
    };
    let opened = eventually(T, open(1)).await;
    assert!(
        opened,
        "{} / {} / {:?}",
        two.b.bob.voice_debug(),
        phone.voice_debug(),
        seen_by(&two.b.alice, &two.b.bob, two.lounge)
    );
    two.joins(&two.b, two.studio).await;
    assert!(eventually(T, open(2)).await);
    two.over().await;
}

/// He presses Join on B and then on a third server, while the call on A still hangs up: the
/// join on B never began.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_outlives_a_join_that_was_overtaken(pool: PgPool) {
    let two = muted_on_a(pool).await;
    let (c, bob) = two.third().await;
    two.engine.hang_up_forever.store(true, Ordering::SeqCst);
    let overtaken = join_soon(&two.b.bob, two.lounge);
    let hanging_up = || async { two.engine.call(0).unwrap().2 };
    assert!(eventually(T, hanging_up).await);
    bob.join_voice(two.lounge).await.unwrap();
    overtaken.await.unwrap().unwrap();
    assert!(asked_of_calls(&two.b).is_empty());
    two.comes_in_muted_on(c, bob).await;
}

/// B lets him in, and puts him out again: his next call is on a third server.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_outlives_a_call_that_the_next_server_ended(pool: PgPool) {
    let two = muted_on_a(pool).await;
    let (c, bob) = two.third().await;
    two.joins(&two.b, two.lounge).await;
    two.b.says(ServerFrame::VoiceLeft {
        user_id: two.b.bob.user().id,
        channel_id: two.lounge,
    });
    two.b.says(ServerFrame::VoiceSeat { channel_id: None });
    let out = || async { two.b.bob.voice_here().is_none() };
    assert!(eventually(T, out).await);
    bob.join_voice(two.lounge).await.unwrap();
    two.comes_in_muted_on(c, bob).await;
}

async fn muted_on_a(pool: PgPool) -> Two {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.a.bob.set_self_mute(true).await.unwrap();
    two
}

impl Two {
    /// There's no such room there.
    async fn b_refuses(&self) {
        let refused = self.b.bob.join_voice(ChannelId::new()).await;
        assert!(matches!(refused, Err(ClientError::NotFound)), "{refused:?}");
        assert!(
            !asked_of_calls(&self.b).is_empty(),
            "it was the server that did"
        );
    }

    /// A third server, with bob's app there too.
    async fn third(&self) -> (Env, ClientHandle) {
        let c = (self.a.env)
            .with_the_same_ids(with_media(&media_at("wss://media.c.example.test")))
            .await;
        let config = ClientConfig {
            call_engine: Some(self.engine.clone()),
            one_call: Some(self.one_call.clone()),
            ..self.a.env.config(c.origin(), "app")
        };
        let bob = signed_in(config, "bob").await;
        support::back_online(&[&bob]).await;
        (c, bob)
    }

    async fn comes_in_muted_on(self, mut c: Env, bob: ClientHandle) {
        assert!(state_becomes(&bob, CallState::Connected).await);
        assert_eq!(bob.voice_here(), Some(self.lounge));
        assert!(never_sent_but(&self.engine, 0) && !bob.mic_open());
        c.stop_server().await;
        self.over().await;
    }
}

/// What B says goes for B, whatever it is and whichever ids it names.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_word_of_a_server_touches_the_call_on_another(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    let (bob, alice) = (two.a.env.s.bob, two.a.env.s.alice);
    let (lounge, studio) = (two.lounge, two.studio);
    let seat = |channel_id, self_mute| VoiceStateDto {
        user_id: bob,
        channel_id,
        self_mute,
        self_deaf: self_mute,
        sharing: None,
        camera: false,
        muted_by_staff: self_mute,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    let in_the = |room| ServerFrame::VoiceSeat {
        channel_id: Some(room),
    };
    let moved = |from, to| ServerFrame::VoiceMoved {
        by: alice,
        from,
        to,
    };
    for frame in [
        // You're in there, and muted.
        in_the(lounge),
        ServerFrame::VoiceJoined(seat(lounge, true)),
        // You're moved.
        moved(lounge, studio),
        ServerFrame::VoiceJoined(seat(studio, false)),
        in_the(studio),
        // You may send nothing.
        ServerFrame::VoiceRights {
            channel_id: lounge,
            sources: Vec::new(),
            reason: None,
            until: None,
        },
        // You're out.
        ServerFrame::VoiceDisconnected {
            by: alice,
            channel_id: lounge,
        },
        ServerFrame::VoiceLeft {
            user_id: bob,
            channel_id: lounge,
        },
        ServerFrame::VoiceSeat { channel_id: None },
        ServerFrame::VoiceSnapshot { states: Vec::new() },
        in_the(lounge),
        ServerFrame::CallRinging(RingDto {
            channel_id: lounge,
            from: alice,
            since: time::OffsetDateTime::now_utc(),
        }),
    ] {
        two.b.says(frame);
    }
    let heard = || async { two.b.bob.incoming_calls().len() == 1 };
    assert!(eventually(T, heard).await, "it has all arrived");
    for _ in 0..20 {
        two.untouched();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    two.over().await;
}

/// The same with what a server really does: its moderators, its rings, its restarts.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_move_a_ring_a_reconnect_and_a_restart_there_leave_your_call_alone(pool: PgPool) {
    let mut two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    let bob = two.b.bob.user().id;

    let moved = (two.b.alice)
        .move_in_voice(bob, two.lounge, two.studio)
        .await;
    assert!(!matches!(moved, Ok(MoveOutcome::Moved)), "{moved:?}");
    two.untouched();

    let dm = two.b.alice.open_direct(&[bob]).await.unwrap();
    two.b.alice.join_voice(dm).await.unwrap();
    let rings = || async { two.b.bob.incoming_calls().len() == 1 };
    assert!(eventually(T, rings).await, "it rings beside the call");
    two.untouched();

    support::cut_off(&two.b.way, &two.b.bob).await;
    two.untouched();
    two.b.way.set_accepting(true);
    support::back_online(&[&two.b.bob]).await;
    two.untouched();
    assert!(asked_of_calls(&two.b).is_empty(), "and it heard nothing");

    two.b.restarts().await;
    two.untouched();
    assert!(asked_of_calls(&two.b).is_empty());
    two.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn answering_a_ring_there_ends_your_call_here(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    let dm = (two.b.alice).open_direct(&[two.b.bob.user().id]).await;
    let dm = dm.unwrap();
    two.b.alice.join_voice(dm).await.unwrap();
    let rings = || async { two.b.bob.incoming_calls().len() == 1 };
    assert!(eventually(T, rings).await);

    two.joins(&two.b, dm).await;
    assert_eq!(two.up(), [B]);
    assert!(two.a.comes_to_have_him_in(None).await);
    two.over().await;
}

/// The call is on B now: whatever A does with the seat bob had, he's not back in there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_server_you_left_cant_get_you_back(pool: PgPool) {
    let mut two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    // It's gone for a moment, with his call there still up, when he joins on the other.
    two.a.env.stop_server().await;
    support::gone_offline(&[&two.a.bob]).await;
    assert_eq!(two.up(), [A]);
    two.joins(&two.b, two.lounge).await;
    assert_eq!(two.up(), [B]);

    let join = join_request(two.lounge);
    let before = two.a.way.asked_for("/voice");
    two.a.starts().await;
    two.a.says(ServerFrame::VoiceMoved {
        by: two.a.env.s.alice,
        from: two.lounge,
        to: two.studio,
    });
    two.a.says(ServerFrame::VoiceSeat {
        channel_id: Some(two.studio),
    });
    for _ in 0..20 {
        assert_eq!((two.up(), two.a.bob.voice_here()), (vec![B.into()], None));
        assert_eq!(two.a.seat(), None, "nor does he ask for it back");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(two.a.way.asked_for(&join), 1, "{before} before");
    assert_eq!(two.engine.placed(), 2);
    two.over().await;
}

/// He pressed Join on A, which takes its time, and then on B: that's what he wants now.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_late_answer_doesnt_take_the_call_back(pool: PgPool) {
    let two = two(pool).await;
    // Both media servers are known from before, so each join says where its call will be.
    two.joins(&two.b, two.lounge).await;
    two.joins(&two.a, two.lounge).await;
    two.a.bob.leave_voice().await.unwrap();
    assert!(two.a.comes_to_have_him_in(None).await);

    let join = join_request(two.lounge);
    two.a.way.hold_answers(Some(&join));
    // And its next pass leads elsewhere.
    *two.a.media.url.lock().unwrap() = Some("wss://media.c.example.test");
    let late = join_soon(&two.a.bob, two.lounge);
    let held = || two.a.way.holds_answer(&join);
    assert!(eventually(T, held).await);
    two.engine.hold.store(true, Ordering::SeqCst);
    let joined = join_soon(&two.b.bob, two.lounge);
    joined.await.unwrap().unwrap();
    two.a.way.hold_answers(None);
    late.await.unwrap().ok();
    assert!(two.a.comes_to_have_him_in(None).await, "it's given back");
    let expected = two.engine.expected.lock().unwrap().last().cloned();
    assert_eq!(expected, Some(Some(B.into())), "still B's call to come");
    two.engine.release();

    assert!(state_becomes(&two.b.bob, CallState::Connected).await);
    assert_eq!((two.up(), two.a.bob.voice_here()), (vec![B.into()], None));
    assert_eq!(two.engine.placed(), 3);
    two.over().await;
}

/// Both at once, over and over: there's one call in the end, and one seat, on the same server.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_presses_at_once_make_one_call(pool: PgPool) {
    let two = two(pool).await;
    for round in 0..10 {
        let pressed = [&two.a, &two.b].map(|side| join_soon(&side.bob, two.lounge));
        for pressed in pressed {
            pressed.await.unwrap().unwrap();
        }
        let one = || async {
            match (two.a.seat(), two.b.seat()) {
                (Some(_), None) => two.up() == [A] && two.b.bob.voice_here().is_none(),
                (None, Some(_)) => two.up() == [B] && two.a.bob.voice_here().is_none(),
                _ => false,
            }
        };
        let now = || (two.up(), two.a.seat(), two.b.seat());
        assert!(eventually(T, one).await, "round {round}: {:?}", now());
    }
    two.over().await;
}

/// The keys go to the client whose call it is. Were another told, nothing comes of it, and no
/// server hears.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_key_held_for_another_server_opens_no_microphone(pool: PgPool) {
    let two = two(pool).await;
    for side in [&two.a, &two.b] {
        side.bob
            .set_voice_input(VoiceInput::PushToTalk)
            .await
            .unwrap();
    }
    two.joins(&two.a, two.lounge).await;
    two.b.bob.set_talking(true);
    two.b.bob.hold_aside(true);
    assert!(!two.b.bob.mic_open() && !two.a.bob.mic_open());
    two.b.bob.set_talking(false);
    two.b.bob.hold_aside(false);

    two.a.bob.set_talking(true);
    let sends = |i: usize| {
        let engine = two.engine.clone();
        move || {
            let engine = engine.clone();
            async move { engine.call(i).is_some_and(|(_, c, _)| c.send) }
        }
    };
    assert!(eventually(T, sends(0)).await);
    assert!(never_sent_but(&two.engine, 0));
    assert!(asked_of_calls(&two.b).is_empty());

    // Still held as he goes over, and let go of there: here it's as good as up.
    two.joins(&two.b, two.lounge).await;
    assert!(!two.b.bob.mic_open(), "a key held for A isn't held for B");
    two.joins(&two.a, two.lounge).await;
    assert!(!two.a.bob.mic_open());
    assert!(never_sent_but(&two.engine, 0));
    two.a.bob.set_talking(true);
    assert!(eventually(T, sends(2)).await, "until it's pressed anew");
    two.over().await;
}

/// Whether no call but number `but` ever sent from the microphone.
fn never_sent_but(engine: &FakeEngine, but: usize) -> bool {
    let calls = engine.calls.lock().unwrap();
    let mut others = calls.iter().enumerate().filter(|(i, _)| *i != but);
    others.all(|(_, call)| call.controls.iter().all(|c| !c.send))
}

/// As while a voice message for B is recorded: A's call doesn't hear it. Nor does it stay shut if
/// B's client is gone by the end.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_asks_for_quiet_there_quiets_the_call_here(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    let sends = |want: bool| {
        let engine = two.engine.clone();
        move || {
            let engine = engine.clone();
            async move { engine.call(0).unwrap().1.send == want }
        }
    };
    let quiet = two.b.bob.quiet_call(CallQuiet::Microphone);
    assert!(!two.a.bob.mic_open());
    assert!(eventually(T, sends(false)).await);
    two.b.bob.clone().shutdown().await;
    drop(quiet);
    assert!(eventually(T, sends(true)).await);
    assert!(asked_of_calls(&two.b).is_empty() && two.up() == [A]);
    two.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_there_leaves_your_call_alone_and_here_ends_it(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.b.bob.clone().logout().await.unwrap();
    assert_eq!((two.up(), two.a.seat()), (vec![A.into()], Some(two.lounge)));
    assert_eq!(two.a.bob.call_state(), CallState::Connected);
    assert!(two.a.bob.mic_open() && asked_of_calls(&two.b).is_empty());

    two.a.bob.clone().logout().await.unwrap();
    assert!(two.up().is_empty());
    two.over().await;
}

/// The client that had the call is gone: the next one gets it by a press, as ever.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_signing_out_of_the_call_the_other_can_have_one(pool: PgPool) {
    let two = two(pool).await;
    two.joins(&two.a, two.lounge).await;
    two.a.bob.clone().logout().await.unwrap();
    assert!(two.up().is_empty());
    assert_eq!(two.b.bob.voice_here(), None, "not by itself");
    two.joins(&two.b, two.lounge).await;
    assert_eq!(two.up(), [B]);
    two.over().await;
}
