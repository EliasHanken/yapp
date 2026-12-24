//! A soundboard's sounds in a call (`soundboard.v1`), the app's side with a real server:
//! which are played, how loud, and what stops one.

use reqwest::Method;
use tokio::sync::broadcast;
use yapp_client_core::{KnownSounds, SoundList, SoundboardPrefs};
use yapp_domain::{ReactionEmoji, Role, SoundName, Standing, UserId, WorkspaceId};
use yapp_ogg_opus::Writer;
use yapp_protocol::http::{LoginRequest, LoginResponse};
use yapp_protocol::soundboard::SoundDto;

use super::*;

/// Longer than a sound that was let through takes to come.
const QUIET: Duration = Duration::from_millis(400);

/// Two frames of nothing, so that nobody waits for it to be over; `n` tells it from others.
fn blip(n: u8) -> Vec<u8> {
    let mut file = Writer::new(0);
    for _ in 0..2 {
        file.push(&[31 << 3, n, n, n]).unwrap();
    }
    file.finish(1_920).unwrap()
}

/// The workspace's sounds, as alice keeps them from another app.
struct Board {
    http: reqwest::Client,
    server: Url,
    token: String,
    workspace: WorkspaceId,
}

impl Board {
    async fn open(env: &Env) -> Board {
        let login = LoginRequest {
            username: "alice".into(),
            password: PW.into(),
            code: None,
        };
        let (http, server) = (support::http(), env.origin());
        let sessions = server.join("/v1/sessions").unwrap();
        let session = http.post(sessions).json(&login).send().await.unwrap();
        let session: LoginResponse = session.json().await.unwrap();
        let board = Board {
            http,
            server,
            token: session.token,
            workspace: env.s.ws_a,
        };
        board.turn(true).await;
        board
    }

    async fn turn(&self, on: bool) {
        let on = serde_json::json!({ "enabled": on });
        let r = self.ask(Method::PUT, "soundboard").json(&on).send().await;
        assert!(r.unwrap().status().is_success());
    }

    fn ask(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let path = format!("/v1/workspaces/{}/{path}", self.workspace);
        let ask = self.http.request(method, self.server.join(&path).unwrap());
        ask.bearer_auth(&self.token)
            .header("yapp-features", "soundboard.v1")
    }

    async fn add(&self, name: &str, n: u8) -> SoundDto {
        let ask = self.ask(Method::POST, "sounds").query(&[("name", name)]);
        let r = ask.body(blip(n)).send().await.unwrap();
        r.json().await.unwrap()
    }

    async fn take_down(&self, sound: &SoundDto) {
        let path = format!("sounds/{}", sound.id);
        let r = self.ask(Method::DELETE, &path).send().await.unwrap();
        assert!(r.status().is_success());
    }
}

/// alice and bob in the lounge, whose workspace has a horn to play.
struct Party {
    engine: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
    board: Board,
    horn: SoundDto,
    env: Env,
}

impl Party {
    async fn new(pool: PgPool, engine: FakeEngine) -> Party {
        Party::with(pool, engine, 1_000).await
    }

    /// With `a_minute` sounds in a room at most.
    async fn with(pool: PgPool, engine: FakeEngine, a_minute: usize) -> Party {
        let config = yapp_server::app::Config {
            media: Some(Arc::new(FakeMediaServer::default())),
            sounds_per_user: (1_000, Duration::from_secs(10)),
            sounds_per_room: (a_minute, Duration::from_secs(60)),
            ..support::server_config()
        };
        let env = Env::with_config(pool, config).await;
        let engine = Arc::new(engine);
        let alice = device(&env, "alice", "alice", &engine).await;
        let bob = device(&env, "bob", "bob", &Arc::new(FakeEngine::default())).await;
        let board = Board::open(&env).await;
        let party = Party {
            lounge: voice_channel(&env, &alice).await,
            horn: board.add("horn", 1).await,
            engine,
            alice,
            bob,
            board,
            env,
        };
        party.join().await;
        party.bob.join_voice(party.lounge).await.unwrap();
        party
    }

