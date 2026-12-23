//! Writing a file, packet by packet.

use crate::page::{NO_PACKET_ENDS, Page};
use crate::{Error, RATE, packet};

/// Packets to a page: a second of 20 ms ones, which keeps the container to 2 % of a
/// voice message.
const PACKETS_PER_PAGE: usize = 50;
/// Every file is one stream, so its number tells nothing apart.
const STREAM: u32 = 1;

/// Puts the packets of one mono Opus encoder into a file.
pub struct Writer {
    out: Vec<u8>,
    pre_skip: u16,
    pages: u32,
    /// The samples of all packets so far, and of the last one alone.
    position: u64,
    last_packet: u64,
    /// The page being filled. It waits for the next packet, as the last page says so.
    segments: Vec<u8>,
    body: Vec<u8>,
    packets: usize,
}

impl Writer {
    /// A file for an encoder with a delay of `pre_skip` samples (its lookahead).
    pub fn new(pre_skip: u16) -> Writer {
        let mut writer = Writer {
            out: Vec::new(),
            pre_skip,
            pages: 0,
            position: 0,
            last_packet: 0,
            segments: Vec::new(),
            body: Vec::new(),
            packets: 0,
        };
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&RATE.to_le_bytes());
        // No gain, and no channel mapping.
        head.extend_from_slice(&[0, 0, 0]);
        writer.fill(&head);
        writer.end_page(0, false);
        // Who wrote it, and no comments: nothing about the person or their device.
        writer.fill(b"OpusTags\x04\0\0\0YAPP\0\0\0\0");
        writer.end_page(0, false);
        writer
    }

    /// Add the encoder's next packet.
    pub fn push(&mut self, packet: &[u8]) -> Result<(), Error> {
        let samples = packet::samples(packet)?;
        let full = self.segments.len() + packet.len() / 255 + 1 > 255;
        if full || self.packets == PACKETS_PER_PAGE {
            self.end_page(self.position, false);
        }
        self.fill(packet);
        self.packets += 1;
        self.position += samples;
        self.last_packet = samples;
        Ok(())
    }

    /// The whole file, for `samples` recorded: the packets must hold those and the
    /// encoder's delay, and the last packet part of them.
    pub fn finish(mut self, samples: u64) -> Result<Vec<u8>, Error> {
        if self.position == 0 || samples == 0 {
            return Err(Error::Empty);
        }
        let end = samples.checked_add(self.pre_skip.into());
        let cut = end.and_then(|end| self.position.checked_sub(end));
        match (end, cut) {
            (Some(end), Some(cut)) if cut < self.last_packet => self.end_page(end, true),
            _ => return Err(Error::Length),
        }
        Ok(self.out)
    }

    fn fill(&mut self, packet: &[u8]) {
        let full = std::iter::repeat_n(u8::MAX, packet.len() / 255);
        self.segments.extend(full);
        self.segments.push((packet.len() % 255) as u8);
        self.body.extend_from_slice(packet);
    }

    fn end_page(&mut self, position: u64, last: bool) {
        debug_assert_ne!(position, NO_PACKET_ENDS);
        let page = Page {
            continued: false,
            first: self.pages == 0,
            last,
            position,
            stream: STREAM,
            number: self.pages,
            segments: &self.segments,
            body: &self.body,
        };
        page.write(&mut self.out);
        self.pages += 1;
        self.segments.clear();
        self.body.clear();
        self.packets = 0;
    }
}
