//! Small made-up pictures for tests, plain and with notes. The place in the notes is
//! invented and no camera was involved.

use crate::Kind;
use crate::png::crc32;

/// The place the notes name. No other part of a picture holds these words.
pub const PLACE: &str = "Invented Cove 17";
/// What stands for a colour profile, in the kinds that hold one as it is (JPEG, WebP).
pub const PROFILE: &[u8] = b"made-up colours";

/// The kinds whose notes can be taken out.
pub const KINDS: [Kind; 4] = [Kind::Jpeg, Kind::Png, Kind::Gif, Kind::WebP];

/// Six pixels wide and four high, without notes; the GIF has two frames.
///
/// # Panics
/// For [`Kind::Other`], of which there's no plain one.
pub fn plain(kind: Kind) -> &'static [u8] {
    match kind {
        Kind::Jpeg => include_bytes!("../samples/plain.jpg"),
        Kind::Png => include_bytes!("../samples/plain.png"),
        Kind::Gif => include_bytes!("../samples/plain.gif"),
        Kind::WebP => include_bytes!("../samples/plain.webp"),
        Kind::Other => panic!("no plain sample of another kind"),
    }
}

/// [`plain`] with every sort of note its kind has, all naming [`PLACE`], and more after its
/// end. All but the GIF say they're to be turned a quarter (6). [`Kind::Other`] is the
/// beginning of a HEIC file.
pub fn with_notes(kind: Kind) -> Vec<u8> {
    let plain = match kind {
        Kind::Other => return heic(),
        kind => plain(kind),
    };
    let place = PLACE.as_bytes();
    let xmp = format!("<x:xmpmeta>{PLACE}</x:xmpmeta>").into_bytes();
    match kind {
        Kind::Jpeg => {
            // After the start and the JFIF segment.
            let (head, rest) = plain.split_at(20);
            let notes = [
                segment(0xE1, &[b"Exif\0\0", &exif(6)[..]]),
                segment(0xE1, &[b"http://ns.adobe.com/xap/1.0/\0", &xmp]),
                segment(0xE2, &[b"ICC_PROFILE\0\x01\x01", PROFILE]),
                segment(0xE2, &[b"MPF\0", place]),
                segment(0xED, &[b"Photoshop 3.0\08BIM\x04\x04", place]),
                segment(0xFE, &[place]),
            ];
            [head, &notes.concat(), rest, plain, place].concat()
        }
        Kind::Png => {
            // After the signature and IHDR, and after IEND.
            let (head, rest) = plain.split_at(33);
            let notes = [
                png_chunk(b"eXIf", &exif(6)),
                png_chunk(b"tEXt", &[b"Comment\0", place].concat()),
                png_chunk(
                    b"iTXt",
                    &[&b"XML:com.adobe.xmp\0\0\0\0\0"[..], &xmp].concat(),
                ),
                png_chunk(b"tIME", &[7, 208, 1, 1, 0, 0, 0]),
                png_chunk(b"plAc", place),
            ];
            [head, &notes.concat(), rest, place].concat()
        }
        Kind::Gif => {
            // After the header and its 256 colours.
            let (head, rest) = plain.split_at(13 + 768);
            let length = u8::try_from(place.len()).unwrap_or_default();
            let comment = [&[0x21, 0xFE, length], place, &[0]].concat();
            // XMP isn't cut into blocks: 258 bytes after it bring a reader back in step.
            let magic: Vec<u8> = std::iter::once(1)
                .chain((0..=255).rev())
                .chain([0])
                .collect();
            let xmp = [&b"\x21\xFF\x0BXMP DataXMP"[..], &xmp, &magic].concat();
            [head, &comment, &xmp, rest, place].concat()
        }
        Kind::WebP => {
            // 6 by 4, with a profile, EXIF and XMP.
            let about = [0x20 | 0x08 | 0x04, 0, 0, 0, 5, 0, 0, 3, 0, 0];
            webp(&[
                webp_chunk(b"VP8X", &about),
                webp_chunk(b"ICCP", PROFILE),
                plain[12..].to_vec(),
                webp_chunk(b"EXIF", &exif(6)),
                webp_chunk(b"XMP ", &xmp),
                webp_chunk(b"NOTE", place),
            ])
        }
        Kind::Other => unreachable!("returned above"),
    }
}

/// A WebP of two frames, with notes beside and inside them.
pub fn moving_webp_with_notes() -> Vec<u8> {
    let place = PLACE.as_bytes();
    let about = [0x02 | 0x04, 0, 0, 0, 5, 0, 0, 3, 0, 0];
    // At the corner, 6 by 4, shown for 100 ms.
    let shown = [0, 0, 0, 0, 0, 0, 5, 0, 0, 3, 0, 0, 100, 0, 0, 0];
    let pixels = &plain(Kind::WebP)[12..];
    let frame = [&shown, pixels, &webp_chunk(b"NOTE", place)].concat();
    webp(&[
        webp_chunk(b"VP8X", &about),
        webp_chunk(b"ANIM", &[0; 6]),
        webp_chunk(b"ANMF", &frame),
        webp_chunk(b"ANMF", &frame),
        webp_chunk(b"XMP ", place),
    ])
}

/// The plain picture of `kind`, cut off before its end.
pub fn cut_off(kind: Kind) -> Vec<u8> {
    let plain = plain(kind);
    plain[..plain.len() - 10].to_vec()
}

