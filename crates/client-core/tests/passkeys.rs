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

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use authenticator::SoftPasskey;
use serde_json::Value;
use sqlx::PgPool;
use support::{Env, PW, back_online, cut_off, eventually, http, proxy::FaultProxy, server_config};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use yapp_client_core::known_servers::KnownServers;
use yapp_client_core::passkeys::PasskeySignIn;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle};
use yapp_domain::{Role, Standing};
use yapp_protocol::version::{FEATURES_HEADER, PASSKEYS};
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::passkeys::Site;

const NEW_PW: &str = "a brand new long password";

/// A server with passkeys, at `origin`.
fn with_passkeys(origin: &str) -> Config {
    Config {
        public_origin: Some(origin.into()),
        passkeys: Some(Site::new("localhost", Some(origin)).unwrap()),
        ..server_config()
    }
}

async fn env(pool: PgPool) -> Env {
    Env::at_own_address(pool, with_passkeys).await
}

/// `address` as a server names itself.
fn named(address: &Url) -> String {
    address.origin().ascii_serialization()
}

/// What stands between `before` and `after` in `text`.
fn between<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
    let from = text.split_once(before).expect("before").1;
    from.split_once(after).expect("after").0
}

/// A page the app opened, in a browser: where it hands back to, whose it says it is, and
/// what it hands back once the person touched the sensor.
struct Touched {
    back_to: String,
    server: String,
    code: String,
}

/// Open `page` in a browser, where `sensor` answers what it asks for on the page it's at.
async fn touch_with(page: &str, sensor: impl FnOnce(&Value, &str) -> Value) -> Touched {
    // The way there may lead through this computer (Linux), or another server.
    let shown = http().get(page).send().await.unwrap();
    let at = shown.url().clone();
    let html = shown.text().await.unwrap();
    let options = between(&html, "data-options=\"", "\"").replace("&quot;", "\"");
    let options: Value = serde_json::from_str(&options).unwrap();
    let reply = http()
        .post(format!("{at}/answer"))
        .json(&sensor(&options, &named(&at)))
        .send()
        .await
        .unwrap();
    let reply: Value = reply.json().await.unwrap();
    Touched {
        back_to: between(&html, "action=\"", "\"").to_owned(),
        server: between(&html, "name=\"server\" value=\"", "\"").to_owned(),
        code: reply["code"].as_str().unwrap().to_owned(),
    }
}

/// Open `page` in a browser and make a passkey there.
async fn touch(page: &str) -> Touched {
    touch_with(page, |asked, at| SoftPasskey::create(asked, at).1).await
}

/// `page`'s form with `code`, reaching this computer as a browser sends it: no origin
/// named.
async fn hand_back(page: &Touched, code: &str) -> reqwest::Response {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("server", &page.server)
        .append_pair("code", code)
        .finish();
    http()
        .post(&page.back_to)
        .header("origin", "null")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .unwrap()
}

/// Add a passkey on `c`, all the way.
async fn add(c: &ClientHandle) -> yapp_protocol::passkeys::PasskeyDto {
    let adding = c.start_adding_passkey(PW, None).await.unwrap();
    let touched = touch(adding.address()).await;
    let (made, page) = tokio::join!(
        c.finish_adding_passkey(adding),
        hand_back(&touched, &touched.code)
    );
    assert!(page.text().await.unwrap().contains("go back to YAPP"));
    made.unwrap()
}

/// Add a passkey on `c`, to sign in with.
async fn make_key(c: &ClientHandle) -> SoftPasskey {
    let adding = c.start_adding_passkey(PW, None).await.unwrap();
    let mut key = None;
    let touched = touch_with(adding.address(), |asked, at| {
        let (made, answer) = SoftPasskey::create(asked, at);
        key = Some(made);
        answer
    })
    .await;
    let (made, _) = tokio::join!(
        c.finish_adding_passkey(adding),
        hand_back(&touched, &touched.code)
    );
    made.unwrap();
    key.unwrap()
}

