//! A local pass-through for the bot API. The bot's `YAPP_SERVER` points here, on
//! `127.0.0.1` and a random port (never another address: the bot's token crosses it in
//! the clear), and every request goes on to the real server unchanged, with one line
//! printed for each ([`super::route::line`]): never a body, a header or a token.
//!
//! - **Caught answers.** An answer to a replayed interaction never reaches the server
//!   ([`Replays::catch`]): the pass-through answers it itself.
//! - **The gateway.** A WebSocket upgrade is passed on too: the connection to the server
//!   is opened with the bot's own `Authorization` header, then frames are relayed both
//!   ways. Replayed events for a gateway bot (the Rust template) are sent into that
//!   relay as `event` frames ([`Gateway::inject`]), and the bot's acks for them stay
//!   here, since the server never sent them.

use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result};
use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::{Connector, WebSocketStream};
use url::Url;
use yapp_domain::DeliveryId;
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame};
use yapp_protocol::events::EventEnvelope;

use super::caught::Replays;
use super::recent::Recent;
use super::{Output, route};

/// The largest request body passed on. The bot API's own limits are far smaller.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
/// The largest answer passed back; the bot API's are far smaller.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How long the real server may take to answer one request.
const UPSTREAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Headers that belong to one connection, not to the request: never passed on.
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
];

