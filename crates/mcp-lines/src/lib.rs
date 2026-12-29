//! MCP's stdio framing: one JSON-RPC message per line, newline-delimited, read with a
//! cap so a runaway client can't make us hold an unbounded line.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lines_are_split_on_newlines_whatever_the_reads() {
        // Two bytes a read, so lines and `\r\n`s straddle reads.
        let input: &[u8] = b"one\r\ntwo\n\nlast without a newline";
        let mut reader = tokio::io::BufReader::with_capacity(2, input);
        let mut got = Vec::new();
        while let Some(line) = next_line(&mut reader, 64).await.unwrap() {
            got.push(line);
        }
        let message = |s: &str| Line::Message(s.as_bytes().to_vec());
        assert_eq!(
            got,
            [
                message("one"),
                message("two"),
                message(""),
                message("last without a newline")
            ]
        );
    }

    #[tokio::test]
    async fn a_line_past_the_cap_is_dropped_whole_and_the_next_is_read() {
        let input: &[u8] = b"0123456789\nok\n";
        let mut reader = tokio::io::BufReader::with_capacity(3, input);
        assert_eq!(
            next_line(&mut reader, 4).await.unwrap(),
            Some(Line::TooLong)
        );
        assert_eq!(
            next_line(&mut reader, 4).await.unwrap(),
            Some(Line::Message(b"ok".to_vec()))
        );
        assert_eq!(next_line(&mut reader, 4).await.unwrap(), None);
    }
}
