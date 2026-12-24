//! The connection a call's signalling goes over, opened by us instead of by the SDK
//! (`livekit_net::set_ws_client`), for three things its own doesn't do:
//!
//! - **It's ready.** The SDK's reads every certificate authority of the system on each
//!   join, some 150 ms on the reference Mac, and as long again on the first in a run, for
//!   a client of web requests a call doesn't use (docs/benchmarks/voice.md, "Joining, from
//!   the click"). Ours keeps one TLS configuration.
//! - **It checks certificates as everything else YAPP sends does** (ADR-0006), with
//!   client-core's own configuration: the system's rules, names and roots.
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
use livekit_net::{Header, TransportError, WsClient, WsConnectResult, WsConnection};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Request};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async};
use url::{Host, Url};

/// What the SDK's own opener looks for to go through a proxy.
const PROXIES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"];

/// How long a connection opened ahead waits for its call.
const KEPT: Duration = Duration::from_secs(5);

/// How long a call waits for one that isn't up yet before it opens another beside it, and
/// takes whichever comes first.
const HEAD_START: Duration = Duration::from_millis(200);

type Line = MaybeTlsStream<TcpStream>;
type Socket = WebSocketStream<Line>;

/// Opens signalling connections. One for the whole process, as the SDK has it.
pub(crate) struct Signalling {
    tls: Arc<ClientConfig>,
    ahead: Mutex<Option<Ahead>>,
}

/// Ours, handed to the SDK the first time it's asked for; `None` where the SDK's own stays.
pub(crate) fn ours() -> Option<&'static Arc<Signalling>> {
    static OURS: OnceLock<Option<Arc<Signalling>>> = OnceLock::new();
    let ours = OURS.get_or_init(|| {
        let proxy = |name| std::env::var_os(name).is_some_and(|proxy| !proxy.is_empty());
        if PROXIES.into_iter().any(proxy) {
            return None;
        }
        match yapp_client_core::tls_client_config(&more_roots()) {
            Ok(tls) => {
                let ours = Arc::new(Signalling::new(tls));
                livekit_net::set_ws_client(ours.clone());
                Some(ours)
            }
            Err(e) => {
                // The SDK's checks certificates too, by the system's roots.
                tracing::warn!(error = %e, "no TLS of our own for calls; the SDK's stays");
                None
            }
        }
    });
    ours.as_ref()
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

/// A call to the media server at `url` has just been asked for: opens the connection it will
/// want, and sends nothing over it. `None`: no call comes, so one opened ahead is closed.
pub(crate) fn expect_call(url: Option<&str>) {
    if let Some(ours) = ours() {
        ours.expect(url.and_then(|url| Origin::read(url).ok()));
    }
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
    fn new(tls: Arc<ClientConfig>) -> Signalling {
        Signalling {
            tls,
            ahead: Mutex::new(None),
        }
    }

    fn expect(self: &Arc<Self>, to: Option<Origin>) {
        let since = Instant::now();
        *self.lock() = to.map(|to| Ahead {
            to: to.clone(),
            since,
            line: tokio::spawn(to.open(self.tls.clone())),
        });
        let ours = self.clone();
        tokio::spawn(async move {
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
    for header in headers {
        let name: HeaderName = header.name.parse().map_err(failed)?;
        let mut value = HeaderValue::from_str(&header.value).map_err(failed)?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    Ok(request)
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
