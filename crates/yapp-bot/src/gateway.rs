//! The bot gateway client (ADR-0016 section 6): a WebSocket the bot opens to the server,
//! so a bot on a laptop gets its events without a public address.
//!
//! - **In.** Open `/v1/bot/gateway` with the token in the `Authorization: Bearer` header
//!   (never in a frame), and wait for the server's `ready`. A token the server refuses
//!   (`401`, or `403` once it stopped working) ends [`run`].
//! - **Events.** Each `event` is dispatched on its own task (the server sends the next
//!   in the same lane only after the ack, so lanes stay in order while an interaction
//!   never waits behind a slow message handler), and acked once its handler succeeded.
//!   A handler that fails isn't acked: the server tries again after its ack timeout.
//! - **Resume.** The server keeps every event it hasn't had acked and sends it again, the
//!   same `delivery_id`, on the next connection. The bot remembers the ids it handled
//!   ([`crate::dedup`], across reconnects), so an event whose ack was lost in a drop is
//!   acked again without running its handler twice, and the stream carries on from the
//!   first event the bot hasn't handled.
//! - **Reconnect.** A dropped connection, a server restart or a missed `ready` reconnects
//!   after a backoff that doubles from [`Options::min_backoff`] to
//!   [`Options::max_backoff`], with jitter so many bots don't return at once; it starts
//!   over after a connection that lasted a minute.
//! - **Silence.** A connection can die without a word: the computer slept, or a router
//!   forgot it. So the bot pings every [`Options::ping_every`], which the server answers,
//!   and reconnects once nothing came for [`Options::silent_for`].
//! - **Live lines.** `panel.watching` says that somebody looks at a live sheet of the bot's, or
//!   nobody any more ([`crate::panel::live`]). It's no event and isn't acked: a new connection
//!   hears of every sheet somebody looks at.
//! - **Voice rooms.** So are `voice.room` and `voice.ended`, for a bot that plays sound in one
//!   ([`crate::voice`]).
//! - **Out.** A refused or revoked token, or another connection taking over, ends
//!   [`run`] with an error: reconnecting wouldn't help, and two copies of a bot would
//!   take turns throwing each other out.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use yapp_domain::DeliveryId;
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame, close};
use yapp_protocol::events::EventEnvelope;

use crate::api::Client;
use crate::bot::Bot;
use crate::error::{Error, Result};
use crate::voice::VoiceNews;

/// How the gateway client waits.
#[derive(Debug, Clone)]
pub struct Options {
    /// The first wait before reconnecting.
    pub min_backoff: Duration,
    /// The longest wait before reconnecting.
    pub max_backoff: Duration,
    /// How long to wait for `ready` once connected.
    pub ready_timeout: Duration,
    /// How often to ask the server for a sign of life.
    pub ping_every: Duration,
    /// How long nothing may come before the connection counts as lost: longer than
    /// [`Self::ping_every`]. Connecting may take as long.
    pub silent_for: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            min_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            ready_timeout: Duration::from_secs(10),
            ping_every: Duration::from_secs(30),
            silent_for: Duration::from_secs(60),
        }
    }
}

/// How one connection ended.
enum End {
    /// Try again: the connection dropped, or never got going. `ready` says whether it
    /// got as far as `ready`.
    Retry { ready: bool, why: String },
    /// Stop: reconnecting can't help.
    Fatal(Error),
}

/// Run `bot` on the gateway, and keep its panels, until its token stops working or another
/// connection takes over.
pub async fn run(bot: Arc<Bot>, options: Options) -> Result<()> {
    tokio::select! {
        ended = stay_connected(&bot, &options) => ended,
        never = bot.keep_panels() => match never {},
        never = bot.keep_live_lines() => match never {},
    }
}

/// A connection that ends sooner is no sign that the next one holds.
const LASTED: Duration = Duration::from_secs(60);

async fn stay_connected(bot: &Arc<Bot>, options: &Options) -> Result<()> {
    let mut backoff = Backoff::new(options.min_backoff, options.max_backoff);
    loop {
        let began = tokio::time::Instant::now();
        match connection(bot, options).await {
            End::Fatal(e) => return Err(e),
            End::Retry { ready, why } => {
                if ready && began.elapsed() >= LASTED {
                    backoff.reset();
                }
                let wait = backoff.next_wait();
                tracing::info!(
                    why,
                    wait_ms = wait.as_millis() as u64,
                    "gateway: reconnecting"
                );
                tokio::time::sleep(wait).await;
            }
        }
    }
}

