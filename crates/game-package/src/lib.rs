//! A game as one file: a mark, how long the list is, the list of files as JSON, then their
//! bytes, one after the other. The server packs it, the app checks its [`digest`], and what
//! plays the game reads it.
//!
//! A game is only ever handed what the list names, by exactly that name. So nothing is
//! unpacked, no path leads anywhere, and what a package takes is what its file takes.
//!
//! What a game may be made of is up to its kind: [`Rules`].

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read as _};
use std::ops::Range;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// What a package may hold, for one kind of game.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// The file it can't do without.
    pub start: &'static str,
    /// The most bytes it has, all together.
    pub max_bytes: u64,
    pub max_files: usize,
    /// Whether this kind of game has a use for the file with this name.
    pub takes: fn(&str) -> bool,
}

/// The longest name of a file, with its folders.
const MAX_NAME: usize = 200;

/// How a package begins; the number is this format's.
const MARK: &[u8; 8] = b"YAPPGM1\n";
/// The mark and the length of the list.
const HEAD: usize = MARK.len() + 4;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this isn't a game's package")]
    NotAPackage,
    /// Not the file that was approved.
    #[error("the package isn't the one that was approved")]
    OtherDigest,
    #[error("it has no {0}, which a game starts with")]
    NoStart(&'static str),
    #[error("a game has at most {0} files")]
    TooManyFiles(usize),
    #[error("a game has at most {} MB", .0 / (1024 * 1024))]
    TooLarge(u64),
    #[error(
        "the file {0:?} needs another name: at most {MAX_NAME} letters, digits and -_.+@~ from \
         the English alphabet"
    )]
    Name(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Serialize, Deserialize)]
struct Listed {
    name: String,
    size: u64,
}

/// A folder packed.
pub struct Packed {
    pub bytes: Vec<u8>,
    /// How many files are in it.
    pub files: usize,
    /// What stayed out, by name: hidden files, links, and what [`Rules::takes`] doesn't.
    pub left_out: Vec<String>,
}

/// Pack the game in `folder`. The same files make the same package.
pub fn pack(folder: &Path, rules: &Rules) -> Result<Packed, Error> {
    look(folder, rules)?.pack(rules, |name| fs::File::open(folder.join(name)))
}

/// What is in `folder`, by name. None of it is read.
pub fn look(folder: &Path, rules: &Rules) -> Result<Found, Error> {
    let mut found = Found::default();
    find(folder, "", rules, &mut found)?;
    let Found {
        files,
        passed_over,
        no_use,
    } = &mut found;
    for names in [files, passed_over, no_use] {
        names.sort_unstable();
    }
    Ok(found)
}

/// Pack the game whose `files` are held here, by name: the same package as [`pack`] makes of a
/// folder with these files.
pub fn pack_held(files: &[(&str, &[u8])], rules: &Rules) -> Result<Packed, Error> {
    let held: BTreeMap<&str, &[u8]> = files.iter().copied().collect();
    let (mut names, mut left_out) = (Vec::new(), Vec::new());
    for name in held.keys() {
        if !(rules.takes)(name) {
            left_out.push((*name).to_owned());
        } else if !is_name(name) {
            return Err(Error::Name((*name).to_owned()));
        } else if names.len() == rules.max_files {
            return Err(Error::TooManyFiles(rules.max_files));
        } else {
            names.push((*name).to_owned());
        }
    }
    let open = |name: &str| {
        held.get(name)
            .copied()
            .ok_or(io::ErrorKind::NotFound.into())
    };
    write(names, left_out, open, rules)
}

/// The package of `files`, which are in order.
fn write<R: io::Read>(
    files: Vec<String>,
    left_out: Vec<String>,
    open: impl Fn(&str) -> io::Result<R>,
    rules: &Rules,
) -> Result<Packed, Error> {
    if !files.iter().any(|name| name == rules.start) {
        return Err(Error::NoStart(rules.start));
    }
    let mut listed = Vec::with_capacity(files.len());
    let mut contents = Vec::new();
    for name in files {
        let before = contents.len();
        let left = rules.max_bytes - before as u64;
        open(&name)?.take(left + 1).read_to_end(&mut contents)?;
        let size = (contents.len() - before) as u64;
        if size > left {
            return Err(Error::TooLarge(rules.max_bytes));
        }
        listed.push(Listed { name, size });
    }
    let list = serde_json::to_vec(&listed).map_err(io::Error::from)?;
    let length = u32::try_from(list.len()).map_err(|_| Error::TooLarge(rules.max_bytes))?;
    let mut bytes = Vec::with_capacity(HEAD + list.len() + contents.len());
    bytes.extend_from_slice(MARK);
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&list);
    bytes.append(&mut contents);
    if bytes.len() as u64 > rules.max_bytes {
        return Err(Error::TooLarge(rules.max_bytes));
    }
    Ok(Packed {
        files: listed.len(),
        bytes,
        left_out,
    })
}

