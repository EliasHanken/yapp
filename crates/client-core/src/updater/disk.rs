//! Why the updater couldn't read or write its files, in terms a person can do something
//! about. An [`io::Error`] may name the path, and so the person whose folder it is in:
//! this never does.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DiskTrouble {
    #[error("the disk is full")]
    Full,
    #[error("not allowed")]
    NotAllowed,
    #[error("the folder or file is missing")]
    Missing,
    #[error("{0}")]
    Other(io::ErrorKind),
}

impl From<io::Error> for DiskTrouble {
    fn from(e: io::Error) -> DiskTrouble {
        use io::ErrorKind::{
            NotFound, PermissionDenied, QuotaExceeded, ReadOnlyFilesystem, StorageFull,
        };
        match e.kind() {
            StorageFull | QuotaExceeded => DiskTrouble::Full,
            PermissionDenied | ReadOnlyFilesystem => DiskTrouble::NotAllowed,
            NotFound => DiskTrouble::Missing,
            other => DiskTrouble::Other(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_known_by_its_kind_and_never_names_a_path() {
        let in_a_folder_of = |name: &str| {
            let missing = std::env::temp_dir().join(name).join("missing");
            tempfile::NamedTempFile::new_in(missing).expect_err("no such folder")
        };
        let e = in_a_folder_of("yapp-somebody");
        assert!(e.to_string().contains("yapp-somebody"), "{e}");
        let why = DiskTrouble::from(e);
        assert_eq!(why, DiskTrouble::Missing);
        assert!(!why.to_string().contains("somebody"), "{why}");

        for (kind, why) in [
            (io::ErrorKind::StorageFull, DiskTrouble::Full),
            (io::ErrorKind::QuotaExceeded, DiskTrouble::Full),
            (io::ErrorKind::PermissionDenied, DiskTrouble::NotAllowed),
            (io::ErrorKind::ReadOnlyFilesystem, DiskTrouble::NotAllowed),
            (
                io::ErrorKind::TimedOut,
                DiskTrouble::Other(io::ErrorKind::TimedOut),
            ),
        ] {
            assert_eq!(DiskTrouble::from(io::Error::from(kind)), why);
        }
    }
}