    /// alice joins, and her call is up.
    async fn join(&self) {
        let calls = self.engine.placed();
        self.alice.join_voice(self.lounge).await.unwrap();
        let up = || async { self.engine.placed() > calls };
        assert!(eventually(T, up).await);
        assert!(state_becomes(&self.alice, CallState::Connected).await);
    }

    /// What alice's calls were given to play.
    fn given(&self) -> Vec<SoundToPlay> {
        let calls = self.engine.calls.lock().unwrap();
        calls.iter().flat_map(|c| c.sounds.clone()).collect()
    }

    /// bob plays `sound`, once the room is free for it.
    async fn bob_plays(&self, sound: &SoundDto) {
        let played = || async { self.bob.play_sound(sound.id).await.is_ok() };
        assert!(eventually(T, played).await);
    }

    /// bob plays the horn, and alice's call is given it.
    async fn hears_the_horn(&self) -> SoundToPlay {
        let before = self.given().len();
        self.bob_plays(&self.horn).await;
        let came = || async { self.given().len() > before };
        assert!(eventually(T, came).await, "alice hears it");
        self.given().pop().unwrap()
    }

    /// bob plays the horn, and alice's call isn't given it.
    async fn doesnt_hear_the_horn(&self, why: &str) {
        let before = self.given().len();
        self.bob_plays(&self.horn).await;
        tokio::time::sleep(QUIET).await;
        assert_eq!(self.given().len(), before, "{why}");
    }

    /// Whether a sound of alice's call `i` still went on when it was hung up.
    async fn hung_up_sounding(&self, i: usize) -> bool {
        let hung_up = || async { self.engine.calls.lock().unwrap()[i].hung_up };
        assert!(eventually(T, hung_up).await);
        self.engine.calls.lock().unwrap()[i].left_sounding
    }

    fn change(&self, change: impl FnOnce(&mut SoundboardPrefs)) {
        self.alice.change_soundboard_prefs(change).unwrap();
    }
}

/// An engine in whose calls nobody else is heard.
fn alone() -> FakeEngine {
    FakeEngine {
        alone: AtomicBool::new(true),
        ..FakeEngine::default()
    }
}

/// Who played what since `events` was last looked at.
fn said(events: &mut broadcast::Receiver<ClientEvent>) -> Vec<(UserId, Option<String>)> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            ClientEvent::SoundPlayed { by, name } => Some((by, name.map(|n| n.to_string()))),
            _ => None,
        })
        .collect()
}

