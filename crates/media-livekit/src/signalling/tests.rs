use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa};
use rcgen::{Issuer, KeyPair};
use time::{Duration as Days, OffsetDateTime};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_tungstenite::accept_async;

use super::*;

const T: Duration = Duration::from_secs(10);

fn trusting(roots: &[Vec<u8>]) -> Arc<Signalling> {
    Arc::new(Signalling::new(roots).unwrap())
}

fn ours() -> Arc<Signalling> {
    trusting(&[])
}

/// A media server that repeats each frame. Counts the connections made to it, and does
/// `first` with the first.
async fn echo(first: First) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url_of(listener.local_addr().unwrap());
    let made = Arc::new(AtomicUsize::new(0));
    tokio::spawn({
        let made = made.clone();
        async move {
            let mut held = Vec::new();
            while let Ok((line, _)) = listener.accept().await {
                match (made.fetch_add(1, Ordering::SeqCst), first) {
                    (0, First::Closes) => {}
                    (0, First::Hangs) => held.push(line),
                    _ => drop(tokio::spawn(repeat(line))),
                }
            }
        }
    });
    (url, made)
}

#[derive(Clone, Copy)]
enum First {
    Works,
    Closes,
    Hangs,
}

fn url_of(at: SocketAddr) -> String {
    format!("ws://{at}/rtc/v1")
}

async fn repeat(line: impl AsyncRead + AsyncWrite + Unpin) {
    let Ok(mut socket) = accept_async(line).await else {
        return;
    };
    while let Some(Ok(message)) = socket.next().await {
        if message.is_binary() && socket.send(message).await.is_err() {
            return;
        }
    }
}

const PASS: &str = "a-pass-nobody-may-read";

async fn says_and_hears(ours: &Signalling, url: &str) -> Result<(), TransportError> {
    let opened = ours.connect(url.into(), with_pass(), T.as_millis() as u64);
    let connection = opened.await?.connection;
    connection.send(b"hello".to_vec()).await?;
    assert_eq!(connection.recv().await?.as_deref(), Some(&b"hello"[..]));
    connection.close().await;
    Ok(())
}

