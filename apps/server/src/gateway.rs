//! WebSocket gateway (ADR-0004, ADR-0007): hello → auth → ready → resume → live pump.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, Seq, UserId};
use yapp_protocol::gateway::{ClientFrame, Hello, MAX_FRAME_BYTES, Ready, ServerFrame, close};
use yapp_protocol::version;

use crate::app::AppState;
use crate::auth::{self, AuthedSession};
use crate::authz;
use crate::error::AppError;
use crate::hub::{Audience, KillReason, KillSwitch, Registration};
use crate::messaging::{self, MAX_PAGE, Page};
use crate::presence;
use crate::voice;

pub async fn upgrade(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _alive = TaskGauge::enter(&state.gateway_tasks);
            let mut socket = socket;
            if let Err(code) = run(&mut socket, &state).await {
                close_with(&mut socket, code, state.config.send_timeout).await;
            }
        })
}

/// Counts a live gateway task for as long as it is held.
struct TaskGauge(std::sync::Arc<AtomicUsize>);

impl TaskGauge {
    fn enter(counter: &std::sync::Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter.clone())
    }
}

impl Drop for TaskGauge {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Best effort: a client that stopped reading never gets the close frame, and is
/// dropped when the write times out.
pub(crate) async fn close_with(socket: &mut WebSocket, code: u16, limit: Duration) {
    let frame = Message::Close(Some(CloseFrame {
        code,
        reason: Utf8Bytes::from_static(""),
    }));
    let _ = tokio::time::timeout(limit, socket.send(frame)).await;
}

/// Every gateway write is bounded so a client that stops reading cannot pin a task.
pub(crate) async fn send_bounded(
    socket: &mut WebSocket,
    msg: Message,
    limit: Duration,
) -> Result<(), ()> {
    match tokio::time::timeout(limit, socket.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}

async fn send_frame(
    socket: &mut WebSocket,
    frame: &ServerFrame,
    limit: Duration,
) -> Result<(), ()> {
    let text = serde_json::to_string(frame).map_err(|_| ())?;
    send_bounded(socket, Message::Text(text.into()), limit).await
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
        .map_err(|e| match e {
            AppError::Unauthorized => close::AUTH_FAILED,
            // A valid token must not look invalid because the database hiccupped: the
            // client treats AUTH_FAILED as "log in again" and stops retrying.
            other => {
                tracing::error!(error = %other, "gateway authentication failed");
                close::SERVER_RESTART
            }
        })?;
    let channels_as_of = std::time::Instant::now();
    let readable: HashMap<ChannelId, Seq> = authz::readable_channels(&state.pool, session.user.id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "readable_channels failed");
            close::SERVER_RESTART
        })?
        .into_iter()
        .collect();
    let channels: Vec<ChannelId> = readable.keys().copied().collect();
    let mut features = version::intersect_features(&hello.features);
    // Listed only when the operator switched MCP on (`--mcp`).
    if !state.config.mcp {
        features.retain(|f| f != version::MCP);
    }
    let wants_presence = features.iter().any(|f| f == version::PRESENCE);
    let wants_voice = features.iter().any(|f| f == version::VOICE);
    let wants_typing = features.iter().any(|f| f == version::TYPING);
    let wants_directory = features.iter().any(|f| f == version::DIRECTORY);
    let wants_calls = features.iter().any(|f| f == version::CALLS);
    let wants_threads = features.iter().any(|f| f == version::THREADS);
    let wants_thread_follows = features.iter().any(|f| f == version::THREADS_FOLLOW);
    let wants_forums = features.iter().any(|f| f == version::FORUM);
    let wants_moderation = features.iter().any(|f| f == version::MODERATION);
    let wants_reminders = features.iter().any(|f| f == version::REMINDERS);
    let wants_account = features.iter().any(|f| f == version::ACCOUNT);
    let wants_profile_extras = features.iter().any(|f| f == version::PROFILE_EXTRAS);
    let wants_dm_requests = features.iter().any(|f| f == version::DM_REQUESTS);
    let wants_voice_pings = features.iter().any(|f| f == version::VOICE_PING);
    let wants_friends = features.iter().any(|f| f == version::FRIENDS);
    let wants_direct_calls = features.iter().any(|f| f == version::CALLS_DIRECT);
    let user = session.user.id;
    let (chosen, chosen_rev) = presence::chosen(&state.pool, user)
        .await
        .map_err(presence_failed)?;
    // After `channels_as_of`: a block or unblock since then is applied on top by the hub.
    let blocks = crate::blocks::both_ways(&state.pool, user)
        .await
        .map_err(presence_failed)?;

