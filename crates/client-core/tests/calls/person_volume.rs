//! How loud each person is for you, and muting someone for yourself.

use yapp_client_core::paths::cache_path;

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

/// The engine tells of who speaks only as that changes: nothing new comes of someone who
/// spoke all along.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_you_hear_again_shows_as_speaking_if_they_are(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let (alice, _) = in_a_call(&env, &engine).await;
    let (a, b) = (env.s.alice, env.s.bob);
    let says = |speaks: bool| {
        let bob = HeardSpeaker {
            identity: b.to_string(),
            level: 0.25,
        };
        CallEvent::Speakers(speaks.then_some(bob).into_iter().collect())
    };
    let usual = PersonVolume::default();
    alice.set_person_volume(b, usual.muted(true));
    engine.report(0, says(true));
    engine.report(0, CallEvent::YouSpeaking(Some(0.5)));
    assert!(eventually(T, || async { alice.is_speaking(a) }).await);
    assert!(!alice.is_speaking(b), "muted for you");
    alice.set_person_volume(b, usual);
    assert!(eventually(T, || async { alice.is_speaking(b) }).await);

    // Who stopped meanwhile doesn't.
    alice.set_person_volume(b, usual.muted(true));
    assert!(eventually(T, || async { !alice.is_speaking(b) }).await);
    engine.report(0, says(false));
    engine.report(0, CallEvent::YouSpeaking(None));
    assert!(eventually(T, || async { !alice.is_speaking(a) }).await);
    alice.set_person_volume(b, usual);
    let told = || last_told(&engine, 0) == Some(usual);
    assert!(eventually(T, || async { told() }).await);
    assert!(!settles(|| alice.is_speaking(b)).await);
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

/// What call `i` was last told of bob's volume.
fn last_told(engine: &FakeEngine, i: usize) -> Option<PersonVolume> {
    engine.volumes(i).last().map(|(_, volume)| *volume)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_you_block_is_muted_for_you_until_you_choose_otherwise_or_unblock_them(
    pool: PgPool,
) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "alice")
    };
    let (alice, lounge) = in_a_call(&env, &engine).await;
    let bob = env.s.bob;
    let quiet = PersonVolume::new(40);
    alice.set_person_volume(bob, quiet);
    engine.report(
        0,
        CallEvent::Speakers(vec![HeardSpeaker {
            identity: bob.to_string(),
            level: 0.5,
        }]),
    );
    assert!(eventually(T, || async { alice.is_speaking(bob) }).await);

    alice.block(bob).await.unwrap();
    assert_eq!(alice.person_volume(bob), quiet.muted(true));
    let muted = || async { last_told(&engine, 0) == Some(quiet.muted(true)) };
    assert!(eventually(T, muted).await, "in the call you're in");
    assert!(eventually(T, || async { !alice.is_speaking(bob) }).await);

    // Heard again by your choice, which holds in the next call and the next run.
    let louder = PersonVolume::new(150);
    alice.set_person_volume(bob, louder);
    assert!(eventually(T, || async { last_told(&engine, 0) == Some(louder) }).await);
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    alice.join_voice(lounge).await.unwrap();
    assert!(eventually(T, || async { last_told(&engine, 1) == Some(louder) }).await);
    alice.shutdown().await;
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    let up = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
    assert_eq!(alice.person_volume(bob), louder);

    alice.unblock(bob).await.unwrap();
    assert_eq!(alice.person_volume(bob), quiet, "as before the block");
    alice.block(bob).await.unwrap();
    assert_eq!(alice.person_volume(bob), quiet.muted(true), "a new block");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_you_muted_before_blocking_them_is_muted_after(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let (bob, usual) = (env.s.bob, PersonVolume::default());
    alice.set_person_volume(bob, usual.muted(true));
    alice.block(bob).await.unwrap();
    alice.set_person_volume(bob, usual);
    assert_eq!(alice.person_volume(bob), usual, "heard while blocked");
    alice.unblock(bob).await.unwrap();
    assert_eq!(alice.person_volume(bob), usual.muted(true));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_blocked_before_is_muted_from_a_calls_start(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let muted = [(env.s.bob.to_string(), PersonVolume::default().muted(true))];
    alice.block(env.s.bob).await.unwrap();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert_eq!(engine.people(0), muted, "before anyone is heard");

    // Whom you blocked on another device isn't known yet: it's read before the call is.
    alice.leave_voice().await.unwrap();
    assert!(state_becomes(&alice, CallState::Idle).await);
    alice.pretend_blocks_unread();
    alice.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&alice, CallState::Connected).await);
    assert!(alice.is_blocked(env.s.bob), "known once connected");
    assert_eq!(engine.people(1), muted);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn choices_that_cant_be_read_arent_written_over(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &engine).await;
    let config = env.config(env.origin(), "alice");
    alice.shutdown().await;
    let path = cache_path(&config.data_dir, &env.origin(), env.s.alice);
    let kept = || rusqlite::Connection::open(&path).unwrap();
    let write = "INSERT OR REPLACE INTO prefs (key, value) VALUES ('voice.person_volumes', ?1)";
    kept().execute(write, ["[a newer app's]"]).unwrap();

    let alice = ClientHandle::restore(config.clone())
        .await
        .unwrap()
        .unwrap();
    let quiet = PersonVolume::new(40);
    alice.set_person_volume(env.s.bob, quiet);
    assert_eq!(alice.person_volume(env.s.bob), quiet, "for this run");
    alice.shutdown().await;
    let read = "SELECT value FROM prefs WHERE key = 'voice.person_volumes'";
    let value: String = kept().query_row(read, [], |r| r.get(0)).unwrap();
    assert_eq!(value, "[a newer app's]");
}
