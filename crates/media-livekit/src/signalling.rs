//! The connection a call's signalling goes over, opened by us instead of by the SDK
//! (`livekit_net::set_ws_client`), for three things its own doesn't do:
//!
//! - **It's ready.** The SDK's reads every certificate authority of the system on each
//!   join, some 150 ms on the reference Mac, and as long again on the first in a run, for
//!   a client of web requests a call doesn't use (docs/benchmarks/voice.md, "Joining, from
//!   the click"). Ours keeps one TLS configuration.
//! - **It checks certificates as everything else YAPP sends does** (ADR-0006), with
//!   client-core's own configuration: the system's rules, names and roots. So does the web
//!   request with the pass by which the SDK asks why a connection was refused
//!   (`livekit_net::set_http_client`).
//! - **It can be opened ahead** ([`expect_call`]): on the click, beside asking YAPP's server
//!   for the seat. Such a connection carries nothing until the call's own request.
//!
//! Kept from the SDK's opener (livekit-net 0.2.0): the pass goes in the `Authorization`
//! header alone, the caller's time limit covers everything, every address of a name is tried
//! in turn, tungstenite's limits on a message's size, a refusal is told by its status, and
//! `ws://` is plain. Dropped: Nagle's delay, as these are short messages that each wait for
//! an answer. With a proxy named in the environment the SDK's own opener stays, as it knows
//! how to go through one.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use livekit_net::{
    Header, HttpClient, HttpMethod, HttpResponse, TransportError, WsClient, WsConnectResult,
    WsConnection,
};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::http::{HeaderMap, HeaderName, HeaderValue, Request};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async};
use url::{Host, Url};
use yapp_client_core::ClientError;

/// What the SDK's own opener looks for to go through a proxy.
const PROXIES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"];

/// How long a connection opened ahead waits for its call.
const KEPT: Duration = Duration::from_secs(5);

/// How long a call waits for one that isn't up yet before it opens another beside it, and
/// takes whichever comes first.
const HEAD_START: Duration = Duration::from_millis(200);

/// How long a web request of the SDK's may take, and how long its answer may be: a status and
/// a line of why.
const WEB_LIMIT: Duration = Duration::from_secs(10);
const WEB_MOST: usize = 256 * 1024;

type Line = MaybeTlsStream<TcpStream>;
type Socket = WebSocketStream<Line>;

/// Opens signalling connections. One for the whole process, as the SDK has it.
struct Signalling {
    tls: Arc<ClientConfig>,
    web: reqwest::Client,
    ahead: Mutex<Option<Ahead>>,
}

/// The process's own, made once. Making it may ask the system for its certificate
/// authorities, so it's done on a thread that may wait.
static OURS: Once = Once::new(ours);

/// Has ours made and handed to the SDK, if it isn't yet. May take a while.
pub(crate) fn make_ready() {
    OURS.get();
}

/// Past [`make_ready`].
pub(crate) async fn ready() {
    if OURS.made.get().is_none() {
        let _ = tokio::task::spawn_blocking(make_ready).await;
    }
}

/// A call to the media server at `url` has just been asked for: opens the connection it will
/// want, and sends nothing over it. `None`: no call comes, so one opened ahead is closed.
/// Returns at once.
pub(crate) fn expect_call(url: Option<&str>) {
    OURS.expect(url.and_then(|url| Origin::read(url).ok()));
}

/// Ours, handed to the SDK; `None` where the SDK's own stays.
fn ours() -> Option<Arc<Signalling>> {
    let proxy = |name| std::env::var_os(name).is_some_and(|proxy| !proxy.is_empty());
    if PROXIES.into_iter().any(proxy) {
        return None;
    }
    match Signalling::new(&more_roots()) {
        Ok(ours) => {
            let ours = Arc::new(ours);
            livekit_net::set_ws_client(ours.clone());
            livekit_net::set_http_client(ours.clone());
            Some(ours)
        }
        Err(e) => {
            // The SDK's checks certificates too, by the system's roots.
            tracing::warn!(error = %e, "no TLS of our own for calls; the SDK's stays");
            None
        }
    }
}

