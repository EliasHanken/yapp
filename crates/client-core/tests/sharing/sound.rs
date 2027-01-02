//! Others read whether a share has sound before they open it (`share.sound.v1`).

use super::*;
use yapp_protocol::share::ShareDto;
use yapp_protocol::version::{SHARE_SOUND, app_features};

/// Alice, whose app speaks `features`, shares a window that can have sound.
struct Shared {
    env: Env,
    engine: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
}

async fn shared(pool: PgPool, media: &Arc<FakeMediaServer>, features: Vec<&'static str>) -> Shared {
    let env = Env::with_config(pool, config(media)).await;
    let engine = Arc::new(FakeEngine::default());
    *engine.sound_of.lock().unwrap() = Some(SoundOf::Computer);
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        features,
        ..env.config(env.origin(), "alice")
    };
    let alice = ClientHandle::login(config, "alice", support::PW, None);
    let alice = alice.await.unwrap();
    back_online(&[&alice]).await;
    let bob = device(&env, env.origin(), "bob", "bob", &Arc::default()).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await);
    Shared {
        env,
        engine,
        alice,
        bob,
        lounge,
    }
}

impl Shared {
    /// Alice's share, as bob has it.
    fn hers(&self) -> Option<ShareDto> {
        let seats = self.bob.voice_in(self.lounge);
        let seat = seats.into_iter().find(|s| s.user_id == self.env.s.alice)?;
        seat.sharing
    }

    async fn bob_reads(&self, sound: bool) -> bool {
        let reads = || self.hers().is_some_and(|share| share.sound == sound);
        eventually(T, || async { reads() }).await
    }

    fn sound_is(&self, state: ShareSoundState) {
        self.engine.report(0, CallEvent::ShareSound(state));
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn others_read_that_your_share_has_sound_while_it_does(pool: PgPool) {
    let media = Arc::default();
    let mut call = shared(pool, &media, app_features()).await;
    let silent = call.hers().unwrap();
    assert!(!silent.sound);

    call.alice.send_share_sound(true, 0);
    let asked = || async { call.engine.sounds() == [true] };
    assert!(eventually(T, asked).await);
    assert!(!call.hers().unwrap().sound, "none of it is in the call yet");
    call.sound_is(ShareSoundState::On);
    assert!(call.bob_reads(true).await);
    assert_eq!(call.hers().unwrap().since, silent.since, "the same share");

    // Held back by a mute for everyone, there is none.
    call.sound_is(ShareSoundState::NotAllowed);
    assert!(call.bob_reads(false).await);
    call.sound_is(ShareSoundState::On);
    assert!(call.bob_reads(true).await);

    // The server restarts under it, and the share goes on.
    call.env.stop_server().await;
    let away = || async { !call.bob.voice_known() };
    assert!(eventually(T, away).await);
    call.env.start_server_with(config(&media)).await;
    let back = || async { call.bob.voice_known() && call.hers().is_some() };
    assert!(eventually(BACK, back).await);
    let heard = ShareDto {
        sound: true,
        ..silent
    };
    assert_eq!(call.hers(), Some(heard), "never said to be without");

    call.alice.send_share_sound(false, 0);
    assert!(call.bob_reads(false).await);
    call.env.stop_server().await;
}

/// It would never say it back, so it would be told again and again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_doesnt_know_of_sound_is_told_nothing_of_it(pool: PgPool) {
    let mut features = app_features();
    features.retain(|feature| *feature != SHARE_SOUND);
    let call = shared(pool, &Arc::default(), features).await;
    call.alice.send_share_sound(true, 0);
    let asked = || async { call.engine.sounds() == [true] };
    assert!(eventually(T, asked).await);
    call.sound_is(ShareSoundState::On);
    let on = || async {
        let sound = call.alice.your_share_sound();
        sound.is_some_and(|sound| sound.state == ShareSoundState::On)
    };
    assert!(eventually(T, on).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!call.hers().unwrap().sound);
}
