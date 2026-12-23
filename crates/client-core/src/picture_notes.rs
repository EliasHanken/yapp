//! Pictures leave this device without their hidden notes (yapp-picture-notes): where and
//! when they were taken, with which camera. Other files go as they are. A picture whose
//! notes can't be taken out isn't sent until the person has said it may go as it is.

use std::path::{Path, PathBuf};

use tokio::io::AsyncReadExt as _;
use yapp_domain::ChannelId;
use yapp_picture_notes::{Error, Kind, LOOK_AT, without_notes};
use yapp_protocol::http::AttachmentDto;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// What becomes of a picture whose notes can't be taken out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StuckNotes {
    /// It isn't sent: [`ClientError::NotesStay`].
    #[default]
    Refuse,
    /// It's sent as it is, as the person was asked and chose.
    SendAsItIs,
}

/// `bytes`, the file called `name`, as they may leave this device.
pub(crate) async fn ready_to_send(
    name: &str,
    bytes: Vec<u8>,
    stuck: StuckNotes,
) -> Result<Vec<u8>> {
    let (bytes, cleaned) = tokio::task::spawn_blocking(move || {
        let cleaned = without_notes(&bytes);
        (bytes, cleaned)
    })
    .await
    .map_err(|e| ClientError::Io(std::io::Error::other(e)))?;
    match (cleaned, stuck) {
        (Ok(Some(clean)), _) => Ok(clean),
        (Ok(None) | Err(Error::NotAPicture), _) => Ok(bytes),
        (Err(Error::OtherKind | Error::Damaged), StuckNotes::SendAsItIs) => Ok(bytes),
        (Err(Error::OtherKind | Error::Damaged), StuckNotes::Refuse) => {
            Err(ClientError::NotesStay {
                names: vec![name.to_owned()],
            })
        }
    }
}

/// The picture at `path`, as it may be sent.
pub(crate) async fn read_picture(path: &Path) -> Result<Vec<u8>> {
    let bytes = tokio::fs::read(path).await?;
    ready_to_send(&name_of(path), bytes, StuckNotes::Refuse).await
}

pub(crate) fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl ClientHandle {
    /// Upload the files at `paths`, in order, to send in `channel` as one message. With
    /// [`StuckNotes::Refuse`] all are looked at before the first is uploaded, so the
    /// person is asked once, about every picture whose notes stay.
    pub async fn upload_attachments(
        &self,
        channel: ChannelId,
        paths: &[PathBuf],
        stuck: StuckNotes,
    ) -> Result<Vec<AttachmentDto>> {
        if stuck == StuckNotes::Refuse {
            let mut names = Vec::new();
            for path in paths {
                self.check_upload_size(tokio::fs::metadata(path).await?.len())?;
                if notes_stay(path).await? {
                    names.push(name_of(path));
                }
            }
            if !names.is_empty() {
                return Err(ClientError::NotesStay { names });
            }
        }
        let mut uploaded = Vec::with_capacity(paths.len());
        for path in paths {
            uploaded.push(self.upload_file(channel, path, stuck).await?);
        }
        Ok(uploaded)
    }
}

/// Whether the file at `path` is a picture whose notes can't be taken out. Only pictures
/// are read whole.
async fn notes_stay(path: &Path) -> Result<bool> {
    let mut head = Vec::with_capacity(LOOK_AT);
    let file = tokio::fs::File::open(path).await?;
    file.take(LOOK_AT as u64).read_to_end(&mut head).await?;
    match Kind::of(&head) {
        None => Ok(false),
        Some(Kind::Other) => Ok(true),
        Some(_) => match read_picture(path).await {
            Ok(_) => Ok(false),
            Err(ClientError::NotesStay { .. }) => Ok(true),
            Err(e) => Err(e),
        },
    }
}