/// Signalling that is made when it's first wanted, by `make`.
struct Once {
    make: fn() -> Option<Arc<Signalling>>,
    made: OnceLock<Option<Arc<Signalling>>>,
    /// How many times it was said what to expect.
    said: Mutex<u64>,
}

impl Once {
    const fn new(make: fn() -> Option<Arc<Signalling>>) -> Once {
        Once {
            make,
            made: OnceLock::new(),
            said: Mutex::new(0),
        }
    }

    fn get(&self) -> Option<&Arc<Signalling>> {
        self.made.get_or_init(self.make).as_ref()
    }

    /// [`Signalling::expect`], once it's made: on another thread if it isn't yet, and then
    /// only if nothing else was said meanwhile.
    fn expect(&'static self, to: Option<Origin>) {
        let mut said = self.said();
        *said += 1;
        if let Some(made) = self.made.get() {
            if let Some(ours) = made {
                ours.expect(to);
            }
        } else if to.is_some() {
            let this = *said;
            tokio::task::spawn_blocking(move || {
                let ours = self.get();
                let said = self.said();
                if let Some(ours) = ours.filter(|_| *said == this) {
                    ours.expect(to);
                }
            });
        }
    }

    fn said(&self) -> MutexGuard<'_, u64> {
        self.said.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Certificate authorities (DER) trusted besides the system's.
#[cfg(feature = "testing")]
static MORE_ROOTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

/// Trusts `root` (DER) too, for a test's own media server. Before the first call.
#[cfg(feature = "testing")]
pub fn trust(root: Vec<u8>) {
    let mut roots = MORE_ROOTS.lock().unwrap_or_else(|p| p.into_inner());
    roots.push(root);
}

fn more_roots() -> Vec<Vec<u8>> {
    #[cfg(feature = "testing")]
    return MORE_ROOTS.lock().unwrap_or_else(|p| p.into_inner()).clone();
    #[cfg(not(feature = "testing"))]
    Vec::new()
}

/// A connection opened before its call asked for it. Dropping it closes it.
struct Ahead {
    to: Origin,
    since: Instant,
    line: JoinHandle<Result<Line, TransportError>>,
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.line.abort();
    }
}

/// Whom a connection is with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    tls: bool,
    host: String,
    port: u16,
}

impl Origin {
    fn read(url: &str) -> Result<Origin, TransportError> {
        let url = Url::parse(url).map_err(failed)?;
        let tls = match url.scheme() {
            "wss" | "https" => true,
            "ws" | "http" => false,
            _ => return Err(failed("an address that isn't a media server's")),
        };
        // Not `host_str`, which has an IPv6 address in brackets.
        let host = match url.host() {
            Some(Host::Domain(name)) => name.to_owned(),
            Some(Host::Ipv4(ip)) => ip.to_string(),
            Some(Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(failed("an address without a host")),
        };
        let port = url.port_or_known_default();
        let port = port.ok_or_else(|| failed("an address without a port"))?;
        Ok(Origin { tls, host, port })
    }

    /// Opens a connection, TLS and its checks included. Nothing of ours goes over it.
    async fn open(self, tls: Arc<ClientConfig>) -> Result<Line, TransportError> {
        let to = (self.host.as_str(), self.port);
        let line = TcpStream::connect(to).await.map_err(failed)?;
        line.set_nodelay(true).map_err(failed)?;
        if !self.tls {
            return Ok(MaybeTlsStream::Plain(line));
        }
        let name = ServerName::try_from(self.host).map_err(failed)?;
        let line = TlsConnector::from(tls).connect(name, line).await;
        Ok(MaybeTlsStream::Rustls(line.map_err(failed)?))
    }
}

fn failed(why: impl std::fmt::Display) -> TransportError {
    TransportError::Connection(why.to_string())
}

impl Signalling {
    /// Trusting `roots` (DER) besides the system's.
    fn new(roots: &[Vec<u8>]) -> Result<Signalling, ClientError> {
        let tls = yapp_client_core::tls_client_config(roots)?;
        // As client-core's own: a pass goes through no proxy and follows no redirect.
        let web = reqwest::Client::builder()
            .tls_backend_preconfigured(ClientConfig::clone(&tls))
            .timeout(WEB_LIMIT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ClientError::Tls(e.to_string()))?;
        Ok(Signalling {
            tls,
            web,
            ahead: Mutex::new(None),
        })
    }

