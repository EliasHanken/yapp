//! Pictures in a workspace's docs (`docs.pictures.v1`, docs/plans/2026-12-27-docs.md): sent
//! when they're added, without their hidden notes, and kept beside the cache once shown.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use yapp_domain::{AttachmentId, DocId, DocPictureId};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::http::{AttachmentDto, ImageInfo};

use crate::client::ClientHandle;
use crate::error::{ClientError, UploadKind};
use crate::hidden_notes::read_picture;
use crate::paths::attachments_dir;

/// A picture of a doc, on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPictureFile {
    pub path: PathBuf,
    pub size: ImageInfo,
}

impl ClientHandle {
    /// Whether the pages there may have pictures (`docs.pictures.v1`).
    pub fn server_has_doc_pictures(&self) -> bool {
        self.shared.server_doc_pictures.load(Ordering::Relaxed)
    }

    /// Pretend they may, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_doc_pictures(&self) {
        (self.shared.server_doc_pictures).store(true, Ordering::Relaxed);
    }

    /// Send the picture at `path`, without its hidden notes, for a text of `doc` to name
    /// ([`yapp_protocol::docs::picture_address`]).
    pub async fn add_doc_picture(
        &self,
        doc: DocId,
        path: &Path,
    ) -> Result<DocPictureDto, ClientError> {
        let max_bytes = self.upload_limit();
        let too_large = ClientError::FileTooLarge {
            what: UploadKind::File,
            max_bytes,
        };
        // Before it's read, so one that's too large says so at once.
        let len = tokio::fs::metadata(path).await?.len();
        if max_bytes.is_some_and(|max| len > max) {
            return Err(too_large);
        }
        let bytes = read_picture(path).await?;
        let sent = self.shared.api.add_doc_picture(doc, bytes).await;
        match sent.map_err(ClientError::from) {
            Err(ClientError::FileTooLarge { .. }) => Err(too_large),
            other => other,
        }
    }

    /// A local copy of `picture` of `doc`, downloaded the first time and kept. Kept by both, so
    /// another doc that names it doesn't show it: whether it may is asked of the server.
    pub async fn doc_picture(
        &self,
        doc: DocId,
        picture: DocPictureId,
    ) -> Result<DocPictureFile, ClientError> {
        let kept = format!("doc-{doc}-{picture}");
        let path = attachments_dir(&self.shared.cache_path).join(kept);
        let at = format!("/v1/docs/{doc}/pictures/{picture}");
        let fetch = async { Ok(self.shared.api.get_bytes(&at).await?) };
        let path = self.shared.kept_files.get(path, fetch).await?;
        let size = self.shared.looked.size_of(&path).await?;
        Ok(DocPictureFile { path, size })
    }

    /// The same picture as a message's would be, and where it's kept: to open, copy and save it
    /// the same way. `shows`: what it's said to show, which it's named after.
    pub async fn doc_picture_file(
        &self,
        doc: DocId,
        picture: DocPictureId,
        shows: &str,
    ) -> Result<(AttachmentDto, PathBuf), ClientError> {
        let kept = self.doc_picture(doc, picture).await?;
        let bytes = tokio::fs::read(&kept.path).await?;
        let (content_type, ending) = match image::guess_format(&bytes) {
            Ok(format) => (
                format.to_mime_type(),
                format.extensions_str().first().copied().unwrap_or("png"),
            ),
            Err(_) => ("application/octet-stream", "bin"),
        };
        let name = match shows.trim() {
            "" => "Picture",
            shows => shows,
        };
        let file = AttachmentDto {
            // Both are made to be the only one of theirs anywhere.
            id: AttachmentId::from_uuid(picture.as_uuid()),
            name: format!("{name}.{ending}"),
            size: bytes.len() as u64,
            content_type: content_type.to_owned(),
            image: Some(kept.size),
            sticker: false,
            voice: None,
            video: None,
        };
        let path = self.keep_attachment(&file, bytes).await?;
        Ok((file, path))
    }
}
