//! What you share goes to the one call there is, and to no other server (#1248, slice 3). The two
//! here have the same ids for everything.

use super::*;
use yapp_client_core::call::OneCall;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_ends_as_you_join_on_another_server_and_isnt_started_there(pool: PgPool) {
    let mut a = env(pool).await;
    let maker = a.client("bob").await;
    back_online(&[&maker]).await;
    let mut b = a.with_the_same_ids(config(&Arc::default())).await;
    let (engine, one_call) = (Arc::new(FakeEngine::default()), OneCall::default());
    let on = async |env: &Env| {
        let config = ClientConfig {
            call_engine: Some(engine.clone()),
            one_call: Some(one_call.clone()),
            ..a.config(env.origin(), "app")
        };
        let login = ClientHandle::login(config, "alice", support::PW, None);
        let client = login.await.unwrap();
        back_online(&[&client]).await;
        client
    };
    let alice_on_a = on(&a).await;
    let lounge = voice_channel(&a, &alice_on_a).await;
    let alice_on_b = on(&b).await;
    let bob_on_b = b.client("bob").await;
    join(&alice_on_a, lounge).await;
    alice_on_a.share_screen(WINDOW).await.unwrap();
    let alice = a.s.alice;
    assert!(shows(&maker, lounge, alice, Some(ShareKind::Window)).await);

    // The other server's client has no call to share into, though its room has that id.
    let refused = alice_on_b.share_screen(WINDOW).await;
    assert_eq!(refused, Err(ShareError::NotInCall));
    engine.with(0, |c| assert_eq!(c.shared, [WINDOW]));

    join(&alice_on_b, lounge).await;
    engine.with(0, |c| assert!(c.hung_up, "with the call"));
    let left = ScreenShare::Stopped(ShareStop::Left);
    assert!(eventually(T, || async { alice_on_a.screen_share() == left }).await);
    assert!(shows(&maker, lounge, alice, None).await);
    let there = || async { bob_on_b.voice_in(lounge).len() == 1 };
    assert!(eventually(T, there).await);
    assert_eq!(engine.placed(), 2);
    engine.with(1, |c| assert!(c.shared.is_empty(), "nothing by itself"));
    assert_eq!(shown(&bob_on_b, lounge, alice), None);
    a.stop_server().await;
    b.stop_server().await;
}
