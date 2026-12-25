//! The decoder's side: it does what it's asked until nobody asks any more.

use std::io::{self, BufWriter, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use yapp_client_core::call::Picture;
use yapp_video_file::Turn;

use super::cutting::{Cutting, opens_at};
use super::link::{self, Ask, Changes};
use super::shape::PIXEL;
use crate::videos::turned::{Rows, turned};
use crate::videos::{Decoder, Frame, Refused, Wanted};

/// Opens a video, all of its file, as `Wanted`. Its pictures are `Picture::Bgra`, the way
/// they're encoded, and it may begin earlier than asked: they're turned and cut after.
pub type OpenFile<'a> = &'a mut dyn FnMut(&[u8], Wanted) -> Result<Box<dyn Decoder>, Refused>;

/// Answers what comes `from` YAPP, until it's gone or done. What can't be asked ends it too.
/// `version` is that of the YAPP this is.
pub fn serve(
    mut from: impl Read,
    to: impl Write,
    version: &str,
    open: OpenFile<'_>,
) -> io::Result<()> {
    // A picture is written at once, whatever this holds.
    let mut to = BufWriter::new(to);
    link::put_hello(&mut to, version)?;
    let mut file = Vec::new();
    let mut opened: Option<Opened> = None;
    while let Some(ask) = link::asked(&mut from)? {
        let answered = match (ask, &mut opened) {
            (Ask::File(new), _) => {
                (file, opened) = (new, None);
                Ok(())
            }
            (Ask::Open(wanted, Changes { turn, cuts }), _) => {
                // The one before first: two would take twice the memory.
                opened = None;
                let (width, height) = wanted.encoded(turn);
                let encoded = Wanted {
                    from: opens_at(&cuts, wanted.from),
                    width,
                    height,
                    ..wanted
                };
                match open(&file, encoded) {
                    Ok(decoder) => {
                        let cutting = Cutting::new(decoder, cuts, wanted.from, wanted.rate);
                        opened = Some(Opened {
                            decoder: Box::new(cutting),
                            wanted,
                            turn,
                        });
                        link::put_opened(&mut to)
                    }
                    Err(refused) => link::put_refused(&mut to, &refused),
                }
            }
            (Ask::Frame, Some(opened)) => match opened.decoder.frame() {
                Ok(frame) => {
                    let frame = frame.map(|frame| opened.shown(frame)).transpose()?;
                    link::put_frame(&mut to, frame, opened.wanted)
                }
                Err(refused) => link::put_refused(&mut to, &refused),
            },
            (Ask::Sound, Some(opened)) => match opened.decoder.sound() {
                Ok(sound) => {
                    let rate = opened.wanted.rate.unwrap_or(0);
                    link::put_sound(&mut to, sound.as_ref(), rate)
                }
                Err(refused) => link::put_refused(&mut to, &refused),
            },
            (Ask::Frame | Ask::Sound, None) => Err(io::Error::other("nothing is open")),
        };
        answered?;
    }
    Ok(())
}

struct Opened {
    decoder: Box<dyn Decoder>,
    wanted: Wanted,
    turn: Turn,
}

impl Opened {
    /// When a picture is due, and its pixels as they're shown.
    fn shown(&self, frame: Frame) -> io::Result<(Duration, Vec<u8>)> {
        let Picture::Bgra(pixels) = frame.picture.picture else {
            return Err(io::Error::other("only pixels go through a pipe"));
        };
        // The only reference, from a decoder that has just made it.
        let pixels = Arc::try_unwrap(pixels).unwrap_or_else(|shared| shared.to_vec());
        if self.turn == Turn::default() {
            return Ok((frame.at, pixels));
        }
        let (width, height) = (self.wanted.width as usize, self.wanted.height as usize);
        let from = Rows {
            bytes: &pixels[..],
            row: self.wanted.encoded(self.turn).0 as usize * PIXEL,
        };
        let mut shown = vec![0; pixels.len()];
        let mut to = Rows {
            bytes: &mut shown[..],
            row: width * PIXEL,
        };
        turned::<PIXEL>(&from, &mut to, (width, height), self.turn)
            .ok_or_else(|| io::Error::other("a picture of another size"))?;
        Ok((frame.at, shown))
    }
}
