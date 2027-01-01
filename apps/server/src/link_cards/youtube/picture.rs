//! A video's picture: small enough, really a JPEG, and without hidden notes. Its pixels stay
//! as YouTube made them, as its rules ask.

use yapp_picture_notes::without_notes;
use yapp_picture_size::{Kind, measure};

/// The most of a picture that's read.
pub(super) const MAX_PICTURE: usize = 256 * 1024;
/// The longest a side may be. YouTube's are 320 by 180.
const MAX_SIDE: u32 = 640;

/// The picture in `bytes` as it's kept; none if it's something else, whatever it was called, or
/// says two sizes. One cut off in its pixels is kept: it shows what came.
pub(super) fn checked(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let clean = without_notes(&bytes).ok()?.unwrap_or(bytes);
    let picture = measure(&clean[..]).ok()?;
    let small = picture.width.max(picture.height) <= MAX_SIDE;
    (picture.kind == Kind::Jpeg && small).then_some(clean)
}

#[cfg(test)]
mod tests {
    use yapp_picture_notes::Kind as Of;
    use yapp_picture_notes::samples::{
        KINDS, PLACE, cut_off, plain, progressive, two_sizes, with_notes,
    };

    use super::*;

    #[test]
    fn only_a_small_jpeg_is_kept_and_without_its_notes() {
        assert_eq!(checked(plain(Of::Jpeg).into()).unwrap(), plain(Of::Jpeg));
        let clean = checked(with_notes(Of::Jpeg)).unwrap();
        let place = PLACE.as_bytes();
        assert!(!clean.windows(place.len()).any(|w| w == place));
        for other in KINDS.into_iter().filter(|k| *k != Of::Jpeg) {
            assert_eq!(checked(plain(other).into()), None, "{other:?}");
        }
        for not_one in ["", "<svg/>", "<html>", "\u{fffd}\u{fffd}"] {
            assert_eq!(checked(not_one.into()), None, "{not_one}");
        }
        // The same picture, saying it's 641 pixels wide.
        let mut wide = plain(Of::Jpeg).to_vec();
        let frame = wide.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        wide[frame + 7..frame + 9].copy_from_slice(&641u16.to_be_bytes());
        assert_eq!(measure(&wide[..]).unwrap().width, 641);
        assert_eq!(checked(wide), None);
        // One that says so only after the pixels.
        for jpeg in [plain(Of::Jpeg), progressive()] {
            assert_eq!(checked(jpeg.into()).unwrap(), jpeg);
            assert_eq!(checked(two_sizes(jpeg)), None);
        }
        let cut = cut_off(Of::Jpeg);
        assert_eq!(checked(cut.clone()), Some(cut), "it shows what came");
    }
}