/// A JPEG of 24 by 16 that comes sharper bit by bit: its pixels are in ten parts with tables
/// between them, and restarts.
pub fn progressive() -> &'static [u8] {
    include_bytes!("../samples/progressive.jpg")
}

/// `jpeg` that says another size after its pixels, 65,535 by 65,535, with more pixels for it.
///
/// # Panics
/// If `jpeg` isn't one of these samples.
pub fn two_sizes(jpeg: &[u8]) -> Vec<u8> {
    let frame = (jpeg.windows(2)).position(|two| matches!(two, [0xFF, 0xC0 | 0xC2]));
    let frame = frame.expect("a size");
    let pixels = jpeg.windows(2).rposition(|two| two == [0xFF, 0xDA]);
    let pixels = pixels.expect("pixels");
    // Marker, length and precision, then the size.
    let length = 2 + usize::from(u16::from_be_bytes([jpeg[frame + 2], jpeg[frame + 3]]));
    let mut other = jpeg[frame..frame + length].to_vec();
    other[5..9].fill(0xFF);
    [&jpeg[..jpeg.len() - 2], &other, &jpeg[pixels..]].concat()
}

fn heic() -> Vec<u8> {
    let head = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
    [&head[..], PLACE.as_bytes()].concat()
}

/// EXIF as a phone writes it: maker, which way up, serial number, place and a preview.
fn exif(turn: u8) -> Vec<u8> {
    const ASCII: u16 = 2;
    const SHORT: u16 = 3;
    const LONG: u16 = 4;
    const FRACTION: u16 = 5;
    const BYTES: u16 = 7;
    let (maker, serial) = (b"Made-up Cameras\0", b"SERIAL-12345\0");
    let area = [b"ASCII\0\0\0", PLACE.as_bytes()].concat();
    // 12, 34 and 56, each over 1.
    let latitude: Vec<u8> = [12u32, 1, 34, 1, 56, 1]
        .iter()
        .flat_map(|n| n.to_be_bytes())
        .collect();
    let preview = plain(Kind::Jpeg);
    // Four lists of entries, then what they point at.
    let long = |n: usize| u32::try_from(n).unwrap_or_default();
    let list = |entries: usize| 2 + 12 * entries + 4;
    let camera = 8 + list(4);
    let place = camera + list(1);
    let small = place + list(3);
    let maker_at = small + list(2);
    let serial_at = maker_at + maker.len();
    let latitude_at = serial_at + serial.len();
    let area_at = latitude_at + latitude.len();
    let preview_at = area_at + area.len();

    let mut out = b"MM\0*\0\0\0\x08".to_vec();
    let mut write = |next: usize, entries: &[(u16, u16, usize, u32)]| {
        out.extend(
            u16::try_from(entries.len())
                .unwrap_or_default()
                .to_be_bytes(),
        );
        for (tag, kind, count, value) in entries {
            out.extend(tag.to_be_bytes());
            out.extend(kind.to_be_bytes());
            out.extend(long(*count).to_be_bytes());
            out.extend(value.to_be_bytes());
        }
        out.extend(long(next).to_be_bytes());
    };
    let first = [
        (0x010F, ASCII, maker.len(), long(maker_at)),
        (0x0112, SHORT, 1, u32::from(turn) << 16),
        (0x8769, LONG, 1, long(camera)),
        (0x8825, LONG, 1, long(place)),
    ];
    write(small, &first);
    write(0, &[(0xA431, ASCII, serial.len(), long(serial_at))]);
    let north = u32::from_be_bytes(*b"N\0\0\0");
    let where_it_was = [
        (0x01, ASCII, 2, north),
        (0x02, FRACTION, 3, long(latitude_at)),
        (0x1C, BYTES, area.len(), long(area_at)),
    ];
    write(0, &where_it_was);
    let where_it_is = [
        (0x0201, LONG, 1, long(preview_at)),
        (0x0202, LONG, 1, long(preview.len())),
    ];
    write(0, &where_it_is);
    out.extend([&maker[..], serial, &latitude, &area, preview].concat());
    out
}

/// A JPEG segment.
pub fn segment(marker: u8, inside: &[&[u8]]) -> Vec<u8> {
    let inside = inside.concat();
    let length = u16::try_from(inside.len() + 2).unwrap_or(u16::MAX);
    [&[0xFF, marker], &length.to_be_bytes()[..], &inside].concat()
}

/// A PNG chunk.
pub fn png_chunk(name: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    let length = u32::try_from(inside.len()).unwrap_or(u32::MAX);
    let named = [name, inside].concat();
    let checksum = crc32(&named).to_be_bytes();
    [&length.to_be_bytes(), &named[..], &checksum].concat()
}

/// A WebP chunk, padded.
pub fn webp_chunk(name: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    let length = u32::try_from(inside.len()).unwrap_or(u32::MAX);
    let padding: &[u8] = if length % 2 == 1 { &[0] } else { &[] };
    [name, &length.to_le_bytes()[..], inside, padding].concat()
}

/// A WebP of these chunks.
pub fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
    let chunks = chunks.concat();
    let length = u32::try_from(chunks.len() + 4).unwrap_or(u32::MAX);
    [b"RIFF", &length.to_le_bytes()[..], b"WEBP", &chunks].concat()
}
