//! Exporting your data (`account.v1`, beta slice 7): ask for it with your password,
//! hear when it's ready ([`ClientEvent::ExportChanged`]), and save it to a folder.

use std::path::{Path, PathBuf};

use yapp_protocol::account::{ExportDto, ExportRequest};
use yapp_protocol::http::ErrorCode;

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

impl ClientHandle {
    /// Ask for an export of your data, with your `password`. It's built on the server;
    /// [`crate::ClientEvent::ExportChanged`] says when it's ready. Once a day
    /// ([`ClientError::RateLimited`] until then).
    pub async fn request_export(&self, password: &str) -> Result<ExportDto> {
        let req = ExportRequest {
            password: password.to_owned(),
        };
        let resp = self
            .shared
            .api
            .request_export(&req)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::WrongPassword,
                    ..
                } => ClientError::WrongPassword,
                other => other.into(),
            })?;
        resp.export
            .ok_or_else(|| ClientError::Server("no export in the answer".into()))
    }

    /// Your latest export, if there is one still to download or being built.
    pub async fn export(&self) -> Result<Option<ExportDto>> {
        Ok(self.shared.api.export_state().await?.export)
    }

    /// Save your ready export into `folder` as `YAPP export <date>.zip` (or
    /// `… (2).zip` and on, never over another file), and say where. Written under a
    /// temporary name first, so a download cut short leaves nothing that looks done.
    pub async fn download_export(&self, folder: &Path) -> Result<PathBuf> {
        let date = match self.export().await? {
            Some(ExportDto::Ready { ready_at, .. }) => ready_at.date(),
            _ => return Err(ClientError::NotFound),
        };
        let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
        let part = folder.join(format!(".YAPP export {date} {nanos}.part"));
        let mut file = tokio::fs::File::create_new(&part).await?;
        let fetched = self.shared.api.download_export(&mut file).await;
        drop(file);
        if let Err(e) = fetched {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
        let saved = claim_name(folder, &format!("YAPP export {date}"), "zip", &part).await;
        if saved.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        saved
    }
}

/// Move `from` to `<stem>.<ext>` in `folder`, or `<stem> (2).<ext>` and on: the first
/// name no file has. Never replaces a file (a hard link fails if the name is taken).
async fn claim_name(folder: &Path, stem: &str, ext: &str, from: &Path) -> Result<PathBuf> {
    for n in 1..1000 {
        let name = match n {
            1 => format!("{stem}.{ext}"),
            _ => format!("{stem} ({n}).{ext}"),
        };
        let to = folder.join(name);
        match tokio::fs::hard_link(from, &to).await {
            Ok(()) => {
                tokio::fs::remove_file(from).await?;
                return Ok(to);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            // A folder that can't hold hard links (some USB drives and network
            // shares): a rename after looking, which can't race with much there.
            Err(_) if !tokio::fs::try_exists(&to).await? => {
                tokio::fs::rename(from, &to).await?;
                return Ok(to);
            }
            Err(_) => {}
        }
    }
    Err(ClientError::Io(std::io::Error::other(
        "too many exports with that name in the folder",
    )))
}
