//! A game's folder as Unity, Godot or anything else made it, packed for people to play, or why
//! not, with what to change.
//!
//! Somebody else made these files. So nothing of them is written anywhere until all of them are
//! read and fine, and what is packed counts by what comes out of it: unpacking stops at the
//! limit, whatever a file says of its own size.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Cursor, ErrorKind, Read};
use std::path::Path;

use anyhow::{anyhow, bail, ensure};
use flate2::bufread::MultiGzDecoder;
use yapp_web_game::package::{self, Error, Packed, Rules};
use yapp_web_game::page::{START, without_gz};

use super::operator::{NOTE, NoUse};

/// How a gzip file begins.
const GZIP: [u8; 2] = [0x1f, 0x8b];
/// How many files a refusal names.
const NAMED: usize = 10;

/// Pack the web game in `folder`, its gzip files unpacked and under the names they have. `rules`
/// are those of web games, and tests set smaller limits.
pub(super) fn pack(folder: &Path, rules: &Rules, no_use: NoUse) -> anyhow::Result<Packed> {
    let mut found = package::look(folder, rules).map_err(|e| refused(e, folder))?;
    found.no_use.retain(|file| file != NOTE);
    if no_use == NoUse::Refuse {
        all_of_use(&found.no_use)?;
    }
    no_two_alike(&found.files)?;
    let left = Cell::new(rules.max_bytes);
    let packed = found.pack(rules, |name| open(folder, name, rules, &left));
    packed.map_err(|e| refused(e, folder))
}

/// Refuse a folder with files in it that a game can't use: it may not start without them.
fn all_of_use(no_use: &[String]) -> anyhow::Result<()> {
    let Some(first) = no_use.first() else {
        return Ok(());
    };
    let brotli = |file: &&String| {
        let end = file.rsplit_once('.').map(|(_, end)| end);
        end.is_some_and(|end| end.eq_ignore_ascii_case("br"))
    };
    if let Some(file) = no_use.iter().find(brotli) {
        bail!(
            "{} is packed with Brotli, which this server can't unpack: build the game again with \
             gzip (in Unity: Player, Publishing Settings, Compression Format: Gzip)",
            file.escape_debug()
        );
    }
    if without_gz(first).is_some_and(|rest| without_gz(rest).is_some()) {
        return Err(packed_twice(first));
    }
    let mut names: Vec<_> = no_use.iter().take(NAMED).map(|f| escaped(f)).collect();
    if let Some(more @ 1..) = no_use.len().checked_sub(NAMED) {
        names.push(format!("{more} more"));
    }
    bail!(
        "a web game can't use {}: take what it doesn't need out of the folder, or add \
         --leave-out to go on without",
        names.join(", ")
    );
}

/// Refuse two files that are one and the same to somebody who looks at the folder: `a.js` beside
/// `a.js.gz`, which may hold something else, or `A.js`, which many computers can't keep beside it.
fn no_two_alike(files: &[String]) -> anyhow::Result<()> {
    let mut seen = HashMap::with_capacity(files.len());
    for file in files {
        let plain = without_gz(file).unwrap_or(file).to_ascii_lowercase();
        if let Some(other) = seen.insert(plain, file) {
            bail!(
                "{other} and {file} differ only in .gz or in capital letters: keep only one of them"
            );
        }
    }
    Ok(())
}

/// Refuse a Godot game whose `page` needs threads: it gets none here, so it would never start.
fn without_threads(page: &[u8]) -> anyhow::Result<()> {
    ensure!(
        !String::from_utf8_lossy(page).contains("GODOT_THREADS_ENABLED = true"),
        "this game needs threads, which a web game here doesn't get: export it again without \
         (in Godot: Export, Web, Thread Support: off)"
    );
    Ok(())
}

/// What the game gets for the file `name` in `folder`. `left`: how much may still be read of its
/// packed files, all together.
fn open<'a>(
    folder: &Path,
    name: &str,
    rules: &Rules,
    left: &'a Cell<u64>,
) -> io::Result<Box<dyn Read + 'a>> {
    let file = File::open(folder.join(name))?;
    if name == START {
        // Read once: what is looked at is what people get.
        let mut page = Vec::new();
        file.take(rules.max_bytes + 1).read_to_end(&mut page)?;
        without_threads(&page).map_err(io::Error::other)?;
        return Ok(Box::new(Cursor::new(page)));
    }
    if without_gz(name).is_none() {
        return Ok(Box::new(file));
    }
    let file = Counted {
        from: file,
        left,
        most: rules.max_bytes,
    };
    let mut unpacked = Unpacked {
        // A file may be several, one after the other: all of them count.
        from: MultiGzDecoder::new(BufReader::new(file)),
        name: name.to_owned(),
    };
    let mut start = Vec::with_capacity(GZIP.len());
    let head = GZIP.len() as u64;
    unpacked.by_ref().take(head).read_to_end(&mut start)?;
    if start == GZIP {
        return Err(io::Error::other(packed_twice(name)));
    }
    Ok(Box::new(Cursor::new(start).chain(unpacked)))
}

/// A packed file as it's read. A gzip file can be endless and unpack to nothing, so what goes in
/// has the limit of what comes out.
struct Counted<'a, R> {
    from: R,
    left: &'a Cell<u64>,
    most: u64,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(buf)?;
        let left = self.left.get().checked_sub(read as u64);
        let left = left.ok_or_else(|| io::Error::other(too_large(self.most)))?;
        self.left.set(left);
        Ok(read)
    }
}

/// What comes out of the gzip file `name`. One that is broken says so in words.
struct Unpacked<R> {
    from: R,
    name: String,
}

impl<R: Read> Read for Unpacked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.from.read(buf).map_err(|e| match e.kind() {
            ErrorKind::InvalidInput | ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
                let why = "is broken, cut off or no gzip file: export the game again";
                io::Error::other(format!("{} {why}", self.name))
            }
            _ => e,
        })
    }
}

fn packed_twice(name: &str) -> anyhow::Error {
    let name = escaped(name);
    anyhow!("{name} is packed twice: pack it only once, or not at all")
}

fn too_large(most: u64) -> anyhow::Error {
    anyhow!(
        "a game has at most {} MB, counted unpacked, and this one has more: make its pictures and \
         sounds smaller",
        most / (1024 * 1024)
    )
}

/// Why the game in `folder` can't be packed, with what to change.
fn refused(e: Error, folder: &Path) -> anyhow::Error {
    match e {
        Error::TooLarge(most) => too_large(most),
        Error::TooManyFiles(most) => anyhow!(
            "a game has at most {most} files, and this one has more: take out what it doesn't need"
        ),
        Error::NoStart(start) => anyhow!(
            "there is no {start} in {}, which a game starts with: name the folder that has it, or \
             export the game under that name",
            folder.display()
        ),
        Error::Name(name) if name.starts_with("Build/") => anyhow!(
            "{}, and Unity calls its files after the folder you build into",
            Error::Name(name)
        ),
        e => e.into(),
    }
}

/// A name as it can be printed: it may hold anything.
fn escaped(name: &str) -> String {
    name.escape_debug().to_string()
}

#[cfg(test)]
mod tests;
