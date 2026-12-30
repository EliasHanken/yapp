//! Sharing only a program's sound, and listening to it, in the app (`voice.listen.v1`): the
//! server is told of either before anything is captured or received, and nobody hears it who
//! didn't press Listen.

use super::*;
use yapp_client_core::call::{OnlySound, OnlySoundNews, Unheard};
use yapp_domain::SessionId;
use yapp_protocol::version::{VOICE_LISTEN, app_features};

const ONLY_SOUND: &str = "/v1/voice/only-sound HTTP";
const LISTENING: &str = "/v1/voice/listening HTTP";

fn spotify() -> ProgramSound {
    ProgramSound {
        id: 7,
        name: Some("Spotify".into()),
    }
}

/// Yours is on, sent, and `unheard` for that.
fn on(of: ProgramSound, unheard: Option<Unheard>) -> OnlySound {
    OnlySound::On {
        of,
        silenced: false,
        unheard,
    }
}

/// One device in the call, which comes to the server by `proxy`.
struct Person {
    id: UserId,
    app: ClientHandle,
    engine: Arc<FakeEngine>,
    proxy: FaultProxy,
}

impl Person {
    async fn new(env: &Env, id: UserId, name: &str, features: Vec<&'static str>) -> Person {
        let proxy = FaultProxy::start(env.addr).await;
        let via = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
        let engine = Arc::new(FakeEngine::default());
        let config = ClientConfig {
            call_engine: Some(engine.clone()),
            features,
            ..env.config(via, name)
        };
        let app = ClientHandle::login(config, name, support::PW, None)
            .await
            .unwrap();
        back_online(&[&app]).await;
        Person {
            id,
            app,
            engine,
            proxy,
        }
    }

    /// Whom its call plays now, and how loud.
    fn plays(&self) -> Option<(UserId, u8)> {
        let last = self.engine.with(0, |c| c.listened.last().cloned());
        last.flatten()
            .map(|(who, volume)| (who.parse().unwrap(), volume))
    }

    /// Asks for the sound of `of` in the call it's in.
    fn asks_to_share(
        &self,
        of: ProgramSound,
    ) -> impl Future<Output = Result<(), ShareError>> + Send + use<> {
        let here = self.app.voice_here().expect("in a call");
        self.app.share_only_sound(of, here)
    }

    async fn shares(&self, of: ProgramSound) {
        let shared = tokio::time::timeout(T, self.asks_to_share(of)).await;
        assert_eq!(shared.expect("in time"), Ok(()));
    }

    async fn comes_to_play(&self, what: Option<(UserId, u8)>) -> bool {
        eventually(T, || async { self.plays() == what }).await
    }

    fn programs(&self) -> Vec<Option<u64>> {
        self.engine.with(0, |c| c.programs.clone())
    }

    /// Who listens to the sound `sharer` shares, as this app says it; `None` if they share
    /// none.
    fn listeners(&self, sharer: UserId) -> Option<Vec<UserId>> {
        let sounds = self.app.only_sounds();
        let theirs = sounds.into_iter().find(|s| s.user_id == sharer)?;
        Some(theirs.listeners)
    }

    async fn sees(&self, sharer: UserId, listeners: Option<&[UserId]>) -> bool {
        let same = || async { self.listeners(sharer).as_deref() == listeners };
        eventually(T, same).await
    }
}

/// Alice, bob and carol in a call.
struct Room {
    env: Env,
    media: Arc<FakeMediaServer>,
    lounge: ChannelId,
    alice: Person,
    bob: Person,
    carol: Person,
}

async fn room(pool: PgPool) -> Room {
    room_where_bob_names(pool, app_features()).await
}

async fn room_where_bob_names(pool: PgPool, features: Vec<&'static str>) -> Room {
    let media = Arc::default();
    let env = Env::with_config(pool, config(&media)).await;
    yapp_server::testing::add_member(&env.pool, env.s.ws_a, env.s.carol, "member").await;
    let alice = Person::new(&env, env.s.alice, "alice", app_features()).await;
    let bob = Person::new(&env, env.s.bob, "bob", features).await;
    let carol = Person::new(&env, env.s.carol, "carol", app_features()).await;
    let lounge = voice_channel(&env, &alice.app).await;
    for person in [&alice, &bob, &carol] {
        join(&person.app, lounge).await;
    }
    Room {
        env,
        media,
        lounge,
        alice,
        bob,
        carol,
    }
}

