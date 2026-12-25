//! Leaving a call by yourself once you're alone in it: the microphone goes with it, and
//! nothing brings it back.

use yapp_client_core::{AloneBecause, AloneTimes, LeftAlone};

use super::*;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_alone_hangs_up_and_nothing_calls_again(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        alone: AloneTimes {
            others_left: Duration::from_millis(200),
            nobody_came: Duration::from_millis(1_500),
            told_for: Duration::from_millis(100),
        },
        ..env.config(env.origin(), "alice")
    };
    let alice = ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap();
    support::back_online(&[&alice]).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.mic_open());

    assert!(state_becomes(&alice, CallState::Idle).await);
    assert!(!alice.mic_open());
    assert!(engine.call(0).unwrap().2, "hung up");
    let left = LeftAlone {
        channel: lounge,
        because: AloneBecause::NobodyCame,
    };
    assert_eq!(alice.left_alone(), Some(left));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(engine.placed(), 1, "nothing calls again");
    assert_eq!(alice.voice_here(), None);
}