async fn stops(sound: &SoundToPlay) -> bool {
    eventually(T, || async { sound.stop.is_stopped() }).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_played_in_your_call_is_played_as_loud_as_you_want_it(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    let first = p.hears_the_horn().await;
    assert_eq!(*first.file, *blip(1));
    assert_eq!(first.volume, 1.0);
    assert!(!first.stop.is_stopped());

    p.change(|prefs| prefs.volume = 50);
    let second = p.hears_the_horn().await;
    assert_eq!(second.volume, 0.25);
    assert!(first.stop.is_stopped(), "one at a time");
    assert!(!second.stop.is_stopped());

    // Your own comes back to you like anyone's; and one added since is known.
    let mut events = p.alice.events();
    let bell = p.board.add("bell", 2).await;
    let told =
        async { while !matches!(events.recv().await, Ok(ClientEvent::SoundsChanged { .. })) {} };
    tokio::time::timeout(T, told).await.unwrap();
    let names = p.alice.sounds(p.board.workspace).await.unwrap();
    assert_eq!(names.len(), 2);
    let play = || async { p.alice.play_sound(bell.id).await.is_ok() };
    assert!(eventually(T, play).await);
    let own = || async { p.given().last().is_some_and(|s| *s.file == *blip(2)) };
    assert!(eventually(T, own).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_dont_want_to_hear_stops_and_the_next_doesnt_start(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    let bob = p.bob.user().id;

    let playing = p.hears_the_horn().await;
    p.change(|prefs| prefs.on = false);
    assert!(stops(&playing).await, "sounds off");
    p.doesnt_hear_the_horn("sounds off").await;
    p.change(|prefs| prefs.on = true);

    let playing = p.hears_the_horn().await;
    p.alice.hear_sounds_of(bob, false).unwrap();
    assert!(stops(&playing).await, "bob's muted");
    p.doesnt_hear_the_horn("bob's muted").await;
    p.alice.hear_sounds_of(bob, true).unwrap();

    let playing = p.hears_the_horn().await;
    let usual = p.alice.person_volume(bob);
    p.alice.set_person_volume(bob, usual.muted(true));
    assert!(stops(&playing).await, "bob's muted altogether");
    p.doesnt_hear_the_horn("bob's muted altogether").await;
    p.alice.set_person_volume(bob, usual);

    let playing = p.hears_the_horn().await;
    p.alice.set_self_deaf(true).await.unwrap();
    assert!(stops(&playing).await, "deafened");
    p.doesnt_hear_the_horn("deafened").await;
    p.alice.set_self_deaf(false).await.unwrap();

    let playing = p.hears_the_horn().await;
    let recording = p.alice.quiet_call(CallQuiet::Everything);
    assert!(stops(&playing).await, "while you record");
    p.doesnt_hear_the_horn("while you record").await;
    drop(recording);

    let playing = p.hears_the_horn().await;
    p.alice.block(bob).await.unwrap();
    assert!(stops(&playing).await, "blocked");
    p.doesnt_hear_the_horn("blocked").await;
    p.alice.unblock(bob).await.unwrap();

    let playing = p.hears_the_horn().await;
    p.bob.leave_voice().await.unwrap();
    assert!(stops(&playing).await, "bob left");
    p.bob.join_voice(p.lounge).await.unwrap();

    let playing = p.hears_the_horn().await;
    p.alice.leave_voice().await.unwrap();
    assert!(stops(&playing).await, "you left");
    p.doesnt_hear_the_horn("you left").await;
    p.join().await;

    let playing = p.hears_the_horn().await;
    p.board.take_down(&p.horn).await;
    assert!(stops(&playing).await, "taken down");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_played_what_is_said_whether_or_not_you_hear_it(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    let bob = p.bob.user().id;
    let mut events = p.alice.events();
    let horn = vec![(bob, Some("horn".to_owned()))];

    p.change(|prefs| prefs.on = false);
    let knows = || async { known(&p.alice).is_some_and(|s| s.len() == 1) };
    assert!(eventually(T, knows).await, "also with sounds off");
    said(&mut events);
    p.doesnt_hear_the_horn("sounds off").await;
    assert_eq!(said(&mut events), horn);
    p.change(|prefs| prefs.on = true);

    p.alice.set_self_deaf(true).await.unwrap();
    p.doesnt_hear_the_horn("deafened").await;
    assert_eq!(said(&mut events), horn);
    p.alice.set_self_deaf(false).await.unwrap();

    p.alice.hear_sounds_of(bob, false).unwrap();
    p.doesnt_hear_the_horn("bob's muted").await;
    assert_eq!(said(&mut events), [], "nor do you want to know");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_calls_soundboard_is_there_while_it_can_be_used(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    let knows = || async { known(&p.bob).is_some_and(|s| *s == [p.horn.clone()]) };
    assert!(eventually(T, knows).await);
    let wait = |of: &ClientHandle| of.call_sounds().and_then(|s| s.wait);
    assert_eq!(wait(&p.bob), None);
    p.bob_plays(&p.horn).await;
    assert!(
        wait(&p.bob).is_some_and(|w| w > Duration::from_secs(9)),
        "bob's own"
    );
    assert!(
        wait(&p.alice).is_none_or(|w| w < Duration::from_secs(1)),
        "not hers"
    );

    p.board.turn(false).await;
    assert!(eventually(T, || async { p.bob.call_sounds().is_none() }).await);
    p.board.turn(true).await;
    assert!(eventually(T, knows).await);
    p.bob.leave_voice().await.unwrap();
    assert_eq!(p.bob.call_sounds(), None, "in no call");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_busy_rooms_wait_stays_there_and_your_own_goes_with_you(pool: PgPool) {
    let p = Party::with(pool, FakeEngine::default(), 1).await;
    let wait = || p.alice.call_sounds().and_then(|s| s.wait);
    let over = |s| wait().is_some_and(|w| w > Duration::from_secs(s));
    let den = voice_channel_called(&p.env, &p.alice, "den").await;
    p.hears_the_horn().await;
    let refused = || async {
        p.alice.play_sound(p.horn.id).await.unwrap_err();
        over(40)
    };
    assert!(eventually(T, refused).await, "one a minute here");

    p.alice.join_voice(den).await.unwrap();
    let there = || async { p.alice.call_sounds().is_some() && wait().is_none() };
    assert!(eventually(T, there).await, "a quiet room");
    p.alice.play_sound(p.horn.id).await.unwrap();
    assert!(over(8));
    p.alice.join_voice(p.lounge).await.unwrap();
    assert!(over(8), "wherever you go");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_sounds_are_there_without_a_microphone_too(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    p.alice.leave_voice().await.unwrap();
    assert!(state_becomes(&p.alice, CallState::Idle).await);
    p.engine.no_devices.store(true, Ordering::SeqCst);
    p.alice.join_voice(p.lounge).await.unwrap();
    assert!(state_becomes(&p.alice, CallState::NoDevices).await);
    let knows = || async { known(&p.alice).is_some() };
    assert!(eventually(T, knows).await);
    p.alice.play_sound(p.horn.id).await.unwrap();
}

/// Others' sounds go on, as the call does.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_trying_out_a_role_you_play_none(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    let ready = || async { known(&p.alice).is_some() };
    assert!(eventually(T, ready).await);
    let mut events = p.bob.events();
    p.alice
        .try_out(p.board.workspace, Standing::built_in(Role::Member), vec![]);
    let refused = p.alice.play_sound(p.horn.id).await;
    let why = refused.expect_err("refused").to_string();
    assert!(why.contains("trying out"), "{why}");
    assert_eq!(said(&mut events), [], "nobody hears of it");
    p.hears_the_horn().await;

    p.alice.stop_trying_out();
    let plays = || async { p.alice.play_sound(p.horn.id).await.is_ok() };
    assert!(eventually(T, plays).await, "it took no turn of hers");
}

/// From the app itself, by someone in no call: only what they may, and everyone hears of it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn those_who_keep_the_sounds_add_change_and_remove_them(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    p.alice.leave_voice().await.unwrap();
    let (alice, bob, workspace) = (&p.alice, &p.bob, p.board.workspace);
    let name = |name| SoundName::parse(name).unwrap();
    let party = ReactionEmoji::parse("🎉").unwrap();
    let bob_knows = |label: (&'static str, Option<ReactionEmoji>)| {
        eventually(T, move || {
            let label = label.clone();
            async move {
                let sounds = known(bob).unwrap_or_default();
                let mut labels = sounds.iter().map(|s| (s.name.as_str(), s.emoji.clone()));
                labels.any(|l| l == label)
            }
        })
    };

    let bell = alice
        .add_sound(workspace, name("Bell & all"), Some(party.clone()), blip(2))
        .await
        .unwrap();
    assert_eq!(bell.created_by, Some(alice.user_id()));
    assert!(bob_knows(("Bell & all", Some(party))).await);
    assert_eq!(*alice.sound_file(bell.id).await.unwrap(), *blip(2));
    let refused = bob.add_sound(workspace, name("mine"), None, blip(3)).await;
    assert!(refused.is_err(), "a member may not");
    let bad = alice.add_sound(workspace, name("no"), None, b"no".to_vec());
    assert!(bad.await.is_err());

    let gong = alice.edit_sound(&bell, name("Gong"), None).await.unwrap();
    assert_eq!((gong.id, gong.name.as_str()), (bell.id, "Gong"));
    assert!(bob_knows(("Gong", None)).await);
    assert!(bob.remove_sound(&gong).await.is_err());
    alice.remove_sound(&gong).await.unwrap();
    assert_eq!(
        *alice.sounds(workspace).await.unwrap(),
        std::slice::from_ref(&p.horn)
    );

    assert!(alice.soundboard_is_on(workspace));
    assert!(bob.set_soundboard(workspace, false).await.is_err());
    alice.set_soundboard(workspace, false).await.unwrap();
    assert!(!alice.soundboard_is_on(workspace), "at once");
    assert!(eventually(T, || async { !bob.soundboard_is_on(workspace) }).await);
}

/// The sounds `of`'s call has, once known.
fn known(of: &ClientHandle) -> Option<SoundList> {
    match of.call_sounds()?.sounds {
        KnownSounds::Known(sounds) => Some(sounds),
        KnownSounds::Loading | KnownSounds::Failed => None,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn alone_the_app_is_handed_the_sound_to_play_itself(pool: PgPool) {
    let p = Party::new(pool, alone()).await;
    let mut events = p.alice.events();
    let given = p.hears_the_horn().await;
    let handed = async {
        loop {
            if let Ok(ClientEvent::PlaySound(sound)) = events.recv().await {
                return sound;
            }
        }
    };
    let handed = tokio::time::timeout(T, handed).await.unwrap();
    assert_eq!(handed, given);
    p.alice.leave_voice().await.unwrap();
    assert!(stops(&handed).await, "the same one: it ends with the call");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_ends_before_its_call_is_hung_up(pool: PgPool) {
    let p = Party::new(pool, alone()).await;

    p.hears_the_horn().await;
    let den = voice_channel_called(&p.env, &p.alice, "den").await;
    p.alice.join_voice(den).await.unwrap();
    assert!(!p.hung_up_sounding(0).await, "another room");

    p.join().await;
    p.hears_the_horn().await;
    p.alice.leave_voice().await.unwrap();
    let last = p.engine.placed() - 1;
    assert!(!p.hung_up_sounding(last).await, "no room");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_still_read_as_you_leave_isnt_handed_to_the_app(pool: PgPool) {
    let p = Party::new(pool, alone()).await;
    // Hanging up takes its time, and reading is over before that is.
    p.engine.slow_sounds.store(true, Ordering::SeqCst);
    p.engine.hang_up_forever.store(true, Ordering::SeqCst);
    p.hears_the_horn().await;
    let mut events = p.alice.events();
    p.alice.leave_voice().await.unwrap();
    p.hung_up_sounding(0).await;
    tokio::time::sleep(QUIET).await;
    let handed = std::iter::from_fn(|| events.try_recv().ok())
        .any(|event| matches!(event, ClientEvent::PlaySound(_)));
    assert!(!handed, "read too late for the speakers");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sound_the_call_gets_to_over_a_second_later_isnt_played(pool: PgPool) {
    let p = Party::new(pool, FakeEngine::default()).await;
    p.alice.leave_voice().await.unwrap();
    assert!(state_becomes(&p.alice, CallState::Idle).await);
    let (calls, attempts) = (p.engine.placed(), p.engine.attempts());
    p.engine.hold.store(true, Ordering::SeqCst);
    p.alice.join_voice(p.lounge).await.unwrap();
    assert!(eventually(T, || async { p.engine.attempts() > attempts }).await);

    p.bob_plays(&p.horn).await;
    tokio::time::sleep(QUIET * 2 + Duration::from_secs(1)).await;
    p.engine.release();
    assert!(eventually(T, || async { p.engine.placed() > calls }).await);
    assert!(state_becomes(&p.alice, CallState::Connected).await);
    tokio::time::sleep(QUIET).await;
    assert_eq!(p.given().len(), 0, "too late");
    p.hears_the_horn().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_choices_are_kept_on_this_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    assert!(eventually(T, || async { alice.server_has_soundboard() }).await);
    let bob = env.s.bob;
    let choose = |prefs: &mut SoundboardPrefs| {
        prefs.volume = 25;
        prefs.muted.insert(bob);
    };
    alice.change_soundboard_prefs(choose).unwrap();
    let kept = alice.soundboard_prefs();
    alice.shutdown().await;
    let again = ClientHandle::restore(env.config(env.origin(), "alice")).await;
    assert_eq!(again.unwrap().unwrap().soundboard_prefs(), kept);
}
