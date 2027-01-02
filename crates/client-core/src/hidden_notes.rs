//! Pictures and videos leave this device without their hidden notes: where and when they
//! were made, with which camera. Other files go as they are. One whose notes can't be taken
//! out isn't sent until the person has said it may go as it is.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bytes::Bytes;
use tokio::sync::watch;
use yapp_domain::{AttachmentId, ChannelId};
use yapp_picture_notes::{self as picture, without_notes};
use yapp_protocol::http::AttachmentDto;
use yapp_video_file::{self as video, Video};

use crate::client::ClientHandle;
use crate::counted::counted;
use crate::error::{ClientError, Result};

/// A file whose notes can't be taken out, as it was when that was found out: what the person
/// is asked about, and what their yes is for. Changed since, it's another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckFile {
    pub path: PathBuf,
    length: u64,
    changed: Option<SystemTime>,
}

/// How far a file is on its way up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoingUp {
    pub size: u64,
    /// As much as this device has handed on. The server may not have all of that yet.
    pub sent: u64,
    /// The server has it, as this.
    pub there: Option<AttachmentId>,
}

impl GoingUp {
    /// A file of `size` bytes that's still to go.
    pub fn of(size: u64) -> Self {
        GoingUp {
            size,
            sent: 0,
            there: None,
        }
    }

    fn is_there(&mut self, file: &AttachmentDto) {
        (self.size, self.sent, self.there) = (file.size, file.size, Some(file.id));
    }
}

impl StuckFile {
    /// `file`, opened at `path`, as it is now.
    fn of(path: &Path, file: &File) -> io::Result<StuckFile> {
        let about = file.metadata()?;
        Ok(StuckFile {
            path: path.to_owned(),
            length: about.len(),
            changed: about.modified().ok(),
        })
    }
}

/// The file at `path`, as it may leave this device: one whose notes stay only if it's among
/// those `approved`.
pub(crate) async fn read_to_send(path: &Path, approved: &[StuckFile]) -> Result<Vec<u8>> {
    let (at, approved) = (path.to_owned(), approved.to_vec());
    let read = on_file(path, move |file| as_it_may_go(&at, file, &approved));
    read.await?
        .map_err(|stuck| ClientError::NotesStay { files: vec![stuck] })
}

/// What's looked at is what's sent, whatever is put at its `path` meanwhile.
fn as_it_may_go(
    path: &Path,
    file: &mut File,
    approved: &[StuckFile],
) -> io::Result<std::result::Result<Vec<u8>, StuckFile>> {
    let before = StuckFile::of(path, file)?;
    let sort = Sort::of(file)?;
    let is_plain = matches!(sort, Sort::File);
    let bytes = match without(file, sort)? {
        Some(bytes) => bytes,
        None if approved.contains(&before) => whole(file)?,
        None => return Ok(Err(before)),
    };
    // Written to while it was read: nobody has looked at that. Other files may grow.
    let after = StuckFile::of(path, file)?;
    Ok(match is_plain || after == before {
        true => Ok(bytes),
        false => Err(after),
    })
}

/// The picture at `path`, as it may be sent.
pub(crate) async fn read_picture(path: &Path) -> Result<Vec<u8>> {
    let at = path.to_owned();
    let read = on_file(path, move |file| {
        let found = clean_picture(whole(file)?)?;
        found.map_or_else(|| StuckFile::of(&at, file).map(Err), |bytes| Ok(Ok(bytes)))
    });
    read.await?
        .map_err(|stuck| ClientError::NotesStay { files: vec![stuck] })
}

/// Runs `work` on the file at `path`, off the threads that must not wait.
async fn on_file<T: Send + 'static>(
    path: &Path,
    work: impl FnOnce(&mut File) -> io::Result<T> + Send + 'static,
) -> Result<T> {
    let path = path.to_owned();
    let done = tokio::task::spawn_blocking(move || work(&mut File::open(path)?));
    Ok(done.await.map_err(io::Error::other)??)
}

/// What a file is, as far as its notes go.
enum Sort {
    Picture,
    Video,
    /// A picture or video of a kind that can't be taken apart.
    Closed,
    /// Anything else.
    File,
}

impl Sort {
    fn of(file: &mut File) -> io::Result<Sort> {
        const LOOK_AT: usize = if picture::LOOK_AT > video::LOOK_AT {
            picture::LOOK_AT
        } else {
            video::LOOK_AT
        };
        let mut head = Vec::with_capacity(LOOK_AT);
        file.by_ref().take(LOOK_AT as u64).read_to_end(&mut head)?;
        file.rewind()?;
        // Pictures first: a HEIC and an MP4 begin alike.
        Ok(match (picture::Kind::of(&head), video::Kind::of(&head)) {
            (Some(picture::Kind::Other), _) => Sort::Closed,
            (Some(_), _) => Sort::Picture,
            (None, Some(video::Kind::Other)) => Sort::Closed,
            (None, Some(video::Kind::Mp4)) => Sort::Video,
            (None, None) => Sort::File,
        })
    }
}

/// `file`, of this `sort`, without its notes, or as it is if it's neither picture nor video.
/// `None` if they can't be taken out.
fn without(file: &mut File, sort: Sort) -> io::Result<Option<Vec<u8>>> {
    match sort {
        Sort::Picture => clean_picture(whole(file)?),
        Sort::Video => clean_video(file),
        Sort::Closed => Ok(None),
        Sort::File => whole(file).map(Some),
    }
}

