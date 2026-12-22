//! One Ogg page (RFC 3533, section 6): a header, a table of segment sizes, and up to
//! 255 segments of at most 255 bytes. A packet is a run of full segments and one that is
//! not full, and may go on in the next page.

use crate::Error;
use crate::crc::checksum;

const HEADER: usize = 27;
const CONTINUED: u8 = 1;
const FIRST: u8 = 2;
const LAST: u8 = 4;

/// The position of a page on which no packet ends.
pub(crate) const NO_PACKET_ENDS: u64 = u64::MAX;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Page<'a> {
    /// It begins in the middle of a packet.
    pub continued: bool,
    pub first: bool,
    pub last: bool,
    /// The samples of all packets up to the last one that ends here.
    pub position: u64,
    pub stream: u32,
    pub number: u32,
    /// Each segment's size.
    pub segments: &'a [u8],
    pub body: &'a [u8],
}

impl<'a> Page<'a> {
    /// The page `bytes` starts with, and what comes after it.
    pub fn read(bytes: &'a [u8]) -> Result<(Page<'a>, &'a [u8]), Error> {
        let (header, rest) = bytes
            .split_first_chunk::<HEADER>()
            .ok_or(Error::Truncated)?;
        let [b'O', b'g', b'g', b'S', 0, flags, header_rest @ ..] = header else {
            return Err(Error::Page);
        };
        let (position, header_rest) = take(header_rest)?;
        let (stream, header_rest) = take(header_rest)?;
        let (number, header_rest) = take(header_rest)?;
        let (sum, header_rest) = take(header_rest)?;
        let count = usize::from(*header_rest.first().ok_or(Error::Truncated)?);
        let (segments, rest) = rest.split_at_checked(count).ok_or(Error::Truncated)?;
        let size = segments.iter().copied().map(usize::from).sum();
        let (body, rest) = rest.split_at_checked(size).ok_or(Error::Truncated)?;
        // The checksum counts its own four bytes as zeros.
        if u32::from_le_bytes(sum)
            != checksum(&[&header[..22], &[0; 4], &header[26..], segments, body])
        {
            return Err(Error::Checksum);
        }
        if segments.is_empty() || flags & !(CONTINUED | FIRST | LAST) != 0 {
            return Err(Error::Page);
        }
        let page = Page {
            continued: flags & CONTINUED != 0,
            first: flags & FIRST != 0,
            last: flags & LAST != 0,
            position: u64::from_le_bytes(position),
            stream: u32::from_le_bytes(stream),
            number: u32::from_le_bytes(number),
            segments,
            body,
        };
        Ok((page, rest))
    }

    /// Append this page to `out`.
    pub fn write(&self, out: &mut Vec<u8>) {
        let flags = [
            (self.continued, CONTINUED),
            (self.first, FIRST),
            (self.last, LAST),
        ];
        let flags = flags
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, flag)| flag)
            .sum::<u8>();
        let start = out.len();
        out.extend_from_slice(b"OggS\0");
        out.push(flags);
        out.extend_from_slice(&self.position.to_le_bytes());
        out.extend_from_slice(&self.stream.to_le_bytes());
        out.extend_from_slice(&self.number.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.push(self.segments.len() as u8);
        out.extend_from_slice(self.segments);
        out.extend_from_slice(self.body);
        let sum = checksum(&[&out[start..]]);
        out[start + 22..start + 26].copy_from_slice(&sum.to_le_bytes());
    }
}

/// The first `N` of `bytes`, and the rest.
pub(crate) fn take<const N: usize>(bytes: &[u8]) -> Result<([u8; N], &[u8]), Error> {
    let (first, rest) = bytes.split_first_chunk::<N>().ok_or(Error::Truncated)?;
    Ok((*first, rest))
}
