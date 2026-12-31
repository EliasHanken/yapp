//! Writing an export's zip as its contents are read, never holding more than a piece of
//! it: JSON and Markdown deflated, stored files as they are (mostly compressed already),
//! then `files.json` and `README.md`, which say what was left out. Written to
//! `<id>.part` and renamed to `<id>.zip` only once complete, so a crash never leaves a
//! zip that looks finished.

use std::fs::File;
use std::io::{self, BufWriter, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::build::{FORMAT, rfc3339};
use super::files::{Listing, MISSING, OVER_CAP, StoredFile};
use crate::storage::ObjectStore;

/// An export's zip being written. Left unfinished, it's removed when dropped.
pub(super) struct ExportZip {
    /// Out only while a piece is written, on a blocking thread.
    open: Option<Open>,
    part: PathBuf,
    done: PathBuf,
    made_at: OffsetDateTime,
}

/// What a blocking thread writes to.
struct Open {
    zip: ZipWriter<BufWriter<File>>,
    listing: Listing,
    objects: Arc<ObjectStore>,
    /// Bytes of stored files that still fit.
    files_left: u64,
}

impl ExportZip {
    /// Start `<dir>/<id>.zip`, with at most `files_cap` bytes of stored files, copied
    /// from `objects`.
    pub(super) async fn create(
        dir: &Path,
        id: Uuid,
        made_at: OffsetDateTime,
        objects: Arc<ObjectStore>,
        files_cap: u64,
    ) -> io::Result<Self> {
        let (folder, part) = (dir.to_owned(), dir.join(format!("{id}.part")));
        let (part_path, listing) = (part.clone(), dir.join(format!("{id}.files")));
        let open = on_blocking_thread(move || {
            std::fs::create_dir_all(folder)?;
            Ok(Open {
                zip: ZipWriter::new(BufWriter::new(File::create(part_path)?)),
                listing: Listing::create(listing)?,
                objects,
                files_left: files_cap,
            })
        })
        .await?;
        Ok(ExportZip {
            open: Some(open),
            part,
            done: dir.join(format!("{id}.zip")),
            made_at,
        })
    }

    /// Start the JSON or Markdown file `name`; [`Self::write`] fills it.
    pub(super) async fn start(&mut self, name: String) -> io::Result<()> {
        let options = deflated(self.made_at);
        self.with(move |open| Ok(open.zip.start_file(name, options)?))
            .await
    }

    /// Add `bytes` to the file started last.
    pub(super) async fn write(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        self.with(move |open| open.zip.write_all(&bytes)).await
    }

    /// Copy a stored file in, if it still fits and is there, and list it either way.
    /// Where it is in the zip, if it is.
    pub(super) async fn add_file(&mut self, file: StoredFile) -> io::Result<Option<String>> {
        let options = deflated(self.made_at).compression_method(CompressionMethod::Stored);
        self.with(move |open| {
            let left_out = open.copy(&file, options)?;
            open.listing.add(&file, left_out)?;
            Ok(left_out.is_none().then(|| file.path()))
        })
        .await
    }

    /// Write `files.json` and the README, and put the zip in its place. Its size.
    pub(super) async fn finish(mut self) -> io::Result<u64> {
        let (part, done, made_at) = (self.part.clone(), self.done.clone(), self.made_at);
        let Some(mut open) = self.open.take() else {
            return Err(gone());
        };
        on_blocking_thread(move || {
            open.write_listing(made_at)?;
            let mut out = open.zip.finish()?;
            out.flush()?;
            out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            std::fs::rename(&part, &done)?;
            Ok(std::fs::metadata(&done)?.len())
        })
        .await
    }

    async fn with<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Open) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let mut open = self.open.take().ok_or_else(gone)?;
        let (open, result) = on_blocking_thread(move || {
            let result = work(&mut open);
            Ok((open, result))
        })
        .await?;
        self.open = Some(open);
        result
    }
}

impl Drop for ExportZip {
    fn drop(&mut self) {
        // Gone already once finished. What stays behind, the sweep removes.
        let _ = std::fs::remove_file(&self.part);
    }
}

