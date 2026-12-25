//! Hearing a passkey page hand back (T97). The page runs in the person's browser, and
//! ends by posting a form with a one-use code to a port of 127.0.0.1 that this app
//! listens on while it waits.
//!
//! Anything on this computer, and any page in its browser, can post here, and the real
//! page names no origin either, so nothing about a request says it's real. What does is
//! the secret made here: the server gives something for a code only together with the
//! secret its page was started with. So every code is tried, a refused one ends nothing,
//! and the browser is told what came of it.
//!
//! A code is worth something only to the server that gave it, so it goes to no other: the
//! page says whose it is, and one that isn't the server's this app is connected to, or
//! doesn't say, is dropped here.
//!
//! Where opening an address puts it on a command line that other people on the computer
//! can read (Linux), the page's own address isn't opened: whoever has it could answer in
//! the person's place. A [`Door`] here is, which sends on only the person's own programs.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout, timeout_at};
use url::Url;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::passkeys::{FinishPasskeyRequest, HAND_BACK_PATH, HandBack};

use crate::api::ApiError;
use crate::error::{ClientError, Result};

/// How many codes are tried. A page hands back once: more are strays.
const TRIES: usize = 10;
/// Connections heard at a time. A browser opens a few it may never use.
const CONNECTIONS: usize = 16;
/// How long one may take to say what it wants.
const PATIENCE: Duration = Duration::from_secs(10);
/// The largest request read: a browser's headers, and room for its cookies.
const MAX_REQUEST: usize = 64 * 1024;
/// The longest code tried; the server's are 43 characters.
const MAX_CODE: usize = 128;

/// The longest address a page may say it's from: a full-length name, and room.
const MAX_SERVER: usize = 300;

/// What waiting too long says.
const TOO_LATE: &str = "Nothing came back from your browser in time. Try again.";
/// What too many wrong codes say.
const TOO_MANY: &str = "What came back from your browser didn't work. Try again.";

/// Where the door is.
const DOOR_PATH: &str = "/open";

/// A way to the page through this computer, for those `may_enter` lets in: it's given who
/// connected, and to what.
struct Door {
    page: String,
    may_enter: fn(SocketAddr, SocketAddr) -> bool,
}

/// Listening for one page. Dropped, it stops.
pub(super) struct Listener {
    /// The server the page is asked of: the only one a code goes to.
    server: url::Origin,
    /// Never sent before a code came, and never logged.
    secret: String,
    port: u16,
    codes: mpsc::Receiver<Handed>,
    door: Arc<OnceLock<Door>>,
    accepting: AbortHandle,
}

/// What a page hands back.
#[derive(Debug, PartialEq, Eq)]
struct Form {
    code: String,
    /// The server that gave the code, as its page has it.
    server: String,
}

/// A form that came, and where to say whether its code worked.
struct Handed {
    form: Form,
    worked: oneshot::Sender<bool>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

impl Listener {
    /// Listen on a free port of 127.0.0.1 for a page of `server`'s, with a new secret.
    pub(super) async fn open(server: &Url) -> Result<Listener> {
        let socket = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = socket.local_addr()?.port();
        let (codes, handed) = mpsc::channel(1);
        let door = Arc::new(OnceLock::new());
        let accepting = crate::spawning::spawn(accept(socket, codes, door.clone())).abort_handle();
        Ok(Listener {
            server: server.origin(),
            secret: new_secret()?,
            port,
            codes: handed,
            door,
            accepting,
        })
    }

    /// What the page is started with: the secret's hash, never the secret.
    pub(super) fn hand_back(&self) -> HandBack {
        HandBack {
            challenge: URL_SAFE_NO_PAD.encode(Sha256::digest(&self.secret)),
            port: self.port,
        }
    }

    /// What to open so the browser shows `page`: itself, or on Linux the door, for this
    /// user's programs only.
    pub(super) fn way_to(&self, page: String) -> String {
        match cfg!(target_os = "linux") {
            true => self.door_to(page, super::whose::is_ours),
            false => page,
        }
    }

    /// Open a door to `page` for those `may_enter` lets in. Its address.
    fn door_to(&self, page: String, may_enter: fn(SocketAddr, SocketAddr) -> bool) -> String {
        // One page a listener, so one door.
        let _ = self.door.set(Door { page, may_enter });
        format!("http://127.0.0.1:{}{DOOR_PATH}", self.port)
    }

