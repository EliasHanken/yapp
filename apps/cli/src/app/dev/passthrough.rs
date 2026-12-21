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

use std::collections::HashMap;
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
use super::{Output, route};

/// The largest request body passed on. The bot API's own limits are far smaller.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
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
    if is_websocket(req.headers()) {
        return Ok(gateway(&shared, req, &log).await);
    }
    let query = req.uri().query().map(str::to_owned);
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

    let url = upstream_url(&shared.upstream, &path, query.as_deref());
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
    let body = match answer.bytes().await {
        Ok(body) => body,
        Err(_) => {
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

/// `upstream` with `path` under its own path, and `query`.
fn upstream_url(upstream: &Url, path: &str, query: Option<&str>) -> Url {
    let mut url = upstream.clone();
    let base = upstream.path().trim_end_matches('/');
    url.set_path(&format!("{base}{path}"));
    url.set_query(query);
    url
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
    log: &impl Fn(u16, Option<&str>, &str),
) -> Answer {
    let Some(key) = req.headers().get(header::SEC_WEBSOCKET_KEY).cloned() else {
        log(400, None, "not a WebSocket opening");
        return plain(StatusCode::BAD_REQUEST);
    };
    let mut url = upstream_url(&shared.upstream, req.uri().path(), req.uri().query());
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
    replayed: HashMap<DeliveryId, &'static str>,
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
    use super::*;

    #[test]
    fn the_upstream_url_keeps_the_servers_own_path() {
        let plain = Url::parse("https://chat.example.org").unwrap();
        assert_eq!(
            upstream_url(&plain, "/v1/bot/me", None).as_str(),
            "https://chat.example.org/v1/bot/me"
        );
        let under = Url::parse("https://example.org/yapp/").unwrap();
        assert_eq!(
            upstream_url(&under, "/v1/bot/channels/x/messages", Some("limit=5")).as_str(),
            "https://example.org/yapp/v1/bot/channels/x/messages?limit=5"
        );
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
