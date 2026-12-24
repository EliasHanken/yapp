//! What a file is, from its first bytes: a name can say anything.

/// A kind of video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// MP4, MOV and their relatives. One without a picture in it, such as an M4A, begins
    /// the same way.
    Mp4,
    /// One that can carry notes and that we can't take apart: WebM and Matroska, AVI,
    /// Windows Media, Flash, RealMedia, MXF, Ogg with pictures, MPEG's streams.
    Other,
}

/// How much of a file's beginning [`Kind::of`] looks at.
pub const LOOK_AT: usize = 1024;

/// Where the first packet of an MPEG stream begins and how far it is to the next, as sent
/// and as cameras store it.
const PACKETS: [(usize, usize); 2] = [(0, 188), (4, 192)];
/// So many packets begin with a `G` where they should. A text hardly has as many there, and
/// a stream with fewer shows nothing yet.
const PACKETS_SEEN: usize = 4;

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
        // Old MOVs begin with some of these, a part of a video in pieces with others, and
        // any part may come first. So can a text have them here, but then its first byte is
        // a letter, which would make for a part of 500 MB.
        b"free" | b"skip" | b"wide" | b"pnot" | b"uuid" | b"udta" | b"meta" | b"styp" | b"sidx"
        | b"moof" => *first < 0x20,
        _ => false,
    }
}

fn is_other(head: &[u8]) -> bool {
    const BEGINNINGS: [&[u8]; 8] = [
        // Matroska and WebM; Windows Media; Flash; RealMedia; MXF.
        b"\x1A\x45\xDF\xA3",
        b"\x30\x26\xB2\x75\x8E\x66\xCF\x11",
        b"FLV\x01",
        b".RMF",
        b"\x06\x0E\x2B\x34\x02\x05\x01\x01",
        // MPEG: a program stream, and pictures with nothing around them.
        b"\0\0\x01\xBA",
        b"\0\0\x01\xB3",
        b"\0\0\x01\xB0",
    ];
    BEGINNINGS.iter().any(|b| head.starts_with(b))
        || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI "))
        || is_ogg_with_pictures(head)
        || is_bare_stream(head)
        || PACKETS.iter().any(|(first, apart)| {
            let mut begins = head.iter().skip(*first).step_by(*apart);
            begins
                .by_ref()
                .take(PACKETS_SEEN)
                .filter(|b| **b == b'G')
                .count()
                == PACKETS_SEEN
        })
}

/// Ogg names what's in it at its beginning, one page for each.
fn is_ogg_with_pictures(head: &[u8]) -> bool {
    const PICTURES: [&[u8]; 5] = [
        b"\x80theora",
        b"\x80daala",
        b"BBCD\0",
        b"OVP80",
        b"\x01video\0",
    ];
    head.starts_with(b"OggS")
        && PICTURES
            .iter()
            .any(|name| head.windows(name.len()).any(|w| w == *name))
}

/// H.264 or HEVC with nothing around it: it begins with its settings, a note, or a mark
/// that a picture begins.
fn is_bare_stream(head: &[u8]) -> bool {
    let first = head.strip_prefix(b"\0").unwrap_or(head);
    matches!(
        first
            .strip_prefix(b"\0\0\x01")
            .or(head.strip_prefix(b"\0\0\x01")),
        Some([0x67 | 0x27 | 0x06 | 0x09, ..] | [0x40 | 0x42 | 0x46 | 0x4E, 0x01, ..])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_are_told_from_other_files() {
        let (mut stream, mut stored) = ([0; LOOK_AT], [0; LOOK_AT]);
        for n in 0..5 {
            (stream[188 * n], stored[4 + 192 * n]) = (0x47, 0x47);
        }
        let mut film = b"OggS\0\x02".to_vec();
        film.resize(28, 0);
        film.extend_from_slice(b"\x80theora\x03\x02");
        // Two lines of a text can begin alike.
        let mut text = [b'.'; LOOK_AT];
        (text[0], text[188]) = (b'G', b'G');
        for (head, kind) in [
            (&b"\0\0\0\x18ftypisom\0\0\0\0"[..], Kind::Mp4),
            (b"\0\0\0\x14ftypqt  \0\0\0\0", Kind::Mp4),
            (b"\0\0\x12\x34moov\0\0\0\x6Cmvhd", Kind::Mp4),
            (b"\0\0\0\x01mdat", Kind::Mp4),
            (b"\0\0\0\x08wide\0\0\0\0mdat", Kind::Mp4),
            (b"\x1A\x45\xDF\xA3\x01\0\0\0", Kind::Other),
            (b"RIFF\0\0\0\0AVI LIST", Kind::Other),
            (b"\0\0\x01\xBA\x44", Kind::Other),
            (b"\0\0\x01\xB3\x14\0\xF0", Kind::Other),
            (b"\0\0\0\x01\x67\x64\0\x28", Kind::Other),
            (b"\x06\x0E\x2B\x34\x02\x05\x01\x01\x0D", Kind::Other),
            (b"\0\0\0\x18uuid\xBE\x7A\xCF\xCB", Kind::Mp4),
            (b"\0\0\0\x18stypmsdh\0\0\0\0", Kind::Mp4),
            (b"\0\0\x01\0moof\0\0\0\x10mfhd", Kind::Mp4),
            (b"\0\0\x01\0udta", Kind::Mp4),
            (b"\0\0\x01\0meta", Kind::Mp4),
            (&film, Kind::Other),
            (b"OggS\0\x02\0\0\0\0\0\0\0\0OVP80\x01", Kind::Other),
            (b"\0\0\x01\x67\x64\0\x28", Kind::Other),
            (b"\0\0\x01\x40\x01\x0C", Kind::Other),
            (b"\0\0\0\x01\x42\x01\x01", Kind::Other),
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
            b"The metal",
            b"OggS\0\x02\0\0\0\0\0\0\0\0\x01vorbis",
            &text,
            b"Good evening",
            b"RIFF\0\0\0\0WAVEfmt ",
            b"RIFF\0\0\0\0WEBPVP8 ",
            b"%PDF-1.7",
            // What the Finder keeps about a folder, and an icon.
            b"\0\0\0\x01Bud1\0\0\x10\0",
            b"\0\0\x01\0\x01\0\x20\x20",
            b"\xFF\xD8\xFF",
            &[0; LOOK_AT],
        ] {
            assert_eq!(Kind::of(none), None, "{none:?}");
        }
    }
}
