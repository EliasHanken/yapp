//! Passkeys in the app's core (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md), against
//! the real server: adding one through a page of the browser, played here with a passkey
//! in software, and what the page hands back to this computer; the list, naming and
//! removing; the other devices saying one was added; and what a password change and a
//! recovery code do to them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../../../apps/server/tests/support/authenticator.rs"]
mod authenticator;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use authenticator::SoftPasskey;
use serde_json::Value;
use sqlx::PgPool;
use support::{Env, PW, back_online, cut_off, eventually, http, proxy::FaultProxy, server_config};
use yapp_client_core::{ClientError, ClientEvent, ClientHandle};
use yapp_server::app::Config;
use yapp_server::passkeys::Site;

const ORIGIN: &str = "https://chat.example.org";
const NEW_PW: &str = "a brand new long password";

async fn env(pool: PgPool) -> Env {
    let config = Config {
        public_origin: Some(ORIGIN.into()),
        passkeys: Some(Site::new("example.org", Some(ORIGIN)).unwrap()),
        ..server_config()
    };
    Env::with_config(pool, config).await
}

/// What stands between `before` and `after` in `text`.
fn between<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
    let from = text.split_once(before).expect("before").1;
    from.split_once(after).expect("after").0
}

/// A page the app opened, in a browser: where it hands back to, and what it hands back
/// once the person touched the sensor.
struct Touched {
    back_to: String,
    code: String,
}

/// Where `address`, on this computer, sends a browser.
async fn sent_on(address: &str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let host = between(address, "http://", "/");
    let mut to = tokio::net::TcpStream::connect(host).await.unwrap();
    to.write_all(b"GET /open HTTP/1.1\r\n\r\n").await.unwrap();
    let mut said = String::new();
    to.read_to_string(&mut said).await.unwrap();
    between(&said, "Location: ", "\r\n").to_owned()
}

/// Open `page` in a browser, where `sensor` answers what it asks for.
async fn touch_with(env: &Env, page: &str, sensor: impl FnOnce(&Value) -> Value) -> Touched {
    // On Linux the way there leads through this computer.
    let page = match page.starts_with(ORIGIN) {
        true => page.to_owned(),
        false => sent_on(page).await,
    };
    let path = page.strip_prefix(ORIGIN).expect("the server's own page");
    let at = env.origin().join(path).unwrap();
    let html = http().get(at.clone()).send().await.unwrap();
    let html = html.text().await.unwrap();
    let options = between(&html, "data-options=\"", "\"").replace("&quot;", "\"");
    let options: Value = serde_json::from_str(&options).unwrap();
    let reply = http()
        .post(format!("{at}/answer"))
        .json(&sensor(&options))
        .send()
        .await
        .unwrap();
    let reply: Value = reply.json().await.unwrap();
    Touched {
        back_to: between(&html, "action=\"", "\"").to_owned(),
        code: reply["code"].as_str().unwrap().to_owned(),
    }
}

/// Open `page` in a browser and make a passkey there.
async fn touch(env: &Env, page: &str) -> Touched {
    touch_with(env, page, |asked| SoftPasskey::create(asked, ORIGIN).1).await
}

/// The page's form reaching this computer, as a browser sends it: no origin named.
async fn hand_back(to: &str, code: &str) -> reqwest::Response {
    http()
        .post(to)
        .header("origin", "null")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("code={code}"))
        .send()
        .await
        .unwrap()
}

/// Add a passkey on `c`, all the way.
async fn add(env: &Env, c: &ClientHandle) -> yapp_protocol::passkeys::PasskeyDto {
    let adding = c.start_adding_passkey(PW, None).await.unwrap();
    let touched = touch(env, adding.address()).await;
    let (made, page) = tokio::join!(
        c.finish_adding_passkey(adding),
        hand_back(&touched.back_to, &touched.code)
    );
    assert!(page.text().await.unwrap().contains("go back to YAPP"));
    made.unwrap()
}

