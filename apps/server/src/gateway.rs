//! WebSocket gateway (ADR-0004, ADR-0007): hello → auth → ready → resume → live pump.

use std::collections::HashMap;
use std::time::Instant;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, Seq};
use yapp_protocol::gateway::{ClientFrame, Hello, MAX_FRAME_BYTES, Ready, ServerFrame, close};
use yapp_protocol::version;

use crate::app::AppState;
use crate::auth::{self, AuthedSession};
use crate::authz;
use crate::hub::{KillReason, KillSwitch};
use crate::messaging::{self, MAX_PAGE, Page};

pub async fn upgrade(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let mut socket = socket;
            if let Err(code) = run(&mut socket, &state).await {
                close_with(&mut socket, code).await;
            }
        })
}

async fn close_with(socket: &mut WebSocket, code: u16) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from_static(""),
        })))
        .await;
}

async fn send_frame(socket: &mut WebSocket, frame: &ServerFrame) -> Result<(), ()> {
    let text = serde_json::to_string(frame).map_err(|_| ())?;
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| ())
}

/// Receive and validate `hello`, or return the close code to use.
async fn receive_hello(socket: &mut WebSocket, state: &AppState) -> Result<Hello, u16> {
    let msg = tokio::time::timeout(state.config.hello_timeout, socket.recv())
        .await
        .map_err(|_| close::HELLO_TIMEOUT)?;
    match msg {
        Some(Ok(Message::Text(text))) => match ClientFrame::decode(&text) {
            Ok(ClientFrame::Hello(h)) => Ok(h),
            Err(_) => Err(close::BAD_FRAME),
        },
        Some(Ok(_)) => Err(close::BAD_FRAME),
        _ => Err(close::BAD_FRAME),
    }
}

async fn run(socket: &mut WebSocket, state: &AppState) -> Result<(), u16> {
    let hello = receive_hello(socket, state).await?;
    let protocol = version::negotiate(hello.protocol).ok_or(close::UNSUPPORTED_PROTOCOL)?;
    let session: AuthedSession = auth::authenticate(&state.pool, &hello.token)
        .await
        .map_err(|_| close::AUTH_FAILED)?;
    let ready = ServerFrame::Ready(Ready {
        protocol,
        features: version::intersect_features(&hello.features),
        user: session.user.clone(),
        session_expires_at: session.expires_at,
    });
    send_frame(socket, &ready)
        .await
        .map_err(|_| close::BAD_FRAME)?;

    let readable: HashMap<ChannelId, Seq> = authz::readable_channels(&state.pool, session.user.id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "readable_channels failed");
            close::SERVER_RESTART
        })?
        .into_iter()
        .collect();
    let channels: Vec<ChannelId> = readable.keys().copied().collect();

    // Register before replay so nothing published meanwhile is missed; clients dedupe.
    let hub = &state.hub;
    let conn = hub.next_conn_id();
    let (tx, rx) = mpsc::channel(hub.queue_capacity());
    let kill = KillSwitch::new();
    hub.register(
        conn,
        session.user.id,
        session.session_id,
        &channels,
        tx,
        kill.clone(),
    );
    let result = async {
        resume(socket, state, &session, &hello, &readable).await?;
        pump(socket, state, rx, &kill, session.expires_at).await
    }
    .await;
    hub.unregister(conn);
    result
}

async fn resume(
    socket: &mut WebSocket,
    state: &AppState,
    session: &AuthedSession,
    hello: &Hello,
    readable: &HashMap<ChannelId, Seq>,
) -> Result<(), u16> {
    for (channel, cursor) in &hello.resume {
        let Some(latest) = readable.get(channel).copied() else {
            send_frame(
                socket,
                &ServerFrame::ChannelUnavailable {
                    channel_id: *channel,
                },
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
            continue;
        };
        let behind = latest.get() - cursor.get();
        if behind < 0 || behind > state.config.replay_reset_threshold {
            send_frame(
                socket,
                &ServerFrame::ChannelReset {
                    channel_id: *channel,
                    latest_seq: latest,
                },
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
            continue;
        }
        let mut after = *cursor;
        loop {
            let (page, more) = messaging::history(
                &state.pool,
                session.user.id,
                *channel,
                Page::After(after),
                MAX_PAGE,
            )
            .await
            .map_err(|_| close::SERVER_RESTART)?;
            for message in page {
                after = message.seq;
                send_frame(socket, &ServerFrame::MessageCreated { message })
                    .await
                    .map_err(|_| close::BAD_FRAME)?;
            }
            if !more {
                break;
            }
        }
    }
    Ok(())
}

async fn pump(
    socket: &mut WebSocket,
    state: &AppState,
    mut rx: mpsc::Receiver<Utf8Bytes>,
    kill: &KillSwitch,
    expires_at: time::OffsetDateTime,
) -> Result<(), u16> {
    // Close when the session expires; the client must re-authenticate.
    let remaining = (expires_at - time::OffsetDateTime::now_utc()).max(time::Duration::ZERO);
    let expiry = tokio::time::sleep(std::time::Duration::try_from(remaining).unwrap_or_default());
    tokio::pin!(expiry);
    let mut ping = tokio::time::interval(state.config.ping_interval);
    ping.tick().await;
    let mut last_seen = Instant::now();
    loop {
        tokio::select! {
            biased;
            reason = kill.killed() => {
                return Err(match reason {
                    KillReason::SlowConsumer => {
                        let _ = send_frame(socket, &ServerFrame::ResyncRequired {}).await;
                        close::RESYNC_REQUIRED
                    }
                    KillReason::SessionRevoked => close::SESSION_REVOKED,
                });
            }
            () = state.shutdown.cancelled() => return Err(close::SERVER_RESTART),
            () = &mut expiry => return Err(close::SESSION_REVOKED),
            frame = rx.recv() => match frame {
                Some(text) => {
                    if socket.send(Message::Text(text)).await.is_err() {
                        return Ok(());
                    }
                }
                None => return Ok(()),
            },
            msg = socket.recv() => match msg {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return Ok(()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => last_seen = Instant::now(),
                // Clients send nothing after hello in protocol v1.
                Some(Ok(Message::Text(_) | Message::Binary(_))) => return Err(close::BAD_FRAME),
            },
            _ = ping.tick() => {
                if last_seen.elapsed() > state.config.idle_timeout {
                    return Ok(());
                }
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}
