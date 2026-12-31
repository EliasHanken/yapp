//! A game's package once more, packed with gzip: what travels to an app that takes it. It's
//! stored beside the package, made once as the game is added, so that nothing is packed while
//! people wait.
//!
//! The digest, the size on the list and what an app keeps are those of the package itself. A copy
//! that isn't there (the game was added before there were any, or it wouldn't be smaller) or can't
//! be opened is no trouble: the package goes out as it is.

use std::io::Write as _;

use axum::http::{HeaderMap, header};
use flate2::Compression;
use flate2::write::GzEncoder;
use uuid::Uuid;

use crate::storage::ObjectStore;

/// What the copy of `package` is stored as.
pub(super) fn key(package: Uuid) -> String {
    format!("{package}.gz")
}

/// `package` as gzip, if that's smaller: so a copy never needs more room than what it's of.
pub(super) fn of(package: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::default());
    packed.write_all(package)?;
    let packed = packed.finish()?;
    Ok((packed.len() < package.len()).then_some(packed))
}

/// The copy of `package` and its size, if it can be sent.
pub(super) async fn open(store: &ObjectStore, package: Uuid) -> Option<(tokio::fs::File, i64)> {
    let key = key(package);
    let opened = async {
        let Some(file) = store.open(&key).await? else {
            return Ok(None);
        };
        let about = file.metadata().await?;
        // A folder opens as well, on some systems.
        let size = i64::try_from(about.len()).ok().filter(|_| about.is_file());
        std::io::Result::Ok(size.map(|size| (file, size)))
    };
    opened.await.unwrap_or_else(|e| {
        tracing::warn!(error = %e, file = %store.path(&key).display(), "a game's packed copy can't be opened: it goes out as it is");
        None
    })
}

/// Whether the one who asks takes gzip: only if they name it, and nowhere with a no (`q=0`).
pub(super) fn takes_gzip(asked: &HeaderMap) -> bool {
    let lines = asked.get_all(header::ACCEPT_ENCODING).iter();
    let named: Vec<bool> = lines
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(','))
        .filter_map(|one| {
            let mut parts = one.split(';').map(str::trim);
            let gzip = parts.next()?.eq_ignore_ascii_case("gzip");
            gzip.then(|| parts.all(is_a_yes))
        })
        .collect();
    !named.is_empty() && named.iter().all(|yes| *yes)
}

/// Whether what follows a name leaves it a yes: a weight over 0, and nothing we don't know.
fn is_a_yes(weight: &str) -> bool {
    let Some((name, value)) = weight.split_once('=') else {
        return false;
    };
    let value = value.trim().parse::<f32>();
    name.trim().eq_ignore_ascii_case("q") && value.is_ok_and(|q| q > 0.0 && q <= 1.0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn only_a_yes_for_gzip_counts() {
        let takes = |lines: &[&str]| {
            let mut asked = HeaderMap::new();
            for line in lines {
                asked.append(header::ACCEPT_ENCODING, line.parse().unwrap());
            }
            takes_gzip(&asked)
        };
        for yes in [
            &["gzip"][..],
            &["br, GZIP;q=0.5"],
            &["br", "gzip ; Q = 1.0"],
        ] {
            assert!(takes(yes), "{yes:?}");
        }
        for no in [
            &[][..],
            &[""],
            &["*"],
            &["br, identity"],
            &["x-gzip"],
            &["gzip;q=0"],
            &["gzip; q=0.000, *"],
            &["gzip", "gzip;q=0"],
            &["gzip;q=no"],
            &["gzip;q=NaN"],
            &["gzip;q=-1"],
            &["gzip;q"],
        ] {
            assert!(!takes(no), "{no:?}");
        }
    }

    #[test]
    fn a_copy_that_isnt_smaller_isnt_made() {
        assert_eq!(of(b"short").unwrap(), None);
        assert!(of(&[7; 5000]).unwrap().unwrap().len() < 5000);
    }
}