    /// Try each code of this server's that comes with `finish`, until one works,
    /// something else goes wrong, or `until`.
    pub(super) async fn finish_with<T, F>(
        mut self,
        until: Instant,
        finish: impl Fn(FinishPasskeyRequest) -> F,
    ) -> Result<T>
    where
        F: Future<Output = Result<T, ApiError>>,
    {
        for _ in 0..TRIES {
            let Ok(Some(handed)) = timeout_at(until, self.codes.recv()).await else {
                return Err(ClientError::Refused(TOO_LATE.into()));
            };
            if !names(&handed.form.server, &self.server) {
                tracing::debug!("a passkey code of another server's, dropped");
                let _ = handed.worked.send(false);
                continue;
            }
            let done = finish(FinishPasskeyRequest {
                code: handed.form.code,
                secret: self.secret.clone(),
            })
            .await;
            let _ = handed.worked.send(done.is_ok());
            match done {
                Ok(done) => return Ok(done),
                Err(ApiError::Status {
                    code: ErrorCode::PasskeyRefused,
                    ..
                }) => tracing::debug!("a passkey code that isn't this page's"),
                Err(e) => return Err(e.into()),
            }
        }
        Err(ClientError::Refused(TOO_MANY.into()))
    }
}

/// Whether `address` is `server`'s: only an address, and the same scheme, host and port
/// however they're written.
fn names(address: &str, server: &url::Origin) -> bool {
    Url::parse(address).is_ok_and(|url| {
        let bare = url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none();
        bare && url.origin() == *server
    })
}

/// 32 bytes from the system's random source, as text.
fn new_secret() -> Result<String> {
    let mut bytes = [0u8; 32];
    crate::tls::crypto_provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| ClientError::Io(std::io::Error::other("no random numbers")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Hear connections until stopped. Each goes on by itself, so one that's being answered
/// when the listening stops still gets its answer.
async fn accept(socket: TcpListener, codes: mpsc::Sender<Handed>, door: Arc<OnceLock<Door>>) {
    let room = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let Ok(place) = room.clone().acquire_owned().await else {
            return;
        };
        match socket.accept().await {
            Ok((stream, _)) => {
                let (codes, door) = (codes.clone(), door.clone());
                crate::spawning::spawn(async move {
                    let _place = place;
                    if let Err(e) = hear(stream, codes, &door).await {
                        tracing::debug!(error = %e, "a connection to the passkey port ended");
                    }
                });
            }
            Err(e) => {
                tracing::debug!(error = %e, "hearing a connection failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn hear(
    mut stream: TcpStream,
    codes: mpsc::Sender<Handed>,
    door: &OnceLock<Door>,
) -> std::io::Result<()> {
    let request = match timeout(PATIENCE, read_request(&mut stream)).await {
        Ok(read) => read?,
        Err(_) => return Ok(()),
    };
    let nothing = ("404 Not Found", "There's nothing here.");
    let (status, words) = match request {
        Request::Door => match door.get() {
            Some(door) if (door.may_enter)(stream.peer_addr()?, stream.local_addr()?) => {
                let Some(answer) = send_on(&door.page) else {
                    return Ok(());
                };
                stream.write_all(answer.as_bytes()).await?;
                return stream.shutdown().await;
            }
            Some(_) => (
                "403 Forbidden",
                "YAPP can't tell that this browser is yours, so it doesn't open the page here.",
            ),
            None => nothing,
        },
        Request::HandBack(form) => match worked(form, &codes).await {
            true => ("200 OK", "Done. You can go back to YAPP."),
            false => (
                "400 Bad Request",
                "That didn't work. Go back to YAPP and try again.",
            ),
        },
        Request::Elsewhere => nothing,
        Request::Broken => ("400 Bad Request", "That isn't from a YAPP page."),
    };
    stream.write_all(answer(status, words).as_bytes()).await?;
    stream.shutdown().await
}

/// Pass `form` on and wait for what came of it. Nobody waiting any more is a no.
async fn worked(form: Form, codes: &mpsc::Sender<Handed>) -> bool {
    let (worked, said) = oneshot::channel();
    codes.send(Handed { form, worked }).await.is_ok() && said.await.unwrap_or(false)
}

/// To `page`. `None` for what isn't an address as [`Url`] writes it, visible ASCII only:
/// a line break in it would end the header.
fn send_on(page: &str) -> Option<String> {
    let written = page.bytes().all(|b| b.is_ascii_graphic());
    written.then(|| {
        format!(
            "HTTP/1.1 303 See Other\r\nLocation: {page}\r\nContent-Length: 0\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
        )
    })
}

fn answer(status: &str, words: &str) -> String {
    let body = format!(
        "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>YAPP</title>\
         <p>{words}</p></html>"
    );
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nContent-Security-Policy: default-src 'none'; \
         frame-ancestors 'none'\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// What a request here is.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// A page handing back.
    HandBack(Form),
    /// The way to the page.
    Door,
    /// Some other address or method, such as a browser asking for an icon.
    Elsewhere,
    Broken,
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<Request> {
    let mut read = Vec::with_capacity(4096);
    loop {
        if let Some(request) = parse(&read) {
            return Ok(request);
        }
        if read.len() >= MAX_REQUEST || stream.read_buf(&mut read).await? == 0 {
            return Ok(Request::Broken);
        }
    }
}

/// The request in `read`, or `None` while there's more to come. Only as much of HTTP as
/// a browser's form needs.
fn parse(read: &[u8]) -> Option<Request> {
    let end = read.windows(4).position(|w| w == b"\r\n\r\n")?;
    let Ok(head) = std::str::from_utf8(&read[..end]) else {
        return Some(Request::Broken);
    };
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    match (first.next(), first.next()) {
        (Some("POST"), Some(HAND_BACK_PATH)) => {}
        (Some("GET"), Some(DOOR_PATH)) => return Some(Request::Door),
        _ => return Some(Request::Elsewhere),
    }
    let length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, length)| length.trim().parse::<usize>().ok());
    let Some(length) = length.filter(|n| *n < MAX_REQUEST) else {
        return Some(Request::Broken);
    };
    let form = read[end + 4..].get(..length)?;
    let field = |wanted: &str, longest: usize| {
        url::form_urlencoded::parse(form)
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.into_owned())
            .filter(|value| (1..=longest).contains(&value.len()))
    };
    let form = field("code", MAX_CODE).zip(field("server", MAX_SERVER));
    Some(form.map_or(Request::Broken, |(code, server)| {
        Request::HandBack(Form { code, server })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "https://chat.example.org";

    async fn open() -> Listener {
        Listener::open(&Url::parse(SERVER).unwrap()).await.unwrap()
    }

    /// Post `body` to `port` as a page does. The answer.
    async fn post(port: u16, body: &str) -> String {
        let mut to = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        to.write_all(form(body).as_bytes()).await.unwrap();
        let mut said = String::new();
        to.read_to_string(&mut said).await.unwrap();
        said
    }

    fn form(body: &str) -> String {
        format!(
            "POST /passkey HTTP/1.1\r\nHost: 127.0.0.1:49152\r\nOrigin: null\r\n\
             content-length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn a_pages_form_is_read_once_all_of_it_came() {
        let whole = form("server=https%3A%2F%2Fchat.example.org&code=a-b_c");
        for some in 0..whole.len() {
            assert_eq!(parse(&whole.as_bytes()[..some]), None, "{some}");
        }
        let read = Form {
            code: "a-b_c".into(),
            server: "https://chat.example.org".into(),
        };
        assert_eq!(parse(whole.as_bytes()), Some(Request::HandBack(read)));
    }

    #[test]
    fn anything_else_gives_no_code() {
        let long = "x".repeat(MAX_CODE + 1);
        for broken in [
            form(""),
            form("code=&server=a"),
            form("code=a"),
            form("code=a&server="),
            form("server=a"),
            form("other=1"),
            form(&format!("server=a&code={long}")),
            form(&format!("code=a&server={}", "x".repeat(MAX_SERVER + 1))),
            "POST /passkey HTTP/1.1\r\n\r\ncode=a".into(),
            "POST /passkey HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n".into(),
        ] {
            assert_eq!(parse(broken.as_bytes()), Some(Request::Broken), "{broken}");
        }
        for elsewhere in [
            "GET /passkey?code=a HTTP/1.1\r\n\r\n",
            "GET /favicon.ico HTTP/1.1\r\n\r\n",
            "POST /passkeys HTTP/1.1\r\nContent-Length: 6\r\n\r\ncode=a",
            "\r\n\r\n",
        ] {
            assert_eq!(
                parse(elsewhere.as_bytes()),
                Some(Request::Elsewhere),
                "{elsewhere}"
            );
        }
        assert_eq!(parse(b"POST \xff\r\n\r\n"), Some(Request::Broken));
    }

    #[test]
    fn a_page_is_the_servers_however_its_address_is_written() {
        let at = |address: &str| Url::parse(address).unwrap().origin();
        let server = at("https://chat.example.org");
        for same in [
            "https://chat.example.org",
            "https://chat.example.org/",
            "https://Chat.Example.ORG:443",
        ] {
            assert!(names(same, &server), "{same}");
            assert!(names("https://chat.example.org", &at(same)), "{same}");
        }
        for other in [
            "http://chat.example.org",
            "https://chat.example.org:8443",
            "https://example.org",
            "https://chat.example.org.",
            "https://chat.example.org.example.com",
            "https://chat.example.org@example.com",
            "https://me@chat.example.org",
            "https://chat.example.org/other",
            "https://chat.example.org?a",
            "https://chat.example.org#a",
            "chat.example.org",
            "null",
            "",
        ] {
            assert!(!names(other, &server), "{other}");
        }
        assert!(!names(
            "http://localhost:7171",
            &at("http://127.0.0.1:7171")
        ));
        let nowhere = "data:text/plain,a";
        assert!(!names(nowhere, &at(nowhere)));
    }

    #[test]
    fn each_page_gets_a_secret_of_its_own() {
        let (a, b) = (new_secret().unwrap(), new_secret().unwrap());
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
    }

    async fn ask(at: &str) -> String {
        let (host, path) = at.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut to = TcpStream::connect(host).await.unwrap();
        let request = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        to.write_all(request.as_bytes()).await.unwrap();
        let mut said = String::new();
        to.read_to_string(&mut said).await.unwrap();
        said
    }

    /// Another person on the computer reads the address off the command line.
    #[tokio::test]
    async fn the_door_lets_in_only_the_persons_own_programs() {
        const PAGE: &str = "https://chat.example.org/passkeys/abc";
        for (theirs, may_enter) in [
            (true, (|_, _| true) as fn(SocketAddr, SocketAddr) -> bool),
            (false, |_, _| false),
        ] {
            let listener = open().await;
            let port = listener.port;
            let door = format!("http://127.0.0.1:{port}/open");
            assert!(ask(&door).await.starts_with("HTTP/1.1 404"), "none yet");
            assert_eq!(listener.door_to(PAGE.into(), may_enter), door);
            let said = ask(&door).await;
            assert_eq!(said.contains(PAGE), theirs, "{said}");
            let status = if theirs { "303" } else { "403" };
            assert!(said.starts_with(&format!("HTTP/1.1 {status}")), "{said}");
        }
    }

    #[test]
    fn nothing_but_an_address_goes_in_an_answer() {
        let page = "https://chat.example.org/passkeys/abc?a=%0D#b";
        let said = send_on(page).unwrap();
        assert!(said.contains(&format!("\r\nLocation: {page}\r\n")));
        for not in [
            "\r\nX: y", "\n", "\r", "\t", "\0", " ", "\u{7f}", "\u{85}", "é",
        ] {
            assert_eq!(send_on(&format!("{page}{not}")), None, "{not:?}");
        }
    }

    fn refused() -> ApiError {
        ApiError::Status {
            status: 400,
            code: ErrorCode::PasskeyRefused,
            message: String::new(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_by_itself() {
        let listener = open().await;
        let until = Instant::now() + Duration::from_secs(300);
        let e = listener
            .finish_with(until, |_| async { Ok::<(), _>(()) })
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), TOO_LATE);
        assert_eq!(Instant::now(), until);
    }

    #[tokio::test]
    async fn strays_are_tried_only_so_often() {
        let listener = open().await;
        let port = listener.port;
        let strays = crate::spawning::spawn(async move {
            for _ in 0..TRIES {
                let said = post(port, &format!("code=stray&server={SERVER}")).await;
                assert!(said.starts_with("HTTP/1.1 400"), "{said}");
                assert!(said.contains("didn't work"));
            }
        });
        let until = Instant::now() + Duration::from_secs(60);
        let e = listener
            .finish_with(until, |_| async { Err::<(), _>(refused()) })
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), TOO_MANY);
        strays.await.unwrap();
    }

    #[tokio::test]
    async fn a_code_goes_only_to_the_server_that_gave_it() {
        let listener = open().await;
        let port = listener.port;
        let pages = crate::spawning::spawn(async move {
            for from in ["https://other.example.org", "http://chat.example.org"] {
                let said = post(port, &format!("code=other&server={from}")).await;
                assert!(said.contains("didn't work"), "{said}");
            }
            assert!(post(port, "code=other").await.contains("isn't from"));
            post(port, &format!("code=ours&server={SERVER}/")).await
        });
        let until = Instant::now() + Duration::from_secs(60);
        let sent = listener
            .finish_with(until, |req| async move { Ok(req.code) })
            .await
            .unwrap();
        assert_eq!(sent, "ours", "the first one that was sent on");
        assert!(pages.await.unwrap().contains("go back to YAPP"));
    }
}
