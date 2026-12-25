//! Reading a file: one pass over its pages, handing out each packet once.

use std::time::Duration;

use crate::page::{NO_PACKET_ENDS, Page, take};
use crate::{Error, MAX_PACKET_BYTES, duration, packet, samples_in};

/// How long the voice message in `bytes` plays, if that's what it is and it plays no
/// longer than `longest`.
pub fn check(bytes: &[u8], longest: Duration) -> Result<Duration, Error> {
    let found = walk(bytes, longest, Maker::Yapp, |_| {})?;
    Ok(duration(found.samples))
}

/// A voice message's packets, to decode one after the other.
#[derive(Debug, Clone)]
pub struct Recording {
    /// All packets, end to end.
    data: Vec<u8>,
    /// Where each ends in `data`.
    ends: Vec<usize>,
    found: Found,
}

impl Recording {
    /// The recording in `bytes`, by the same rules as [`check`].
    pub fn read(bytes: &[u8], longest: Duration) -> Result<Recording, Error> {
        Self::made_by(Maker::Yapp, bytes, longest)
    }

    /// The recording in a file any program may have made, to make one of ours from: it may
    /// have two channels, and be wrong about its length. Its gain is passed over, so what is
    /// done with it must not depend on how loud it is.
    pub fn read_from_elsewhere(bytes: &[u8], longest: Duration) -> Result<Recording, Error> {
        Self::made_by(Maker::Elsewhere, bytes, longest)
    }

    fn made_by(maker: Maker, bytes: &[u8], longest: Duration) -> Result<Recording, Error> {
        let (mut data, mut ends) = (Vec::new(), Vec::new());
        let found = walk(bytes, longest, maker, |packet| {
            data.extend_from_slice(packet);
            ends.push(data.len());
        })?;
        Ok(Recording { data, ends, found })
    }

    /// How long it plays.
    pub fn length(&self) -> Duration {
        duration(self.found.samples)
    }

    /// How many samples it plays: those decoded, less [`Self::pre_skip`] at the start and
    /// whatever is more than this at the end.
    pub fn samples(&self) -> u64 {
        self.found.samples
    }

    /// How many decoded samples to drop at the start: the encoder's delay.
    pub fn pre_skip(&self) -> u16 {
        self.found.pre_skip
    }

    /// Packet `index`, counted from 0, and how many samples it plays.
    pub fn packet(&self, index: usize) -> Option<(&[u8], usize)> {
        let end = *self.ends.get(index)?;
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        let packet = &self.data[start..end];
        let samples = packet::samples(packet).ok()?;
        Some((packet, samples as usize))
    }

    /// Its packets, in order. Decoding one may still fail.
    pub fn packets(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        let mut start = 0;
        self.ends
            .iter()
            .map(move |end| &self.data[std::mem::replace(&mut start, *end)..*end])
    }
}

#[derive(Debug, Clone, Copy)]
struct Found {
    pre_skip: u16,
    samples: u64,
}

/// Whose file it should be, which says how much has to be right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Maker {
    /// One as [`crate::Writer`] makes them, to be kept and given to others.
    Yapp,
    /// Any program's.
    Elsewhere,
}

/// Goes through the file, giving `each` every packet of sound.
fn walk(
    bytes: &[u8],
    longest: Duration,
    maker: Maker,
    mut each: impl FnMut(&[u8]),
) -> Result<Found, Error> {
    let longest = samples_in(longest);
    if !bytes.starts_with(b"OggS") {
        return Err(Error::NotOpus);
    }
    let (first, mut rest) = Page::read(bytes)?;
    let pre_skip = read_head(&first, maker)?;
    let mut packets = Packets::default();
    let mut number = first.number;
    let mut commented = false;
    // The samples of the packets so far, and of the last one alone.
    let (mut position, mut last_packet) = (0_u64, 0);
    loop {
        if rest.is_empty() {
            return match maker {
                Maker::Elsewhere if !packets.open => found(pre_skip, position, longest),
                _ => Err(Error::Truncated),
            };
        }
        let (page, after) = Page::read(rest)?;
        rest = after;
        if page.first || page.stream != first.stream {
            return Err(Error::SeveralStreams);
        }
        number = number.wrapping_add(1);
        if page.number != number {
            return Err(Error::Order);
        }
        let comments_page = !commented;
        packets.most = match maker {
            // A cover picture may be in there. It isn't kept.
            Maker::Elsewhere if comments_page => bytes.len(),
            _ => MAX_PACKET_BYTES,
        };
        let ended = packets.of(&page, |packet| {
            // The comments end their page: sound starts on the next (section 3).
            if comments_page {
                return match std::mem::replace(&mut commented, true) {
                    true => Err(Error::Header),
                    false => check_comments(packet),
                };
            }
            // This packet is longer than what is still allowed, so stop here.
            if position.saturating_sub(pre_skip.into()) >= longest {
                return Err(Error::TooLong);
            }
            last_packet = packet::samples(packet)?;
            position += last_packet;
            each(packet);
            Ok(())
        })?;
        if comments_page {
            if ended && packets.open {
                return Err(Error::Header);
            }
        } else if !page.last && maker == Maker::Yapp {
            let expected = if ended { position } else { NO_PACKET_ENDS };
            if page.position != expected {
                return Err(Error::Length);
            }
        }
        if page.last {
            if packets.open {
                return Err(Error::Truncated);
            }
            if !rest.is_empty() {
                return Err(Error::SeveralStreams);
            }
            let until = match (played(page.position, position, last_packet), maker) {
                _ if last_packet == 0 => 0,
                (Ok(until), _) => until,
                (Err(_), Maker::Elsewhere) => position,
                (Err(e), Maker::Yapp) => return Err(e),
            };
            return found(pre_skip, until, longest);
        }
    }
}

