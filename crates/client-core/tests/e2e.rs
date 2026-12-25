#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use url::Url;
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ClientMessageId, MessageBody};

const T: Duration = Duration::from_secs(15);

fn bodies(c: &ClientHandle, ch: ChannelId) -> Vec<(i64, String)> {
    let v = c.open_channel(ch).unwrap();
    v.rows(0..v.len())
        .unwrap()
        .into_iter()
        .map(|r| (r.seq.map_or(-1, |s| s.get()), r.body))
        .collect()
}

fn all_sent(c: &ClientHandle, ch: ChannelId, n: usize) -> bool {
    let v = c.open_channel(ch).unwrap();
    v.len() == n
        && v.rows(0..n)
            .unwrap()
            .iter()
            .all(|r| r.state == DeliveryState::Sent)
}

async fn online(c: &ClientHandle) {
    assert!(
        eventually(T, || async { c.connection() == ConnectionState::Online }).await,
        "never came online"
    );
}

async fn server_count(pool: &PgPool, ch: ChannelId) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel_id = $1")
        .bind(ch.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_clients_exchange_persisted_messages(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    for i in 1..=5 {
        alice
            .send_message(env.s.a_general, &format!("hello {i}"))
            .await
            .unwrap();
    }
    assert!(
        eventually(T, || async { all_sent(&bob, env.s.a_general, 5) }).await,
        "bob: {:?}",
        bodies(&bob, env.s.a_general)
    );
    let expected: Vec<(i64, String)> = (1..=5).map(|i| (i, format!("hello {i}"))).collect();
    assert_eq!(bodies(&bob, env.s.a_general), expected);
    assert!(eventually(T, || async { all_sent(&alice, env.s.a_general, 5) }).await);

    // Restart both from disk: history renders before any network round trip.
    let (acfg, bcfg) = (
        env.config(env.origin(), "alice"),
        env.config(env.origin(), "bob"),
    );
    alice.shutdown().await;
    bob.shutdown().await;
    let bob = ClientHandle::restore(bcfg)
        .await
        .unwrap()
        .expect("saved session");
    assert_eq!(bodies(&bob, env.s.a_general), expected);
    let alice = ClientHandle::restore(acfg)
        .await
        .unwrap()
        .expect("saved session");
    assert_eq!(bodies(&alice, env.s.a_general), expected);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_clients_converge_on_same_order(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let (a, b) = (alice.clone(), bob.clone());
    let ch = env.s.a_general;
    let ta = tokio::spawn(async move {
        for i in 0..50 {
            a.send_message(ch, &format!("a{i}")).await.unwrap();
        }
    });
    let tb = tokio::spawn(async move {
        for i in 0..50 {
            b.send_message(ch, &format!("b{i}")).await.unwrap();
        }
    });
    ta.await.unwrap();
    tb.await.unwrap();
    assert!(
        eventually(T, || async {
            all_sent(&alice, ch, 100) && all_sent(&bob, ch, 100)
        })
        .await
    );
    let (va, vb) = (bodies(&alice, ch), bodies(&bob, ch));
    assert_eq!(va, vb);
    assert_eq!(
        va.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        (1..=100).collect::<Vec<_>>()
    );
    // Each sender's own messages keep their send order.
    let a_order: Vec<_> = va
        .iter()
        .filter(|(_, b)| b.starts_with('a'))
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(
        a_order,
        (0..50).map(|i| format!("a{i}")).collect::<Vec<_>>()
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn retry_after_lost_ack_creates_one_message(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = ClientHandle::login(env.config(origin, "alice"), "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;

    proxy.set_blackhole_downstream(true);
    alice
        .send_message(env.s.a_general, "exactly once")
        .await
        .unwrap();
    // The server commits, but alice never sees the response.
    assert!(
        eventually(T, || async {
            server_count(&env.pool, env.s.a_general).await == 1
        })
        .await
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(matches!(
        bodies_state(&alice, env.s.a_general),
        Some(DeliveryState::Pending)
    ));
    proxy.set_blackhole_downstream(false);
    proxy.cut_all().await;

    assert!(
        eventually(T, || async { all_sent(&alice, env.s.a_general, 1) }).await,
        "{:?}",
        bodies(&alice, env.s.a_general)
    );
    assert!(eventually(T, || async { all_sent(&bob, env.s.a_general, 1) }).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server_count(&env.pool, env.s.a_general).await, 1);
    assert_eq!(
        bodies(&alice, env.s.a_general),
        vec![(1, "exactly once".to_string())]
    );
    assert_eq!(
        bodies(&bob, env.s.a_general),
        vec![(1, "exactly once".to_string())]
    );
}

fn bodies_state(c: &ClientHandle, ch: ChannelId) -> Option<DeliveryState> {
    let v = c.open_channel(ch).unwrap();
    v.rows(0..1).unwrap().into_iter().next().map(|r| r.state)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_send_delivers_on_reconnect(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = ClientHandle::login(env.config(origin, "alice"), "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    online(&alice).await;

    proxy.set_accepting(false);
    proxy.cut_all().await;
    assert!(
        eventually(T, || async {
            matches!(alice.connection(), ConnectionState::Offline { .. })
        })
        .await
    );
    for i in 1..=3 {
        alice
            .send_message(env.s.a_general, &format!("offline {i}"))
            .await
            .unwrap();
    }
    let v = alice.open_channel(env.s.a_general).unwrap();
    assert_eq!(v.len(), 3);
    assert!(
        v.rows(0..3)
            .unwrap()
            .iter()
            .all(|r| r.state == DeliveryState::Pending)
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(server_count(&env.pool, env.s.a_general).await, 0);

    proxy.set_accepting(true);
    assert!(eventually(T, || async { all_sent(&alice, env.s.a_general, 3) }).await);
    assert!(eventually(T, || async { all_sent(&bob, env.s.a_general, 3) }).await);
    let expected: Vec<_> = (1..=3).map(|i| (i, format!("offline {i}"))).collect();
    assert_eq!(bodies(&bob, env.s.a_general), expected);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn server_restart_resumes_without_loss_or_dupes(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    alice.send_message(env.s.a_general, "before").await.unwrap();
    assert!(eventually(T, || async { all_sent(&bob, env.s.a_general, 1) }).await);

    env.stop_server().await;
    support::gone_offline(&[&bob]).await;
    for i in 1..=10 {
        yapp_server::messaging::post_message(
            &env.pool,
            env.s.alice,
            env.s.a_general,
            ClientMessageId::new(),
            MessageBody::parse(&format!("while down {i}")).unwrap(),
        )
        .await
        .unwrap();
    }
    env.start_server().await;
    support::back_online(&[&bob]).await;
    assert!(
        eventually(T, || async { all_sent(&bob, env.s.a_general, 11) }).await,
        "{:?}",
        bodies(&bob, env.s.a_general)
    );
    let seqs: Vec<i64> = bodies(&bob, env.s.a_general)
        .iter()
        .map(|(s, _)| *s)
        .collect();
    assert_eq!(seqs, (1..=11).collect::<Vec<_>>());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn far_behind_client_resets_and_backfills_on_scroll(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let post = |text: String| {
        let pool = env.pool.clone();
        let (a, ch) = (env.s.alice, env.s.a_general);
        async move {
            yapp_server::messaging::post_message(
                &pool,
                a,
                ch,
                ClientMessageId::new(),
                MessageBody::parse(&text).unwrap(),
            )
            .await
            .unwrap();
        }
    };
    post("first".into()).await;
    // Live delivery isn't published for repository posts, so wait for bob via resume:
    let cfg = env.config(env.origin(), "bob");
    bob.shutdown().await;
    let bob = ClientHandle::restore(cfg.clone()).await.unwrap().unwrap();
    assert!(eventually(T, || async { all_sent(&bob, env.s.a_general, 1) }).await);
    bob.shutdown().await;

    for i in 2..=601 {
        post(format!("m{i}")).await;
    }
    let bob = ClientHandle::restore(cfg).await.unwrap().unwrap();
    // 600 behind > 500: server sends channel.reset; bob adopts the newest page.
    assert!(
        eventually(T, || async {
            let v = bob.open_channel(env.s.a_general).unwrap();
            v.len() >= 51
                && v.rows(v.len() - 1..v.len()).unwrap()[0]
                    .seq
                    .map(|s| s.get())
                    == Some(601)
        })
        .await
    );
    // History below the newest page is fetched on scroll, not auto-filled as a hole:
    // after two hole-filler ticks only seq 1 plus the newest page (100) are cached.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(bob.open_channel(env.s.a_general).unwrap().len(), 101);
    while bob.load_older(env.s.a_general).await.unwrap() > 0 {}
    let seqs: Vec<i64> = bodies(&bob, env.s.a_general)
        .iter()
        .map(|(s, _)| *s)
        .collect();
    assert_eq!(seqs, (1..=601).collect::<Vec<_>>());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn non_member_client_never_caches_foreign_messages(pool: PgPool) {
    let env = Env::new(pool).await;
    let carol = env.client("carol").await;
    let alice = env.client("alice").await;
    online(&carol).await;
    online(&alice).await;
    alice
        .send_message(env.s.a_general, "not for carol")
        .await
        .unwrap();
    assert!(eventually(T, || async { all_sent(&alice, env.s.a_general, 1) }).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(carol.open_channel(env.s.a_general).unwrap().is_empty());
    assert!(carol.search("not for carol", 10).unwrap().is_empty());
    let ws = carol.workspaces().unwrap();
    assert_eq!(ws.len(), 1);
    assert_eq!(ws[0].id, env.s.ws_b);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn logout_deletes_cache(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let dir = env.dir.path().join("bob");
    let files_before = count_files(&dir);
    assert!(files_before >= 2, "cache and session files exist");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for f in walk(&dir) {
            let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            if name == "session.token" || name.ends_with(".sqlite3") {
                assert_eq!(mode, 0o600, "{name}");
            }
        }
    }
    bob.logout().await.unwrap();
    assert_eq!(count_files(&dir), 0, "no files left after logout");
    assert!(
        ClientHandle::restore(env.config(env.origin(), "bob"))
            .await
            .unwrap()
            .is_none()
    );
}

/// The files with something of the account's in them: not the server's locks, which are
/// empty and stay.
fn count_files(dir: &std::path::Path) -> usize {
    let files = walk(dir).into_iter();
    let locks = ["client.lock", "session.lock"];
    files
        .filter(|f| !locks.iter().any(|l| f.ends_with(l)))
        .count()
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p))
            } else {
                out.push(p)
            }
        }
    }
    out
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn invalid_send_is_marked_failed_not_retried(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    alice
        .send_unchecked_for_tests(env.s.a_general, &"x".repeat(4001))
        .await
        .unwrap();
    assert!(
        eventually(T, || async {
            matches!(
                bodies_state(&alice, env.s.a_general),
                Some(DeliveryState::Failed { .. })
            )
        })
        .await
    );
    match bodies_state(&alice, env.s.a_general) {
        Some(DeliveryState::Failed { reason }) => {
            // The server's words, without its wire code (`invalid_request`).
            assert!(
                reason.contains("the limit is 4000") && !reason.contains("invalid_request"),
                "{reason}"
            );
        }
        other => panic!("{other:?}"),
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(matches!(
        bodies_state(&alice, env.s.a_general),
        Some(DeliveryState::Failed { .. })
    ));
    assert_eq!(server_count(&env.pool, env.s.a_general).await, 0);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn bad_credentials_and_auth_expiry(pool: PgPool) {
    let env = Env::new(pool).await;
    assert!(
        ClientHandle::login(env.config(env.origin(), "x"), "alice", "wrong", None)
            .await
            .is_err()
    );
    let bob = env.client("bob").await;
    online(&bob).await;
    sqlx::query("UPDATE sessions SET revoked_at = now()")
        .execute(&env.pool)
        .await
        .unwrap();
    // Revocation in the database alone takes effect on the next reconnect.
    let cfg = env.config(env.origin(), "bob");
    bob.shutdown().await;
    let bob = ClientHandle::restore(cfg).await.unwrap().unwrap();
    assert!(
        eventually(T, || async {
            bob.connection() == ConnectionState::AuthExpired
        })
        .await
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn switching_accounts_in_one_data_dir_leaves_nothing_behind(pool: PgPool) {
    let env = Env::new(pool).await;
    let cfg = env.config(env.origin(), "shared");
    let alice = ClientHandle::login(cfg.clone(), "alice", PW, None)
        .await
        .unwrap();
    online(&alice).await;
    alice
        .send_message(env.s.a_general, "alice was here")
        .await
        .unwrap();
    assert!(eventually(T, || async { all_sent(&alice, env.s.a_general, 1) }).await);
    alice.shutdown().await;

    // Bob logs in on the same machine and data dir, then logs out.
    let bob = ClientHandle::login(cfg.clone(), "bob", PW, None)
        .await
        .unwrap();
    online(&bob).await;
    bob.logout().await.unwrap();
    assert_eq!(
        count_files(&env.dir.path().join("shared")),
        0,
        "{:?}",
        walk(&env.dir.path().join("shared"))
    );
    // Alice's replaced session was revoked too, not left valid on the server.
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions s JOIN users u ON u.id = s.user_id WHERE u.username = 'alice' AND s.revoked_at IS NULL",
    )
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(live, 0);
}

/// A server or network that stops answering without closing the connection (#181):
/// the app says it's offline within a few link checks, not after the 50 s idle limit,
/// and comes back once the link answers again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_link_that_goes_silent_is_noticed_and_reconnected(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let config = ClientConfig {
        link_check: Duration::from_secs(1),
        ..env.config(origin, "alice")
    };
    let alice = ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap();
    online(&alice).await;

    // The server still hears alice, but nothing it says reaches her.
    proxy.set_blackhole_downstream(true);
    assert!(
        eventually(Duration::from_secs(10), || async {
            matches!(alice.connection(), ConnectionState::Offline { .. })
        })
        .await,
        "still {:?}",
        alice.connection()
    );
    // Stay silent past her first retries (each waits at most a second here), so one of
    // them is lost in the silence, as a real outage would lose it.
    tokio::time::sleep(Duration::from_secs(2)).await;

    // The link answers again. A connection whose replies were eaten stays broken (TCP
    // would have resent them; the proxy threw them away), so it goes too: otherwise
    // her retry waits out its whole request timeout (30 s here) and the check below
    // measures that, not the reconnect.
    proxy.set_blackhole_downstream(false);
    proxy.cut_all().await;
    online(&alice).await;
}

/// Another network, or a router that started anew: what was connected is dead and nothing says
/// so, and new connections work. The app keeps a few connections for its requests, and mustn't
/// try them one after the other, each for as long as a request may take.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn on_another_network_it_is_back_without_trying_the_dead_connections(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let config = ClientConfig {
        link_check: Duration::from_secs(1),
        request_timeout: Duration::from_secs(10),
        ..env.config(origin, "alice")
    };
    let alice = ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap();
    online(&alice).await;
    // Three at once, so three connections are kept.
    let (a, b, c) = tokio::join!(alice.sessions(), alice.sessions(), alice.sessions());
    assert!(a.is_ok() && b.is_ok() && c.is_ok());

    proxy.forget_all();
    support::gone_offline(&[&alice]).await;
    let since = std::time::Instant::now();
    online(&alice).await;
    let took = since.elapsed();
    println!("back after {took:?}");
    assert!(took < Duration::from_secs(3), "back only after {took:?}");
    alice
        .send_message(env.s.a_general, "from the train")
        .await
        .unwrap();
    assert!(eventually(T, || async { all_sent(&alice, env.s.a_general, 1) }).await);
}