/// One connection, from connecting until it ends.
async fn connection(bot: &Arc<Bot>, options: &Options) -> End {
    let request = match opening_request(bot.client(), bot.client().gateway_url()) {
        Ok(r) => r,
        Err(e) => return End::Fatal(e),
    };
    let connector = tokio_tungstenite::Connector::Rustls(bot.client().tls());
    let connecting =
        tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector));
    let (mut sink, mut stream) = match timeout(options.silent_for, connecting).await {
        Ok(Ok((ws, _))) => ws.split(),
        Ok(Err(WsError::Http(answer))) => return refused(answer.status().as_u16()),
        // Never the request itself: it holds the token.
        Ok(Err(e)) => return retry(false, format!("can't connect: {e}")),
        Err(_) => return retry(false, "can't connect: no answer in time".into()),
    };
    match timeout(options.ready_timeout, ready(&mut stream)).await {
        Ok(Ok(())) => bot.connected(),
        Ok(Err(end)) => return end,
        Err(_) => return retry(false, "no ready in time".into()),
    }

    let (acks, mut to_ack) = mpsc::unbounded_channel::<DeliveryId>();
    let mut ping = interval_at(Instant::now() + options.ping_every, options.ping_every);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            () = sleep_until(heard + options.silent_for) => {
                return retry(true, "nothing came for too long".into());
            }
            _ = ping.tick() => {
                if let Err(e) = sink.send(Frame::Ping(Default::default())).await {
                    return retry(true, format!("can't ping: {e}"));
                }
            }
            frame = stream.next() => {
                // Whatever it is, the server is there.
                heard = Instant::now();
                if let Some(end) = took(bot, frame, &acks) {
                    return end;
                }
            }
            Some(id) = to_ack.recv() => {
                let ack = BotClientFrame::Ack { delivery_id: id };
                if let Err(e) = sink.send(Frame::text(to_json(&ack))).await {
                    return retry(true, format!("can't ack: {e}"));
                }
            }
        }
    }
}

/// Take what came from the server. If the connection is over with it, how.
fn took(
    bot: &Arc<Bot>,
    frame: Option<std::result::Result<Frame, WsError>>,
    acks: &mpsc::UnboundedSender<DeliveryId>,
) -> Option<End> {
    match frame {
        Some(Ok(Frame::Text(text))) => match serde_json::from_str::<BotServerFrame>(&text) {
            Ok(BotServerFrame::Event { event }) => {
                // Detached on purpose: a handler may outlive this connection; its ack is then
                // dropped, and the event comes again on the next one.
                tokio::spawn(handle(Arc::clone(bot), *event, acks.clone()));
            }
            Ok(BotServerFrame::Watching {
                channel_id,
                panel_id,
                sheet,
                on,
            }) => bot.looked_at(channel_id, &panel_id, &sheet, on),
            Ok(BotServerFrame::Ready { .. }) => {}
            Ok(BotServerFrame::VoiceRoom {
                channel_id: channel,
                allowed,
                anyone,
                listened,
                everyone,
            }) => bot.heard(VoiceNews::Room {
                channel,
                allowed,
                anyone,
                listened,
                everyone,
            }),
            Ok(BotServerFrame::VoiceEnded {
                channel_id: channel,
                why,
            }) => bot.heard(VoiceNews::Ended { channel, why }),
            // A frame a newer server sends: skip it.
            Ok(BotServerFrame::Unknown) => {
                tracing::debug!("gateway: skipped a frame it doesn't know");
            }
            Err(e) => tracing::warn!(error = %e, "gateway: skipped a frame it can't read"),
        },
        Some(Ok(Frame::Close(frame))) => return Some(closed(frame, true)),
        Some(Ok(_)) => {}
        Some(Err(e)) => return Some(retry(true, format!("connection lost: {e}"))),
        None => return Some(retry(true, "connection closed".into())),
    }
    None
}

/// The request that opens a WebSocket at `url`, the token in its `Authorization` header.
pub(crate) fn opening_request(
    client: &Client,
    url: url::Url,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|e| Error::Config(format!("the server's address can't be used: {e}")))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", client.token().expose()))
        .map_err(|_| Error::Config("the token can't go in a header".into()))?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, bearer);
    Ok(request)
}

