//! The stored files an export names: where each goes in the zip, and what `files.json`
//! says of it.

use std::fs::File;
use std::io::{self, BufRead as _, BufReader, BufWriter, Write as _};
use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;
use yapp_domain::MessageId;

use super::names::part;

/// Why a file isn't in the zip.
pub(super) const OVER_CAP: &str = "over the export's limit for files";
pub(super) const MISSING: &str = "missing on the server";

/// A stored file the export names, as `files.json` lists it.
#[derive(Serialize)]
pub(super) struct StoredFile {
    pub id: Uuid,
    pub kind: &'static str,
    pub name: String,
    pub size: u64,
    pub content_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
}

impl StoredFile {
    /// Where it goes in the zip. The id keeps every name apart, so none needs numbering.
    pub(super) fn path(&self) -> String {
        match self.kind {
            "avatar" | "banner" => {
                format!("profile/{}{}", self.kind, extension(&self.content_type))
            }
            "sticker" => format!("stickers/{}-{}", self.id, part(&self.name)),
            _ => format!("files/{}-{}", self.id, part(&self.name)),
        }
    }
}

/// A file extension for a picture's type.
pub(super) fn extension(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        _ => ".bin",
    }
}

/// What `files.json` lists, kept in a file of its own until the zip has everything else:
/// a zip takes one entry at a time, and there may be too many to hold. Removed when
/// dropped.
pub(super) struct Listing {
    path: PathBuf,
    lines: BufWriter<File>,
}

impl Listing {
    pub(super) fn create(path: PathBuf) -> io::Result<Self> {
        let file = File::options()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)?;
        Ok(Listing {
            path,
            lines: BufWriter::new(file),
        })
    }

    /// List `file`: in the zip, or left out and why.
    pub(super) fn add(&mut self, file: &StoredFile, left_out: Option<&str>) -> io::Result<()> {
        let mut entry = serde_json::to_value(file)?;
        entry["path"] = match left_out {
            None => file.path().into(),
            Some(_) => Value::Null,
        };
        if let Some(why) = left_out {
            entry["left_out"] = why.into();
        }
        serde_json::to_writer(&mut self.lines, &entry)?;
        self.lines.write_all(b"\n")
    }

    /// Every entry, as added: one line of JSON each.
    pub(super) fn entries(&mut self) -> io::Result<impl Iterator<Item = io::Result<String>>> {
        self.lines.flush()?;
        Ok(BufReader::new(File::open(&self.path)?).lines())
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        // What stays behind, the sweep removes.
        let _ = std::fs::remove_file(&self.path);
    }
}