    // Register before replay so nothing published meanwhile is missed; clients dedupe.
    let hub = &state.hub;
    let conn = hub.next_conn_id();
    let (tx, rx) = mpsc::channel(hub.queue_capacity());
    let kill = KillSwitch::new();
    hub.register(Registration {
        conn,
        user: session.user.id,
        session: session.session_id,
        channels,
        channels_as_of,
        tx,
        kill: kill.clone(),
        chosen,
        presence_rev: chosen_rev,
        blocks,
        wants_presence,
        wants_voice,
        wants_typing,
        wants_directory,
        wants_calls,
        wants_threads,
        wants_thread_follows,
        wants_forums,
        wants_moderation,
        wants_reminders,
        wants_account,
        wants_profile_extras,
        wants_dm_requests,
        wants_voice_pings,
        wants_friends,
        wants_direct_calls,
    });
    let result = async {
        // Read the choice again now that a change would reach this connection: one made
        // while connecting must not be lost (the hub keeps the newer of the two).
        let (chosen, chosen_rev) = presence::chosen(&state.pool, user)
            .await
            .map_err(presence_failed)?;
        hub.set_presence(user, chosen.clone(), chosen_rev);
        let watchers = presence::watchers_of(&state.pool, user)
            .await
            .map_err(presence_failed)?;
        hub.announce_presence(user, &watchers);
        // Ready only after registering: from here on any access change resyncs this
        // connection, and anything changed before is in what the client fetches on Ready.
        let ready = ServerFrame::Ready(Ready {
            protocol,
            features,
            user: session.user.clone(),
            session_expires_at: session.expires_at,
            presence: chosen.presence,
            max_attachment_bytes: Some(state.config.max_attachment_bytes),
            public_origin: state.config.public_origin.clone(),
            server_version: Some(crate::version::text()),
        });
        send_frame(socket, &ready, state.config.send_timeout)
            .await
            .map_err(|_| close::BAD_FRAME)?;
        resume(socket, state, &session, &hello, &readable, wants_threads).await?;
        if wants_presence {
            // After resume, so it's fresh; changes since registering are queued behind it.
            // The hub leaves out anyone blocked since `watchers` was read.
            let statuses = hub.statuses(user, &watchers, wants_profile_extras);
            send_frame(
                socket,
                &ServerFrame::PresenceSnapshot { statuses },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
        }
        if wants_moderation {
            // Like presence: counted after registering, so changes since are queued
            // behind it. Only a badge: a failure leaves it to the next change.
            match crate::reports::counts_on_connect(&state.pool, user).await {
                Ok(frames) => {
                    for frame in &frames {
                        send_frame(socket, frame, state.config.send_timeout)
                            .await
                            .map_err(|_| close::BAD_FRAME)?;
                    }
                }
                Err(e) => tracing::warn!(error = %e, "counting open reports failed"),
            }
        }
        // A connection killed while resuming (its access changed) gets no snapshot of
        // channels it may no longer read; it reconnects and gets a fresh one.
        if wants_voice && !kill.is_killed() {
            // Like presence: fresh, with changes since registering queued behind it.
            let channels: Vec<ChannelId> = readable.keys().copied().collect();
            let states = hub.voice_states(&channels);
            send_frame(
                socket,
                &ServerFrame::VoiceSnapshot { states },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
            let channel_id = hub.voice_seat_here(user, session.session_id);
            send_frame(
                socket,
                &ServerFrame::VoiceSeat { channel_id },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
        }
        if wants_calls && !kill.is_killed() {
            // Rings decided from here on are queued behind it.
            let rings = hub.rings_of(user);
            send_frame(
                socket,
                &ServerFrame::CallRings { rings },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
        }
        pump(socket, state, rx, &kill, session.expires_at).await
    }
    .await;
    hub.unregister(conn);
    voice::device_gone(state, user, session.session_id);
    // If that was the last device, tell whoever shares something with them now (not at
    // connect time: someone removed meanwhile must not hear it). The hub records the
    // change even if no one can be told.
    let watchers = presence::watchers_of(&state.pool, user)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading watchers at disconnect failed");
            crate::hub::Watchers::now(Vec::new())
        });
    hub.announce_presence(user, &watchers);
    result
}

fn presence_failed(e: AppError) -> u16 {
    tracing::error!(error = %e, "reading presence failed");
    close::SERVER_RESTART
}

async fn resume(
    socket: &mut WebSocket,
    state: &AppState,
    session: &AuthedSession,
    hello: &Hello,
    readable: &HashMap<ChannelId, Seq>,
    wants_threads: bool,
) -> Result<(), u16> {
    // Channels sent `channel.reset`: their newest page brings the summaries in it, and
    // the rest come when their thread is opened, so none are replayed one by one.
    let mut reset = HashSet::new();
    for (channel, cursor) in &hello.resume {
        let Some(latest) = readable.get(channel).copied() else {
            send_frame(
                socket,
                &ServerFrame::ChannelUnavailable {
                    channel_id: *channel,
                },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
            continue;
        };
        let behind = latest.get() - cursor.get();
        // A client with nothing cached (cursor 0) only needs the newest page; replaying a
        // long history frame by frame would cost far more than one HTTP page.
        let fresh_and_long = cursor.get() == 0 && behind > i64::from(MAX_PAGE);
        let threshold = state.config.replay_reset_threshold;
        if behind < 0
            || behind > threshold
            || fresh_and_long
            || (wants_threads && summaries_behind(state, *channel, hello).await? > threshold)
        {
            reset.insert(*channel);
            send_frame(
                socket,
                &ServerFrame::ChannelReset {
                    channel_id: *channel,
                    latest_seq: latest,
                },
                state.config.send_timeout,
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
                // History pages hold only channel messages, which all have a seq.
                if let Some(seq) = message.seq {
                    after = seq;
                }
                send_frame(
                    socket,
                    &ServerFrame::MessageCreated { message },
                    state.config.send_timeout,
                )
                .await
                .map_err(|_| close::BAD_FRAME)?;
            }
            if !more {
                break;
            }
        }
    }
    for (channel, cursor) in &hello.resume {
        if readable.contains_key(channel) {
            let since = hello.revisions.get(channel).copied();
            send_revisions(
                socket,
                state,
                session.user.id,
                *channel,
                cursor.get() == 0,
                since,
                Threads {
                    replies: wants_threads,
                    summaries: wants_threads && !reset.contains(channel),
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// How many of `channel`'s thread summaries changed since the client's revision cursor
/// (counted up to just past the replay threshold).
async fn summaries_behind(state: &AppState, channel: ChannelId, hello: &Hello) -> Result<i64, u16> {
    let since = hello.revisions.get(&channel).copied().unwrap_or(0);
    let cap = state.config.replay_reset_threshold.saturating_add(1);
    crate::threads::changed_count(&state.pool, channel, since, cap)
        .await
        .map_err(|_| close::SERVER_RESTART)
}

/// What of threads a resumed connection is sent (ADR-0015).
#[derive(Clone, Copy)]
struct Threads {
    /// Changes to replies only in a thread, as `thread.reply_updated`.
    replies: bool,
    /// The summaries that changed, as `thread.updated`.
    summaries: bool,
}

/// Send the edits and deletes a client missed in `channel`, then `channel.revised`
/// (ADR-0004 amendment). A client with nothing cached (`fresh`) fetches current state
/// anyway, so it only gets the marker. Changes to thread-only replies go only to a
/// client that speaks threads, as `thread.reply_updated`, and so do the thread summaries
/// that changed, as `thread.updated`, after them: a summary says how far its thread
/// goes, so the client knows which replies it lacks (ADR-0015).
async fn send_revisions(
    socket: &mut WebSocket,
    state: &AppState,
    viewer: UserId,
    channel: ChannelId,
    fresh: bool,
    since: Option<u64>,
    threads: Threads,
) -> Result<(), u16> {
    let up_to = messaging::last_rev(&state.pool, channel)
        .await
        .map_err(|_| close::SERVER_RESTART)?;
    let since = since.unwrap_or(0);
    if up_to <= since {
        return Ok(());
    }
    if !fresh {
        let mut after = since;
        loop {
            let (page, more) =
                messaging::changes(&state.pool, viewer, channel, after, up_to, MAX_PAGE)
                    .await
                    .map_err(|_| close::SERVER_RESTART)?;
            for message in page {
                after = message.rev;
                let (frame, audience) = crate::threads::updated(message);
                if audience == Audience::Threads && !threads.replies {
                    continue;
                }
                send_frame(socket, &frame, state.config.send_timeout)
                    .await
                    .map_err(|_| close::BAD_FRAME)?;
            }
            if !more {
                break;
            }
        }
        if threads.summaries {
            send_thread_changes(socket, state, channel, since, up_to).await?;
        }
    }
    send_frame(
        socket,
        &ServerFrame::ChannelRevised {
            channel_id: channel,
            rev: up_to,
        },
        state.config.send_timeout,
    )
    .await
    .map_err(|_| close::BAD_FRAME)
}

/// `thread.updated` for each of `channel`'s summaries that changed in `(since, up_to]`.
async fn send_thread_changes(
    socket: &mut WebSocket,
    state: &AppState,
    channel: ChannelId,
    since: u64,
    up_to: u64,
) -> Result<(), u16> {
    let mut after = since;
    loop {
        let (page, more) = crate::threads::changed(&state.pool, channel, after, up_to, MAX_PAGE)
            .await
            .map_err(|_| close::SERVER_RESTART)?;
        for thread in page {
            after = thread.rev;
            send_frame(
                socket,
                &ServerFrame::ThreadUpdated { thread },
                state.config.send_timeout,
            )
            .await
            .map_err(|_| close::BAD_FRAME)?;
        }
        if !more {
            return Ok(());
        }
    }
}

async fn kill_close(socket: &mut WebSocket, reason: KillReason, limit: Duration) -> u16 {
    match reason {
        KillReason::SlowConsumer | KillReason::AccessChanged => {
            let _ = send_frame(socket, &ServerFrame::ResyncRequired {}, limit).await;
            close::RESYNC_REQUIRED
        }
        KillReason::SessionRevoked => close::SESSION_REVOKED,
    }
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
    let limit = state.config.send_timeout;
    loop {
        tokio::select! {
            biased;
            reason = kill.killed() => return Err(kill_close(socket, reason, limit).await),
            () = state.shutdown.cancelled() => return Err(close::SERVER_RESTART),
            () = &mut expiry => return Err(close::SESSION_REVOKED),
            frame = rx.recv() => match frame {
                Some(text) => {
                    // A kill must win even while this write is blocked on a full socket.
                    tokio::select! {
                        biased;
                        reason = kill.killed() => return Err(kill_close(socket, reason, limit).await),
                        sent = send_bounded(socket, Message::Text(text), limit) => {
                            if sent.is_err() {
                                return Ok(());
                            }
                        }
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
                if send_bounded(socket, Message::Ping(Default::default()), limit).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}
