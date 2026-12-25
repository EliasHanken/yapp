//! Videos that play in a message (`videos.v1`, docs/plans/2026-12-24-videos-in-chat.md):
//! what an upload is, read from its container. Nothing is decoded, and nothing in the file
//! is changed: notes hidden in it are for the sender's app to take out, as in every file.
//!
//! What isn't a video, or is a larger or longer one than plays, stays a plain file: it's no
//! reason to refuse it.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

use yapp_domain::UserId;
use yapp_protocol::videos::{MAX_BYTES, VideoCodec, VideoDto};
use yapp_video_file::{About, Codec, Error, Kind, LOOK_AT, Video};

use crate::error::AppError;
use crate::picture_check::{at_the_file, in_turn};

/// The video in `user`'s file at `path`, if it's one that plays.
pub(crate) async fn video_in(path: &Path, user: UserId) -> Result<Option<VideoDto>, AppError> {
    let file = path.to_owned();
    let is_one = at_the_file(move || {
        let mut head = Vec::with_capacity(LOOK_AT);
        let file = File::open(file)?;
        file.take(LOOK_AT as u64).read_to_end(&mut head)?;
        Ok(Kind::of(&head) == Some(Kind::Mp4))
    });
    if !is_one.await? {
        return Ok(None);
    }
    let file = path.to_owned();
    // An index made to be costly takes memory, so a few at a time.
    in_turn(user, move || look(&mut File::open(file)?)).await
}

fn look(file: &mut File) -> io::Result<Option<VideoDto>> {
    if file.metadata()?.len() > MAX_BYTES {
        return Ok(None);
    }
    match Video::read(file) {
        Ok(video) => Ok(said(video.about())),
        Err(Error::File(kind)) => Err(kind.into()),
        Err(Error::NotAVideo | Error::OtherKind | Error::Damaged) => Ok(None),
    }
}

/// What the server says of a video, if it's one that plays.
fn said(about: About) -> Option<VideoDto> {
    about.plays().then(|| VideoDto {
        // Up to the next millisecond, so that none is 0 long; `plays` bounds it.
        duration_ms: about.length.as_nanos().div_ceil(1_000_000) as u32,
        width: about.width,
        height: about.height,
        codec: match about.codec {
            Codec::H264 => VideoCodec::H264,
            Codec::Hevc => VideoCodec::Hevc,
            Codec::Av1 => VideoCodec::Av1,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use yapp_video_file::Sound;

    use super::*;

    /// The database takes no video of 0 ms, and the upload would fail with it.
    #[test]
    fn the_shortest_and_the_longest_can_be_kept() {
        for (length, ms) in [
            (Duration::from_nanos(1), 1),
            (Duration::from_micros(1_001), 2),
            (yapp_video_file::LONGEST, 600_000),
        ] {
            let about = About {
                length,
                width: 16,
                height: 16,
                coded: Some((16, 16)),
                codec: Codec::H264,
                pictures: 1,
                left_over: 0,
                sound: Sound::None,
                own_speed: true,
            };
            assert_eq!(said(about).map(|v| v.duration_ms), Some(ms), "{length:?}");
        }
    }
}