/// A running pass-through.
pub struct PassThrough {
    addr: SocketAddr,
    gateway: Gateway,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for PassThrough {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Shared {
    /// Where the pass-through listens: requests must name it as their `Host`.
    addr: SocketAddr,
    upstream: Url,
    http: reqwest::Client,
    connector: Connector,
    replays: Arc<Replays>,
    gateway: Gateway,
    out: Output,
}

impl PassThrough {
    /// Listen on `127.0.0.1` (a port of the system's choosing) and pass requests on to
    /// `upstream`.
    pub async fn start(upstream: Url, replays: Arc<Replays>, out: Output) -> Result<PassThrough> {
        let tls = yapp_bot::tls::client_config()?;
        let http = super::http_client(UPSTREAM_TIMEOUT)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .context("listening on 127.0.0.1")?;
        let addr = listener.local_addr()?;
        let gateway = Gateway::new(Arc::clone(&out));
        let shared = Arc::new(Shared {
            addr,
            upstream,
            http,
            connector: Connector::Rustls(tls),
            replays,
            gateway: gateway.clone(),
            out,
        });
        let task = tokio::spawn(serve(listener, shared));
        Ok(PassThrough {
            addr,
            gateway,
            task,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The address to give the bot as `YAPP_SERVER`.
    pub fn url(&self) -> Url {
        Url::parse(&format!("http://{}", self.addr()))
            .unwrap_or_else(|_| unreachable!("a socket address is a URL's host"))
    }

    /// The bot's gateway connection through here, to send replayed events into.
    pub fn gateway(&self) -> &Gateway {
        &self.gateway
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        if !peer.ip().is_loopback() {
            continue; // Can't happen on a loopback socket; refused if it ever did.
        }
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            let service = service_fn(move |req| handle(Arc::clone(&shared), req));
            // A connection that fails mid-request has only itself to blame.
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
        });
    }
}

type Answer = Response<Full<Bytes>>;

async fn handle(shared: Arc<Shared>, req: Request<Incoming>) -> Result<Answer, Infallible> {
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let log = |status: u16, code: Option<&str>, note: &str| {
        (shared.out)(route::line(&method, &path, status, code, note));
    };
    // A web page can reach 127.0.0.1 through a name of its own (DNS rebinding); the bot
    // names this address.
    if !addressed_here(req.headers(), shared.addr) {
        log(403, None, "not addressed to 127.0.0.1");
        return Ok(plain(StatusCode::FORBIDDEN));
    }
    let Some(url) = upstream_url(&shared.upstream, &path, req.uri().query()) else {
        log(400, None, "a path with . or .. in it");
        return Ok(plain(StatusCode::BAD_REQUEST));
    };
    if is_websocket(req.headers()) {
        return Ok(gateway(&shared, req, url, &log).await);
    }
    let (parts, body) = req.into_parts();
    let body = match Limited::new(body, MAX_BODY_BYTES).collect().await {
        Ok(body) => body.to_bytes(),
        Err(_) => {
            log(413, None, "too big to pass on");
            return Ok(plain(StatusCode::PAYLOAD_TOO_LARGE));
        }
    };
    if let Some(caught) = shared.replays.catch(&method, &path, &body) {
        log(caught.status, None, "caught, not sent");
        return Ok(json(caught.status, caught.body));
    }

    let mut request = shared.http.request(parts.method, url);
    for (name, value) in &parts.headers {
        if !is_hop_by_hop(name) {
            request = request.header(name, value);
        }
    }
    let answer = match request.body(body).send().await {
        Ok(answer) => answer,
        Err(e) => {
            let note = if e.is_timeout() {
                "the server didn't answer in time"
            } else {
                "can't reach the server"
            };
            log(502, None, note);
            return Ok(plain(StatusCode::BAD_GATEWAY));
        }
    };
    let status = answer.status();
    let headers = answer.headers().clone();
    let body = match read_capped(answer, MAX_ANSWER_BYTES).await {
        Ok(body) => body,
        Err(Unread::TooBig) => {
            log(502, None, "the server's answer is over 16 MiB");
            return Ok(plain(StatusCode::BAD_GATEWAY));
        }
        Err(Unread::BrokeOff) => {
            log(502, None, "the server's answer broke off");
            return Ok(plain(StatusCode::BAD_GATEWAY));
        }
    };
    let code = (!status.is_success())
        .then(|| route::error_code(&body))
        .flatten();
    log(status.as_u16(), code.as_deref(), "");
    let mut response = Response::new(Full::new(body));
    *response.status_mut() = status;
    for (name, value) in &headers {
        if !is_hop_by_hop(name) {
            response.headers_mut().append(name, value.clone());
        }
    }
    Ok(response)
}

/// Why an answer wasn't read.
enum Unread {
    TooBig,
    BrokeOff,
}

/// `answer`'s body, if it's at most `cap` bytes.
async fn read_capped(mut answer: reqwest::Response, cap: usize) -> Result<Bytes, Unread> {
    if answer.content_length().is_some_and(|n| n > cap as u64) {
        return Err(Unread::TooBig);
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|_| Unread::BrokeOff)? {
        if body.len() + chunk.len() > cap {
            return Err(Unread::TooBig);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(body))
}

/// `upstream` with `path` under its own path, and `query`; `None` for a path with a
/// `.` or `..` segment (written plainly or percent-encoded), which could climb out of
/// the server's own path.
fn upstream_url(upstream: &Url, path: &str, query: Option<&str>) -> Option<Url> {
    let dotted = path.split('/').any(|segment| {
        let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
        decoded == "." || decoded == ".."
    });
    if dotted {
        return None;
    }
    let mut url = upstream.clone();
    let base = upstream.path().trim_end_matches('/');
    url.set_path(&format!("{base}{path}"));
    url.set_query(query);
    Some(url)
}

/// Whether the request's `Host` is this pass-through: `127.0.0.1` or `localhost`, on
/// its port.
fn addressed_here(headers: &HeaderMap, addr: SocketAddr) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let port = addr.port().to_string();
    let host = host.to_ascii_lowercase();
    match host.rsplit_once(':') {
        Some((name, p)) => p == port && (name == "127.0.0.1" || name == "localhost"),
        None => false,
    }
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    HOP_BY_HOP.contains(&name.as_str())
}

fn is_websocket(headers: &HeaderMap) -> bool {
    headers
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

fn plain(status: StatusCode) -> Answer {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}

fn json(status: u16, body: Vec<u8>) -> Answer {
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Pass a WebSocket upgrade on: open the server's side first, with the bot's own
/// `Authorization`, so a refusal (`401`, `403`) reaches the bot as it was.
async fn gateway(
    shared: &Shared,
    mut req: Request<Incoming>,
    mut url: Url,
    log: &impl Fn(u16, Option<&str>, &str),
) -> Answer {
    let Some(key) = req.headers().get(header::SEC_WEBSOCKET_KEY).cloned() else {
        log(400, None, "not a WebSocket opening");
        return plain(StatusCode::BAD_REQUEST);
    };
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    if url.set_scheme(scheme).is_err() {
        log(502, None, "the server's address can't take a WebSocket");
        return plain(StatusCode::BAD_GATEWAY);
    }
    let Ok(mut opening) = url.as_str().into_client_request() else {
        log(502, None, "the server's address can't take a WebSocket");
        return plain(StatusCode::BAD_GATEWAY);
    };
    for name in [header::AUTHORIZATION, header::USER_AGENT] {
        if let Some(value) = req.headers().get(&name) {
            let mut value = value.clone();
            value.set_sensitive(name == header::AUTHORIZATION);
            opening.headers_mut().insert(name, value);
        }
    }
    let connected = tokio_tungstenite::connect_async_tls_with_config(
        opening,
        None,
        false,
        Some(shared.connector.clone()),
    )
    .await;
    let server = match connected {
        Ok((server, _)) => server,
        Err(WsError::Http(refused)) => {
            let status = refused.status();
            let body = refused.body().clone().unwrap_or_default();
            let code = route::error_code(&body);
            log(status.as_u16(), code.as_deref(), "");
            return json(status.as_u16(), body);
        }
        // Never the error itself: the request it failed on held the token.
        Err(_) => {
            log(502, None, "can't reach the server's gateway");
            return plain(StatusCode::BAD_GATEWAY);
        }
    };
    let upgrade = hyper::upgrade::on(&mut req);
    let relay = shared.gateway.clone();
    tokio::spawn(async move {
        if let Ok(upgraded) = upgrade.await {
            let bot =
                WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
            relay.relay(bot, server).await;
        }
    });
    log(101, None, "");
    let mut response = plain(StatusCode::SWITCHING_PROTOCOLS);
    let headers = response.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(accept) = HeaderValue::from_str(&derive_accept_key(key.as_bytes())) {
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    }
    response
}

/// The bot's gateway connection through the pass-through, if it has one: replayed
/// events go into it, and the bot's acks for them are kept back from the server.
#[derive(Clone)]
pub struct Gateway {
    state: Arc<Mutex<GatewayState>>,
    out: Output,
}

#[derive(Default)]
struct GatewayState {
    /// The connection open now: its number and where to send events into it.
    open: Option<(u64, mpsc::Sender<EventEnvelope>)>,
    opened: u64,
    /// Replayed events not yet acked, by delivery id: their type.
    replayed: Recent<DeliveryId, &'static str>,
}

/// The bot isn't connected to the gateway through the pass-through (yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotConnected;

impl Gateway {
    fn new(out: Output) -> Gateway {
        Gateway {
            state: Arc::new(Mutex::new(GatewayState::default())),
            out,
        }
    }

    /// Send `event` to the bot over its gateway connection.
    pub fn inject(&self, event: EventEnvelope) -> Result<(), NotConnected> {
        let mut state = self.state();
        let Some((_, sender)) = &state.open else {
            return Err(NotConnected);
        };
        let (id, kind) = (event.delivery_id, event.event.type_name());
        sender.try_send(event).map_err(|_| NotConnected)?;
        state.replayed.insert(id, kind);
        Ok(())
    }

    /// Relay frames between the bot and the server until either side closes.
    async fn relay<B, S>(&self, bot: WebSocketStream<B>, server: WebSocketStream<S>)
    where
        B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let (mut to_bot, mut from_bot) = bot.split();
        let (mut to_server, mut from_server) = server.split();
        let (sender, mut injected) = mpsc::channel::<EventEnvelope>(16);
        let number = {
            let mut state = self.state();
            state.opened += 1;
            state.open = Some((state.opened, sender));
            state.opened
        };
        loop {
            tokio::select! {
                frame = from_server.next() => match frame {
                    // Each side answers its own pings.
                    Some(Ok(Frame::Ping(_) | Frame::Pong(_) | Frame::Frame(_))) => {}
                    Some(Ok(frame)) => {
                        let close = frame.is_close();
                        if to_bot.send(frame).await.is_err() || close {
                            break;
                        }
                    }
                    _ => {
                        let _ = to_bot.close().await;
                        break;
                    }
                },
                frame = from_bot.next() => match frame {
                    Some(Ok(Frame::Ping(_) | Frame::Pong(_) | Frame::Frame(_))) => {}
                    Some(Ok(Frame::Text(text))) if self.is_replayed_ack(text.as_str()) => {}
                    Some(Ok(frame)) => {
                        let close = frame.is_close();
                        if to_server.send(frame).await.is_err() || close {
                            break;
                        }
                    }
                    _ => {
                        let _ = to_server.close().await;
                        break;
                    }
                },
                Some(event) = injected.recv() => {
                    let frame = BotServerFrame::Event { event: Box::new(event) };
                    let Ok(text) = serde_json::to_string(&frame) else { continue };
                    if to_bot.send(Frame::text(text)).await.is_err() {
                        break;
                    }
                }
            }
        }
        let mut state = self.state();
        if state.open.as_ref().is_some_and(|(n, _)| *n == number) {
            state.open = None;
        }
    }

    /// Whether `text` is the bot's ack for a replayed event: kept here, and said.
    fn is_replayed_ack(&self, text: &str) -> bool {
        let Ok(BotClientFrame::Ack { delivery_id }) = BotClientFrame::decode(text) else {
            return false;
        };
        let Some(kind) = self.state().replayed.remove(&delivery_id) else {
            return false;
        };
        (self.out)(format!("[replay] the bot handled the {kind} event"));
        true
    }

    fn state(&self) -> std::sync::MutexGuard<'_, GatewayState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// A stand-in for the server: `/v1/bot/redirect` redirects, `/v1/bot/big` answers
    /// 17 MiB, anything else `200 seen`. Counts what reaches it.
    async fn upstream() -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let counter = Arc::clone(&counter);
                tokio::spawn(async move {
                    let service = service_fn(move |req: Request<Incoming>| {
                        counter.fetch_add(1, Ordering::SeqCst);
                        async move {
                            let mut answer = match req.uri().path() {
                                "/v1/bot/redirect" => {
                                    let mut a = plain(StatusCode::FOUND);
                                    a.headers_mut().insert(
                                        header::LOCATION,
                                        HeaderValue::from_static("https://elsewhere.example/"),
                                    );
                                    a
                                }
                                "/v1/bot/big" => Response::new(Full::new(Bytes::from(vec![
                                    b'x';
                                    MAX_ANSWER_BYTES
                                        + 1
                                ]))),
                                _ => Response::new(Full::new(Bytes::from_static(b"seen"))),
                            };
                            answer
                                .headers_mut()
                                .insert("x-upstream", HeaderValue::from_static("1"));
                            Ok::<_, Infallible>(answer)
                        }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        (url, hits)
    }

    async fn pass_through() -> (PassThrough, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let (url, hits) = upstream().await;
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let out: Output = Arc::new(move |l| sink.lock().unwrap().push(l));
        let replays = Replays::new(yapp_domain::UserId::new(), Arc::clone(&out));
        (
            PassThrough::start(url, replays, out).await.unwrap(),
            hits,
            lines,
        )
    }

    /// Send `request` as it is, and the status line of the answer.
    async fn raw(addr: SocketAddr, request: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        String::from_utf8_lossy(&answer)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned()
    }

    #[tokio::test]
    async fn a_redirect_is_passed_back_not_followed() {
        let (pass, hits, lines) = pass_through().await;
        let http = crate::app::dev::http_client(std::time::Duration::from_secs(5)).unwrap();
        let answer = http
            .get(pass.url().join("/v1/bot/redirect").unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 302);
        assert_eq!(answer.headers()["location"], "https://elsewhere.example/");
        assert_eq!(answer.headers()["x-upstream"], "1");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            ["[api] GET /v1/bot/:id 302"]
        );
    }

    #[tokio::test]
    async fn a_body_over_4_mib_is_refused_and_not_passed_on() {
        let (pass, hits, lines) = pass_through().await;
        let http = crate::app::dev::http_client(std::time::Duration::from_secs(5)).unwrap();
        let answer = http
            .post(pass.url().join("/v1/bot/me").unwrap())
            .body(vec![b'x'; MAX_BODY_BYTES + 1])
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 413);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            ["[api] POST /v1/bot/me 413 (too big to pass on)"]
        );
    }

    #[tokio::test]
    async fn an_answer_over_16_mib_is_not_passed_back() {
        let (pass, _, lines) = pass_through().await;
        let http = crate::app::dev::http_client(std::time::Duration::from_secs(10)).unwrap();
        let answer = http
            .get(pass.url().join("/v1/bot/big").unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 502);
        assert!(lines.lock().unwrap()[0].ends_with("502 (the server's answer is over 16 MiB)"));
    }

    #[tokio::test]
    async fn a_request_for_another_host_is_refused() {
        let (pass, hits, lines) = pass_through().await;
        let status = raw(
            pass.addr(),
            "GET /v1/bot/me HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(status.contains(" 403 "), "{status}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            ["[api] GET /v1/bot/me 403 (not addressed to 127.0.0.1)"]
        );
    }

    #[tokio::test]
    async fn a_path_climbing_out_is_refused() {
        let (pass, hits, _) = pass_through().await;
        let request = format!(
            "GET /v1/bot/%2e%2e/%2e%2e/admin HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            pass.addr()
        );
        let status = raw(pass.addr(), &request).await;
        assert!(status.contains(" 400 "), "{status}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_upstream_url_keeps_the_servers_own_path() {
        let plain = Url::parse("https://chat.example.org").unwrap();
        assert_eq!(
            upstream_url(&plain, "/v1/bot/me", None).unwrap().as_str(),
            "https://chat.example.org/v1/bot/me"
        );
        let under = Url::parse("https://example.org/yapp/").unwrap();
        assert_eq!(
            upstream_url(&under, "/v1/bot/channels/x/messages", Some("limit=5"))
                .unwrap()
                .as_str(),
            "https://example.org/yapp/v1/bot/channels/x/messages?limit=5"
        );
    }

    #[test]
    fn a_path_can_never_climb_out_of_the_servers_own() {
        let under = Url::parse("https://example.org/yapp/").unwrap();
        for path in [
            "/v1/bot/../../admin",
            "/v1/bot/%2e%2e/admin",
            "/v1/bot/%2E%2e/admin",
            "/v1/bot/.%2e/admin",
            "/v1/./bot/me",
            "/..",
        ] {
            assert_eq!(upstream_url(&under, path, None), None, "{path}");
        }
        assert!(upstream_url(&under, "/v1/bot/channels/a..b/messages", None).is_some());
    }

    #[test]
    fn only_requests_naming_this_address_are_taken() {
        let addr: SocketAddr = "127.0.0.1:50123".parse().unwrap();
        let host = |h: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_str(h).unwrap());
            addressed_here(&headers, addr)
        };
        assert!(host("127.0.0.1:50123"));
        assert!(host("localhost:50123"));
        assert!(host("LOCALHOST:50123"));
        assert!(!host("evil.example:50123"));
        assert!(!host("127.0.0.1:50124"));
        assert!(!host("127.0.0.1"));
        assert!(!addressed_here(&HeaderMap::new(), addr));
    }

    #[test]
    fn connection_headers_are_never_passed_on() {
        for name in [
            "connection",
            "host",
            "transfer-encoding",
            "upgrade",
            "content-length",
        ] {
            assert!(is_hop_by_hop(&HeaderName::from_static(name)), "{name}");
        }
        for name in ["authorization", "content-type", "user-agent", "retry-after"] {
            assert!(!is_hop_by_hop(&HeaderName::from_static(name)), "{name}");
        }
    }
}
