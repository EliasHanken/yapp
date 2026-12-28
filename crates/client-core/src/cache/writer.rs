//! The single writer thread that owns the write connection (ADR-0005).

use std::cell::Cell;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;

use crate::error::{ClientError, Result};

thread_local! {
    /// A job on this writer's thread deleted what mustn't stay on the disk.
    static WIPE: Cell<bool> = const { Cell::new(false) };
}

/// From a job: what it deleted mustn't stay in the write-ahead log either, where SQLite
/// keeps pages as they were. Once the queue is empty the log is emptied into the file,
/// which overwrites what's deleted (`secure_delete`).
pub(super) fn wipe() {
    WIPE.set(true);
}

/// Do what [`wipe`] asked for. While someone reads, it's left for after the next job, for
/// closing, or for the next start.
fn wiped(conn: &Connection) {
    // Writes wait behind this, so it doesn't wait long for whoever reads.
    let emptied = conn
        .busy_timeout(Duration::from_millis(50))
        .and_then(|()| conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0)));
    if let Err(e) = conn.busy_timeout(super::PATIENCE) {
        tracing::warn!(error = %e, "setting how long the cache waits failed");
    }
    match emptied {
        Ok(busy) => WIPE.set(busy),
        Err(e) => tracing::warn!(error = %e, "emptying the cache's log failed"),
    }
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

enum Msg {
    Job(Job),
    Close(tokio::sync::oneshot::Sender<()>),
}

pub(crate) struct Writer {
    tx: mpsc::Sender<Msg>,
}

impl Writer {
    pub(crate) fn spawn(conn: Connection) -> Result<Writer> {
        let (tx, rx) = mpsc::channel::<Msg>();
        thread::Builder::new()
            .name("yapp-cache-writer".into())
            .spawn(move || {
                let mut conn = conn;
                let mut next = None;
                // What was deleted just before the app quit may still be in the log.
                wipe();
                wiped(&conn);
                while let Some(msg) = next.take().or_else(|| rx.recv().ok()) {
                    match msg {
                        Msg::Job(job) => job(&mut conn),
                        Msg::Close(done) => {
                            if let Err((_, e)) = conn.close() {
                                tracing::warn!(error = %e, "closing cache writer failed");
                            }
                            let _ = done.send(());
                            return;
                        }
                    }
                    if WIPE.get() {
                        next = rx.try_recv().ok();
                        if next.is_none() {
                            wiped(&conn);
                        }
                    }
                }
            })?;
        Ok(Writer { tx })
    }

    /// Run `f` on the writer thread and await its result.
    pub(crate) async fn run<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let (otx, orx) = tokio::sync::oneshot::channel();
        self.tx
            .send(Msg::Job(Box::new(move |conn| {
                let _ = otx.send(f(conn));
            })))
            .map_err(|_| ClientError::Closed)?;
        orx.await.map_err(|_| ClientError::Closed)?
    }

    /// Queue `f` without waiting for it; a failure is only logged. For small writes a
    /// caller that can't wait (a synchronous setter) still wants kept, in order with the
    /// rest.
    pub(crate) fn queue<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce(&mut Connection) -> Result<()> + Send + 'static,
    {
        self.tx
            .send(Msg::Job(Box::new(move |conn| {
                if let Err(e) = f(conn) {
                    tracing::warn!(error = %e, "a queued cache write failed");
                }
            })))
            .map_err(|_| ClientError::Closed)
    }

    /// Close the write connection after queued jobs finish. Later jobs fail with
    /// `Closed`.
    pub(crate) async fn close(&self) {
        let (done, wait) = tokio::sync::oneshot::channel();
        if self.tx.send(Msg::Close(done)).is_ok() {
            let _ = wait.await;
        }
    }
}
