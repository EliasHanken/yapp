//! The single writer thread that owns the write connection (ADR-0005).

use std::sync::mpsc;
use std::thread;

use rusqlite::Connection;

use crate::error::{ClientError, Result};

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
                for msg in rx {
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
