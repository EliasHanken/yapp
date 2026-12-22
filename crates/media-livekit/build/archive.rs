//! Which functions a static library has, from the index at its start: for `build.rs`, on
//! the systems we build on, without their tools.

use std::collections::HashSet;
use std::io::{self, Read};

/// No library's index is near this large (libwebrtc's is 6 MB).
const LARGEST_INDEX: u64 = 256 << 20;

/// Those of `needed` that the library in `archive` doesn't have, or `None` if it has no
/// index to look in.
pub fn missing(archive: &mut impl Read, needed: &[&str]) -> io::Result<Option<Vec<String>>> {
    let mut magic = [0; 8];
    archive.read_exact(&mut magic)?;
    if &magic != b"!<arch>\n" {
        return Err(io::Error::other("not a static library"));
    }
    let mut header = [0; 60];
    archive.read_exact(&mut header)?;
    let text = |range| String::from_utf8_lossy(&header[range]).trim().to_owned();
    let size: u64 = (text(48..58).parse()).map_err(|_| io::Error::other("a malformed library"))?;
    let mut index = Vec::new();
    archive
        .take(size.min(LARGEST_INDEX))
        .read_to_end(&mut index)?;

    let names = match text(0..16).as_str() {
        // GNU's, which Windows' libraries begin with too.
        "/" => gnu_names(&index, 4),
        "/SYM64/" => gnu_names(&index, 8),
        // BSD's, on macOS: the member's own name comes first.
        name => name
            .strip_prefix("#1/")
            .and_then(|size| index.split_at_checked(size.parse().ok()?))
            .filter(|(name, _)| name.starts_with(b"__.SYMDEF"))
            .and_then(|(_, index)| bsd_names(index)),
    };
    let Some(names) = names else { return Ok(None) };
    let has: HashSet<&[u8]> = names.split(|byte| *byte == 0).collect();
    // C functions have an underscore in front on macOS.
    let found =
        |name: &str| has.contains(name.as_bytes()) || has.contains(format!("_{name}").as_bytes());
    let missing = needed.iter().filter(|name| !found(name));
    Ok(Some(missing.map(|name| (*name).to_owned()).collect()))
}

/// How many, that many positions of `width` bytes, then the names.
fn gnu_names(index: &[u8], width: usize) -> Option<&[u8]> {
    let (count, rest) = index.split_at_checked(width)?;
    let count = count.iter().fold(0_usize, |n, b| n << 8 | usize::from(*b));
    rest.get(count.checked_mul(width)?..)
}

/// The positions' size in bytes, the positions, the names' size, then the names.
fn bsd_names(index: &[u8]) -> Option<&[u8]> {
    let (size, rest) = index.split_first_chunk::<4>()?;
    let rest = rest.get(u32::from_le_bytes(*size) as usize..)?;
    rest.get(4..)
}