/// What the server's refusal to open the gateway means for us.
fn refused(status: u16) -> End {
    match status {
        401 => End::Fatal(Error::TokenRefused("unknown token")),
        403 => End::Fatal(Error::TokenRefused(REVOKED)),
        other => retry(false, format!("the server answered {other}")),
    }
}

/// Why a token stopped working.
const REVOKED: &str =
    "the installation was disabled or removed, its token rotated, or the app switched off";

/// Read until `ready`.
async fn ready<S>(stream: &mut S) -> std::result::Result<(), End>
where
    S: futures_util::Stream<
            Item = std::result::Result<Frame, tokio_tungstenite::tungstenite::Error>,
        > + Unpin,
{
    loop {
        match stream.next().await {
            Some(Ok(Frame::Text(text))) => {
                if let Ok(BotServerFrame::Ready {
                    installation_id, ..
                }) = serde_json::from_str(&text)
                {
                    tracing::info!(installation = %installation_id, "gateway: ready");
                    return Ok(());
                }
            }
            Some(Ok(Frame::Close(frame))) => return Err(closed(frame, false)),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(retry(false, format!("connection lost: {e}"))),
            None => return Err(retry(false, "connection closed".into())),
        }
    }
}

/// Dispatch one event; ack it once its handler succeeded.
async fn handle(bot: Arc<Bot>, event: EventEnvelope, acks: mpsc::UnboundedSender<DeliveryId>) {
    let (id, kind) = (event.delivery_id, event.event.type_name());
    match bot.dispatch(event).await {
        // The connection may be gone by now; then the event comes again on the next one.
        Ok(_) => drop(acks.send(id)),
        Err(e) => tracing::warn!(delivery = %id, kind, error = %e, "a handler failed"),
    }
}

/// What the server's close code means for us.
fn closed(frame: Option<CloseFrame>, ready: bool) -> End {
    let code = frame.as_ref().map(|f| u16::from(f.code));
    match code {
        Some(close::REVOKED) => End::Fatal(Error::TokenRefused(REVOKED)),
        Some(close::REPLACED) => End::Fatal(Error::Replaced),
        Some(close::BAD_FRAME) => End::Fatal(Error::Decode(
            "the server refused a frame this SDK sent".into(),
        )),
        _ => retry(ready, format!("closed by the server ({code:?})")),
    }
}

fn retry(ready: bool, why: String) -> End {
    End::Retry { ready, why }
}

fn to_json(frame: &BotClientFrame) -> String {
    serde_json::to_string(frame).unwrap_or_else(|_| unreachable!("frames always serialize"))
}

/// Waits that double from `min` to `max`, each somewhere in its upper half.
#[derive(Debug)]
pub(crate) struct Backoff {
    min: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    pub(crate) fn new(min: Duration, max: Duration) -> Backoff {
        Backoff {
            min,
            max: max.max(min),
            next: min,
        }
    }

    pub(crate) fn next_wait(&mut self) -> Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(self.max);
        wait.mul_f64(0.5 + fastrand::f64() / 2.0)
    }

    pub(crate) fn reset(&mut self) {
        self.next = self.min;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backoff_doubles_up_to_its_cap_and_starts_over() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(5));
        let waits: Vec<Duration> = (0..5).map(|_| b.next_wait()).collect();
        let caps = [1, 2, 4, 5, 5].map(Duration::from_secs);
        for (wait, cap) in waits.iter().zip(caps) {
            assert!(*wait <= cap && *wait >= cap / 2, "{wait:?} vs {cap:?}");
        }
        b.reset();
        assert!(b.next_wait() <= Duration::from_secs(1));
    }

    #[test]
    fn some_closes_end_the_bot_and_others_reconnect() {
        let frame = |code: u16| {
            Some(CloseFrame {
                code: code.into(),
                reason: "".into(),
            })
        };
        assert!(matches!(
            closed(frame(close::REVOKED), true),
            End::Fatal(Error::TokenRefused(_))
        ));
        assert!(matches!(
            closed(frame(close::REPLACED), true),
            End::Fatal(Error::Replaced)
        ));
        assert!(matches!(
            closed(frame(close::SERVER_RESTART), true),
            End::Retry { ready: true, .. }
        ));
        assert!(matches!(
            closed(None, false),
            End::Retry { ready: false, .. }
        ));
    }
}