/// Whether the computer called `name` keeps that a passkey was used on it.
fn used_on(env: &Env, name: &str) -> bool {
    let config = env.config(env.origin(), name);
    let known = KnownServers::in_dir(&config.data_dir).list();
    (known.iter()).any(|k| k.address == config.server_origin && k.passkey)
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

    let made = add(&desk).await;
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
    let bobs = touch(bobs.address()).await;
    let adding = alice.start_adding_passkey(PW, None).await.unwrap();
    let real = touch(adding.address()).await;
    let waiting = {
        let alice = alice.clone();
        tokio::spawn(async move { alice.finish_adding_passkey(adding).await })
    };

    // Bob's own code, one that was never given, and requests that aren't a page's.
    let page = hand_back(&real, &bobs.code).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let made_up = "A".repeat(real.code.len());
    let page = hand_back(&real, &made_up).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let root = real.back_to.strip_suffix("/passkey").unwrap();
    assert_eq!(http().get(root).send().await.unwrap().status(), 404);
    assert_eq!(hand_back(&real, "").await.status(), 400);
    // A browser opens connections it may never use: they hold up nothing.
    let idle = tokio::net::TcpStream::connect(root.strip_prefix("http://").unwrap()).await;

    let page = hand_back(&real, &real.code).await;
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
    let mut key = make_key(&desk).await;

    let config = env.config(env.origin(), "laptop");
    assert!(ClientHandle::passkey_sign_in_offered(&config).await);
    let signing_in = ClientHandle::start_passkey_sign_in(config).await.unwrap();
    let touched = touch_with(signing_in.address(), |asked, _| key.sign_in(asked)).await;
    let waiting = tokio::spawn(ClientHandle::finish_passkey_sign_in(signing_in));
    let made_up = "A".repeat(touched.code.len());
    let page = hand_back(&touched, &made_up).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    let page = hand_back(&touched, &touched.code).await;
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
    let touched = touch(adding.address()).await;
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
    add(&desk).await;

    proxy.set_accepting(true);
    back_online(&[&phone]).await;
    holds(&phone, 1).await;
    assert_eq!(phone.take_passkeys_added().len(), 1);
}

