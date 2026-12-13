//! Post-commit fanout hub (ADR-0004).
//!
//! Maps channels to live gateway connections. Each connection has a bounded queue; a
//! connection whose queue is full is cancelled (it reconnects and resumes) instead of
//! slowing the publisher or other readers. Frames are encoded once and shared.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::extract::ws::Utf8Bytes;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::gateway::ServerFrame;

/// Identifies one gateway connection.
pub type ConnId = u64;

/// A frame serialized once and shared by every recipient.
pub type EncodedFrame = Utf8Bytes;

/// Why the hub cancelled a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillReason {
    SlowConsumer,
    SessionRevoked,
    /// The user's workspaces or channels changed: the device refetches and reconnects.
    AccessChanged,
}

/// Per-connection kill switch with a reason, shared between hub and gateway task.
#[derive(Debug, Clone, Default)]
pub struct KillSwitch {
    token: CancellationToken,
    reason: Arc<AtomicU8>,
}

impl KillSwitch {
    pub fn new() -> Self {
        Self::default()
    }
    fn kill(&self, reason: KillReason) {
        let code = match reason {
            KillReason::SlowConsumer => 1,
            KillReason::SessionRevoked => 2,
            KillReason::AccessChanged => 3,
        };
        // First reason wins.
        let _ = self
            .reason
            .compare_exchange(0, code, Ordering::AcqRel, Ordering::Acquire);
        self.token.cancel();
    }
    pub fn is_killed(&self) -> bool {
        self.token.is_cancelled()
    }
    pub async fn killed(&self) -> KillReason {
        self.token.cancelled().await;
        match self.reason.load(Ordering::Acquire) {
            2 => KillReason::SessionRevoked,
            3 => KillReason::AccessChanged,
            _ => KillReason::SlowConsumer,
        }
    }
}

#[derive(Clone)]
struct Conn {
    tx: mpsc::Sender<EncodedFrame>,
    kill: KillSwitch,
}

struct ConnEntry {
    user: UserId,
    session: SessionId,
    channels: Vec<ChannelId>,
    kill: KillSwitch,
    /// Held so the connection's queue stays open even with no channel subscriptions.
    _tx: mpsc::Sender<EncodedFrame>,
}

#[derive(Default)]
struct Inner {
    by_channel: HashMap<ChannelId, HashMap<ConnId, Conn>>,
    /// Each user's connections (their devices), for frames only they should get.
    by_user: HashMap<UserId, HashMap<ConnId, Conn>>,
    conns: HashMap<ConnId, ConnEntry>,
    /// Sessions revoked recently. A connection that authenticated just before its
    /// session was revoked, but registers just after, is killed on register.
    recently_revoked: HashMap<SessionId, Instant>,
    /// When each user's access last changed, for the same window: a connection whose
    /// channel list was read before the change, but registers after it, resyncs.
    access_changed: HashMap<UserId, Instant>,
}

/// How long a revocation is remembered for the authenticate→register window.
const REVOCATION_MEMORY: Duration = Duration::from_secs(60);

/// Delivery counters returned by [`Hub::publish`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PublishStats {
    pub delivered: usize,
    pub killed_slow: usize,
}

pub struct Hub {
    queue_capacity: usize,
    next_id: AtomicU64,
    inner: RwLock<Inner>,
}

impl Hub {
    pub fn new(queue_capacity: usize) -> Self {
        Self {
            queue_capacity: queue_capacity.max(1),
            next_id: AtomicU64::new(1),
            inner: RwLock::new(Inner::default()),
        }
    }

