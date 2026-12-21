//! MCP's stdio framing: one JSON-RPC message per line, newline-delimited, read with a
//! cap so a runaway client can't make the bridge hold an unbounded line.

use tokio::io::{AsyncBufRead, AsyncBufReadExt as _};

/// The longest line read: the server's own cap on a request (`MAX_REQUEST_BYTES`). Past
/// it the line is skipped and answered with an error whose id is null, since the id
/// can't be read from a line that wasn't kept.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// One line from stdin.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// Its bytes, without the newline (or a `\r\n`'s `\r`).
    Message(Vec<u8>),
    /// Longer than the cap: read to its end and dropped.
    TooLong,
}

/// The next line of `input`, `None` at the end. A last line without a newline counts.
pub async fn next_line<R: AsyncBufRead + Unpin>(
    input: &mut R,
    cap: usize,
) -> std::io::Result<Option<Line>> {
    let mut line = Vec::new();
    let mut too_long = false;
    let mut read_any = false;
    loop {
        let available = input.fill_buf().await?;
        if available.is_empty() {
            return Ok(read_any.then(|| finish(line, too_long)));
        }
        read_any = true;
        let (part, used, ended) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (&available[..i], i + 1, true),
            None => (available, available.len(), false),
        };
        if !too_long {
            if line.len() + part.len() > cap {
                too_long = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(part);
            }
        }
        input.consume(used);
        if ended {
            return Ok(Some(finish(line, too_long)));
        }
    }
}

fn finish(mut line: Vec<u8>, too_long: bool) -> Line {
    if too_long {
        return Line::TooLong;
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Line::Message(line)
}
