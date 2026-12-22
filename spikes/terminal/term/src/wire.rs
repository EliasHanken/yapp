//! What is sent: JSON, at most [`PACKET`] bytes each. A row is a list of runs; a run is
//! plain text, or text with colours and attributes. No escape sequence has a place here.
use serde::{Deserialize, Serialize};

/// LiveKit's reliable packets hold 15 KiB; a little is left for the envelope.
pub const PACKET: usize = 15_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Color {
    Index(u8),
    Rgb(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Run {
    Plain(String),
    Styled(String, Option<Color>, Option<Color>, u16),
}

impl Run {
    pub fn text(&self) -> &str {
        match self {
            Run::Plain(t) | Run::Styled(t, ..) => t,
        }
    }
}

/// `w`: the row goes on in the next one (a wrapped line).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Row {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub r: Vec<Run>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub w: bool,
}

impl Row {
    pub fn text(&self) -> String {
        self.r.iter().map(Run::text).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// Everything on the screen, and with it the last lines that scrolled off.
    Screen {
        epoch: u32,
        n: u64,
        part: [u16; 2],
        cols: u16,
        rows: u16,
        cursor: [u16; 2],
        /// Rows by number; -1 is the newest line scrolled off, -2 the one before.
        lines: Vec<(i32, Row)>,
    },
    /// What changed since `n - 1`: the screen moved up `shift` rows into the scrollback,
    /// whose lines that weren't on screen before are in `scrolled` (by age: 0 is the
    /// oldest of the `shift`), `skipped` are lines nobody gets, then `lines` replace rows.
    Rows {
        epoch: u32,
        n: u64,
        part: [u16; 2],
        cursor: [u16; 2],
        #[serde(default)]
        shift: u32,
        #[serde(default)]
        skipped: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scrolled: Vec<(u32, Row)>,
        lines: Vec<(u16, Row)>,
    },
    Ended,
}

/// Split `items` into packets, each at most about [`PACKET`] bytes when serialised.
fn split<T: Serialize + Clone>(items: &[T], room: usize) -> Vec<Vec<T>> {
    let mut out = vec![Vec::new()];
    let mut size = 0;
    for item in items {
        let len = serde_json::to_vec(item).map_or(0, |v| v.len()) + 1;
        if size + len > room && size > 0 {
            out.push(Vec::new());
            size = 0;
        }
        size += len;
        out.last_mut().unwrap().push(item.clone());
    }
    out
}

/// `msg` as packets.
pub fn encode(msg: &Msg) -> Vec<Vec<u8>> {
    let whole = serde_json::to_vec(msg).unwrap();
    if whole.len() <= PACKET {
        return vec![whole];
    }
    let room = PACKET - 400;
    let parts: Vec<Msg> = match msg {
        Msg::Screen { epoch, n, cols, rows, cursor, lines, .. } => split(lines, room)
            .into_iter()
            .map(|lines| Msg::Screen { epoch: *epoch, n: *n, part: [0, 0], cols: *cols, rows: *rows, cursor: *cursor, lines })
            .collect(),
        Msg::Rows { epoch, n, cursor, shift, skipped, scrolled, lines, .. } => {
            let a = split(scrolled, room).into_iter().filter(|p| !p.is_empty()).map(|p| (p, vec![]));
            let b = split(lines, room).into_iter().filter(|p| !p.is_empty()).map(|p| (vec![], p));
            a.chain(b)
                .map(|(scrolled, lines)| Msg::Rows { epoch: *epoch, n: *n, part: [0, 0], cursor: *cursor, shift: *shift, skipped: *skipped, scrolled, lines })
                .collect()
        }
        Msg::Ended => vec![Msg::Ended],
    };
    let of = parts.len() as u16;
    parts
        .into_iter()
        .enumerate()
        .map(|(i, mut m)| {
            match &mut m {
                Msg::Screen { part, .. } | Msg::Rows { part, .. } => *part = [i as u16 + 1, of],
                Msg::Ended => {}
            }
            serde_json::to_vec(&m).unwrap()
        })
        .collect()
}
