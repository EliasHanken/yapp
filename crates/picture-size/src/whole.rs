//! Whether a GIF can be read to its end. Its pixels are packed so that only reading them
//! tells whether they're whole.

use std::io::Read;
use std::time::{Duration, Instant};

use gif::{ColorOutput, DecodeOptions, DecodingError};

use crate::NotShown;

/// Reading takes no longer than this, looked at between frames.
const AT_MOST: Duration = Duration::from_secs(3);

/// Read a GIF of so many `frames` to its end. It keeps one frame at a time, a byte for each
/// pixel: [`crate::measure`] it first.
pub(crate) fn read(file: impl Read, frames: u64) -> Result<(), NotShown> {
    read_within(AT_MOST, file, frames)
}

fn read_within(at_most: Duration, file: impl Read, frames: u64) -> Result<(), NotShown> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    let mut reader = options.read_info(file).map_err(why)?;
    let started = Instant::now();
    let (mut pixels, mut bad) = (Vec::new(), 0);
    while started.elapsed() < at_most {
        let read = match reader.next_frame_info() {
            Ok(None) => return Ok(()),
            Ok(Some(_)) => {
                pixels.resize(reader.buffer_size(), 0);
                reader.read_into_buffer(&mut pixels)
            }
            Err(error) => Err(error),
        };
        match read.map_err(why) {
            Ok(()) => {}
            Err(NotShown::Damaged) if bad < frames => bad += 1,
            Err(why) => return Err(why),
        }
    }
    Err(NotShown::OutOfTime)
}

fn why(error: DecodingError) -> NotShown {
    match error {
        DecodingError::Io(error) => error.into(),
        _ => NotShown::Damaged,
    }
}

#[cfg(test)]
mod tests {
    use yapp_picture_notes::Kind;
    use yapp_picture_notes::samples::{cut_off, plain};

    use super::*;

    #[test]
    fn a_gif_is_read_to_its_end_or_it_says_why_not() {
        let gif = plain(Kind::Gif);
        assert_eq!(read(gif, 2), Ok(()));
        assert_eq!(read(&cut_off(Kind::Gif)[..], 2), Err(NotShown::Damaged));
        let hurried = read_within(Duration::ZERO, gif, 2);
        assert_eq!(hurried, Err(NotShown::OutOfTime), "not called damaged");
    }
}
