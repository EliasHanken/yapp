//! What goes up to the server, telling how much of it has gone.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};

/// It goes in parts of this size, so that's how finely it's told.
const PART: usize = 16 * 1024;

/// `bytes` to send. After each part is handed on to the connection, `tells` hears how many have
/// been. Some of those still wait on this device: only the server's answer says it has them all.
pub(crate) fn counted(
    bytes: Bytes,
    tells: impl Fn(u64) + Send + Sync + Unpin + 'static,
) -> reqwest::Body {
    reqwest::Body::wrap(Counted {
        left: bytes,
        sent: 0,
        tells,
    })
}

struct Counted<T> {
    left: Bytes,
    sent: u64,
    tells: T,
}

impl<T: Fn(u64) + Unpin> Body for Counted<T> {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if self.left.is_empty() {
            return Poll::Ready(None);
        }
        let most = self.left.len().min(PART);
        let part = self.left.split_to(most);
        self.sent += part.len() as u64;
        (self.tells)(self.sent);
        Poll::Ready(Some(Ok(Frame::data(part))))
    }

    fn is_end_stream(&self) -> bool {
        self.left.is_empty()
    }

    /// Known from the start, so the server hears how long it is before it comes.
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_all_goes_and_each_part_is_told() {
        let bytes = Bytes::from_iter((0..PART * 2 + 5).map(|nth| nth as u8));
        let told = std::cell::RefCell::new(Vec::new());
        let mut body = Counted {
            left: bytes.clone(),
            sent: 0,
            tells: |sent| told.borrow_mut().push(sent),
        };
        assert_eq!(body.size_hint().exact(), Some(bytes.len() as u64));
        let mut gone = Vec::new();
        let mut cx = Context::from_waker(std::task::Waker::noop());
        while let Poll::Ready(Some(Ok(part))) = Pin::new(&mut body).poll_frame(&mut cx) {
            gone.extend(part.into_data().expect("bytes"));
        }
        assert!(gone == bytes, "as it was");
        assert!(body.is_end_stream());
        let part = PART as u64;
        assert_eq!(*told.borrow(), [part, part * 2, part * 2 + 5]);
    }
}
