//! Writing an export's zip, on a blocking thread: JSON and Markdown deflated, stored
//! files as they are (mostly compressed already), then `files.json` and `README.md`,
//! which say what was left out. Written to `<id>.part` and renamed to `<id>.zip` only
//! once complete, so a crash never leaves a zip that looks finished.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Read as _, Write as _};
use std::path::Path;

use time::OffsetDateTime;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::build::{FORMAT, FileListing, MISSING, Plan};
use crate::storage::ObjectStore;

/// Write `plan` as `<dir>/<id>.zip`, copying stored files from `objects`. Returns its
/// size in bytes. Nothing is left behind on failure.
pub(super) fn write(
    dir: &Path,
    id: uuid::Uuid,
    plan: Plan,
    objects: &ObjectStore,
) -> io::Result<u64> {
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!("{id}.part"));
    let done = dir.join(format!("{id}.zip"));
    let written = write_to(&part, plan, objects).and_then(|()| {
        std::fs::rename(&part, &done)?;
        Ok(std::fs::metadata(&done)?.len())
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

fn write_to(path: &Path, plan: Plan, objects: &ObjectStore) -> io::Result<()> {
    let file = File::create(path)?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let when = zip_time(plan.made_at);
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(when)
        .unix_permissions(0o644);
    let stored = deflated
        .compression_method(CompressionMethod::Stored)
        .large_file(true);

    for (name, bytes) in &plan.texts {
        zip.start_file(name.as_str(), deflated)
            .map_err(io::Error::other)?;
        zip.write_all(bytes)?;
    }
    let mut listed = Vec::with_capacity(plan.files.len());
    for entry in plan.files {
        let mut listing = entry.listed;
        if let (Some(key), Some(path)) = (entry.key, listing.path.clone()) {
            match objects.open_blocking(&key)? {
                Some(file) => {
                    zip.start_file(path.as_str(), stored)
                        .map_err(io::Error::other)?;
                    // Never more than its row says, so the cap holds.
                    io::copy(&mut file.take(listing.size), &mut zip)?;
                }
                None => {
                    listing.path = None;
                    listing.left_out = Some(MISSING);
                }
            }
        }
        listed.push(listing);
    }
    let files = serde_json::to_vec_pretty(&serde_json::json!({
        "format": FORMAT,
        "made_at": rfc3339(plan.made_at),
        "files": listed,
    }))
    .map_err(io::Error::other)?;
    zip.start_file("files.json", deflated)
        .map_err(io::Error::other)?;
    zip.write_all(&files)?;
    zip.start_file("README.md", deflated)
        .map_err(io::Error::other)?;
    zip.write_all(readme(plan.made_at, &listed).as_bytes())?;
    let mut out = zip.finish().map_err(io::Error::other)?;
    out.flush()?;
    out.into_inner().map_err(|e| e.into_error())?.sync_all()
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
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
fn readme(made_at: OffsetDateTime, files: &[FileListing]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Your YAPP data\n");
    let _ = writeln!(
        out,
        "Made {} (UTC). Everything you could read or did yourself on this server at that \
         moment, and nothing else.\n",
        rfc3339(made_at)
    );
    out.push_str(
        "## What each file is\n\n\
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
         - `files/`: files you sent with your messages. `stickers/`: your own stickers.\n\
         - `files.json`: every file the export names, and where it is in this zip.\n\
         - `saved.json`, `scheduled.json`, `reminders.json`: as listed in the app.\n\
         - `apps.json`: apps you registered: name, description, commands, and the \
         workspaces you're in that have them.\n\
         - `ai_tokens.json`: the AI tokens you made: their names, workspaces, what they \
         may read, and when they were made, last used, end or were revoked; and each \
         one's recent use, the calls AI tools made with it in the last 7 days.\n\n\
         Every JSON file says `\"format\": \"yapp-export-1\"`. Times are UTC.\n\n\
         ## What isn't here, and why\n\n\
         - Passwords, sessions, recovery codes, bot and AI tokens and app secrets: never \
         exported, so this file can't be used to sign in as you.\n\
         - Messages in channels or workspaces you've left, and other people's \
         conversations: you can't read them now.\n\
         - Deleted messages and calls' records.\n\
         - Reports and the audit log: they belong to the moderators' process.\n",
    );
    let left: Vec<&FileListing> = files.iter().filter(|f| f.left_out.is_some()).collect();
    if !left.is_empty() {
        let _ = writeln!(out, "\n## Files left out\n");
        for f in left {
            let _ = writeln!(
                out,
                "- {} ({} bytes): {}",
                f.name.replace(['\n', '\r'], " "),
                f.size,
                f.left_out.unwrap_or_default()
            );
        }
    }
    out
}
