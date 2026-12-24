//! Pictures and videos leave this device without their hidden notes: where and when they
//! were made, with which camera. Other files go as they are. One whose notes can't be taken
//! out isn't sent until the person has said it may go as it is.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use yapp_domain::ChannelId;
use yapp_picture_notes::{self as picture, without_notes};
use yapp_protocol::http::AttachmentDto;
use yapp_video_file::{self as video, Video};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// A file whose notes can't be taken out, as it was when that was found out: what the person
/// is asked about, and what their yes is for. Changed since, it's another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckFile {
    pub path: PathBuf,
    length: u64,
    changed: Option<SystemTime>,
}

impl StuckFile {
    /// The file at `path` as it is now.
    async fn at(path: &Path) -> io::Result<StuckFile> {
        let about = tokio::fs::metadata(path).await?;
        Ok(StuckFile {
            path: path.to_owned(),
            length: about.len(),
            changed: about.modified().ok(),
        })
    }
}

/// What becomes of a file whose notes can't be taken out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StuckNotes {
    /// It isn't sent: [`ClientError::NotesStay`].
    Refuse,
    /// It's sent as it is, as the person was asked and chose.
    SendAsItIs,
}

/// The file at `path`, as it may leave this device.
pub(crate) async fn read_to_send(path: &Path, stuck: StuckNotes) -> Result<Vec<u8>> {
    let found = on_file(path, move |file| match (without(file)?, stuck) {
        (None, StuckNotes::SendAsItIs) => whole(file).map(Some),
        (found, _) => Ok(found),
    });
    match found.await? {
        Some(bytes) => Ok(bytes),
        None => Err(stays(path).await?),
    }
}

/// The picture at `path`, as it may be sent.
pub(crate) async fn read_picture(path: &Path) -> Result<Vec<u8>> {
    let found = on_file(path, |file| clean_picture(whole(file)?));
    match found.await? {
        Some(bytes) => Ok(bytes),
        None => Err(stays(path).await?),
    }
}

async fn stays(path: &Path) -> io::Result<ClientError> {
    let files = vec![StuckFile::at(path).await?];
    Ok(ClientError::NotesStay { files })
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

/// `file` without its notes, or as it is if it's neither picture nor video. `None` if they
/// can't be taken out.
fn without(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    match Sort::of(file)? {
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
        let mut files = Vec::new();
        for path in paths {
            let now = StuckFile::at(path).await?;
            self.check_upload_size(now.length)?;
            if !approved.contains(&now) && on_file(path, notes_stay).await? {
                files.push(now);
            }
        }
        if !files.is_empty() {
            return Err(ClientError::NotesStay { files });
        }
        let mut uploaded = Vec::with_capacity(paths.len());
        for path in paths {
            // Again: the ones before it took their time.
            let stuck = match approved.contains(&StuckFile::at(path).await?) {
                true => StuckNotes::SendAsItIs,
                false => StuckNotes::Refuse,
            };
            uploaded.push(self.upload_file(channel, path, stuck).await?);
        }
        Ok(uploaded)
    }
}