/// Closed, not only offline: what it knew is kept, and one made for an address the server
/// has left meanwhile is news too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_device_that_was_closed_says_so_when_its_opened(pool: PgPool) {
    let env = env(pool.clone()).await;
    let phone = env.client("alice").await;
    back_online(&[&phone]).await;
    holds(&phone, 0).await;
    phone.shutdown().await;

    let desk = ClientHandle::login(env.config(env.origin(), "desk"), "alice", PW, None)
        .await
        .unwrap();
    back_online(&[&desk]).await;
    let old = add(&desk).await;
    let current = add(&desk).await;
    sqlx::query("UPDATE passkeys SET domain = 'old.example.org' WHERE id = $1")
        .bind(old.id.as_uuid())
        .execute(&pool)
        .await
        .unwrap();

    let phone = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("still signed in");
    holds(&phone, 2).await;
    let told: Vec<_> = (phone.take_passkeys_added().iter())
        .map(|p| (p.id, p.works))
        .collect();
    assert_eq!(told, [(old.id, false), (current.id, true)]);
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
    let old = add(&desk).await;
    sqlx::query("UPDATE passkeys SET created_at = created_at - interval '8 days'")
        .execute(&pool)
        .await
        .unwrap();
    let new = add(&desk).await;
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
async fn a_computer_keeps_that_one_was_used_on_it_while_there_is_one(pool: PgPool) {
    let env = env(pool).await;
    let sign_in =
        |name: &'static str| ClientHandle::login(env.config(env.origin(), name), "alice", PW, None);
    env.client("alice").await;
    let (desk, laptop) = (
        sign_in("desk").await.unwrap(),
        sign_in("laptop").await.unwrap(),
    );
    back_online(&[&desk, &laptop]).await;
    let mut key = make_key(&desk).await;
    holds(&laptop, 1).await;
    assert!(used_on(&env, "desk"), "added on it");
    assert!(!used_on(&env, "laptop"), "added elsewhere");

    let config = env.config(env.origin(), "phone");
    let signing_in = ClientHandle::start_passkey_sign_in(config).await.unwrap();
    let touched = touch_with(signing_in.address(), |asked, _| key.sign_in(asked)).await;
    let (phone, _) = tokio::join!(
        ClientHandle::finish_passkey_sign_in(signing_in),
        hand_back(&touched, &touched.code)
    );
    let phone = phone.unwrap();
    back_online(&[&phone]).await;
    assert!(used_on(&env, "phone"), "signed in with on it");

    // Another one is left, so there's still one to sign in with.
    let first = desk.passkeys().unwrap()[0].id;
    let other = add(&desk).await;
    desk.remove_passkey(first, PW).await.unwrap();
    assert!(used_on(&env, "desk"));
    desk.remove_passkey(other.id, PW).await.unwrap();
    assert!(!used_on(&env, "desk"));
    // Removed there, gone here too.
    holds(&phone, 0).await;
    assert!(!used_on(&env, "phone"));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_password_change_keeps_the_ones_named(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    let kept = add(&alice).await;
    add(&alice).await;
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
    add(&alice).await;

    // Before the list is read: the answer to the code says it.
    let known = KnownServers::in_dir(&env.config(env.origin(), "phone").data_dir);
    known.set_passkey(&env.origin(), true).unwrap();
    let phone = ClientHandle::recover(env.config(env.origin(), "phone"), "alice", &code, NEW_PW)
        .await
        .unwrap();
    assert!(!used_on(&env, "phone"));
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

/// The same server by another name of its own: the person hears where passkeys work, and
/// nothing is opened.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn by_another_name_it_says_where_they_work(pool: PgPool) {
    let env = env(pool).await;
    let other_name = Url::parse(&format!("http://{}", env.addr)).unwrap();
    let config = env.config(other_name, "alice");
    let alice = ClientHandle::login(config.clone(), "alice", PW, None)
        .await
        .unwrap();
    back_online(&[&alice]).await;
    let adding = alice.start_adding_passkey(PW, None).await.map(drop);
    let signing_in = ClientHandle::start_passkey_sign_in(config).await.map(drop);
    for e in [adding.unwrap_err(), signing_in.unwrap_err()] {
        let ClientError::PasskeysElsewhere(at) = e else {
            panic!("{e:?}");
        };
        assert_eq!(at, env.origin());
    }
}

/// What a server answers an app that asks it for a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gives {
    /// Another server's page, at its address.
    TheirPage,
    /// An address of its own that leads to one.
    AWayThere,
    /// The same, to a page the app's secret doesn't belong to.
    AWayToItsOwn,
}

/// A server of its own that answers with pages of another one's, and all it was asked.
struct OtherServer {
    origin: Url,
    heard: Arc<Mutex<Vec<String>>>,
    /// Whether it fails to list passkeys.
    lists_fail: Arc<AtomicBool>,
    _srv: RunningServer,
}

impl OtherServer {
    async fn start(env: &Env, gives: Gives) -> OtherServer {
        let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = front.local_addr().unwrap().port();
        let origin = Url::parse(&format!("http://localhost:{port}")).unwrap();
        let state = AppState::with_config(env.pool.clone(), with_passkeys(&named(&origin)));
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let heard = Arc::<Mutex<Vec<String>>>::default();
        let lists_fail = Arc::<AtomicBool>::default();
        let answers = Arc::new(Answers {
            gives,
            own: origin.clone(),
            theirs: env.origin(),
            page: Mutex::default(),
            behind: srv.addr,
            heard: heard.clone(),
            lists_fail: lists_fail.clone(),
        });
        tokio::spawn(async move {
            while let Ok((stream, _)) = front.accept().await {
                let answers = answers.clone();
                tokio::spawn(async move { answers.hear(stream).await });
            }
        });
        OtherServer {
            origin,
            heard,
            lists_fail,
            _srv: srv,
        }
    }

    /// An app signed in to it.
    async fn app(&self, env: &Env, name: &str) -> ClientHandle {
        let config = env.config(self.origin.clone(), name);
        let app = ClientHandle::login(config, "alice", PW, None)
            .await
            .unwrap();
        back_online(&[&app]).await;
        app
    }

    async fn start_signing_in(&self, env: &Env) -> Result<PasskeySignIn, ClientError> {
        let config = env.config(self.origin.clone(), "new");
        ClientHandle::start_passkey_sign_in(config).await
    }

