//! The parts ("boxes") an MP4 is made of: reading them from memory, never past their end,
//! and writing them. A part is a length, four letters that say what it is, and its bytes,
//! which can be parts again.

use crate::Error;

/// What a part is.
pub(crate) type Name = [u8; 4];

/// Going through a part's fields from front to back; past its end it's [`Error::Damaged`].
#[derive(Clone)]
pub(crate) struct Fields<'a> {
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Fields { rest: bytes }
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        self.rest
    }

    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (taken, rest) = self.rest.split_at_checked(n).ok_or(Error::Damaged)?;
        self.rest = rest;
        Ok(taken)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (taken, rest) = self.rest.split_first_chunk().ok_or(Error::Damaged)?;
        self.rest = rest;
        Ok(*taken)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, Error> {
        self.array().map(u8::from_be_bytes)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_be_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64, Error> {
        self.array().map(u64::from_be_bytes)
    }

    /// A number of 32 bits, or of 64 if the part is of the `long` version.
    pub(crate) fn time(&mut self, long: bool) -> Result<u64, Error> {
        match long {
            true => self.u64(),
            false => self.u32().map(u64::from),
        }
    }

    /// The version and flags many parts begin with.
    pub(crate) fn version(&mut self) -> Result<(u8, u32), Error> {
        let both = self.u32()?;
        Ok(((both >> 24) as u8, both & 0xFF_FFFF))
    }

    /// As [`Self::version`], saying whether its times are long. Only versions 0 and 1 are.
    pub(crate) fn long(&mut self) -> Result<(bool, u32), Error> {
        match self.version()? {
            (0, flags) => Ok((false, flags)),
            (1, flags) => Ok((true, flags)),
            _ => Err(Error::Damaged),
        }
    }
}

/// The parts in `bytes`, one after another. Ends at the first error.
pub(crate) struct Parts<'a>(Fields<'a>);

pub(crate) fn parts(bytes: &[u8]) -> Parts<'_> {
    Parts(Fields::new(bytes))
}

impl<'a> Iterator for Parts<'a> {
    type Item = Result<(Name, &'a [u8]), Error>;

    fn next(&mut self) -> Option<Self::Item> {
        // Some programs end a list with four empty bytes.
        if self.0.rest.len() < 8 {
            return None;
        }
        let next = self.read();
        if next.is_err() {
            self.0.rest = &[];
        }
        Some(next)
    }
}

impl<'a> Parts<'a> {
    fn read(&mut self) -> Result<(Name, &'a [u8]), Error> {
        let whole = self.0.rest.len();
        let (short, name) = (self.0.u32()?, self.0.array()?);
        let length = match short {
            0 => whole as u64,
            1 => self.0.u64()?,
            n => u64::from(n),
        };
        let head = whole - self.0.rest.len();
        let length = usize::try_from(length).map_err(|_| Error::Damaged)?;
        let body = length.checked_sub(head).ok_or(Error::Damaged)?;
        Ok((name, self.0.take(body)?))
    }
}

/// The part of `bytes` called `name`. Two of them are damage: readers would differ on which
/// counts.
pub(crate) fn find<'a>(bytes: &'a [u8], name: &Name) -> Result<Option<&'a [u8]>, Error> {
    let mut found = None;
    for part in parts(bytes) {
        let (is, body) = part?;
        if is == *name && found.replace(body).is_some() {
            return Err(Error::Damaged);
        }
    }
    Ok(found)
}

/// As [`find`], for one that has to be there.
pub(crate) fn need<'a>(bytes: &'a [u8], name: &Name) -> Result<&'a [u8], Error> {
    find(bytes, name)?.ok_or(Error::Damaged)
}

/// Writes a part called `name` to `out`, with what `body` writes in it.
pub(crate) fn part(out: &mut Vec<u8>, name: &Name, body: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(name);
    body(out);
    // What's read is far below 4 GB (`MAX_INDEX`), and what's written is hardly more.
    let length = u32::try_from(out.len() - at).unwrap_or(u32::MAX);
    out[at..at + 4].copy_from_slice(&length.to_be_bytes());
}

/// Fields for [`part`] to write.
pub(crate) trait Put {
    fn put(&mut self, bytes: &[u8]);
    fn put_u16(&mut self, n: u16) {
        self.put(&n.to_be_bytes());
    }
    fn put_u32(&mut self, n: u32) {
        self.put(&n.to_be_bytes());
    }
    fn put_u64(&mut self, n: u64) {
        self.put(&n.to_be_bytes());
    }
    /// The version and flags: version 1 if the part's times are `long`.
    fn put_long(&mut self, long: bool, flags: u32) {
        self.put_u32(u32::from(long) << 24 | flags);
    }
    /// What [`Fields::time`] reads.
    fn put_time(&mut self, long: bool, time: u64) {
        match u32::try_from(time) {
            Ok(time) if !long => self.put_u32(time),
            _ => self.put_u64(time),
        }
    }
}

impl Put for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// Whether a part with these times has to be of the long version.
pub(crate) fn is_long(times: &[u64]) -> bool {
    times.iter().any(|t| *t > u64::from(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_not_believed() {
        let damaged = Some(Err(Error::Damaged));
        for bytes in [
            &b"\0\0\0\x09free"[..],
            b"\0\0\0\x07free",
            b"\xFF\xFF\xFF\xFFfree\0",
            b"\0\0\0\x01free\0\0\0\0\0\0\0\x0F",
            b"\0\0\0\x01free\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        ] {
            let mut read = parts(bytes);
            assert_eq!(read.next(), damaged, "{bytes:?}");
            assert_eq!(read.next(), None, "{bytes:?}");
        }
        let long = b"\0\0\0\x01free\0\0\0\0\0\0\0\x11!";
        assert_eq!(parts(long).next(), Some(Ok((*b"free", &b"!"[..]))));
        let rest = b"\0\0\0\0free all of it";
        assert_eq!(parts(rest).next(), Some(Ok((*b"free", &b" all of it"[..]))));
    }
}
