//! What you and your friends are doing, from the client (`doing.v1`): said once connected,
//! again after a restart, kept back when it's not to be seen, and never said to a server
//! that doesn't have it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually, proxy::FaultProxy};
use yapp_client_core::{ClientEvent, ClientHandle, Doing};
use yapp_domain::{DoingName, Presence, UserId};
use yapp_protocol::doing::DoingKind;
use yapp_protocol::version::DOING;

const T: Duration = support::PATIENCE;

fn playing(name: &str) -> Doing {
    Doing {
        kind: DoingKind::Playing,
        name: DoingName::parse(name).unwrap(),
    }
}

async fn friends(env: &Env, a: UserId, b: UserId) {
    let sql = "INSERT INTO friendships (user_lo, user_hi) VALUES (least($1, $2), greatest($1, $2))";
    let made = sqlx::query(sql).bind(a.as_uuid()).bind(b.as_uuid());
    made.execute(&env.pool).await.unwrap();
}

/// Whether `c` comes to see `user` do `name`, or nothing.
async fn sees(c: &ClientHandle, user: UserId, name: Option<&str>) -> bool {
    let want = name.map(playing);
    eventually(T, || async { c.doing_of(user) == want }).await
}

/// Alice's and carol's devices, who are friends, both connected.
async fn two(env: &Env) -> (ClientHandle, ClientHandle) {
    friends(env, env.s.alice, env.s.carol).await;
    let (alice, carol) = (env.client("alice").await, env.client("carol").await);
    support::back_online(&[&alice, &carol]).await;
    (alice, carol)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_friend_sees_it_come_and_go_and_you_see_what_they_do(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, carol) = two(&env).await;
    let a = alice.user_id();
    let mut events = carol.events();
    assert!(alice.server_has_doing());
    assert_eq!(alice.my_doing(), None, "until the app says so");

    alice.set_doing(Some(playing("Hades II")));
    assert!(sees(&carol, a, Some("Hades II")).await);
    let mine = || async { alice.my_doing() == Some(playing("Hades II")) };
    assert!(eventually(T, mine).await, "yours says what they see");
    alice.set_doing(Some(playing("Counter-Strike 2")));
    assert!(sees(&carol, a, Some("Counter-Strike 2")).await);
    alice.set_doing(None);
    assert!(sees(&carol, a, None).await);
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, ClientEvent::DoingChanged);
    }
    assert!(told, "carol's app is told to redraw");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn do_not_disturb_keeps_it_back_until_you_are_online_again(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, carol) = two(&env).await;
    let a = alice.user_id();
    for hidden in [Presence::DoNotDisturb, Presence::Invisible] {
        alice.set_doing(Some(playing("Hades II")));
        assert!(sees(&carol, a, Some("Hades II")).await);
        alice.set_presence(hidden).await.unwrap();
        assert_eq!(alice.my_doing(), None, "yours, at once");
        assert!(sees(&carol, a, None).await);
        alice.set_doing(Some(playing("Counter-Strike 2")));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(carol.doing_of(a), None);
        assert_eq!(env.hub.doing_count(), 0);

        alice.set_presence(Presence::Online).await.unwrap();
        assert!(sees(&carol, a, Some("Counter-Strike 2")).await);
    }
    // Hidden and back so fast that nothing was said between: the server dropped it, so it's
    // said again.
    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    alice.set_presence(Presence::Online).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(sees(&carol, a, Some("Counter-Strike 2")).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_said_again_after_a_restart_unless_its_over(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, carol) = two(&env).await;
    let a = alice.user_id();
    alice.set_doing(Some(playing("Hades II")));
    assert!(sees(&carol, a, Some("Hades II")).await);

    env.stop_server().await;
    support::gone_offline(&[&alice, &carol]).await;
    assert_eq!(carol.doing_of(a), None, "nobody knows while disconnected");
    assert_eq!(alice.my_doing(), None);
    env.start_server().await;
    support::back_online(&[&alice, &carol]).await;
    assert!(sees(&carol, a, Some("Hades II")).await);

    env.stop_server().await;
    support::gone_offline(&[&alice, &carol]).await;
    alice.set_doing(None);
    env.start_server().await;
    support::back_online(&[&alice, &carol]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(carol.doing_of(a), None);
    assert_eq!(env.hub.doing_count(), 0);
}

/// Only alice loses her connection, as when a laptop is closed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_goes_with_your_connection(pool: PgPool) {
    let env = Env::new(pool).await;
    friends(&env, env.s.alice, env.s.carol).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, carol) = (
        env.client_via(&proxy, "alice").await,
        env.client("carol").await,
    );
    support::back_online(&[&alice, &carol]).await;
    let a = alice.user_id();
    alice.set_doing(Some(playing("Hades II")));
    assert!(sees(&carol, a, Some("Hades II")).await);
    support::cut_off(&proxy, &alice).await;
    assert!(sees(&carol, a, None).await);
}

