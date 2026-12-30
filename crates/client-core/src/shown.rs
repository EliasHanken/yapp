//! What may be shown of the pictures a server or a GIF host sends. Whatever draws one
//! decodes it whole into memory. So it's looked at here first, whichever server it came
//! from.

use std::collections::HashMap;
use std::io::{self, BufReader, Cursor};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use yapp_picture_size::{MAX_PIXELS, NotShown, Picture, shown};
use yapp_protocol::http::{AttachmentDto, ImageInfo};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The most pixels a GIF from the library has, all its frames together: more than a
/// picture from a server, since the library's own are often larger.
const MAX_GIF_PIXELS: u64 = 100_000_000;

/// The kept files looked at before, and how large each is if it can be shown. A file never changes
/// under its name ([`crate::kept_files`]).
#[derive(Debug, Default)]
pub(crate) struct Looked(Mutex<HashMap<PathBuf, Option<ImageInfo>>>);

impl Looked {
    /// The kept file at `path`, if it's a picture that can be shown.
    pub(crate) async fn picture_at(&self, path: PathBuf) -> Result<PathBuf> {
        self.size_of(&path).await?;
        Ok(path)
    }

    /// How large the kept file at `path` is, if it's a picture that can be shown.
    pub(crate) async fn size_of(&self, path: &PathBuf) -> Result<ImageInfo> {
        let before = self.lock().get(path).copied();
        let size = match before {
            Some(known) => known,
            None => {
                let file = path.clone();
                let found = tokio::task::spawn_blocking(move || {
                    let file = BufReader::new(std::fs::File::open(file)?);
                    can_be_shown(shown(file, MAX_PIXELS))
                });
                let found = found.await.map_err(io::Error::other)??;
                self.lock().insert(path.clone(), found);
                found
            }
        };
        size.ok_or(ClientError::NotShown)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Option<ImageInfo>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How large a picture is, if it can be shown. One that couldn't be read, or not in time, may be next
/// time.
fn can_be_shown(looked: std::result::Result<Picture, NotShown>) -> Result<Option<ImageInfo>> {
    match looked {
        Ok(Picture { width, height, .. }) => Ok(Some(ImageInfo { width, height })),
        Err(NotShown::OtherKind | NotShown::Damaged | NotShown::TooLarge) => Ok(None),
        Err(NotShown::OutOfTime) => Err(io::Error::from(io::ErrorKind::TimedOut).into()),
        Err(NotShown::Unreadable(kind)) => Err(io::Error::from(kind).into()),
    }
}

/// The file of a GIF from the library, if it can be shown.
pub(crate) async fn library_gif(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let looking = tokio::task::spawn_blocking(move || {
        match can_be_shown(shown(Cursor::new(&bytes), MAX_GIF_PIXELS))? {
            Some(_) => Ok(bytes),
            None => Err(ClientError::NotShown),
        }
    });
    looking.await.map_err(io::Error::other)?
}

impl ClientHandle {
    /// A local copy of `file`, a picture to show: [`Self::attachment_file`], refused as
    /// [`ClientError::NotShown`] if it's damaged or too large for that. It can still be
    /// saved.
    pub async fn picture_file(&self, file: &AttachmentDto) -> Result<PathBuf> {
        let path = self.attachment_file(file).await?;
        self.shared.looked.picture_at(path).await
    }
}

#[cfg(test)]
mod tests {
    use yapp_picture_notes::Kind;
    use yapp_picture_notes::samples::{cut_off, moving_webp_with_notes, plain};

    use super::*;

    #[tokio::test]
    async fn a_library_gif_is_shown_if_its_whole() {
        for good in [plain(Kind::Gif).to_vec(), moving_webp_with_notes()] {
            assert_eq!(library_gif(good.clone()).await.unwrap(), good);
        }
        for bad in [cut_off(Kind::WebP), cut_off(Kind::Gif), b"<svg/>".to_vec()] {
            assert!(matches!(library_gif(bad).await, Err(ClientError::NotShown)));
        }
    }

    #[test]
    fn a_file_not_read_says_nothing_of_the_picture() {
        assert_eq!(can_be_shown(Err(NotShown::Damaged)).unwrap(), None);
        assert_eq!(can_be_shown(Err(NotShown::TooLarge)).unwrap(), None);
        // An error, so it isn't kept, and can be tried again.
        for why in [
            NotShown::OutOfTime,
            NotShown::Unreadable(io::ErrorKind::Other),
        ] {
            let unknown = can_be_shown(Err(why));
            assert!(matches!(unknown, Err(ClientError::Io(_))), "{why:?}");
        }
    }

    #[tokio::test]
    async fn a_kept_file_is_shown_if_its_whole() {
        let dir = tempfile::tempdir().unwrap();
        let looked = Looked::default();
        for (n, (bytes, shown)) in [
            (plain(Kind::Gif).to_vec(), true),
            (plain(Kind::Png).to_vec(), true),
            (cut_off(Kind::WebP), false),
            (cut_off(Kind::Gif), false),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(n.to_string());
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(looked.picture_at(path.clone()).await.is_ok(), shown);
            std::fs::remove_file(&path).unwrap();
            let again = looked.picture_at(path).await;
            assert_eq!(again.is_ok(), shown, "known, so not read again");
        }
    }
}
