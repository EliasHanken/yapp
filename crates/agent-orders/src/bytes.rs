//! Writing and reading the bytes that are signed. Every value has one spelling: fixed
//! lengths, numbers with the largest byte first, a mark of 0 or 1 before what may be absent.
//! So there's nothing to tidy before a check, and two readers can't differ.

use uuid::Uuid;

use crate::order::Kind;

/// The most files one order, or one message of the agent, names: as many as a message has.
pub const MAX_FILES: usize = yapp_domain::MAX_ATTACHMENTS_PER_MESSAGE;

/// How long both kinds of signature are: r and s for P-256, R and S for ed25519.
pub(crate) const SIGNATURE_BYTES: usize = 64;

/// More than the longest of our signed types has with its signature (an order with everything:
/// 761 bytes). Anything longer is refused before it's copied or read.
pub const MAX_SIGNED_BYTES: usize = 1024;

/// Whole seconds since 1970 (UTC). Passed in everywhere: this crate never asks for the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(u64);

impl Time {
    pub const fn from_unix_seconds(seconds: u64) -> Time {
        Time(seconds)
    }

    pub const fn unix_seconds(self) -> u64 {
        self.0
    }

    /// Later by so many seconds, or the last time there is.
    pub const fn plus(self, seconds: u64) -> Time {
        Time(self.0.saturating_add(seconds))
    }
}

/// Why bytes aren't one of ours, or a draft can't be signed. Says nothing about who signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Malformed {
    #[error("it ends too early")]
    TooShort,
    #[error("it is longer than any of ours")]
    TooLong,
    #[error("there are bytes left over")]
    LeftOver,
    #[error("it is something else than expected")]
    AnotherType,
    #[error("it is of a version this program doesn't know")]
    UnknownVersion,
    #[error("it is of a kind this program doesn't know")]
    UnknownKind,
    #[error("only the device's own key may sign this kind")]
    NotForADayKey(Kind),
    #[error("a mark that says whether something follows is neither 0 nor 1")]
    UnknownMark,
    #[error("an id is all zeros")]
    EmptyId,
    #[error("the number that works once is all zeros")]
    EmptyNumber,
    #[error("it names another key than the one that signs")]
    AnotherKey,
    #[error("it names too many files")]
    TooManyFiles,
    #[error("a file's name isn't written as the server keeps names")]
    UncleanFileName,
    #[error("the certificate allows nothing")]
    NoKinds,
    #[error("the kinds allowed are named twice or out of order")]
    KindsOutOfOrder,
    #[error("it ends before it begins")]
    EndsBeforeItBegins,
    #[error("it would be good for too long")]
    GoodForTooLong,
}

/// What a type's bytes begin with: `name` with its version and a zero byte. No signature over
/// one type can then pass for one over another.
pub(crate) struct Domain {
    /// With the slash before the version.
    pub name: &'static [u8],
    pub version: &'static [u8],
}

pub(crate) struct Writer(Vec<u8>);

impl Writer {
    pub fn new(domain: &Domain) -> Writer {
        Writer([domain.name, domain.version].concat())
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub fn byte(&mut self, byte: u8) {
        self.0.push(byte);
    }

    pub fn id(&mut self, id: Uuid) {
        self.raw(id.as_bytes());
    }

    pub fn time(&mut self, time: Time) {
        self.raw(&time.0.to_be_bytes());
    }

    pub fn optional(&mut self, bytes: Option<&[u8]>) {
        self.byte(u8::from(bytes.is_some()));
        self.raw(bytes.unwrap_or_default());
    }

    /// How many, in four bytes: for what's kept on a disk, where a list can be longer.
    pub fn long_count(&mut self, count: usize) {
        let count = u32::try_from(count).expect("fewer than four billion were kept");
        self.raw(&count.to_be_bytes());
    }

    /// How many, then each.
    pub fn list<'a>(
        &mut self,
        items: impl ExactSizeIterator<Item = &'a [u8]>,
    ) -> Result<(), Malformed> {
        self.byte(u8::try_from(items.len()).map_err(|_| Malformed::TooManyFiles)?);
        items.for_each(|item| self.raw(item));
        Ok(())
    }

    pub fn done(self) -> Vec<u8> {
        self.0
    }
}