/// Opens one ahead, as the click does, and waits until the server has it.
async fn opened_ahead(ours: &Arc<Signalling>, url: &str, made: &AtomicUsize) {
    ours.expect(Some(Origin::read(url).unwrap()));
    let until = Instant::now() + T;
    while made.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "opened ahead");
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_call_takes_the_connection_opened_for_it_and_the_next_one_its_own() {
    let (url, made) = echo(First::Works).await;
    let ours = ours();
    opened_ahead(&ours, &url, &made).await;
    says_and_hears(&ours, &url).await.unwrap();
    assert_eq!(made.load(Ordering::SeqCst), 1, "the one opened ahead");
    says_and_hears(&ours, &url).await.unwrap();
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn one_opened_ahead_that_is_gone_or_hangs_costs_only_another() {
    let (url, made) = echo(First::Closes).await;
    let ours = ours();
    opened_ahead(&ours, &url, &made).await;
    says_and_hears(&ours, &url).await.unwrap();
    assert_eq!(made.load(Ordering::SeqCst), 2);

    // Over TLS a server that says nothing keeps the connection from ever coming up.
    let (url, made) = echo(First::Hangs).await;
    let silent = url.replace("ws:", "wss:");
    opened_ahead(&ours, &silent, &made).await;
    let to = Origin::read(&url).unwrap();
    ours.lock().as_mut().unwrap().to = to;
    says_and_hears(&ours, &url).await.unwrap();
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn nobody_there_yet_is_no_harm() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let nobody = url_of(listener.local_addr().unwrap());
    drop(listener);
    let ours = ours();
    ours.expect(Some(Origin::read(&nobody).unwrap()));
    let (url, _) = echo(First::Works).await;
    ours.lock().as_mut().unwrap().to = Origin::read(&url).unwrap();
    says_and_hears(&ours, &url).await.unwrap();
}

/// A connection opened ahead closes in `within` once `then` is done, and the server got
/// nothing over it.
async fn closes(
    within: Duration,
    ours: &Arc<Signalling>,
    then: impl AsyncFnOnce(&Arc<Signalling>),
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    ours.expect(Origin::read(&url_of(listener.local_addr().unwrap())).ok());
    let (mut line, _) = listener.accept().await.unwrap();
    then(ours).await;
    let mut got = Vec::new();
    let closed = timeout(within, line.read_to_end(&mut got)).await;
    closed.expect("closed").unwrap();
    assert!(got.is_empty(), "nothing goes over it: {got:?}");
}

#[tokio::test]
async fn one_that_no_call_takes_carries_nothing_and_closes() {
    // After a few seconds,
    closes(KEPT * 2, &ours(), async |_| tokio::time::pause()).await;
    tokio::time::resume();
    // at once if the seat is refused,
    closes(KEPT / 2, &ours(), async |ours| ours.expect(None)).await;
    // and when the pass turns out to be for another server.
    closes(KEPT / 2, &ours(), async |ours| {
        let (elsewhere, made) = echo(First::Works).await;
        says_and_hears(ours, &elsewhere).await.unwrap();
        assert_eq!(made.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn a_refused_pass_is_said_as_one_and_goes_in_its_header_alone() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url_of(listener.local_addr().unwrap());
    let asked = tokio::spawn(async move {
        let (mut line, _) = listener.accept().await.unwrap();
        let mut asked = vec![0; 4096];
        let n = line.read(&mut asked).await.unwrap();
        let no = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n";
        line.write_all(no).await.unwrap();
        String::from_utf8(asked[..n].to_vec()).unwrap()
    });
    let refused = says_and_hears(&ours(), &url).await.unwrap_err();
    assert!(
        matches!(refused, TransportError::Http { status: 401 }),
        "{refused:?}"
    );
    let asked = asked.await.unwrap();
    let with_it: Vec<_> = asked.lines().filter(|line| line.contains(PASS)).collect();
    assert_eq!(with_it, [format!("authorization: Bearer {PASS}")]);
}

/// A web server that answers every request with `answer`; the requests it got.
async fn web(answer: &'static [u8]) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/rtc/validate", listener.local_addr().unwrap());
    let got = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn({
        let got = got.clone();
        async move {
            while let Ok((mut line, _)) = listener.accept().await {
                let mut asked = vec![0; 4096];
                let n = line.read(&mut asked).await.unwrap();
                let asked = String::from_utf8(asked[..n].to_vec()).unwrap();
                got.lock().unwrap().push(asked);
                // It may stop reading before the end.
                let _ = line.write_all(answer).await;
            }
        }
    });
    (url, got)
}

fn with_pass() -> Vec<Header> {
    vec![Header {
        name: "Authorization".into(),
        value: format!("Bearer {PASS}"),
    }]
}

async fn asks(ours: &Signalling, url: &str) -> Result<HttpResponse, TransportError> {
    let get = HttpMethod::Get;
    ours.request(get, url.to_owned(), with_pass(), None).await
}

#[tokio::test]
async fn why_a_call_was_refused_is_asked_there_and_nowhere_else() {
    let (elsewhere, asked_elsewhere) = web(b"").await;
    let no = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 7\r\nx-why: a\r\n\r\nrevoked";
    let (url, asked) = web(no).await;
    let answer = asks(&ours(), &url).await.unwrap();
    assert_eq!((answer.status, &answer.body[..]), (401, &b"revoked"[..]));
    assert!(
        answer
            .headers
            .iter()
            .any(|h| h.name == "x-why" && h.value == "a")
    );
    let asked = asked.lock().unwrap().join("");
    let with_it: Vec<_> = asked.lines().filter(|line| line.contains(PASS)).collect();
    assert_eq!(with_it, [format!("authorization: Bearer {PASS}")]);

    // A redirect isn't followed, with the pass or without.
    let moved = format!("HTTP/1.1 302 Found\r\nlocation: {elsewhere}\r\ncontent-length: 0\r\n\r\n");
    let (url, _) = web(moved.leak().as_bytes()).await;
    assert_eq!(asks(&ours(), &url).await.unwrap().status, 302);
    assert!(asked_elsewhere.lock().unwrap().is_empty());

    // An answer without end isn't read to it.
    let long = format!("HTTP/1.1 500 No\r\n\r\n{}", "a".repeat(WEB_MOST + 1));
    let (url, _) = web(long.leak().as_bytes()).await;
    let too_long = asks(&ours(), &url).await;
    assert!(matches!(
        too_long,
        Err(TransportError::ResponseTooLarge { .. })
    ));
}

#[tokio::test]
async fn why_is_asked_only_of_whom_the_certificate_names() {
    let (url, root) = over_tls("localhost", 90).await;
    let url = url.replace("wss:", "https:");
    // It speaks WebSocket alone, so no answer comes over a connection that was let through.
    let why = |answer: Result<HttpResponse, TransportError>| match answer {
        Err(TransportError::Connection(why)) => why,
        other => panic!("{other:?}"),
    };
    let known = why(asks(&trusting(&[root]), &url).await);
    assert!(!known.contains("certificate"), "{known}");
    let unknown = why(asks(&ours(), &url).await);
    assert!(unknown.contains("certificate"), "{unknown}");
}

/// Set once [`SLOW`] may finish being made, which it does by itself after a while.
static MAY_FINISH: AtomicBool = AtomicBool::new(false);
static SLOW: Once = Once::new(|| {
    let since = Instant::now();
    while !MAY_FINISH.load(Ordering::SeqCst) && since.elapsed() < T {
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(ours())
});

#[tokio::test]
async fn the_first_call_isnt_held_up_by_making_ours() {
    let made = async || {
        let until = Instant::now() + T;
        while SLOW.made.get().is_none() {
            assert!(Instant::now() < until, "made");
            sleep(Duration::from_millis(5)).await;
        }
        // Whoever made it says what to expect right after.
        sleep(Duration::from_millis(100)).await;
    };
    let (url, came) = echo(First::Works).await;
    let to = || Some(Origin::read(&url).unwrap());
    SLOW.expect(to());
    SLOW.expect(None);
    assert!(SLOW.made.get().is_none(), "the caller waited for it");
    MAY_FINISH.store(true, Ordering::SeqCst);
    made().await;
    assert_eq!(came.load(Ordering::SeqCst), 0, "no call came after all");
    SLOW.expect(to());
    let until = Instant::now() + T;
    while came.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "opened ahead");
        sleep(Duration::from_millis(5)).await;
    }
}

#[test]
fn a_pass_is_never_written_out() {
    let request = request("wss://media.example.org/rtc", &with_pass()).unwrap();
    assert!(!format!("{request:?}").contains(PASS), "{request:?}");
}

#[test]
fn addresses() {
    let read = |url| Origin::read(url).map(|o| (o.tls, o.host, o.port)).ok();
    let at = |tls, host: &str, port| Some((tls, host.to_owned(), port));
    assert_eq!(
        read("wss://m.example.org/a"),
        at(true, "m.example.org", 443)
    );
    assert_eq!(
        read("https://m.example.org"),
        at(true, "m.example.org", 443)
    );
    assert_eq!(read("ws://127.0.0.1:7880"), at(false, "127.0.0.1", 7880));
    assert_eq!(read("wss://[::1]:7881"), at(true, "::1", 7881));
    assert_eq!(read("file:///etc/hosts"), None);
    assert_eq!(read("not an address"), None);
}

/// A media server over TLS on this machine, its certificate from an authority of its own,
/// for `name` and good for `days` more: its address as localhost, and the authority.
async fn over_tls(name: &str, days: i64) -> (String, Vec<u8>) {
    let authority_key = KeyPair::generate().unwrap();
    let mut authority = CertificateParams::new(Vec::<String>::new()).unwrap();
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let called = &mut authority.distinguished_name;
    called.push(DnType::CommonName, "YAPP test CA");
    let root = authority.self_signed(&authority_key).unwrap();
    let issuer = Issuer::new(authority, authority_key);
    let key = KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::new(vec![name.to_owned()]).unwrap();
    leaf.distinguished_name.push(DnType::CommonName, name);
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let now = OffsetDateTime::now_utc();
    leaf.not_before = now - Days::days(90);
    leaf.not_after = now + Days::days(days);
    let leaf = leaf.signed_by(&key, &issuer).unwrap();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
    #[allow(deprecated)] // As client-core's `tls::crypto_provider`.
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((line, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(line) = acceptor.accept(line).await {
                    repeat(line).await;
                }
            });
        }
    });
    (
        format!("wss://localhost:{port}/rtc/v1"),
        root.der().to_vec(),
    )
}

