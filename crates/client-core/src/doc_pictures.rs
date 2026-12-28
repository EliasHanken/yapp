//! Pictures in a workspace's docs (`docs.pictures.v1`, docs/plans/2026-12-27-docs.md): sent
//! when they're added, without their hidden notes, and kept beside the cache once shown.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use yapp_domain::{DocId, DocPictureId};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::http::ImageInfo;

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
}
