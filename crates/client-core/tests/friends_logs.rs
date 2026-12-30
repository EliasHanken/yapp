//! A name you type to ask someone to be friends is yours, and what you're doing is for your
//! friends: neither reaches the logs, whatever comes of it, here or on the server. Its own
//! test binary, since it holds the process's only
//! subscriber.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::ConnectionState;

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything logged in this process, at every level.
fn logs() -> &'static Buf {
    static LOGS: OnceLock<Buf> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("the only global subscriber");
        buf
    })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_typed_username_never_reaches_the_logs(pool: PgPool) {
    let logs = logs();
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    for c in [&alice, &carol] {
        assert!(
            eventually(support::PATIENCE, || async {
                c.connection() == ConnectionState::Online
            })
            .await
        );
    }
    // A name nobody has, and one that gets a request (as typed, in another case).
    let _ = alice.send_friend_request("Zq-Typed-Name-91").await;
    alice.send_friend_request("  @CaRoL ").await.unwrap();
    carol.accept_friend_request(env.s.alice).await.unwrap();
    assert!(
        eventually(support::PATIENCE, || async {
            !alice.friend_lists().friends.is_empty()
        })
        .await
    );
    let text = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(!text.is_empty(), "logs were captured");
    // As typed: the odd case is what only the typing has.
    for typed in ["Zq-Typed-Name-91", "zq-typed-name-91", "CaRoL"] {
        assert!(!text.contains(typed), "{typed} was logged");
    }
}

/// With everything that can come of it: seen, refused, limited, over, and a server that's gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_play_never_reaches_the_logs(pool: PgPool) {
    use yapp_client_core::Doing;
    use yapp_domain::DoingName;
    use yapp_protocol::doing::DoingKind;

    let logs = logs();
    let mut env = Env::new(pool).await;
    sqlx::query(
        "INSERT INTO friendships (user_lo, user_hi) VALUES (least($1, $2), greatest($1, $2))",
    )
    .bind(env.s.alice.as_uuid())
    .bind(env.s.carol.as_uuid())
    .execute(&env.pool)
    .await
    .unwrap();
    let (alice, carol) = (env.client("alice").await, env.client("carol").await);
    support::back_online(&[&alice, &carol]).await;
    let playing = |name: &str, kind| {
        Some(Doing {
            kind,
            name: DoingName::parse(name).unwrap(),
        })
    };
    let game = playing("Quillfeather Harbour", DoingKind::Playing);
    alice.set_doing(game.clone());
    let a = env.s.alice;
    assert!(eventually(support::PATIENCE, || async { carol.doing_of(a) == game }).await);
    // The server refuses this one.
    alice.set_doing(playing("Quillfeather Harbour 2", DoingKind::Unknown));
    assert!(eventually(support::PATIENCE, || async { carol.doing_of(a).is_none() }).await);
    alice.set_doing(game);
    env.stop_server().await;
    support::gone_offline(&[&alice, &carol]).await;
    let text = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(text.contains("saying what you do failed"), "it was refused");
    assert!(!text.contains("Quillfeather"), "a game was logged");
}
