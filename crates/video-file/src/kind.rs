//! What a file is, from its first bytes: a name can say anything.

/// A kind of video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// MP4, MOV and their relatives. One without a picture in it, such as an M4A, begins
    /// the same way.
    Mp4,
    /// One that can carry notes and that we can't take apart: WebM and Matroska, AVI,
    /// Windows Media, Flash, MPEG's streams.
    Other,
}

/// How much of a file's beginning [`Kind::of`] looks at.
pub const LOOK_AT: usize = 256;

/// From one packet of an MPEG stream to the next, as sent and as cameras store it.
const PACKETS: [(usize, usize); 2] = [(0, 188), (4, 192)];

impl Kind {
    /// What the file beginning with `head` is; `None` if it's no video we know.
    /// [`LOOK_AT`] bytes are enough.
    pub fn of(head: &[u8]) -> Option<Kind> {
        if is_mp4(head) {
            Some(Kind::Mp4)
        } else if is_other(head) {
            Some(Kind::Other)
        } else {
            None
        }
    }
}

fn is_mp4(head: &[u8]) -> bool {
    let (Some(first), Some(name)) = (head.first(), head.get(4..8)) else {
        return false;
    };
    match name {
        b"ftyp" | b"moov" | b"mdat" => true,
        // Old MOVs begin with these. So can a text have them here, but then its first byte
        // is a letter, which would make for a part of 500 MB.
        b"free" | b"skip" | b"wide" | b"pnot" => *first < 0x20,
        _ => false,
    }
}

fn is_other(head: &[u8]) -> bool {
    const BEGINNINGS: [&[u8]; 4] = [
        // Matroska and WebM; Windows Media; Flash; an MPEG program stream.
        b"\x1A\x45\xDF\xA3",
        b"\x30\x26\xB2\x75\x8E\x66\xCF\x11",
        b"FLV\x01",
        b"\0\0\x01\xBA",
    ];
    let packets = |(first, apart): &(usize, usize)| {
        head.get(*first) == Some(&0x47) && head.get(first + apart) == Some(&0x47)
    };
    BEGINNINGS.iter().any(|b| head.starts_with(b))
        || matches!(
            head,
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'A',
                b'V',
                b'I',
                b' ',
                ..
            ]
        )
        || PACKETS.iter().any(packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_are_told_from_other_files() {
        let mut stream = [0; LOOK_AT];
        (stream[0], stream[188]) = (0x47, 0x47);
        let mut stored = [0; LOOK_AT];
        (stored[4], stored[196]) = (0x47, 0x47);
        for (head, kind) in [
            (&b"\0\0\0\x18ftypisom\0\0\0\0"[..], Kind::Mp4),
            (b"\0\0\0\x14ftypqt  \0\0\0\0", Kind::Mp4),
            (b"\0\0\x12\x34moov\0\0\0\x6Cmvhd", Kind::Mp4),
            (b"\0\0\0\x01mdat", Kind::Mp4),
            (b"\0\0\0\x08wide\0\0\0\0mdat", Kind::Mp4),
            (b"\x1A\x45\xDF\xA3\x01\0\0\0", Kind::Other),
            (b"RIFF\0\0\0\0AVI LIST", Kind::Other),
            (b"\0\0\x01\xBA\x44", Kind::Other),
            (&stream, Kind::Other),
            (&stored, Kind::Other),
        ] {
            assert_eq!(Kind::of(head), Some(kind), "{head:?}");
        }
        for none in [
            &b""[..],
            b"\0",
            b"The free world",
            b"The skipper",
            b"Good evening",
            b"RIFF\0\0\0\0WAVEfmt ",
            b"RIFF\0\0\0\0WEBPVP8 ",
            b"%PDF-1.7",
            b"\xFF\xD8\xFF",
            &[0; LOOK_AT],
        ] {
            assert_eq!(Kind::of(none), None, "{none:?}");
        }
    }
}
