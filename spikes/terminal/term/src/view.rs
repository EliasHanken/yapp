//! A viewer's copy of a shared screen. It checks what it's given again.
use std::collections::VecDeque;

use crate::wire::{Msg, PACKET, Row};

pub const SCROLLBACK: usize = 5_000;

#[derive(Debug, PartialEq, Eq)]
pub enum Took {
    /// The screen is as the sharer sent it.
    Current,
    /// Parts are missing yet.
    Waiting,
    /// An update went missing: ask for a fresh screen.
    Gap,
    /// Not something an honest helper sends.
    Bad,
}

#[derive(Default)]
pub struct View {
    pub cols: u16,
    pub screen: Vec<Row>,
    pub scrollback: VecDeque<Row>,
    pub skipped: u64,
    epoch: u32,
    pub n: u64,
    ready: bool,
    parts: Vec<Msg>,
}

impl View {
    pub fn take(&mut self, packet: &[u8]) -> Took {
        if packet.len() > PACKET + 400 {
            return Took::Bad;
        }
        let Ok(msg) = serde_json::from_slice::<Msg>(packet) else { return Took::Bad };
        let (n, part, whole) = match &msg {
            Msg::Screen { n, part, .. } => (*n, *part, true),
            Msg::Rows { n, part, .. } => (*n, *part, false),
            Msg::Ended => return Took::Current,
        };
        if !whole && (!self.ready || n <= self.n) {
            // Older than the screen we hold (sent before it), or before the first one.
            return if self.ready { Took::Current } else { Took::Waiting };
        }
        if part[0] != self.parts.len() as u16 + 1 {
            self.parts.clear();
            if part[0] != 1 {
                return self.gap();
            }
        }
        self.parts.push(msg);
        if part[0] < part[1] {
            return Took::Waiting;
        }
        let parts = std::mem::take(&mut self.parts);
        if !whole && n != self.n + 1 {
            return self.gap();
        }
        for p in parts {
            if !self.apply(p) {
                return Took::Bad;
            }
        }
        self.n = n;
        self.ready = true;
        Took::Current
    }

    fn gap(&mut self) -> Took {
        self.ready = false;
        Took::Gap
    }

    fn apply(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Screen { epoch, part, cols, rows, lines, .. } => {
                if cols > 500 || rows > 200 {
                    return false;
                }
                if part[0] <= 1 {
                    self.screen = vec![Row::default(); rows as usize];
                    self.scrollback.clear();
                }
                (self.epoch, self.cols) = (epoch, cols);
                for (i, row) in lines {
                    if i < 0 {
                        self.scrollback.push_front(row);
                    } else if let Some(at) = self.screen.get_mut(i as usize) {
                        *at = row;
                    }
                }
            }
            Msg::Rows { epoch, part, shift, skipped, scrolled, lines, .. } => {
                if epoch != self.epoch || shift > 10_000 {
                    return false;
                }
                if part[0] <= 1 {
                    let have = self.screen.len();
                    let shift = shift as usize;
                    self.skipped += skipped;
                    for i in 0..if skipped > 0 { 0 } else { shift } {
                        let row = self.screen.get(i).cloned().unwrap_or_default();
                        self.scrollback.push_back(row);
                    }
                    if skipped > 0 {
                        self.scrollback.extend(std::iter::repeat_n(Row::default(), shift));
                    }
                    self.screen.rotate_left(shift.min(have));
                    for row in self.screen.iter_mut().skip(have.saturating_sub(shift)) {
                        *row = Row::default();
                    }
                }
                let start = self.scrollback.len().saturating_sub(shift as usize);
                for (i, row) in scrolled {
                    if let Some(at) = self.scrollback.get_mut(start + i as usize) {
                        *at = row;
                    }
                }
                for (i, row) in lines {
                    if let Some(at) = self.screen.get_mut(i as usize) {
                        *at = row;
                    }
                }
                while self.scrollback.len() > SCROLLBACK {
                    self.scrollback.pop_front();
                }
            }
            Msg::Ended => {}
        }
        true
    }

    pub fn text(&self) -> Vec<String> {
        self.screen.iter().map(Row::text).collect()
    }
}