    /// Capacity to use for each connection's queue.
    pub fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }

    pub fn next_conn_id(&self) -> ConnId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Subscribe `conn` to `channels`, the user's readable channels as read at
    /// `channels_as_of`.
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        conn: ConnId,
        user: UserId,
        session: SessionId,
        channels: &[ChannelId],
        channels_as_of: Instant,
        tx: mpsc::Sender<EncodedFrame>,
        kill: KillSwitch,
    ) {
        let handle = Conn {
            tx: tx.clone(),
            kill: kill.clone(),
        };
        let mut inner = self.write();
        if inner.recently_revoked.contains_key(&session) {
            kill.kill(KillReason::SessionRevoked);
        }
        if inner
            .access_changed
            .get(&user)
            .is_some_and(|at| *at >= channels_as_of)
        {
            kill.kill(KillReason::AccessChanged);
        }
        for ch in channels {
            inner
                .by_channel
                .entry(*ch)
                .or_default()
                .insert(conn, handle.clone());
        }
        inner
            .by_user
            .entry(user)
            .or_default()
            .insert(conn, handle.clone());
        inner.conns.insert(
            conn,
            ConnEntry {
                user,
                session,
                channels: channels.to_vec(),
                kill,
                _tx: tx,
            },
        );
    }

    pub fn unregister(&self, conn: ConnId) {
        let mut inner = self.write();
        if let Some(entry) = inner.conns.remove(&conn) {
            if let Some(conns) = inner.by_user.get_mut(&entry.user) {
                conns.remove(&conn);
                if conns.is_empty() {
                    inner.by_user.remove(&entry.user);
                }
            }
            for ch in entry.channels {
                if let Some(conns) = inner.by_channel.get_mut(&ch) {
                    conns.remove(&conn);
                    if conns.is_empty() {
                        inner.by_channel.remove(&ch);
                    }
                }
            }
        }
    }

    /// Encode `frame` once and offer it to every connection subscribed to `channel`.
    pub fn publish(&self, channel: ChannelId, frame: &ServerFrame) -> PublishStats {
        self.offer(frame, |inner| inner.by_channel.get(&channel))
    }

    /// Encode `frame` once and offer it to every connection of `user` (their devices).
    pub fn send_to_user(&self, user: UserId, frame: &ServerFrame) -> PublishStats {
        self.offer(frame, |inner| inner.by_user.get(&user))
    }

    /// Offer `frame` to the connections `targets` picks; a full queue evicts its
    /// connection (slow consumer).
    fn offer(
        &self,
        frame: &ServerFrame,
        targets: impl FnOnce(&Inner) -> Option<&HashMap<ConnId, Conn>>,
    ) -> PublishStats {
        let text = match serde_json::to_string(frame) {
            Ok(t) => EncodedFrame::from(t),
            Err(e) => {
                tracing::error!(error = %e, "failed to encode frame");
                return PublishStats::default();
            }
        };
        let mut stats = PublishStats::default();
        let mut dead = Vec::new();
        {
            let inner = self.read();
            let Some(conns) = targets(&inner) else {
                return stats;
            };
            for (id, conn) in conns {
                match conn.tx.try_send(text.clone()) {
                    Ok(()) => stats.delivered += 1,
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        conn.kill.kill(KillReason::SlowConsumer);
                        stats.killed_slow += 1;
                        dead.push(*id);
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => dead.push(*id),
                }
            }
        }
        for id in dead {
            self.unregister(id);
        }
        if stats.killed_slow > 0 {
            tracing::info!(killed = stats.killed_slow, "evicted slow gateway consumers");
        }
        stats
    }

    /// Close every connection authenticated with `session`, including connections that
    /// register within the next minute (authenticate→register race).
    pub fn revoke_session(&self, session: SessionId) {
        let now = Instant::now();
        let mut inner = self.write();
        inner
            .recently_revoked
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        inner.recently_revoked.insert(session, now);
        for entry in inner.conns.values() {
            if entry.session == session {
                entry.kill.kill(KillReason::SessionRevoked);
            }
        }
    }

    /// The workspaces or channels `users` can see changed: their devices refetch them and
    /// reconnect, which also updates what they are subscribed to.
    pub fn access_changed(&self, users: &[UserId]) {
        let now = Instant::now();
        let mut inner = self.write();
        inner
            .access_changed
            .retain(|_, at| now.duration_since(*at) < REVOCATION_MEMORY);
        for user in users {
            inner.access_changed.insert(*user, now);
        }
        for entry in inner.conns.values() {
            if users.contains(&entry.user) {
                entry.kill.kill(KillReason::AccessChanged);
            }
        }
    }

    /// Number of registered connections (diagnostics and tests).
    pub fn connection_count(&self) -> usize {
        self.read().conns.len()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|p| p.into_inner())
    }
}
