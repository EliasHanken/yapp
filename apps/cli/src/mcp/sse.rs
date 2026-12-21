//! Server-sent events, as Streamable HTTP may answer a POST: an incremental parser that
//! turns bytes into each event's data. Only what MCP uses: `data` lines (joined with
//! newlines), the default `message` event type, comments ignored, `\n` or `\r\n` line
//! ends. `id` and `retry` are for resuming a stream, which the bridge doesn't do.

/// Bytes in, events' data out.
#[derive(Debug, Default)]
pub struct Parser {
    /// The current line, until its newline arrives.
    line: Vec<u8>,
    /// The current event's data so far.
    data: Vec<u8>,
    has_data: bool,
    /// The current event's type, if it named one other than `message`.
    other_type: bool,
}

impl Parser {
    /// Feed `bytes`; returns the data of every event they complete. An event left
    /// incomplete when the stream ends is dropped, as the SSE standard says.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut events = Vec::new();
        for &b in bytes {
            if b != b'\n' {
                self.line.push(b);
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(data) = self.end_line(&line) {
                events.push(data);
            }
        }
        events
    }

    fn end_line(&mut self, line: &[u8]) -> Option<Vec<u8>> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line[0] == b':' {
            return None; // a comment, such as a keep-alive
        }
        let (field, value) = match line.iter().position(|&b| b == b':') {
            Some(i) => {
                let value = &line[i + 1..];
                (&line[..i], value.strip_prefix(b" ").unwrap_or(value))
            }
            None => (line, &[][..]),
        };
        match field {
            b"data" => {
                if self.has_data {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
                self.has_data = true;
            }
            b"event" => self.other_type = !value.is_empty() && value != b"message",
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<Vec<u8>> {
        let data = std::mem::take(&mut self.data);
        let (has_data, other_type) = (self.has_data, self.other_type);
        self.has_data = false;
        self.other_type = false;
        (has_data && !other_type).then_some(data)
    }
}