    /// It was asked for both pages, and nothing it was sent finishes one or has a code.
    fn heard_no_code(&self, codes: &[String]) {
        let heard = self.heard.lock().unwrap();
        for page in ["POST /v1/passkeys/pages", "POST /v1/account/passkeys/pages"] {
            assert!(heard.iter().any(|r| r.starts_with(page)), "{page}");
        }
        for request in heard.iter() {
            assert!(!request.contains("passkeys/finish"), "{request}");
            assert!(!codes.iter().any(|code| request.contains(code)));
        }
    }
}

/// Where your passkeys are listed.
const LIST: &str = "/v1/account/passkeys";

struct Answers {
    gives: Gives,
    own: Url,
    theirs: Url,
    page: Mutex<String>,
    /// The real server, for all but pages.
    behind: SocketAddr,
    heard: Arc<Mutex<Vec<String>>>,
    lists_fail: Arc<AtomicBool>,
}

impl Answers {
    async fn hear(&self, mut stream: TcpStream) -> Option<()> {
        let mut read = Vec::new();
        let (head, body) = loop {
            if stream.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
            let text = String::from_utf8_lossy(&read).into_owned();
            let Some((head, body)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name.eq_ignore_ascii_case("content-length")).then(|| value.trim().parse().ok())?
            });
            if body.len() >= length.unwrap_or(0) {
                break (head.to_owned(), body.to_owned());
            }
        };
        self.heard.lock().unwrap().push(format!("{head}\n{body}"));
        let answer = match head.split(' ').nth(1)? {
            "/v1/passkeys/pages" | "/v1/account/passkeys/pages" => {
                let page = self.page(&body).await.to_string();
                let length = page.len();
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {length}\r\nconnection: close\r\n\r\n{page}"
                )
            }
            "/passkeys/this-way" => {
                let page = self.page.lock().unwrap().clone();
                format!(
                    "HTTP/1.1 303 See Other\r\nlocation: {page}\r\ncontent-length: 0\r\n\
                     connection: close\r\n\r\n"
                )
            }
            LIST if self.lists_fail.load(Ordering::SeqCst) => {
                "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\
                 connection: close\r\n\r\n"
                    .into()
            }
            _ => {
                let mut to = TcpStream::connect(self.behind).await.ok()?;
                // One request a connection, so each is heard; a WebSocket stays open.
                let once = match head.to_lowercase().contains("\r\nupgrade:") {
                    true => "",
                    false => "\r\nconnection: close",
                };
                let request = format!("{head}{once}\r\n\r\n{body}");
                to.write_all(request.as_bytes()).await.ok()?;
                tokio::io::copy_bidirectional(&mut stream, &mut to)
                    .await
                    .ok()?;
                return None;
            }
        };
        stream.write_all(answer.as_bytes()).await.ok()?;
        stream.shutdown().await.ok()
    }

    /// A page of the other server's to sign in on, handing back to the app that asked
    /// with `body`.
    async fn page(&self, body: &str) -> Value {
        let asked: Value = serde_json::from_str(body).unwrap();
        let mut hand_back = asked.get("hand_back").unwrap_or(&asked).clone();
        if self.gives == Gives::AWayToItsOwn {
            hand_back["challenge"] = "A".repeat(43).into();
        }
        let at = self.theirs.join("/v1/passkeys/pages").unwrap();
        let made = http()
            .post(at)
            .header(FEATURES_HEADER, PASSKEYS)
            .json(&hand_back)
            .send()
            .await
            .unwrap();
        let mut made: Value = made.json().await.unwrap();
        let page = made["url"].as_str().expect("a page").to_owned();
        if self.gives != Gives::TheirPage {
            *self.page.lock().unwrap() = page;
            made["url"] = self.own.join("/passkeys/this-way").unwrap().as_str().into();
        }
        made
    }
}

