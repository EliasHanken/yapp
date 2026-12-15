//! The last few kilobytes of a stream (the app's stderr), so a stalled run leaves a
//! trace without a chatty one filling the disk.

use std::collections::VecDeque;

/// Keeps the last `cap` bytes pushed.
#[derive(Debug)]
pub struct Tail {
    cap: usize,
    buf: VecDeque<u8>,
    dropped: u64,
}

impl Tail {
    pub fn new(cap: usize) -> Tail {
        Tail {
            cap,
            buf: VecDeque::with_capacity(cap.min(64 * 1024)),
            dropped: 0,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend(bytes);
        let over = self.buf.len().saturating_sub(self.cap);
        if over > 0 {
            self.buf.drain(..over);
            self.dropped += over as u64;
        }
    }

    /// The kept bytes as text. After a cut, it starts at the next line (unless the
    /// whole tail is one line) under a note saying how much was left out.
    pub fn text(&self) -> String {
        let (a, b) = self.buf.as_slices();
        let bytes = [a, b].concat();
        if self.dropped == 0 {
            return String::from_utf8_lossy(&bytes).into_owned();
        }
        let start = match bytes.iter().position(|&c| c == b'\n') {
            Some(nl) if nl + 1 < bytes.len() => nl + 1,
            _ => 0,
        };
        format!(
            "[… {} earlier bytes not kept]\n{}",
            self.dropped + start as u64,
            String::from_utf8_lossy(&bytes[start..])
        )
    }
}