    fn expect(self: &Arc<Self>, to: Option<Origin>) {
        let since = Instant::now();
        let ahead = to.map(|to| Ahead {
            to: to.clone(),
            since,
            line: yapp_client_core::spawning::spawn(to.open(self.tls.clone())),
        });
        let none = ahead.is_none();
        *self.lock() = ahead;
        if none {
            return;
        }
        let ours = self.clone();
        yapp_client_core::spawning::spawn(async move {
            sleep(KEPT).await;
            let mut ahead = ours.lock();
            if ahead.as_ref().is_some_and(|a| a.since == since) {
                *ahead = None;
            }
        });
    }

    /// The connection opened ahead to `to`, if there's one that comes up. One to anywhere
    /// else is closed.
    async fn opened(&self, to: &Origin) -> Option<Line> {
        let mut ahead = self.lock().take().filter(|ahead| ahead.to == *to)?;
        (&mut ahead.line).await.ok()?.ok()
    }

    /// A connection to `to`, and whether it was opened ahead. One opened ahead that hangs or
    /// fails costs [`HEAD_START`] at most.
    async fn line(&self, to: &Origin) -> Result<(Line, bool), TransportError> {
        let opened = self.opened(to);
        tokio::pin!(opened);
        if let Ok(opened) = timeout(HEAD_START, &mut opened).await {
            return match opened {
                Some(line) => Ok((line, true)),
                None => Ok((self.fresh(to).await?, false)),
            };
        }
        let fresh = self.fresh(to);
        tokio::pin!(fresh);
        tokio::select! {
            Some(line) = &mut opened => Ok((line, true)),
            line = &mut fresh => Ok((line?, false)),
        }
    }

    async fn fresh(&self, to: &Origin) -> Result<Line, TransportError> {
        to.clone().open(self.tls.clone()).await
    }

