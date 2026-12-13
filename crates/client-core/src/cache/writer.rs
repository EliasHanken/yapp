//! The single writer thread that owns the write connection (ADR-0005).

use std::sync::mpsc;
use std::thread;

use rusqlite::Connection;

use crate::error::{ClientError, Result};

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

pub(crate) struct Writer {
    tx: mpsc::Sender<Job>,
}

impl Writer {
    pub(crate) fn spawn(mut conn: Connection) -> Result<Writer> {
        let (tx, rx) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("yapp-cache-writer".into())
            .spawn(move || {
                for job in rx {
                    job(&mut conn);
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
            .send(Box::new(move |conn| {
                let _ = otx.send(f(conn));
            }))
            .map_err(|_| ClientError::Closed)?;
        orx.await.map_err(|_| ClientError::Closed)?
    }
}