/// The files of a folder, by their names from its top and in order: see [`look`].
#[derive(Debug, Default)]
pub struct Found {
    /// What the game is made of.
    pub files: Vec<String>,
    /// Hidden files and links, which never belong to a game.
    pub passed_over: Vec<String>,
    /// What [`Rules::takes`] doesn't.
    pub no_use: Vec<String>,
}

impl Found {
    /// Pack [`Found::files`], each with what `open` gives for its name. That may be more than the
    /// file's own bytes, as where it unpacks them: what is read counts, and reading stops at the
    /// limit.
    pub fn pack<R: io::Read>(
        self,
        rules: &Rules,
        open: impl Fn(&str) -> io::Result<R>,
    ) -> Result<Packed, Error> {
        let mut left_out = [self.passed_over, self.no_use].concat();
        left_out.sort_unstable();
        write(self.files, left_out, open, rules)
    }
}

/// The files in `folder` and in the folders in it, by their names from the top, `above`.
fn find(folder: &Path, above: &str, rules: &Rules, found: &mut Found) -> Result<(), Error> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let part = entry.file_name();
        let name = format!("{above}{}", part.to_string_lossy());
        // Of the entry itself: a link isn't followed, wherever it leads.
        let kind = entry.file_type()?;
        let hidden = part.as_encoded_bytes().starts_with(b".");
        if hidden || kind.is_symlink() {
            found.passed_over.push(name);
            continue;
        }
        if !(kind.is_dir() || kind.is_file() && (rules.takes)(&name)) {
            found.no_use.push(name);
            continue;
        }
        if !is_name(&name) {
            return Err(Error::Name(name));
        }
        if kind.is_dir() {
            find(&entry.path(), &format!("{name}/"), rules, found)?;
        } else if found.files.len() == rules.max_files {
            return Err(Error::TooManyFiles(rules.max_files));
        } else {
            found.files.push(name);
        }
    }
    Ok(())
}

/// Whether a file can be called `name`: plain words with `/` between them, the same on every
/// system and in an address.
fn is_name(name: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.+@~".contains(&b);
    name.len() <= MAX_NAME
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && part.bytes().all(plain))
}

/// What a package is known by: the SHA-256 of the whole file, in lowercase hex.
pub fn digest(package: &[u8]) -> String {
    let hash = Sha256::digest(package);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A package, read and checked.
#[derive(Debug)]
pub struct Package {
    bytes: Vec<u8>,
    files: HashMap<String, Range<usize>>,
}

impl Package {
    /// The next `size` bytes of `from` as a package, if it's the one with this [`digest`].
    pub fn receive(
        from: impl io::Read,
        size: u64,
        digest: &str,
        rules: &Rules,
    ) -> Result<Package, Error> {
        if size > rules.max_bytes {
            return Err(Error::TooLarge(rules.max_bytes));
        }
        let mut bytes = Vec::new();
        from.take(size).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        if self::digest(&bytes) != digest {
            return Err(Error::OtherDigest);
        }
        Package::read(bytes, rules)
    }

    pub fn read(bytes: Vec<u8>, rules: &Rules) -> Result<Package, Error> {
        if bytes.len() as u64 > rules.max_bytes {
            return Err(Error::TooLarge(rules.max_bytes));
        }
        let rest = bytes.strip_prefix(MARK).ok_or(Error::NotAPackage)?;
        let (length, rest) = rest.split_first_chunk().ok_or(Error::NotAPackage)?;
        let length = u32::from_le_bytes(*length) as usize;
        let list = rest.get(..length).ok_or(Error::NotAPackage)?;
        let listed: Vec<Listed> = serde_json::from_slice(list).map_err(|_| Error::NotAPackage)?;
        if listed.len() > rules.max_files {
            return Err(Error::TooManyFiles(rules.max_files));
        }
        let mut at = HEAD + length;
        let mut files = HashMap::with_capacity(listed.len());
        for Listed { name, size } in listed {
            let size = usize::try_from(size).map_err(|_| Error::NotAPackage)?;
            let end = at.checked_add(size).filter(|end| *end <= bytes.len());
            let end = end.ok_or(Error::NotAPackage)?;
            if !is_name(&name) || !(rules.takes)(&name) {
                return Err(Error::Name(name));
            }
            if files.insert(name, at..end).is_some() {
                return Err(Error::NotAPackage);
            }
            at = end;
        }
        if at != bytes.len() {
            return Err(Error::NotAPackage);
        }
        if !files.contains_key(rules.start) {
            return Err(Error::NoStart(rules.start));
        }
        Ok(Package { bytes, files })
    }

    /// The file called exactly `name`.
    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(|at| &self.bytes[at.clone()])
    }
}