/// What plays `until` there, if it's something and not too long.
fn found(pre_skip: u16, until: u64, longest: u64) -> Result<Found, Error> {
    match until.saturating_sub(pre_skip.into()) {
        0 => Err(Error::Empty),
        samples if samples > longest => Err(Error::TooLong),
        samples => Ok(Found { pre_skip, samples }),
    }
}

/// The samples up to the end that the last page claims: all `position` of them, or fewer
/// by part of the last packet, which the encoder had to fill up.
fn played(claimed: u64, position: u64, last_packet: u64) -> Result<u64, Error> {
    match position.checked_sub(claimed) {
        Some(cut) if cut < last_packet => Ok(claimed),
        _ => Err(Error::Length),
    }
}

/// The first page: the Opus header (section 5.1), alone. Returns how much to skip.
fn read_head(page: &Page, maker: Maker) -> Result<u16, Error> {
    let Some(head) = page.body.strip_prefix(b"OpusHead") else {
        return Err(Error::NotOpus);
    };
    if !page.first || page.continued {
        return Err(Error::NotOpus);
    }
    let &[
        version,
        channels,
        skip_low,
        skip_high,
        _,
        _,
        _,
        _,
        gain_low,
        gain_high,
        mapping,
        ref more @ ..,
    ] = head
    else {
        return Err(Error::Header);
    };
    if channels != 1 && !(channels == 2 && maker == Maker::Elsewhere) {
        return Err(Error::Channels(channels));
    }
    let gain = [gain_low, gain_high] != [0, 0] && maker == Maker::Yapp;
    let alone = page.segments.len() == 1;
    // Any version below 16 reads as version 1.
    if !more.is_empty() || version >= 16 || gain || mapping != 0 || !alone || page.last {
        return Err(Error::Header);
    }
    Ok(u16::from_le_bytes([skip_low, skip_high]))
}

/// The comments (section 5.2): not kept, but their sizes must be true, for other players
/// that a saved file may be opened with.
fn check_comments(packet: &[u8]) -> Result<(), Error> {
    let malformed = |_| Error::Header;
    let sized = |bytes| -> Result<&[u8], Error> {
        let (size, rest) = take(bytes).map_err(malformed)?;
        let size = usize::try_from(u32::from_le_bytes(size)).map_err(|_| Error::Header)?;
        rest.get(size..).ok_or(Error::Header)
    };
    let rest = packet.strip_prefix(b"OpusTags").ok_or(Error::Header)?;
    let (count, mut rest) = take(sized(rest)?).map_err(malformed)?;
    // Each takes at least four bytes, so a lying count ends with them.
    for _ in 0..u32::from_le_bytes(count) {
        rest = sized(rest)?;
    }
    Ok(())
}

/// Puts packets together from pages' segments.
#[derive(Default)]
pub(crate) struct Packets {
    /// What earlier pages held of a packet that goes on.
    begun: Vec<u8>,
    /// Whether a packet goes on in the next page.
    pub open: bool,
    /// The most bytes one that goes on over pages may have.
    pub most: usize,
}

impl Packets {
    pub fn of_up_to(most: usize) -> Packets {
        Packets {
            most,
            ..Packets::default()
        }
    }

    /// Gives `each` every packet that ends in `page`; says whether any did.
    pub fn of<E: From<Error>>(
        &mut self,
        page: &Page,
        mut each: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<bool, E> {
        if page.continued != self.open {
            return Err(Error::Page.into());
        }
        let (mut body, mut size, mut ended) = (page.body, 0, false);
        for segment in page.segments {
            size += usize::from(*segment);
            if *segment == u8::MAX {
                continue;
            }
            let (end, rest) = body.split_at_checked(size).ok_or(Error::Page)?;
            (body, size, ended) = (rest, 0, true);
            if self.begun.is_empty() {
                each(end)?;
            } else {
                self.go_on(end)?;
                each(&self.begun)?;
                self.begun.clear();
            }
        }
        self.open = page.segments.last() == Some(&u8::MAX);
        self.go_on(body)?;
        Ok(ended)
    }

    fn go_on(&mut self, part: &[u8]) -> Result<(), Error> {
        if self.begun.len() + part.len() > self.most {
            return Err(Error::Packet);
        }
        self.begun.extend_from_slice(part);
        Ok(())
    }
}
