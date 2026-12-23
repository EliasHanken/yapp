//! A soundboard's sounds in a call (`soundboard.v1`), the app's side with a real server:
//! which are played, how loud, and what stops one.

use reqwest::Method;
use yapp_client_core::SoundboardPrefs;
use yapp_domain::WorkspaceId;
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
        let on = serde_json::json!({ "enabled": true });
        let r = board.ask(Method::PUT, "soundboard").json(&on).send().await;
        assert!(r.unwrap().status().is_success());
        board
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
    _env: Env,
}

impl Party {
    async fn new(pool: PgPool, engine: FakeEngine) -> Party {
        let config = yapp_server::app::Config {
            media: Some(Arc::new(FakeMediaServer::default())),
            sounds_per_user: (1_000, Duration::from_secs(10)),
            sounds_per_room: (1_000, Duration::from_secs(60)),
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
            _env: env,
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

    fn change(&self, change: impl FnOnce(&mut SoundboardPrefs)) {
        self.alice.change_soundboard_prefs(change).unwrap();
    }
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
async fn alone_the_app_is_handed_the_sound_to_play_itself(pool: PgPool) {
    let engine = FakeEngine {
        alone: AtomicBool::new(true),
        ..FakeEngine::default()
    };
    let p = Party::new(pool, engine).await;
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