fn clean_picture(bytes: Vec<u8>) -> io::Result<Option<Vec<u8>>> {
    Ok(match without_notes(&bytes) {
        Ok(Some(clean)) => Some(clean),
        Ok(None) | Err(picture::Error::NotAPicture) => Some(bytes),
        Err(picture::Error::OtherKind | picture::Error::Damaged) => None,
    })
}

/// Only the new file is ever in memory, not the old one beside it.
fn clean_video(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    let written = Video::read(file).and_then(|video| {
        let mut clean = Vec::with_capacity(usize::try_from(video.length()).unwrap_or(0));
        video.write(file, &mut clean)?;
        Ok(clean)
    });
    match written {
        Ok(clean) => Ok(Some(clean)),
        Err(video::Error::NotAVideo) => whole(file).map(Some),
        Err(video::Error::OtherKind | video::Error::Damaged) => Ok(None),
        Err(video::Error::File(kind)) => Err(kind.into()),
    }
}

fn whole(file: &mut File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether the notes of `file` can't be taken out. Only pictures are read whole.
fn notes_stay(file: &mut File) -> io::Result<bool> {
    match Sort::of(file)? {
        Sort::Picture => Ok(clean_picture(whole(file)?)?.is_none()),
        Sort::Video => match Video::read(file) {
            Ok(_) | Err(video::Error::NotAVideo) => Ok(false),
            Err(video::Error::OtherKind | video::Error::Damaged) => Ok(true),
            Err(video::Error::File(kind)) => Err(kind.into()),
        },
        Sort::Closed => Ok(true),
        Sort::File => Ok(false),
    }
}

/// What a file is called.
pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What `files` are called, in a row.
pub fn names_of(files: &[StuckFile]) -> String {
    let names: Vec<_> = files.iter().map(|f| name_of(&f.path)).collect();
    names.join(", ")
}

impl ClientHandle {
    /// Upload the files at `paths`, in order, to send in `channel` as one message. A
    /// picture or video whose notes stay goes only if it's one of `approved`, which the
    /// person was asked about. All are looked at before the first is uploaded, so they're
    /// asked once, about every other one.
    pub async fn upload_attachments(
        &self,
        channel: ChannelId,
        paths: &[PathBuf],
        approved: &[StuckFile],
    ) -> Result<Vec<AttachmentDto>> {
        let nobody = watch::Sender::default();
        self.upload_telling(channel, paths, approved, &nobody).await
    }

    /// [`Self::upload_attachments`], telling how far each file is, in their order.
    pub async fn upload_telling(
        &self,
        channel: ChannelId,
        paths: &[PathBuf],
        approved: &[StuckFile],
        tells: &watch::Sender<Vec<GoingUp>>,
    ) -> Result<Vec<AttachmentDto>> {
        let mut files = Vec::new();
        for path in paths {
            self.check_upload_size(tokio::fs::metadata(path).await?.len())?;
            let (at, approved) = (path.clone(), approved.to_vec());
            let looked = on_file(path, move |file| {
                let now = StuckFile::of(&at, file)?;
                Ok((!approved.contains(&now) && notes_stay(file)?).then_some(now))
            });
            files.extend(looked.await?);
        }
        if !files.is_empty() {
            return Err(ClientError::NotesStay { files });
        }
        let mut uploaded = Vec::with_capacity(paths.len());
        for (nth, path) in paths.iter().enumerate() {
            let tell = tells.clone();
            let counts = move |bytes: Bytes| {
                // Without its notes it may be smaller than the file is here.
                let size = bytes.len() as u64;
                counted(bytes, move |sent| {
                    tell.send_modify(|files| {
                        if let Some(going) = files.get_mut(nth) {
                            (going.size, going.sent) = (size, sent);
                        }
                    });
                })
            };
            let file = (self.upload_file(channel, path, approved, counts)).await?;
            tells.send_modify(|files| {
                if let Some(going) = files.get_mut(nth) {
                    going.is_there(&file);
                }
            });
            uploaded.push(file);
        }
        Ok(uploaded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A video nobody here can clean, and another one put in its place once it's open.
    #[test]
    fn a_file_put_in_its_place_is_not_sent() {
        const OLD: &[u8] = b"\x1A\x45\xDF\xA3 as it was";
        let dir = tempfile::tempdir().expect("a folder");
        let (path, other) = (dir.path().join("a.webm"), dir.path().join("b.webm"));
        std::fs::write(&path, OLD).expect("written");
        let mut file = File::open(&path).expect("open");
        let approved = [StuckFile::of(&path, &file).expect("there")];
        std::fs::write(&other, b"\x1A\x45\xDF\xA3 another").expect("written");
        std::fs::rename(&other, &path).expect("moved");

        let sent = as_it_may_go(&path, &mut file, &approved).expect("read");
        assert_eq!(sent, Ok(OLD.to_vec()), "what they were asked about");
        let mut new = File::open(&path).expect("open");
        let stuck = as_it_may_go(&path, &mut new, &approved).expect("read");
        assert_eq!(stuck, StuckFile::of(&path, &new).map(Err).expect("there"));
    }
}