/// Whether a call gets through over TLS, with and without a connection opened ahead.
async fn gets_through(ours: Arc<Signalling>, url: &str) -> Result<(), TransportError> {
    let alone = says_and_hears(&ours, url).await;
    ours.expect(Origin::read(url).ok());
    let ahead = says_and_hears(&ours, url).await;
    assert_eq!(alone.is_ok(), ahead.is_ok(), "{alone:?}, {ahead:?}");
    alone
}

#[tokio::test]
async fn a_certificate_is_checked_for_its_root_its_name_and_its_time() {
    let (good, root) = over_tls("localhost", 90).await;
    gets_through(trusting(&[root]), &good).await.unwrap();

    let refused = |result: Result<(), TransportError>| match result {
        Err(TransportError::Connection(why)) => why,
        other => panic!("not refused: {other:?}"),
    };
    let unknown = refused(gets_through(ours(), &good).await);
    assert!(unknown.contains("certificate"), "{unknown}");

    let (other_name, root) = over_tls("media.example.org", 90).await;
    let why = refused(gets_through(trusting(&[root]), &other_name).await);
    assert!(why.contains("certificate"), "{why}");

    let (expired, root) = over_tls("localhost", -1).await;
    let why = refused(gets_through(trusting(&[root]), &expired).await);
    assert!(why.contains("certificate"), "{why}");
}
