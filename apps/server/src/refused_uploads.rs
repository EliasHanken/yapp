//! Reads out the rest of an upload that was refused before all of it came, so that its
//! sender hears why.
//!
//! Closing a connection with bytes on it nobody read resets it. On Windows the answer is
//! then lost even if it had arrived, and the app could only say that the connection broke.

use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Error;
use axum::body::{Body, BodyDataStream, Bytes, HttpBody as _};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use futures_util::StreamExt as _;
use futures_util::stream::poll_fn;

/// The most that's read to nobody: a voice message or a picture over its limit. Whoever
/// has more to send than that is cut off, as before.
const MOST: u64 = 4 << 20;
/// The longest that goes on.
const LONGEST: Duration = Duration::from_secs(5);

/// The bytes still to come: its handler takes from them, and what it leaves is here.
#[derive(Clone)]
struct Rest(Arc<Mutex<BodyDataStream>>);

impl Rest {
    fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes, Error>>> {
        let mut rest = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rest.poll_next_unpin(cx)
    }

    /// What its sender says is still to come, as far as that's known.
    fn at_least(&self) -> u64 {
        let rest = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rest.size_hint().lower()
    }

    async fn read_out(&self) {
        let mut read = 0;
        let mut rest = poll_fn(|cx| self.poll_next(cx));
        // What is known to be too much isn't begun.
        while read + self.at_least() <= MOST {
            let Some(Ok(bytes)) = rest.next().await else {
                return;
            };
            read += bytes.len() as u64;
        }
    }
}

/// The layer around the routes that take files.
pub(crate) async fn read_out(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let rest = Rest(Arc::new(Mutex::new(body.into_data_stream())));
    let taken = rest.clone();
    let body = Body::from_stream(poll_fn(move |cx| taken.poll_next(cx)));
    let response = next.run(Request::from_parts(parts, body)).await;
    // Not for people we don't know: they'd have us read for nothing.
    let refused = response.status().is_client_error();
    if refused && response.status() != StatusCode::UNAUTHORIZED {
        let _ = tokio::time::timeout(LONGEST, rest.read_out()).await;
    }
    response
}
