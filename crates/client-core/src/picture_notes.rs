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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StuckNotes {
    /// It isn't sent: [`ClientError::NotesStay`].
    Refuse,
    /// It's sent as it is, as the person was asked and chose.
    SendAsItIs,
}

/// `bytes`, the file at `path`, as they may leave this device.
pub(crate) async fn ready_to_send(
    path: &Path,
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
                files: vec![path.to_owned()],
            })
        }
    }
}

/// The picture at `path`, as it may be sent.
pub(crate) async fn read_picture(path: &Path) -> Result<Vec<u8>> {
    let bytes = tokio::fs::read(path).await?;
    ready_to_send(path, bytes, StuckNotes::Refuse).await
}

/// What a file is called.
pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What `files` are called, in a row.
pub fn names_of(files: &[PathBuf]) -> String {
    let names: Vec<_> = files.iter().map(|f| name_of(f)).collect();
    names.join(", ")
}

impl ClientHandle {
    /// Upload the files at `paths`, in order, to send in `channel` as one message. A
    /// picture whose notes stay goes only if it's one of `approved`, which the person was
    /// asked about. All are looked at before the first is uploaded, so they're asked once,
    /// about every other one.
    pub async fn upload_attachments(
        &self,
        channel: ChannelId,
        paths: &[PathBuf],
        approved: &[PathBuf],
    ) -> Result<Vec<AttachmentDto>> {
        let mut files = Vec::new();
        for path in paths {
            self.check_upload_size(tokio::fs::metadata(path).await?.len())?;
            if !approved.contains(path) && notes_stay(path).await? {
                files.push(path.clone());
            }
        }
        if !files.is_empty() {
            return Err(ClientError::NotesStay { files });
        }
        let mut uploaded = Vec::with_capacity(paths.len());
        for path in paths {
            let stuck = match approved.contains(path) {
                true => StuckNotes::SendAsItIs,
                false => StuckNotes::Refuse,
            };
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
