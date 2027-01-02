//! What goes into the chip and what comes out of it, as bytes.

/// Writes a picture of `width` dots a row as NV12, which every chip takes: the brightness, then
/// both colours by turns. Each plane is its bytes, and how far its rows are apart.
pub(super) fn to_nv12(
    (y, stride_y): (&[u8], usize),
    (u, stride_u): (&[u8], usize),
    (v, stride_v): (&[u8], usize),
    width: usize,
    out: &mut Vec<u8>,
) {
    out.clear();
    for row in y.chunks(stride_y) {
        out.extend_from_slice(&row[..width]);
    }
    for (u, v) in u.chunks(stride_u).zip(v.chunks(stride_v)) {
        let both = u[..width / 2].iter().zip(&v[..width / 2]);
        out.extend(both.flat_map(|(u, v)| [*u, *v]));
    }
}

/// The kind of a unit that only fills up. Some chips send them to keep to their rate.
const FILLING: u8 = 12;

/// Appends `coded` to `out` without the units that only fill up.
pub(super) fn without_filling(coded: &[u8], out: &mut Vec<u8>) {
    let starts: Vec<usize> = (coded.windows(4).enumerate())
        .filter(|(_, bytes)| bytes.starts_with(&[0, 0, 1]))
        .map(|(at, _)| at)
        .collect();
    let fills = |start: usize| coded[start + 3] & 0x1f == FILLING;
    if !starts.iter().any(|start| fills(*start)) {
        return out.extend_from_slice(coded);
    }
    let ends = starts.iter().skip(1).copied().chain([coded.len()]);
    for (start, end) in starts.iter().copied().zip(ends) {
        if !fills(start) {
            out.push(0);
            out.extend_from_slice(&coded[start..end]);
        }
    }
}

/// Whether `coded` is a key frame, if it's a picture that can go out: one `asked` for as a key
/// frame is one, and a key frame has what's needed to begin with it. Else what's wrong: those who
/// watch would see nothing new, and nobody would notice here.
pub(super) fn checked(coded: &[u8], asked: bool) -> Result<bool, &'static str> {
    const SLICE: u8 = 1;
    const KEY_SLICE: u8 = 5;
    const PARAMETERS: [u8; 2] = [7, 8];
    let units = (coded.windows(4)).filter(|bytes| bytes.starts_with(&[0, 0, 1]));
    let mut before = Vec::new();
    // What a key frame needs comes before its first slice: no need to read on.
    for kind in units.map(|bytes| bytes[3] & 0x1f) {
        match kind {
            SLICE if asked => return Err("no key frame came where one was asked for"),
            SLICE => return Ok(false),
            KEY_SLICE if PARAMETERS.iter().all(|kind| before.contains(kind)) => return Ok(true),
            KEY_SLICE => return Err("a key frame came without its parameter sets"),
            kind => before.push(kind),
        }
    }
    Err("an empty picture came")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_with_wider_rows_comes_out_without_what_is_beside_it() {
        // 4 × 2 dots; 9 is beside the picture, and missing after the last row.
        let y = [1, 2, 3, 4, 9, 9, 5, 6, 7, 8];
        let (u, v) = ([10, 11, 9], [20, 21]);
        let mut out = vec![7; 3];
        to_nv12((&y, 6), (&u, 3), (&v, 2), 4, &mut out);
        assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8, 10, 20, 11, 21]);
    }

    #[test]
    fn what_cant_be_shown_is_noticed() {
        let unit = |kind: u8| [0, 0, 0, 1, 0x60 | kind, 9, 9];
        let of = |kinds: &[u8]| kinds.iter().copied().flat_map(unit).collect::<Vec<_>>();
        assert_eq!(checked(&of(&[1]), false), Ok(false));
        assert_eq!(checked(&of(&[9, 7, 8, 6, 5, 5]), true), Ok(true));
        assert_eq!(checked(&of(&[7, 8, 5]), false), Ok(true), "one by itself");
        assert!(
            checked(&of(&[1]), true).is_err(),
            "asked for, and didn't come"
        );
        assert!(
            checked(&of(&[5]), true).is_err(),
            "nobody could begin with it"
        );
        assert!(checked(&of(&[7, 5]), false).is_err());
        for none in [&[][..], &[0, 0, 1], &of(&[7, 8]), &of(&[9])] {
            assert!(checked(none, false).is_err(), "{none:?}");
        }
    }

    #[test]
    fn only_what_fills_up_is_left_out() {
        let whole = [0, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x65, 6, 7];
        let mut out = vec![];
        without_filling(&whole, &mut out);
        assert_eq!(out, whole, "as it came");
        let mut filled = whole.to_vec();
        filled.extend([0, 0, 1, 0x0c, 0xff, 0xff, 0x80]);
        out.clear();
        without_filling(&filled, &mut out);
        assert_eq!(out, [0, 0, 0, 1, 0x67, 5, 0, 0, 0, 1, 0x65, 6, 7]);
        for short in [&[][..], &[0, 0, 1], &[0, 0, 1, 0x0c]] {
            out.clear();
            without_filling(short, &mut out);
            assert!(out.len() <= short.len());
        }
    }
}