async fn holds(c: &ClientHandle, count: usize) {
    let there = eventually(Duration::from_secs(10), || async {
        c.passkeys().is_some_and(|p| p.len() == count)
    });
    assert!(there.await, "{count} passkeys: {:?}", c.passkeys());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_passkey_is_added_named_and_removed(pool: PgPool) {
    let env = env(pool).await;
    let desk = env.client("alice").await;
    let laptop = ClientHandle::login(env.config(env.origin(), "laptop"), "alice", PW, None)
        .await
        .unwrap();
    back_online(&[&desk, &laptop]).await;
    assert!(desk.server_has_passkeys());
    holds(&desk, 0).await;
    holds(&laptop, 0).await;

    let e = desk.start_adding_passkey("not it", None).await.unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");

    let made = add(&env, &desk).await;
    assert_eq!((made.name.as_str(), made.works), ("Passkey", true));
    assert_eq!(desk.passkeys().unwrap(), std::slice::from_ref(&made));
    assert!(
        desk.take_passkeys_added().is_empty(),
        "it knows: it was added here"
    );
    holds(&laptop, 1).await;
    assert_eq!(laptop.take_passkeys_added().len(), 1, "the other says so");
    assert!(laptop.take_passkeys_added().is_empty(), "once");

    let e = desk.rename_passkey(made.id, "  ").await.unwrap_err();
    assert_eq!(e.to_string(), "Give the passkey a name.");
    let mut events = laptop.events();
    let named = desk.rename_passkey(made.id, " Desk ").await.unwrap();
    assert_eq!(named.name, "Desk");
    assert_eq!(desk.passkeys().unwrap()[0].name, "Desk");
    while !matches!(events.recv().await.unwrap(), ClientEvent::PasskeysChanged) {}
    assert_eq!(laptop.passkeys().unwrap()[0].name, "Desk");

    let e = desk.remove_passkey(made.id, "not it").await.unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");
    desk.remove_passkey(made.id, PW).await.unwrap();
    assert_eq!(desk.passkeys().unwrap(), []);
    holds(&laptop, 0).await;
    assert!(laptop.take_passkeys_added().is_empty());
}

/// T97: the hand-back names no origin, so anything on this computer can send one. Only
/// the page this app started counts, and nothing else ends the wait for it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_code_from_elsewhere_doesnt_end_an_adding(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    back_online(&[&alice, &bob]).await;

    let bobs = bob.start_adding_passkey(PW, None).await.unwrap();
    let bobs = touch(&env, bobs.address()).await;
    let adding = alice.start_adding_passkey(PW, None).await.unwrap();
    let real = touch(&env, adding.address()).await;
    let waiting = {
        let alice = alice.clone();
        tokio::spawn(async move { alice.finish_adding_passkey(adding).await })
    };

    // Bob's own code, one that was never given, and requests that aren't a page's.
    let page = hand_back(&real.back_to, &bobs.code).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let made_up = "A".repeat(real.code.len());
    let page = hand_back(&real.back_to, &made_up).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let root = real.back_to.strip_suffix("/passkey").unwrap();
    assert_eq!(http().get(root).send().await.unwrap().status(), 404);
    assert_eq!(hand_back(&real.back_to, "").await.status(), 400);
    // A browser opens connections it may never use: they hold up nothing.
    let idle = tokio::net::TcpStream::connect(root.strip_prefix("http://").unwrap()).await;

    let page = hand_back(&real.back_to, &real.code).await;
    assert!(page.text().await.unwrap().contains("go back to YAPP"));
    waiting.await.unwrap().unwrap();
    drop(idle);
    assert_eq!(alice.passkeys().unwrap().len(), 1);
    assert_eq!(bob.refresh_passkeys().await.unwrap(), []);
}

