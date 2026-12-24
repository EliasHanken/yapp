//! A YAPP that has just started is in no call, though the server still holds the seat it
//! had a moment ago: before a crash, a forced quit or an ordinary one. Only a press opens
//! the microphone again.

use yapp_client_core::{ClientConfig, ClientHandle};

use super::*;

/// `device`'s YAPP starts, still signed in; its calls go to `engine`.
async fn starts(env: &Env, device: &str, engine: &Arc<FakeEngine>) -> ClientHandle {
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), device)
    };
    let client = ClientHandle::restore(config).await.unwrap();
    let client = client.expect("still signed in");
    let known = || async { client.voice_known() };
    assert!(eventually(T, known).await);
    client
}

/// alice in the lounge on her laptop, and bob, who sees her there.
async fn in_the_lounge(env: &Env) -> (ClientHandle, ClientHandle, ChannelId) {
    let alice = device(env, "alice", "laptop", &Arc::default()).await;
    let bob = env.client("bob").await;
    let lounge = voice_channel(env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let seen = || async { seen_by(&bob, &alice, lounge).is_some() };
    assert!(eventually(T, seen).await);
    (alice, bob, lounge)
}

/// Long enough for a call to begin, had it been going to.
async fn a_while() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

fn placed(engine: &FakeEngine) -> String {
    let calls = engine.calls.lock().unwrap();
    let calls: Vec<_> = calls.iter().map(|c| (&c.pass.url, &c.controls)).collect();
    format!("{calls:?}")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_fresh_start_is_in_no_call_and_gives_the_seat_back(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, bob, lounge) = in_the_lounge(&env).await;
    alice.shutdown().await;
    assert_eq!(bob.voice_in(lounge).len(), 1, "the server holds her seat");

    let engine = Arc::new(FakeEngine::default());
    let alice = starts(&env, "laptop", &engine).await;
    let gone = || async { bob.voice_in(lounge).is_empty() };
    let gone = eventually(T, gone).await;
    a_while().await;
    assert_eq!(placed(&engine), "[]", "no call by itself");
    assert!(gone, "the others see that she's out");
    assert_eq!(alice.voice_here(), None);
    assert_eq!(alice.my_voice_channel(), None);

    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.mic_open(), "she wasn't muted, and joined herself");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_after_a_fresh_start_keeps_the_mute_you_had(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, bob, lounge) = in_the_lounge(&env).await;
    alice.set_self_mute(true).await.unwrap();
    alice.shutdown().await;

    let engine = Arc::new(FakeEngine::default());
    let alice = starts(&env, "laptop", &engine).await;
    let gone = || async { bob.voice_in(lounge).is_empty() };
    assert!(eventually(T, gone).await);
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    let muted = || async { seen_by(&bob, &alice, lounge) == Some((true, false)) };
    assert!(eventually(T, muted).await);
    assert!(never_sent(&engine));
}

/// Her phone took the seat meanwhile: that's the phone's.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_fresh_start_leaves_another_devices_seat_alone(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (alice, bob, lounge) = in_the_lounge(&env).await;
    alice.shutdown().await;
    let phone_engine = Arc::new(FakeEngine::default());
    let phone = device(&env, "alice", "phone", &phone_engine).await;
    phone.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&phone, CallState::Connected).await);

    let engine = Arc::new(FakeEngine::default());
    let alice = starts(&env, "laptop", &engine).await;
    a_while().await;
    assert_eq!(placed(&engine), "[]");
    assert_eq!(alice.my_voice_channel(), Some(lounge), "on her phone");
    assert_eq!(phone.call_state(), CallState::Connected);
    assert_eq!(bob.voice_in(lounge).len(), 1);
}

/// A second copy on the same computer has the same session, and so the same seat: it
/// neither joins, which would end the first one's call, nor gives the seat back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_copy_leaves_the_first_ones_call_alone(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let (first, bob, lounge) = in_the_lounge(&env).await;

    let engine = Arc::new(FakeEngine::default());
    let second = starts(&env, "laptop", &engine).await;
    a_while().await;
    assert_eq!(placed(&engine), "[]");
    assert_eq!(second.voice_here(), None);
    assert_eq!(first.call_state(), CallState::Connected);
    assert_eq!(first.voice_here(), Some(lounge));
    assert_eq!(bob.voice_in(lounge).len(), 1);
}