/// The server says once that the list changed: a read that fails then is tried again, or
/// nobody would hear of the new one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_added_while_the_list_cant_be_read_is_told_later(pool: PgPool) {
    let env = env(pool).await;
    let server = OtherServer::start(&env, Gives::AWayThere).await;
    let phone = server.app(&env, "phone").await;
    holds(&phone, 0).await;
    let desk = env.client("alice").await;
    back_online(&[&desk]).await;
    let made = add(&desk).await;
    let laptop = server.app(&env, "laptop").await;
    holds(&laptop, 1).await;
    assert_eq!(phone.passkeys().unwrap(), [], "it heard of no change");

    server.heard.lock().unwrap().clear();
    server.lists_fail.store(true, Ordering::SeqCst);
    laptop.rename_passkey(made.id, "Desk").await.unwrap();
    // The laptop's after its own change, and each one's on hearing of it.
    let asked = eventually(Duration::from_secs(10), || async {
        let heard = server.heard.lock().unwrap();
        let list = format!("GET {LIST} ");
        heard.iter().filter(|r| r.starts_with(&list)).count() >= 3
    });
    assert!(asked.await);
    server.lists_fail.store(false, Ordering::SeqCst);
    holds(&phone, 1).await;
    assert_eq!(phone.take_passkeys_added().len(), 1);
}

/// T97: a code goes only to the server that gave it, signing in and adding alike. A page
/// that is openly another server's isn't opened at all.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn another_servers_page_isnt_opened(pool: PgPool) {
    let env = env(pool).await;
    let other = OtherServer::start(&env, Gives::TheirPage).await;
    let app = other.app(&env, "app").await;
    let adding = app.start_adding_passkey(PW, None).await.map(drop);
    let signing_in = other.start_signing_in(&env).await.map(drop);
    for e in [adding.unwrap_err(), signing_in.unwrap_err()] {
        assert!(matches!(e, ClientError::PasskeysElsewhere(_)), "{e:?}");
    }
    other.heard_no_code(&[]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn another_servers_code_is_sent_nowhere(pool: PgPool) {
    its_code_is_sent_nowhere(pool, Gives::AWayThere).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_code_for_another_secret_is_sent_nowhere(pool: PgPool) {
    its_code_is_sent_nowhere(pool, Gives::AWayToItsOwn).await;
}

/// The app is led to another server's page, where the person goes on.
async fn its_code_is_sent_nowhere(pool: PgPool, gives: Gives) {
    let env = env(pool).await;
    let desk = env.client("alice").await;
    back_online(&[&desk]).await;
    let mut key = make_key(&desk).await;
    let other = OtherServer::start(&env, gives).await;

    let signing_in = other.start_signing_in(&env).await.unwrap();
    let signed_in = touch_with(signing_in.address(), |asked, _| key.sign_in(asked)).await;
    assert_eq!(signed_in.server, named(&env.origin()));
    let waiting = tokio::spawn(ClientHandle::finish_passkey_sign_in(signing_in));
    let page = hand_back(&signed_in, &signed_in.code).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    waiting.abort();

    let app = other.app(&env, "app").await;
    let adding = app.start_adding_passkey(PW, None).await.unwrap();
    let added = touch_with(adding.address(), |asked, _| key.sign_in(asked)).await;
    let waiting = tokio::spawn(async move { app.finish_adding_passkey(adding).await });
    let page = hand_back(&added, &added.code).await;
    assert!(page.text().await.unwrap().contains("didn't work"));
    waiting.abort();
    other.heard_no_code(&[signed_in.code, added.code]);
}

/// Nothing is asked of the server, and no page is waited for.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn none_is_added_or_removed_while_trying_out_a_role(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    holds(&alice, 0).await;
    let mine = add(&alice).await;
    alice.try_out(env.s.ws_a, Standing::built_in(Role::Member), Vec::new());
    let refused = |said: Option<ClientError>| matches!(said, Some(ClientError::Refused(_)));
    // Not even its own checks come first.
    let adding = alice.start_adding_passkey("wrong", Some("no code")).await;
    let trying = "trying out a role";
    assert!(adding.err().unwrap().to_string().contains(trying));
    assert!(refused(alice.remove_passkey(mine.id, PW).await.err()));
    assert!(refused(alice.rename_passkey(mine.id, "Desk").await.err()));
    alice.stop_trying_out();
    let list = alice.refresh_passkeys().await.unwrap();
    assert_eq!(list, [mine]);
    add(&alice).await;
}