impl Open {
    /// Copy `file` in; why not, if it's left out.
    fn copy(
        &mut self,
        file: &StoredFile,
        options: SimpleFileOptions,
    ) -> io::Result<Option<&'static str>> {
        if file.size > self.files_left {
            return Ok(Some(OVER_CAP));
        }
        self.files_left -= file.size;
        let Some(stored) = self.objects.open_blocking(&file.id.to_string())? else {
            return Ok(Some(MISSING));
        };
        self.zip.start_file(file.path(), options)?;
        // Never more than its row says, so the cap holds.
        io::copy(&mut stored.take(file.size), &mut self.zip)?;
        Ok(None)
    }

    fn write_listing(&mut self, made_at: OffsetDateTime) -> io::Result<()> {
        let options = deflated(made_at);
        self.zip.start_file("files.json", options)?;
        let made = rfc3339(made_at);
        write!(
            self.zip,
            "{{\"format\":\"{FORMAT}\",\"made_at\":\"{made}\",\"files\":["
        )?;
        for (i, entry) in self.listing.entries()?.enumerate() {
            let comma = if i > 0 { "," } else { "" };
            write!(self.zip, "{comma}\n{}", entry?)?;
        }
        self.zip.write_all(b"\n]}\n")?;

        self.zip.start_file("README.md", options)?;
        write!(
            self.zip,
            "# Your YAPP data\n\n{}{README}",
            made_line(made_at)
        )?;
        let mut any = false;
        for entry in self.listing.entries()? {
            let entry: Value = serde_json::from_str(&entry?)?;
            let Some(why) = entry["left_out"].as_str() else {
                continue;
            };
            if !any {
                self.zip.write_all(b"\n## Files left out\n\n")?;
                any = true;
            }
            let name = entry["name"].as_str().unwrap_or_default();
            let name = name.replace(['\n', '\r'], " ");
            writeln!(self.zip, "- {name} ({} bytes): {why}", entry["size"])?;
        }
        Ok(())
    }
}

async fn on_blocking_thread<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

/// An earlier piece never came back from its thread, so the zip can't go on.
fn gone() -> io::Error {
    io::Error::other("the export's zip is no longer open")
}

/// How text is written. Any entry may pass 4 GiB.
fn deflated(made_at: OffsetDateTime) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip_time(made_at))
        .unix_permissions(0o644)
        .large_file(true)
}

fn made_line(made_at: OffsetDateTime) -> String {
    format!(
        "Made {} (UTC). Everything you could read or did yourself on this server at that \
         moment, and nothing else.\n\n",
        rfc3339(made_at)
    )
}

/// A zip's own timestamp (to the even second, from 1980 on).
fn zip_time(t: OffsetDateTime) -> DateTime {
    DateTime::from_date_and_time(
        u16::try_from(t.year()).unwrap_or(1980),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
    )
    .unwrap_or_default()
}

/// What the export is, file by file, and what it leaves out and why.
const README: &str = "## What each file is\n\n\
     - `account.json`: your account: username, display name, bio, when you joined, \
     your status choice and sentence, your local time setting and colour, who can \
     message you and the message requests waiting on you (pending or ignored), who \
     can send you friend requests, your friends, the friend requests waiting on you, \
     those you declined and those you sent (each only as sent, with its date), and \
     where your picture and banner are.\n\
     - `profile/`: your picture and banner.\n\
     - `messages.json`: every message you wrote in channels you can read now, and \
     both sides of your direct conversations, with reactions and replies' context.\n\
     - `markdown/`: the same, one readable file per channel or conversation.\n\
     - `docs.json`: where this server has Docs, by workspace: the pages you wrote in \
     or an agent of yours made, and can read now, whole and as they are now, whoever else wrote in them, with \
     the versions you wrote in; and the comments you wrote on pages you can read now.\n\
     - `docs/`: the same pages, one Markdown file each.\n\
     - `doc_mentions.json`: where you were mentioned in Docs, as Activity lists it, \
     the newest 200: which page, by whom and when. Not the words, which other people wrote.\n\
     - `files/`: files you sent with your messages, and pictures that you or your agents \
     added to pages that show them (`yapp:` and the file's id in a page). `stickers/`: your own \
     stickers.\n\
     - `files.json`: every file the export names, and where it is in this zip.\n\
     - `saved.json`, `scheduled.json`, `reminders.json`: as listed in the app.\n\
     - `inbox.json`: the messages in your Activity, finished ones too: which message, \
     where, by whom and since when. Not their words, which other people wrote.\n\
     - `events.json`: your answers to events in channels you can read: which event, \
     whether you're interested, the days you said you're going, and when you want to be \
     reminded. Events you made are in `messages.json`.\n\
     - `apps.json`: apps you registered: name, description, commands, and the \
     workspaces you're in that have them.\n\
     - `ai_tokens.json`: the AI tokens you made: their names, workspaces, what they \
     may read, and when they were made, last used, end or were revoked; and each \
     one's recent use, the calls AI tools made with it in the last 7 days.\n\
     - `passkeys.json`: your passkeys: their names, and when each was added and last \
     used. Not the passkeys themselves: those never leave your devices.\n\
     - `game_players.json`: the games' programs that know you, in which community and \
     since when, and the number each knows you by.\n\n\
     Every JSON file says `\"format\": \"yapp-export-1\"`. Times are UTC.\n\n\
     ## What isn't here, and why\n\n\
     - Passwords, sessions, recovery codes, bot and AI tokens and app secrets: never \
     exported, so this file can't be used to sign in as you.\n\
     - Messages in channels or workspaces you've left, and other people's \
     conversations: you can't read them now.\n\
     - Deleted messages and calls' records.\n\
     - Pages, and comments on them, that you can't read now: closed to you, deleted, \
     or in a workspace you've left. Pages you only read, and what others said about \
     one.\n\
     - Older versions of pages, and what was typed letter by letter, which the server \
     keeps for a week: what was taken out of a page isn't here.\n\
     - Reports and the audit log: they belong to the moderators' process.\n";
