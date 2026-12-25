//! What someone types at a prompt (`app dev`'s replay, `netsim`), a line at a time.
//!
//! The lines are read on a thread of their own, not with `tokio::io::stdin`: a read of a
//! terminal can't be cancelled, and the runtime waits for tokio's before it ends. After
//! Ctrl-C the process would then stay until someone pressed Enter. It doesn't wait for
//! this thread.

use std::io::BufRead;

use tokio::sync::mpsc;

/// The lines typed, in order.
pub struct TypedLines(mpsc::Receiver<String>);

impl TypedLines {
    /// This process's stdin, from now on.
    pub fn stdin() -> TypedLines {
        TypedLines::read(|| std::io::stdin().lock())
    }

    /// Lines of what `open` gives, opened on the thread that reads it.
    fn read<R: BufRead>(open: impl FnOnce() -> R + Send + 'static) -> TypedLines {
        let (lines, typed) = mpsc::channel(16);
        std::thread::spawn(move || {
            for line in open().lines() {
                let Ok(line) = line else { return };
                if lines.blocking_send(line).is_err() {
                    return;
                }
            }
        });
        TypedLines(typed)
    }

    /// The next line; `None` once there are no more, or they can't be read. Dropped while
    /// it waits, it loses no line.
    pub async fn next(&mut self) -> Option<String> {
        self.0.recv().await
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor, Read};
    use std::time::Duration;

    use super::*;

    /// A terminal nobody types at: reading it never returns.
    struct NobodyTypes;

    impl Read for NobodyTypes {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            loop {
                std::thread::park();
            }
        }
    }

    #[tokio::test]
    async fn lines_come_in_order_and_then_end() {
        let mut typed = TypedLines::read(|| Cursor::new("/hello world\r\npress wave\nquit"));
        assert_eq!(typed.next().await.as_deref(), Some("/hello world"));
        assert_eq!(typed.next().await.as_deref(), Some("press wave"));
        assert_eq!(typed.next().await.as_deref(), Some("quit"));
        assert_eq!(typed.next().await, None);
    }

    #[test]
    fn a_prompt_nobody_types_at_does_not_keep_the_process() {
        let (ended, end) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let mut typed = TypedLines::read(|| BufReader::new(NobodyTypes));
                let waited = tokio::time::timeout(Duration::from_millis(50), typed.next()).await;
                assert!(waited.is_err(), "nobody typed");
            });
            drop(rt); // As at the end of `main`.
            ended.send(()).unwrap();
        });
        end.recv_timeout(Duration::from_secs(10))
            .expect("the runtime ends while the prompt still waits for a line");
    }
}
