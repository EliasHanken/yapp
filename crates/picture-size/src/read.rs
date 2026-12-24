//! Going through a file from front to back; an early end is an error.

use std::io::{self, Read};

pub(crate) fn read_array<const N: usize>(file: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Read past `n` bytes.
pub(crate) fn skip(file: &mut impl Read, n: u64) -> io::Result<()> {
    if io::copy(&mut file.take(n), &mut io::sink())? == n {
        Ok(())
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}