impl Room {
    async fn alice_shares(&self) {
        self.alice.shares(spotify()).await;
        assert!(self.bob.sees(self.alice.id, Some(&[])).await);
    }

    /// Another call, with nobody in it.
    async fn studio(&self) -> ChannelId {
        let (public, voice) = (ChannelKind::Public, ChannelMedium::Voice);
        let made = self
            .alice
            .app
            .create_channel(self.env.s.ws_a, "studio", public, voice);
        made.await.unwrap()
    }

    async fn restart(&mut self) {
        self.env.stop_server().await;
        let apps = [&self.alice.app, &self.bob.app, &self.carol.app];
        gone_offline(&apps).await;
        self.env.start_server_with(config(&self.media)).await;
    }

    async fn session_of(&self, person: &Person) -> SessionId {
        let session = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
            .bind(person.id.as_uuid())
            .fetch_one(&self.env.pool)
            .await
            .unwrap();
        SessionId::from_uuid(session)
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_is_received_only_once_you_listen_and_the_call_was_told(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    let shared = &bob.app.only_sounds()[0];
    assert_eq!(shared.from.as_deref(), Some("Spotify"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asked = |p: &Person| p.engine.with(0, |c| c.listened.clone());
    assert!(asked(bob).is_empty() && asked(&room.carol).is_empty());

    bob.proxy.set_holding_downstream(true);
    bob.app.listen(alice.id);
    assert_eq!(bob.app.listening_to(), Some(alice.id));
    assert!(alice.sees(alice.id, Some(&[bob.id])).await, "said");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(asked(bob).is_empty(), "not before the server has answered");
    bob.proxy.set_holding_downstream(false);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    bob.app.set_share_volume(alice.id, ShareVolume::new(20));
    assert!(bob.comes_to_play(Some((alice.id, 20))).await);

    bob.app.stop_listening();
    assert!(bob.comes_to_play(None).await);
    assert!(alice.sees(alice.id, Some(&[])).await, "the name goes too");
    assert_eq!(bob.app.listening_to(), None);
    assert!(asked(&room.carol).is_empty(), "carol never asked");
    // Nothing of yours to listen to, nor of someone who shares none.
    alice.app.listen(alice.id);
    bob.app.listen(room.carol.id);
    assert_eq!(alice.app.listening_to(), None);
    assert_eq!(bob.app.listening_to(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn you_listen_to_one_at_a_time_and_only_until_it_ends(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob, carol) = (&room.alice, &room.bob, &room.carol);
    room.alice_shares().await;
    carol.shares(spotify()).await;
    assert!(bob.sees(carol.id, Some(&[])).await);
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    bob.app.listen(carol.id);
    assert!(bob.comes_to_play(Some((carol.id, 70))).await);
    assert!(alice.sees(alice.id, Some(&[])).await);
    assert!(alice.sees(carol.id, Some(&[bob.id])).await);

    carol.app.stop_only_sound();
    assert!(bob.comes_to_play(None).await);
    assert!(bob.sees(carol.id, None).await);
    let not = || async { bob.app.listening_to().is_none() };
    assert!(eventually(T, not).await);
    // Their next one is another.
    carol.shares(spotify()).await;
    assert!(bob.sees(carol.id, Some(&[])).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(bob.plays(), None);
    assert_eq!(bob.app.listening_to(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_blocked_persons_sound_isnt_heard(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    bob.app.block(alice.id).await.unwrap();
    assert!(bob.comes_to_play(None).await);
    bob.app.listen(alice.id);
    assert_eq!(bob.app.listening_to(), None);
    // The other way round it's the server that says no.
    let carol = &room.carol;
    alice.app.block(carol.id).await.unwrap();
    carol.app.listen(alice.id);
    let refused = || async { carol.app.listening_to().is_none() };
    assert!(eventually(T, refused).await);
    assert_eq!(carol.plays(), None);
}

/// Requests go over connections of their own and could pass each other.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn listening_is_said_one_thing_at_a_time(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    let asked = || bob.proxy.asked_for(LISTENING);
    bob.proxy.set_holding_downstream(true);
    bob.app.listen(alice.id);
    assert!(eventually(T, || async { asked() == 1 }).await);
    bob.app.stop_listening();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked(), 1, "the first isn't answered yet");
    bob.proxy.set_holding_downstream(false);
    assert!(eventually(T, || async { asked() == 2 }).await);
    assert!(alice.sees(alice.id, Some(&[])).await);
    assert_eq!(bob.plays(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_name_you_didnt_leave_at_a_sound_is_taken_back(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    let hub = &room.env.hub;
    let session = room.session_of(bob).await;
    hub.listen(bob.id, session, room.lounge, hub.request_turn(), alice.id)
        .unwrap();
    assert!(eventually(T, || async { bob.proxy.asked_for(LISTENING) == 1 }).await);
    assert!(alice.sees(alice.id, Some(&[])).await);
    assert_eq!(bob.plays(), None);
}

/// Bob listens, and is out of the lounge and in again before the gateway says any of it: by
/// `glance` into another room whose call hasn't connected, or while the call from before still
/// hangs up.
async fn listens_out_and_in_again(pool: PgPool, glance: bool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    assert!(alice.sees(alice.id, Some(&[bob.id])).await);
    let studio = room.studio().await;

    bob.proxy.hold_gateway(true);
    let _connects;
    if glance {
        _connects = bob.engine.hold_connecting();
        join(&bob.app, studio).await;
        assert!(bob.engine.comes_to_connect().await);
        join(&bob.app, room.lounge).await;
    } else {
        let over = bob.engine.hold_hanging_up();
        bob.app.leave_voice().await.unwrap();
        assert!(bob.engine.comes_to_hang_up().await);
        join(&bob.app, room.lounge).await;
        over.send(()).unwrap();
    }
    assert!(eventually(T, || async { bob.engine.placed() == 2 }).await);
    assert!(alice.sees(alice.id, Some(&[])).await, "he left");
    let heard = || bob.engine.with(1, |c| c.listened.last().cloned().flatten());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(heard(), None, "he hasn't asked for it");
    assert_eq!(bob.app.listening_to(), None);
    assert_eq!(bob.listeners(alice.id), None, "what was so then");

    bob.proxy.hold_gateway(false);
    assert!(bob.sees(alice.id, Some(&[])).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(heard(), None, "still not");
    bob.app.listen(alice.id);
    assert!(alice.sees(alice.id, Some(&[bob.id])).await);
    assert!(eventually(T, || async { heard().is_some() }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_glance_into_another_room_ends_what_you_listened_to(pool: PgPool) {
    listens_out_and_in_again(pool, true).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn out_and_in_again_ends_what_you_listened_to(pool: PgPool) {
    listens_out_and_in_again(pool, false).await;
}

/// Offline nobody can say whether they still share it, so it's silent meanwhile.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_is_silent_while_youre_offline_and_comes_back(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    cut_off(&bob.proxy, &bob.app).await;
    assert!(bob.comes_to_play(Some((alice.id, 0))).await);
    bob.proxy.set_accepting(true);
    back_online(&[&bob.app]).await;
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
}

/// The same sound by when it began: it goes on, and whoever listened still does.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_goes_on_through_a_restart_of_the_server(pool: PgPool) {
    let mut room = room(pool).await;
    room.alice_shares().await;
    let (a, b) = (room.alice.id, room.bob.id);
    room.bob.app.listen(a);
    assert!(room.bob.comes_to_play(Some((a, 70))).await);
    let began = room.bob.app.only_sounds()[0].since;

    room.restart().await;
    let back = || async { room.alice.listeners(a).as_deref() == Some(&[b]) };
    assert!(
        eventually(BACK, back).await,
        "{}",
        room.bob.app.voice_debug()
    );
    assert_eq!(room.bob.app.only_sounds()[0].since, began);
    assert!(room.bob.comes_to_play(Some((a, 70))).await);
    assert_eq!(room.alice.programs(), [Some(7)], "captured all along");

    // Leaving ends both.
    room.bob.app.leave_voice().await.unwrap();
    assert!(room.alice.sees(a, Some(&[])).await);
    let none = || async { room.bob.app.listening_to().is_none() };
    assert!(eventually(T, none).await);
    room.alice.app.leave_voice().await.unwrap();
    assert!(room.carol.sees(a, None).await);
    let left = OnlySound::Stopped(ShareStop::Left);
    let over = || async { room.alice.app.only_sound() == left };
    assert!(eventually(T, over).await);
}

/// The server hears that it's off once it has given the seat back: it took the seat with the
/// sound the app had when it asked.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_stopped_while_the_seat_is_taken_back_is_withdrawn(pool: PgPool) {
    let mut room = room(pool).await;
    room.alice_shares().await;
    let a = room.alice.id;
    let reclaim = format!("PUT /v1/channels/{}/voice/reclaim", room.lounge);
    room.alice.proxy.hold_answers(Some(&reclaim));
    room.restart().await;
    let seated = || async {
        let seats = room.env.hub.voice_states(&[room.lounge]);
        seats.iter().any(|seat| seat.user_id == a)
    };
    assert!(eventually(BACK, seated).await);
    assert!(eventually(BACK, || async { room.bob.listeners(a).is_some() }).await);
    room.alice.app.stop_only_sound();
    let off = || async { room.alice.programs() == [Some(7), None] };
    assert!(eventually(T, off).await);
    room.alice.proxy.hold_answers(None);
    assert!(room.bob.sees(a, None).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_is_captured_before_the_server_agreed(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    alice.proxy.hold_answers(Some(ONLY_SOUND));
    let sharing = tokio::spawn(alice.asks_to_share(spotify()));
    assert!(bob.sees(alice.id, Some(&[])).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(alice.programs().is_empty());
    assert_eq!(alice.app.only_sound(), OnlySound::Starting(spotify()));
    // Taken back before it answers: nothing starts, and nobody is shown it.
    alice.app.stop_only_sound();
    assert_eq!(sharing.await.unwrap(), Err(ShareError::Stopped));
    assert_eq!(alice.proxy.asked_for(ONLY_SOUND), 1, "one at a time");
    alice.proxy.hold_answers(None);
    assert!(bob.sees(alice.id, None).await);
    assert!(alice.programs().is_empty());
}

/// However it came there, it isn't left standing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_you_dont_share_is_withdrawn(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    let hub = &room.env.hub;
    let session = room.session_of(alice).await;
    let now = time::OffsetDateTime::now_utc();
    hub.start_sound(
        alice.id,
        session,
        room.lounge,
        hub.request_turn(),
        None,
        now,
    )
    .unwrap();
    let told = || async { alice.proxy.asked_for("DELETE /v1/voice/only-sound") == 1 };
    assert!(eventually(T, told).await);
    assert!(bob.sees(alice.id, None).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_ends_with_its_program_and_one_person_has_one_sound(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    let news = |news| alice.engine.report(0, CallEvent::OnlySound(news));
    news(OnlySoundNews::Silenced(true));
    let silenced =
        || async { matches!(alice.app.only_sound(), OnlySound::On { silenced: true, .. }) };
    assert!(eventually(T, silenced).await);
    news(OnlySoundNews::Ended(CaptureEnd::SourceClosed));
    assert!(bob.sees(alice.id, None).await);
    let closed = OnlySound::Stopped(ShareStop::SourceClosed);
    assert_eq!(alice.app.only_sound(), closed);

    // The sound of your screen and one without a picture take each other's place.
    *alice.engine.sound_of.lock().unwrap() = Some(SoundOf::Computer);
    alice.app.share_screen(WINDOW).await.unwrap();
    alice.app.send_share_sound(true, 0);
    assert!(eventually(T, || async { alice.engine.sounds() == [true] }).await);
    room.alice_shares().await;
    assert_eq!(alice.engine.sounds(), [true, false]);
    assert_eq!(alice.app.screen_share(), ScreenShare::On(WINDOW));
    alice.app.send_share_sound(true, 0);
    assert!(bob.sees(alice.id, None).await);
    assert_eq!(alice.app.only_sound(), OnlySound::Stopped(ShareStop::You));
    assert_eq!(alice.engine.sounds(), [true, false, true]);
}

/// You may have been moved between reading where it goes and pressing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_meant_for_another_call_isnt_shared_here(pool: PgPool) {
    let room = room(pool).await;
    let alice = &room.alice;
    let elsewhere = ChannelId::new();
    let refused = alice.app.share_only_sound(spotify(), elsewhere).await;
    assert_eq!(refused, Err(ShareError::OtherCall));
    assert_eq!(alice.app.only_sound(), OnlySound::Off);
    assert_eq!(alice.proxy.asked_for(ONLY_SOUND), 0, "nobody is told");
    assert!(alice.programs().is_empty());
}

/// The driver looks once more: it may still carry the call from before.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_isnt_shared_into_the_call_from_before(pool: PgPool) {
    let room = room(pool).await;
    let alice = &room.alice;
    let studio = room.studio().await;
    // The app is in the next call, and nothing has its driver look at that before it's asked.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut seats = alice.app.voice_in(room.lounge);
    seats.iter_mut().for_each(|seat| seat.channel_id = studio);
    alice.app.pretend_in_voice(studio, seats);
    let refused = alice.app.share_only_sound(spotify(), studio).await;
    assert_eq!(refused, Err(ShareError::OtherCall));
    assert_eq!(alice.proxy.asked_for(ONLY_SOUND), 0, "nobody is told");
    assert!(alice.programs().is_empty());
}

/// Moved while the request is on its way: nobody in the next call reads what you play.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_asked_for_as_you_are_moved_isnt_shown_in_the_next_call(pool: PgPool) {
    let room = room(pool).await;
    let bob = &room.bob;
    let studio = room.studio().await;
    // Bob's app doesn't hear of the move yet.
    bob.proxy.set_holding_downstream(true);
    (room.alice.app)
        .move_in_voice(bob.id, room.lounge, studio)
        .await
        .unwrap();
    let asked = tokio::spawn(bob.asks_to_share(spotify()));
    let put = || async { bob.proxy.asked_for(ONLY_SOUND) == 1 };
    assert!(eventually(T, put).await);
    let shown = || async { !room.env.hub.voice_company(studio).sounds.is_empty() };
    assert!(!eventually(Duration::from_millis(500), shown).await);
    bob.proxy.set_holding_downstream(false);
    let answer = tokio::time::timeout(T, asked).await.unwrap().unwrap();
    let quiet = [Err(ShareError::OtherCall), Err(ShareError::Stopped)];
    assert!(quiet.contains(&answer), "{answer:?}");
    assert_eq!(bob.app.only_sound(), OnlySound::Stopped(ShareStop::Left));
    assert!(bob.programs().is_empty());
    assert!(room.env.hub.voice_company(studio).sounds.is_empty());
}

/// A proxy in front of the server keeps the addresses that are asked for, beside where from.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_address_says_whose_sound_you_listen_to(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    let before = [alice, bob].map(|person| person.proxy.addresses().len());
    room.alice_shares().await;
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    assert!(bob.sees(alice.id, Some(&[bob.id])).await);
    bob.app.stop_listening();
    assert!(bob.comes_to_play(None).await && bob.sees(alice.id, Some(&[])).await);
    alice.app.stop_only_sound();
    assert!(bob.sees(alice.id, None).await);
    let [shared, listened] = [(alice, before[0]), (bob, before[1])]
        .map(|(person, before)| person.proxy.addresses().split_off(before));
    for (asked, path) in [(&shared, ONLY_SOUND), (&listened, LISTENING)] {
        for method in ["PUT", "DELETE"] {
            let told = format!("{method} {}", path.trim_end_matches(" HTTP"));
            let times = asked.iter().filter(|line| line.ends_with(&told)).count();
            assert_eq!(times, 1, "{told} in {asked:?}");
        }
        for who in [alice.id, bob.id] {
            let who = who.to_string();
            let named = asked.iter().find(|line| line.contains(&who));
            assert_eq!(named, None);
        }
    }
}

/// The list is this device's own business: looked for when the person opens it, never else,
/// and nothing of it is told to anyone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_programs_that_play_are_looked_for_only_when_asked(pool: PgPool) {
    let room = room(pool).await;
    let alice = &room.alice;
    let looked = || alice.engine.looked.load(Ordering::SeqCst);
    assert_eq!(alice.app.only_sound_support(), OnlySoundSupport::Here);
    room.alice_shares().await;
    alice.app.stop_only_sound();
    assert_eq!(looked(), 0, "nobody opened the list");
    assert_eq!(alice.app.program_sounds().await, Ok(fake_programs()));
    assert_eq!(looked(), 1);

    let why = "Not on this system.".to_owned();
    *alice.engine.no_programs.lock().unwrap() = Some(why.clone());
    let support = OnlySoundSupport::NotHere(why.clone());
    assert_eq!(alice.app.only_sound_support(), support);
    let refused = ShareError::Failed(why);
    assert_eq!(alice.app.program_sounds().await, Err(refused.clone()));
    assert_eq!(looked(), 1, "there is nothing to look for");
    let (told, before) = (alice.proxy.asked_for(ONLY_SOUND), alice.programs());
    assert_eq!(alice.asks_to_share(spotify()).await, Err(refused));
    assert_eq!(alice.proxy.asked_for(ONLY_SOUND), told, "nobody is told");
    assert_eq!(alice.programs(), before);
}

/// The computer's own sound is off, or the system lets nothing through: the person reads why
/// nobody hears it, for as long as that is so. It's shared all the while.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn you_are_told_why_nothing_of_it_is_heard(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    assert_eq!(alice.app.only_sound(), on(spotify(), None));
    let mut events = alice.app.events();
    for unheard in [Some(Unheard::OutputOff), Some(Unheard::NothingComes), None] {
        let news = OnlySoundNews::Unheard(unheard);
        alice.engine.report(0, CallEvent::OnlySound(news));
        let shown = || async { alice.app.only_sound() == on(spotify(), unheard) };
        assert!(eventually(T, shown).await, "{unheard:?}");
        let redrawn =
            async { while !matches!(events.recv().await, Ok(ClientEvent::ShareChanged)) {} };
        assert!(tokio::time::timeout(T, redrawn).await.is_ok());
    }
    // A mute for everyone on top of it takes neither away.
    let off = Some(Unheard::OutputOff);
    for news in [OnlySoundNews::Unheard(off), OnlySoundNews::Silenced(true)] {
        alice.engine.report(0, CallEvent::OnlySound(news));
    }
    let both = OnlySound::On {
        of: spotify(),
        silenced: true,
        unheard: off,
    };
    assert!(eventually(T, || async { alice.app.only_sound() == both }).await);
    assert!(bob.sees(alice.id, Some(&[])).await, "it goes on");

    // The next one begins without it.
    alice.shares(spotify()).await;
    assert_eq!(alice.app.only_sound(), on(spotify(), None));
}

/// Another program's in its place: those who listen go on, as it's still what alice shares.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn another_program_takes_the_place_of_the_first(pool: PgPool) {
    let room = room(pool).await;
    let (alice, bob) = (&room.alice, &room.bob);
    room.alice_shares().await;
    bob.app.listen(alice.id);
    assert!(bob.comes_to_play(Some((alice.id, 70))).await);
    let player = ProgramSound {
        id: 8,
        name: Some("Player".into()),
    };
    alice.shares(player.clone()).await;
    assert_eq!(alice.programs(), [Some(7), None, Some(8)]);
    let named = || async {
        let sounds = bob.app.only_sounds();
        sounds.first().and_then(|s| s.from.clone()) == player.name
    };
    assert!(eventually(T, named).await);
    assert_eq!(bob.app.listening_to(), Some(alice.id));
    assert_eq!(alice.app.only_sound(), on(player, None));
}

/// The engine may still have to say of the one before that its program closed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_end_of_the_one_before_doesnt_end_the_next(pool: PgPool) {
    let room = room(pool).await;
    let alice = &room.alice;
    room.alice_shares().await;
    let asked = alice.proxy.asked_for(ONLY_SOUND);
    alice.proxy.hold_answers(Some(ONLY_SOUND));
    let player = ProgramSound { id: 8, name: None };
    let sharing = tokio::spawn(alice.asks_to_share(player.clone()));
    let asks = || async { alice.proxy.asked_for(ONLY_SOUND) > asked };
    assert!(eventually(T, asks).await);
    let ended = OnlySoundNews::Ended(CaptureEnd::SourceClosed);
    alice.engine.report(0, CallEvent::OnlySound(ended));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(alice.app.only_sound(), OnlySound::Starting(player));
    alice.proxy.hold_answers(None);
    assert_eq!(sharing.await.unwrap(), Ok(()));
    assert_eq!(alice.programs(), [Some(7), None, Some(8)]);
}

/// An app from before this names no such feature: it asks for nothing, and shows nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_the_feature_nothing_of_it_is_there(pool: PgPool) {
    let mut before = app_features();
    before.retain(|feature| *feature != VOICE_LISTEN);
    let room = room_where_bob_names(pool, before).await;
    let (alice, bob) = (&room.alice, &room.bob);
    alice.shares(spotify()).await;
    assert!(room.carol.sees(alice.id, Some(&[])).await);
    // The server tells bob's app too, as it knows who watches a screen.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!bob.app.can_share_only_sound() && alice.app.can_share_only_sound());
    assert!(bob.app.only_sounds().is_empty());
    bob.app.listen(alice.id);
    assert_eq!(bob.app.listening_to(), None);
    let refused = bob.asks_to_share(spotify()).await;
    assert!(matches!(refused, Err(ShareError::Failed(_))));
    let asked = [ONLY_SOUND, LISTENING].map(|path| bob.proxy.asked_for(path));
    assert_eq!(asked, [0, 0]);
}