/// What a newer server sends in a kind, or a broken one in a name, shows as nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_this_app_cant_show_shows_as_nothing(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, carol) = two(&env).await;
    let a = alice.user_id();
    for doing in [
        serde_json::json!({ "kind": "listening", "by": ["Somebody"] }),
        serde_json::json!({ "kind": "playing", "name": "Hades\nII" }),
        serde_json::json!({ "kind": "playing", "name": "x".repeat(65) }),
    ] {
        alice.set_doing(Some(playing("Hades II")));
        assert!(sees(&carol, a, Some("Hades II")).await);
        let frame = serde_json::json!({
            "t": "friend.doing",
            "d": { "user_id": a, "doing": doing },
        });
        let sent = env
            .hub
            .send_raw_to_user(carol.user_id(), &frame.to_string());
        assert_eq!(sent.delivered, 1);
        assert!(sees(&carol, a, None).await, "{frame}");
        alice.set_doing(None);
        assert!(eventually(T, || async { env.hub.doing_count() == 0 }).await);
    }
}

/// To a server that doesn't name `doing.v1`, nothing of it goes out at all.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_is_said_to_an_older_server(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = url::Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let mut config = env.config(origin, "alice");
    // The server names only what both have, so this is what such a server says.
    config.features.retain(|f| *f != DOING);
    let alice = ClientHandle::login(config, "alice", support::PW, None)
        .await
        .unwrap();
    support::back_online(&[&alice]).await;
    assert!(!alice.server_has_doing());
    alice.set_doing(Some(playing("Hades II")));
    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    alice.set_presence(Presence::Online).await.unwrap();
    alice.set_doing(None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.my_doing(), None);
    assert_eq!(proxy.asked_for("PUT /v1/account/presence"), 2);
    for never in ["/v1/account/doing", "Hades II"] {
        assert_eq!(proxy.asked_for(never), 0, "{never}");
    }
}

/// Turned off while the server's answer to the first is still on its way.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_last_word_said_is_the_last_one_heard(pool: PgPool) {
    let env = Env::new(pool).await;
    friends(&env, env.s.alice, env.s.carol).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, carol) = (
        env.client_via(&proxy, "alice").await,
        env.client("carol").await,
    );
    support::back_online(&[&alice, &carol]).await;
    let a = alice.user_id();
    proxy.hold_answers(Some("/v1/account/doing"));
    alice.set_doing(Some(playing("Hades II")));
    assert!(sees(&carol, a, Some("Hades II")).await);
    alice.set_doing(None);
    proxy.hold_answers(None);
    assert!(sees(&carol, a, None).await);
    assert!(eventually(T, || async { env.hub.doing_count() == 0 }).await);
}

/// Do Not Disturb and back while the answer to the first is still on its way: the server took
/// it, and dropped it since. So it's said again, though that answer says all is well.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_that_was_overtaken_isnt_believed(pool: PgPool) {
    let env = Env::new(pool).await;
    friends(&env, env.s.alice, env.s.carol).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, carol) = (
        env.client_via(&proxy, "alice").await,
        env.client("carol").await,
    );
    support::back_online(&[&alice, &carol]).await;
    let a = alice.user_id();
    proxy.hold_answers(Some("/v1/account/doing"));
    alice.set_doing(Some(playing("Hades II")));
    assert!(sees(&carol, a, Some("Hades II")).await);
    alice.set_presence(Presence::DoNotDisturb).await.unwrap();
    assert!(sees(&carol, a, None).await);
    alice.set_presence(Presence::Online).await.unwrap();
    proxy.hold_answers(None);
    assert!(sees(&carol, a, Some("Hades II")).await);
}