    async fn open(&self, url: &str, headers: &[Header]) -> Result<Socket, TransportError> {
        let to = Origin::read(url)?;
        let (line, ahead) = self.line(&to).await?;
        match client_async(request(url, headers)?, line).await {
            Ok((socket, _)) => return Ok(socket),
            // Closed meanwhile. A refusal is the server's answer, over any connection.
            Err(e) if ahead && !matches!(e, WsError::Http(_)) => {
                tracing::debug!("the connection opened ahead was gone");
            }
            Err(e) => return Err(refused(e)),
        }
        let line = self.fresh(&to).await?;
        let opened = client_async(request(url, headers)?, line).await;
        opened.map(|(socket, _)| socket).map_err(refused)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Ahead>> {
        self.ahead.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// `url` as the request that opens a WebSocket. `headers` carry the pass.
fn request(url: &str, headers: &[Header]) -> Result<Request<()>, TransportError> {
    let mut request = url.into_client_request().map_err(failed)?;
    request.headers_mut().extend(sensitive(headers)?);
    Ok(request)
}

/// `headers`, none of which writes its value out.
fn sensitive(headers: &[Header]) -> Result<HeaderMap, TransportError> {
    let read = |header: &Header| {
        let name: HeaderName = header.name.parse().map_err(failed)?;
        let mut value = HeaderValue::from_str(&header.value).map_err(failed)?;
        value.set_sensitive(true);
        Ok((name, value))
    };
    headers.iter().map(read).collect()
}

/// Why a WebSocket didn't open. The SDK goes by the status: a pass that's refused isn't
/// tried again.
fn refused(e: WsError) -> TransportError {
    match e {
        WsError::Http(answer) => TransportError::Http {
            status: answer.status().as_u16(),
        },
        e => failed(e),
    }
}

#[async_trait::async_trait]
impl WsClient for Signalling {
    async fn connect(
        &self,
        url: String,
        headers: Vec<Header>,
        timeout_ms: u64,
    ) -> Result<WsConnectResult, TransportError> {
        let limit = Duration::from_millis(timeout_ms);
        let socket = timeout(limit, self.open(&url, &headers)).await;
        let (writer, reader) = socket.map_err(|_| TransportError::Timeout)??.split();
        Ok(WsConnectResult {
            connection: Arc::new(Connection {
                writer: tokio::sync::Mutex::new(writer),
                reader: tokio::sync::Mutex::new(reader),
            }),
        })
    }
}

/// After a refusal the SDK asks `/rtc/validate` why, with the pass.
#[async_trait::async_trait]
impl HttpClient for Signalling {
    async fn request(
        &self,
        method: HttpMethod,
        url: String,
        headers: Vec<Header>,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse, TransportError> {
        let method = match method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
        };
        let mut request = self.web.request(method, url).headers(sensitive(&headers)?);
        if let Some(body) = body {
            request = request.body(body);
        }
        // Down to what was wrong, but not where: an address may have a query.
        let failed = |e: reqwest::Error| {
            let e = e.without_url();
            let whys = std::iter::successors(Some(&e as &dyn std::error::Error), |e| e.source());
            failed(whys.map(ToString::to_string).collect::<Vec<_>>().join(": "))
        };
        let mut answer = request.send().await.map_err(failed)?;
        let status = answer.status().as_u16();
        let said = |(name, value): (&HeaderName, &HeaderValue)| {
            let value = value.to_str().ok()?.to_owned();
            let name = name.to_string();
            Some(Header { name, value })
        };
        let headers = answer.headers().iter().filter_map(said).collect();
        let mut body = Vec::new();
        while let Some(more) = answer.chunk().await.map_err(failed)? {
            body.extend_from_slice(&more);
            if body.len() > WEB_MOST {
                return Err(TransportError::ResponseTooLarge { headers });
            }
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// An open signalling connection, read and written as the SDK's own is.
struct Connection {
    writer: tokio::sync::Mutex<SplitSink<Socket, Message>>,
    reader: tokio::sync::Mutex<SplitStream<Socket>>,
}

#[async_trait::async_trait]
impl WsConnection for Connection {
    async fn send(&self, frame: Vec<u8>) -> Result<(), TransportError> {
        let mut writer = self.writer.lock().await;
        let sent = writer.send(Message::Binary(frame.into())).await;
        sent.map_err(failed)
    }

    async fn recv(&self) -> Result<Option<Vec<u8>>, TransportError> {
        let mut reader = self.reader.lock().await;
        loop {
            match reader.next().await {
                Some(Ok(Message::Binary(frame))) => return Ok(Some(frame.to_vec())),
                Some(Ok(Message::Ping(said))) => {
                    let _ = self.writer.lock().await.send(Message::Pong(said)).await;
                }
                Some(Ok(Message::Pong(_) | Message::Frame(_) | Message::Text(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Ok(None),
                Some(Err(e)) if is_end(&e) => return Ok(None),
                Some(Err(e)) => return Err(failed(e)),
            }
        }
    }

    async fn close(&self) {
        let _ = self.writer.lock().await.close().await;
    }
}

/// Whether the other side just went, without the goodbyes of a WebSocket or of TLS.
fn is_end(e: &WsError) -> bool {
    match e {
        WsError::ConnectionClosed | WsError::AlreadyClosed => true,
        WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => true,
        WsError::Io(e) => e.kind() == std::io::ErrorKind::UnexpectedEof,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
