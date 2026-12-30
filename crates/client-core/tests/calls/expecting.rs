//! The engine hears where a call will likely be on the click, before the seat is answered, so
//! it can open its connection meanwhile. It's only a hint.

use super::*;

impl FakeEngine {
    /// What it was told to expect since last asked.
    fn expected(&self) -> Vec<Option<String>> {
        std::mem::take(&mut *self.expected.lock().unwrap())
    }
}

fn at(url: &str) -> Option<String> {
    Some(url.to_owned())
}

/// In `room`, its call is up, and the gateway has said so too: until then an older word of its
/// may still take you elsewhere for a moment.
async fn joins(alice: &ClientHandle, room: ChannelId) {
    alice.join_voice(room).await.unwrap();
    assert!(eventually(T, || async { alice.company_known() }).await);
    assert_eq!(alice.voice_here(), Some(room));
    assert!(state_becomes(alice, CallState::Connected).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_join_expects_its_call_where_the_last_one_was(pool: PgPool) {
    let (env, media) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let attic = voice_channel_called(&env, &alice, "attic").await;

    joins(&alice, lounge).await;
    assert_eq!(engine.expected(), [], "no pass has said where yet");
    joins(&alice, attic).await;
    assert_eq!(engine.expected(), [at(MEDIA_URL)]);
    // Where the call is up already, no other comes.
    alice.join_voice(attic).await.unwrap();
    assert_eq!(engine.expected(), []);
    alice.leave_voice().await.unwrap();
    assert_eq!(
        engine.expected(),
        [],
        "the call was up: nothing to let go of"
    );

    // The media server moved: the call goes where the pass says, and the next one is
    // expected there.
    const MOVED: &str = "wss://other.example.test";
    *media.url.lock().unwrap() = Some(MOVED);
    joins(&alice, lounge).await;
    assert_eq!(engine.expected(), [at(MEDIA_URL), None], "let go of");
    let last = engine.placed() - 1;
    assert_eq!(engine.calls.lock().unwrap()[last].pass.url, MOVED);
    joins(&alice, attic).await;
    assert_eq!(engine.expected(), [at(MOVED)]);

    // Known from the start the next time the app runs.
    alice.leave_voice().await.unwrap();
    alice.shutdown().await;
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(eventually(T, || async { alice.voice_known() }).await);
    joins(&alice, lounge).await;
    assert_eq!(engine.expected(), [at(MOVED)]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_that_is_refused_expects_no_call(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    joins(&alice, lounge).await;
    alice.leave_voice().await.unwrap();
    engine.expected();

    assert!(alice.join_voice(ChannelId::new()).await.is_err());
    assert_eq!(engine.expected(), [at(MEDIA_URL), None]);
}

/// A connection opened for a call that won't come isn't left to its few seconds.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_you_no_longer_want_is_let_go_of_at_once(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let proxy = FaultProxy::start(env.addr).await;
    let through = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = device_via(&env, through, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let let_go = [at(MEDIA_URL), None];
    joins(&alice, lounge).await;
    alice.leave_voice().await.unwrap();
    engine.expected();

    // Left while it was connecting.
    engine.hold.store(true, Ordering::SeqCst);
    alice.join_voice(lounge).await.unwrap();
    alice.leave_voice().await.unwrap();
    assert_eq!(engine.expected(), let_go);

    // The app didn't wait for the seat.
    proxy.set_holding_downstream(true);
    let soon = Duration::from_millis(200);
    let joining = tokio::time::timeout(soon, alice.join_voice(lounge)).await;
    assert!(joining.is_err(), "answered");
    assert_eq!(engine.expected(), let_go);
    proxy.set_holding_downstream(false);

    // Signed out meanwhile.
    alice.leave_voice().await.unwrap();
    engine.expected();
    alice.join_voice(lounge).await.unwrap();
    alice.logout().await.unwrap();
    let said = engine.expected();
    assert_eq!(said[..2], let_go);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_gives_no_passes_any_more_is_forgotten(pool: PgPool) {
    let (mut env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    joins(&alice, lounge).await;
    alice.leave_voice().await.unwrap();
    engine.expected();

    // The same server, without a media service.
    env.stop_server().await;
    support::gone_offline(&[&alice]).await;
    env.start_server().await;
    support::back_online(&[&alice]).await;
    assert!(eventually(T, || async { alice.voice_known() }).await);
    alice.join_voice(lounge).await.unwrap();
    assert_eq!(engine.expected(), [at(MEDIA_URL), None]);
    alice.leave_voice().await.unwrap();
    engine.expected();
    alice.join_voice(lounge).await.unwrap();
    assert_eq!(engine.expected(), [], "nowhere to expect it");
}
