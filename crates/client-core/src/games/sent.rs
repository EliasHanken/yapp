//! A game's package as the server sent it. It may have packed it with gzip for the way, and says
//! so itself: a bad server could send a little that unpacks to a lot. So both what is read and
//! what comes out are counted here as they come, and what comes out is only a package once its
//! digest is the one on the list ([`super::package_of`]).

use std::io::Read as _;

use flate2::bufread::GzDecoder;
use reqwest::header::{CONTENT_ENCODING, HeaderMap};

/// How the bytes of an answer are to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    AsItIs,
    Gzip,
}

impl Way {
    /// What an answer says of itself. `None` for anything we didn't ask for.
    pub(crate) fn of(answer: &HeaderMap) -> Option<Way> {
        let mut said = answer.get_all(CONTENT_ENCODING).iter();
        match (said.next(), said.next()) {
            (None, _) => Some(Way::AsItIs),
            (Some(one), None) if one.as_bytes().eq_ignore_ascii_case(b"gzip") => Some(Way::Gzip),
            _ => None,
        }
    }
}

/// What came, read to its end.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SentPackage {
    pub way: Way,
    pub bytes: Vec<u8>,
}

impl SentPackage {
    /// The package, or `None` if it's broken or longer than `at_most` bytes. Of a longer one no
    /// more than that is unpacked. It takes a moment: not for a thread that others wait on.
    pub(crate) fn unpacked(self, at_most: u64) -> Option<Vec<u8>> {
        let bytes = match self.way {
            Way::AsItIs => self.bytes,
            Way::Gzip => {
                let (bytes, rest) = unpack(&self.bytes, at_most.saturating_add(1)).ok()?;
                // One gzip file and nothing after it. It has a rest, too, if it was too long.
                if !rest.is_empty() {
                    return None;
                }
                bytes
            }
        };
        (bytes.len() as u64 <= at_most).then_some(bytes)
    }
}

/// The first `most` bytes that come out of the gzip file `packed`, and what wasn't read of it.
fn unpack(packed: &[u8], most: u64) -> std::io::Result<(Vec<u8>, &[u8])> {
    let mut from = GzDecoder::new(packed);
    let mut bytes = Vec::new();
    from.by_ref().take(most).read_to_end(&mut bytes)?;
    Ok((bytes, from.into_inner()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut to = GzEncoder::new(Vec::new(), Compression::fast());
        to.write_all(bytes).unwrap();
        to.finish().unwrap()
    }

    fn unpacked(bytes: Vec<u8>, at_most: u64) -> Option<Vec<u8>> {
        let way = Way::Gzip;
        SentPackage { way, bytes }.unpacked(at_most)
    }

    #[test]
    fn packed_or_not_its_the_same_package() {
        let package = b"a game's package".to_vec();
        assert_eq!(unpacked(gz(&package), 16), Some(package.clone()));
        let (way, bytes) = (Way::AsItIs, package.clone());
        assert_eq!(
            SentPackage { way, bytes }.unpacked(16),
            Some(package.clone())
        );
        let (way, bytes) = (Way::AsItIs, package.clone());
        assert_eq!(SentPackage { way, bytes }.unpacked(15), None);
        assert_eq!(unpacked(gz(&package), 15), None);
    }

    #[test]
    fn unpacking_stops_at_the_limit() {
        const MB: usize = 1024 * 1024;
        let bomb = gz(&vec![0; 64 * MB]);
        assert!(bomb.len() < MB);
        let (bytes, rest) = unpack(&bomb, MB as u64 + 1).unwrap();
        assert_eq!(bytes.len(), MB + 1);
        assert!(rest.len() > bomb.len() / 2, "most of it isn't even read");
        assert_eq!(unpacked(bomb, MB as u64), None);
    }

    #[test]
    fn what_is_broken_or_has_more_behind_it_is_no_package() {
        let whole = gz(b"a game's package");
        for cut in 0..whole.len() {
            assert_eq!(unpacked(whole[..cut].to_vec(), 100), None, "cut at {cut}");
        }
        let mut says_less = whole.clone();
        let size = says_less.len() - 4;
        says_less[size] -= 1;
        for odd in [
            b"no gzip".to_vec(),
            says_less,
            [&whole[..], b"x"].concat(),
            [&whole[..], &gz(b"")].concat(),
            gz(b"").repeat(1000),
        ] {
            assert_eq!(unpacked(odd, 100), None);
        }
    }

    #[test]
    fn only_gzip_or_nothing_is_taken() {
        let way = |said: &[&str]| {
            let mut answer = HeaderMap::new();
            for one in said {
                answer.append(CONTENT_ENCODING, one.parse().unwrap());
            }
            Way::of(&answer)
        };
        assert_eq!(way(&[]), Some(Way::AsItIs));
        assert_eq!(way(&["gzip"]), Some(Way::Gzip));
        assert_eq!(way(&["GZIP"]), Some(Way::Gzip));
        for odd in [
            &["br"][..],
            &["identity"],
            &["gzip, gzip"],
            &["gzip", "gzip"],
            &["gzip", "br"],
            &[""],
        ] {
            assert_eq!(way(odd), None, "{odd:?}");
        }
    }
}
