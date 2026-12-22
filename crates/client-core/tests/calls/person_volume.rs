//! How loud each person is for you, and muting someone for yourself.

use super::*;

/// Alice in the lounge on `engine`, connected.
async fn in_a_call(env: &Env, engine: &Arc<FakeEngine>) -> (ClientHandle, ChannelId) {
    let alice = device(env, "alice", "alice", engine).await;
    let lounge = voice_channel(env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    (alice, lounge)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_loud_someone_is_for_you_applies_at_once_and_in_every_call_after(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let (alice, lounge) = in_a_call(&env, &engine).await;
    let bob = env.s.bob;
    let usual = PersonVolume::default();
    assert_eq!(alice.person_volume(bob), usual);
    assert!(engine.volumes(0).is_empty(), "nobody's volume was chosen");

    let mut events = alice.events();
    let quiet = PersonVolume::new(40);
    alice.set_person_volume(bob, quiet);
    assert_eq!(alice.person_volume(bob), quiet, "at once");
    told(&mut events, ClientEvent::PersonVolumesChanged).await;
    let bobs = |volume| (bob.to_string(), volume);
    assert!(eventually(T, || async { engine.volumes(0) == [bobs(quiet)] }).await);
    alice.set_person_volume(bob, quiet.muted(true));
    let after = [bobs(quiet), bobs(quiet.muted(true))];
    assert!(eventually(T, || async { engine.volumes(0) == after }).await);

    // Another call, from its start, as when the connection was lost or in another room.
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    alice.join_voice(lounge).await.unwrap();
    assert!(
        eventually(T, || async {
            engine.volumes(1) == [bobs(quiet.muted(true))]
        })
        .await
    );
    alice.shutdown().await;

    // Another run of the app on this device.
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    assert_eq!(alice.person_volume(bob), quiet.muted(true), "remembered");
    alice.set_person_volume(bob, usual);
    assert_eq!(alice.person_volume(bob), usual, "as it was");
    alice.set_person_volume(env.s.alice, quiet);
    assert_eq!(alice.person_volume(env.s.alice), usual, "never your own");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn putting_someone_back_to_the_usual_reaches_the_call(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let (alice, _) = in_a_call(&env, &engine).await;
    let bob = env.s.bob;
    for volume in [PersonVolume::new(150), PersonVolume::default()] {
        alice.set_person_volume(bob, volume);
        let last = Some((bob.to_string(), volume));
        assert!(eventually(T, || async { engine.volumes(0).last() == last.as_ref() }).await);
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_you_mute_for_yourself_goes_dark_at_once_and_stays_dark(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let (alice, _) = in_a_call(&env, &engine).await;
    let (a, b) = (env.s.alice, env.s.bob);
    let bob_speaks = || {
        CallEvent::Speakers(vec![HeardSpeaker {
            identity: b.to_string(),
            level: 0.5,
        }])
    };
    engine.report(0, bob_speaks());
    assert!(eventually(T, || async { alice.is_speaking(b) }).await);

    alice.set_person_volume(b, PersonVolume::default().muted(true));
    assert!(eventually(T, || async { !alice.is_speaking(b) }).await);
    // The media server may still say so: not sent any more is a moment away.
    engine.report(0, bob_speaks());
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(eventually(T, || async { alice.is_speaking(a) }).await);
    assert!(!alice.is_speaking(b), "you don't hear them");

    alice.set_person_volume(b, PersonVolume::default());
    engine.report(0, bob_speaks());
    assert!(eventually(T, || async { alice.is_speaking(b) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_forgets_how_loud_people_were(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    alice.set_person_volume(env.s.bob, PersonVolume::new(40));
    alice.logout().await.unwrap();
    let alice = device(&env, "alice", "alice", &engine).await;
    assert_eq!(alice.person_volume(env.s.bob), PersonVolume::default());
}