pub(crate) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], domain: &Domain) -> Result<Reader<'a>, Malformed> {
        let rest = bytes
            .strip_prefix(domain.name)
            .ok_or(Malformed::AnotherType)?;
        rest.strip_prefix(domain.version)
            .map(Reader)
            .ok_or(Malformed::UnknownVersion)
    }

    pub fn raw<const N: usize>(&mut self) -> Result<[u8; N], Malformed> {
        let (first, rest) = self.0.split_first_chunk::<N>().ok_or(Malformed::TooShort)?;
        self.0 = rest;
        Ok(*first)
    }

    pub fn byte(&mut self) -> Result<u8, Malformed> {
        self.raw::<1>().map(|[byte]| byte)
    }

    /// An id of all zeros is refused: it could be read as "none".
    pub fn id(&mut self) -> Result<Uuid, Malformed> {
        let id = Uuid::from_bytes(self.raw()?);
        if id.is_nil() {
            return Err(Malformed::EmptyId);
        }
        Ok(id)
    }

    pub fn time(&mut self) -> Result<Time, Malformed> {
        Ok(Time(u64::from_be_bytes(self.raw()?)))
    }

    pub fn long_count(&mut self) -> Result<u32, Malformed> {
        self.raw().map(u32::from_be_bytes)
    }

    /// Reads with `read` what follows a 1, and nothing after a 0.
    pub fn optional<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Malformed>,
    ) -> Result<Option<T>, Malformed> {
        match self.byte()? {
            0 => Ok(None),
            1 => read(self).map(Some),
            _ => Err(Malformed::UnknownMark),
        }
    }

    /// The hashes of files, at most [`MAX_FILES`].
    pub fn files<T>(&mut self, make: impl Fn([u8; 32]) -> T) -> Result<Vec<T>, Malformed> {
        let count = usize::from(self.byte()?);
        if count > MAX_FILES {
            return Err(Malformed::TooManyFiles);
        }
        (0..count).map(|_| self.raw().map(&make)).collect()
    }

    pub fn end(self) -> Result<(), Malformed> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Malformed::LeftOver)
        }
    }
}

/// Is `issued` to `expires` a stretch of time, and at most `longest` seconds?
pub(crate) fn check_stretch(issued: Time, expires: Time, longest: u64) -> Result<(), Malformed> {
    match expires.0.checked_sub(issued.0) {
        None | Some(0) => Err(Malformed::EndsBeforeItBegins),
        Some(seconds) if seconds > longest => Err(Malformed::GoodForTooLong),
        Some(_) => Ok(()),
    }
}

/// Splits what travels into the bytes that were signed and the signature after them.
pub(crate) fn split_signature(whole: &[u8]) -> Result<(&[u8], &[u8; SIGNATURE_BYTES]), Malformed> {
    whole
        .split_last_chunk::<SIGNATURE_BYTES>()
        .ok_or(Malformed::TooShort)
}

/// A type for signed bytes that travel. It keeps them as they came, beside what was read from
/// them, which only the checks in this crate can reach.
macro_rules! signed_bytes {
    ($(#[$meta:meta])* $name:ident, $body:ty, $read:path) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name {
            whole: Vec<u8>,
            body: $body,
        }

        impl $name {
            /// Reads the bytes that travelled. This says only that they have the right form;
            /// who signed them, and whether they count, is for the check.
            pub fn from_bytes(whole: &[u8]) -> Result<Self, $crate::bytes::Malformed> {
                if whole.len() > $crate::bytes::MAX_SIGNED_BYTES {
                    return Err($crate::bytes::Malformed::TooLong);
                }
                let (signed, _) = $crate::bytes::split_signature(whole)?;
                Ok(Self { whole: whole.to_vec(), body: $read(signed)? })
            }

            /// The bytes to send along: what was signed, then the signature.
            pub fn as_bytes(&self) -> &[u8] {
                &self.whole
            }

            pub(crate) fn put_together(
                mut signed: Vec<u8>,
                signature: &[u8; $crate::bytes::SIGNATURE_BYTES],
            ) -> Result<Self, $crate::bytes::Malformed> {
                signed.extend_from_slice(signature);
                Self::from_bytes(&signed)
            }

            /// What was read. Nobody vouches for it before the signature is checked.
            pub(crate) fn unchecked(&self) -> &$body {
                &self.body
            }

            /// The signed bytes and the signature.
            pub(crate) fn parts(
                &self,
            ) -> (&[u8], &[u8; $crate::bytes::SIGNATURE_BYTES]) {
                $crate::bytes::split_signature(&self.whole)
                    .expect("reading it found a signature")
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, concat!(stringify!($name), "({} bytes)"), self.whole.len())
            }
        }
    };
}
pub(crate) use signed_bytes;
