//! Builds Ogg files page by page, right and wrong ones, without the crate's own writer:
//! what the tests compare it with.

/// A 20 ms packet of `size` bytes: one frame, with padding after it if it's more than a
/// frame may be.
pub fn packet(size: usize) -> Vec<u8> {
    const CELT_20_MS: u8 = 31 << 3;
    let mut bytes = vec![CELT_20_MS];
    if size > 1276 {
        const ONE_FRAME_PADDED: u8 = 0x40 | 1;
        bytes = vec![CELT_20_MS | 3, ONE_FRAME_PADDED];
        // The padding's size, 254 to a byte that says it goes on, and the padding itself.
        let padding = size - 2 - 1000;
        bytes.extend(vec![255; (padding - 1) / 255]);
        bytes.push(((padding - 1) % 255) as u8);
    }
    bytes.extend((bytes.len()..size).map(|i| i as u8));
    bytes
}

/// The samples `packet` plays.
pub const FRAME: u64 = 960;
pub const PRE_SKIP: u16 = 312;

#[allow(dead_code)] // Only one of the test files goes on over pages.
pub const CONTINUED: u8 = 1;
pub const FIRST: u8 = 2;
pub const LAST: u8 = 4;

#[derive(Clone)]
pub struct Page {
    pub flags: u8,
    pub position: u64,
    pub stream: u32,
    pub number: u32,
    pub segments: Vec<u8>,
    pub body: Vec<u8>,
}

impl Page {
    /// Page `number` with whole `packets`.
    pub fn new(flags: u8, number: u32, position: u64, packets: &[Vec<u8>]) -> Page {
        let mut segments = Vec::new();
        for p in packets {
            segments.extend(std::iter::repeat_n(255, p.len() / 255));
            segments.push((p.len() % 255) as u8);
        }
        Page {
            flags,
            position,
            stream: 7,
            number,
            segments,
            body: packets.concat(),
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = b"OggS\0".to_vec();
        out.push(self.flags);
        out.extend(self.position.to_le_bytes());
        out.extend(self.stream.to_le_bytes());
        out.extend(self.number.to_le_bytes());
        out.extend([0; 4]);
        out.push(self.segments.len() as u8);
        out.extend(&self.segments);
        out.extend(&self.body);
        let sum = checksum(&out).to_le_bytes();
        out[22..26].copy_from_slice(&sum);
        out
    }
}

/// Ogg's checksum, bit by bit.
pub fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |mut crc: u32, byte| {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            let carry = crc & 0x8000_0000 != 0;
            crc = (crc << 1) ^ if carry { 0x04C1_1DB7 } else { 0 };
        }
        crc
    })
}

pub fn head(channels: u8, gain: i16, mapping: u8) -> Vec<u8> {
    let mut head = b"OpusHead\x01".to_vec();
    head.push(channels);
    head.extend(PRE_SKIP.to_le_bytes());
    head.extend(48_000_u32.to_le_bytes());
    head.extend(gain.to_le_bytes());
    head.push(mapping);
    head
}

pub fn tags(vendor: &str, comments: &[&str]) -> Vec<u8> {
    let mut tags = b"OpusTags".to_vec();
    tags.extend((vendor.len() as u32).to_le_bytes());
    tags.extend(vendor.as_bytes());
    tags.extend((comments.len() as u32).to_le_bytes());
    for c in comments {
        tags.extend((c.len() as u32).to_le_bytes());
        tags.extend(c.as_bytes());
    }
    tags
}

/// The two header pages, then one page for each count in `packets`, each packet 20 ms;
/// `cut` samples off the end.
pub fn pages(packets: &[usize], cut: u64) -> Vec<Page> {
    let mut pages = vec![
        Page::new(FIRST, 0, 0, &[head(1, 0, 0)]),
        Page::new(0, 1, 0, &[tags("test", &[])]),
    ];
    let mut position = 0;
    for (i, count) in packets.iter().enumerate() {
        position += *count as u64 * FRAME;
        let last = i + 1 == packets.len();
        let (flags, end) = if last {
            (LAST, position - cut)
        } else {
            (0, position)
        };
        let audio: Vec<Vec<u8>> = (0..*count).map(|n| packet(60 + n)).collect();
        pages.push(Page::new(flags, i as u32 + 2, end, &audio));
    }
    pages
}

pub fn file(pages: &[Page]) -> Vec<u8> {
    pages.iter().flat_map(Page::bytes).collect()
}