/// Signing in on a computer with no session: no username, no password, and a stray code
/// ends nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_passkey_signs_in_by_itself(pool: PgPool) {
    let env = env(pool).await;
    let desk = env.client("alice").await;
    back_online(&[&desk]).await;
    let adding = desk.start_adding_passkey(PW, None).await.unwrap();
    let mut key = None;
    let touched = touch_with(&env, adding.address(), |asked| {
        let (made, answer) = SoftPasskey::create(asked, ORIGIN);
        key = Some(made);
        answer
    })
    .await;
    let (made, _) = tokio::join!(
        desk.finish_adding_passkey(adding),
        hand_back(&touched.back_to, &touched.code)
    );
    made.unwrap();
    let mut key = key.unwrap();

    let config = env.config(env.origin(), "laptop");
    assert!(ClientHandle::passkey_sign_in_offered(&config).await);
    let signing_in = ClientHandle::start_passkey_sign_in(config).await.unwrap();
    let touched = touch_with(&env, signing_in.address(), |asked| key.sign_in(asked)).await;
    let waiting = tokio::spawn(ClientHandle::finish_passkey_sign_in(signing_in));
    let made_up = "A".repeat(touched.code.len());
    let page = hand_back(&touched.back_to, &made_up).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let page = hand_back(&touched.back_to, &touched.code).await;
    assert!(page.text().await.unwrap().contains("go back to YAPP"));
    let laptop = waiting.await.unwrap().unwrap();
    assert_eq!(laptop.user().id, desk.user().id);
    back_online(&[&laptop]).await;
    let again = ClientHandle::restore(env.config(env.origin(), "laptop"));
    assert!(again.await.unwrap().is_some(), "the session was saved");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_in_with_one_is_offered_only_where_it_works(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let config = env.config(env.origin(), "laptop");
    assert!(!ClientHandle::passkey_sign_in_offered(&config).await);
    assert!(
        ClientHandle::start_passkey_sign_in(config.clone())
            .await
            .is_err()
    );
    env.stop_server().await;
    assert!(!ClientHandle::passkey_sign_in_offered(&config).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn giving_up_stops_listening(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    let adding = alice.start_adding_passkey(PW, None).await.unwrap();
    let touched = touch(&env, adding.address()).await;
    let at = between(&touched.back_to, "http://", "/").to_owned();
    drop(adding);
    let closed = eventually(Duration::from_secs(5), || async {
        tokio::net::TcpStream::connect(&at).await.is_err()
    });
    assert!(closed.await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_device_that_was_away_says_so_when_its_back(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let phone = env.client_via(&proxy, "alice").await;
    back_online(&[&phone]).await;
    holds(&phone, 0).await;
    cut_off(&proxy, &phone).await;

    let desk = ClientHandle::login(env.config(env.origin(), "desk"), "alice", PW, None)
        .await
        .unwrap();
    back_online(&[&desk]).await;
    add(&env, &desk).await;

    proxy.set_accepting(true);
    back_online(&[&phone]).await;
    holds(&phone, 1).await;
    assert_eq!(phone.take_passkeys_added().len(), 1);
}

/// Signing a device out makes it forget what it knew. Whoever adds a passkey and then
/// signs out the owner's devices is still told of, when they sign in again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_device_signed_out_meanwhile_still_says_one_was_added(pool: PgPool) {
    let env = env(pool.clone()).await;
    let desk = ClientHandle::login(env.config(env.origin(), "desk"), "alice", PW, None)
        .await
        .unwrap();
    back_online(&[&desk]).await;
    let old = add(&env, &desk).await;
    sqlx::query("UPDATE passkeys SET created_at = created_at - interval '8 days'")
        .execute(&pool)
        .await
        .unwrap();
    let new = add(&env, &desk).await;
    assert!(desk.take_passkeys_added().is_empty(), "added here");

    // The phone knew of neither, or was signed out: the same to it.
    let phone = || ClientHandle::login(env.config(env.origin(), "phone"), "alice", PW, None);
    let phone_now = phone().await.unwrap();
    holds(&phone_now, 2).await;
    let told: Vec<_> = (phone_now.take_passkeys_added().iter())
        .map(|p| p.id)
        .collect();
    assert_eq!(told, [new.id], "not {}, from last week", old.id);
    assert!(phone_now.take_passkeys_added().is_empty(), "once");

    let sessions = desk.sessions().await.unwrap();
    for other in sessions.iter().filter(|s| !s.current) {
        desk.revoke_session(other.id).await.unwrap();
    }
    // What the app does when the server signs it out: nothing is kept.
    phone_now.logout().await.unwrap();
    let again = phone().await.unwrap();
    holds(&again, 2).await;
    assert_eq!(again.take_passkeys_added().len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_password_change_keeps_the_ones_named(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    let kept = add(&env, &alice).await;
    add(&env, &alice).await;
    alice
        .change_password(PW, NEW_PW, vec![kept.id])
        .await
        .unwrap();
    let left = alice.refresh_passkeys().await.unwrap();
    assert_eq!(left.iter().map(|p| p.id).collect::<Vec<_>>(), [kept.id]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_recovery_code_removes_them_and_says_so(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    let codes = alice.new_recovery_codes(PW).await.unwrap();
    alice.confirm_recovery_codes(codes.batch()).await.unwrap();
    let code = codes.shown()[0].clone();
    drop(codes);
    add(&env, &alice).await;

    let phone = ClientHandle::recover(env.config(env.origin(), "phone"), "alice", &code, NEW_PW)
        .await
        .unwrap();
    assert!(phone.take_passkeys_removed(), "said once");
    assert!(!phone.take_passkeys_removed());
    holds(&phone, 0).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_them_is_asked_nothing(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    assert!(!alice.server_has_passkeys());
    assert_eq!(alice.passkeys(), None);
    let e = alice.start_adding_passkey(PW, None).await.unwrap_err();
    assert!(matches!(e, ClientError::ServerOutdated), "{e:?}");
}
