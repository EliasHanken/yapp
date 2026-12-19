//! The device's `crash-reports/` folder: the person's choice, and reports waiting to be
//! sent. A report file is the exact body that is sent ([`crate::report::to_bytes`]), so
//! "See what's sent" shows the file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use yapp_protocol::crash::{CrashReportRequest, MAX_CRASH_REPORT_BYTES};

use crate::report::to_bytes;

/// Reports kept waiting at most; past it the oldest go.
pub const MAX_PENDING: usize = 5;
/// How long a report waits for a server that takes it.
pub const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const CONSENT_FILE: &str = "consent";
const DUMP_FILE: &str = "pending.dmp";
const REPORT_SUFFIX: &str = ".json";

/// The person's choice about crash reports, for this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Consent {
    /// Ask after a crash (the default: nothing is sent until the person says so).
    #[default]
    Ask,
    Always,
    /// Keep nothing.
    Never,
}

impl Consent {
    fn as_str(self) -> &'static str {
        match self {
            Consent::Ask => "ask",
            Consent::Always => "always",
            Consent::Never => "never",
        }
    }

    fn parse(text: &str) -> Consent {
        match text.trim() {
            "always" => Consent::Always,
            "never" => Consent::Never,
            _ => Consent::Ask,
        }
    }
}

/// A report waiting to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub path: PathBuf,
    /// The bytes sent: the file as it is.
    pub bytes: Vec<u8>,
    pub report: CrashReportRequest,
    pub written: SystemTime,
}

/// The `crash-reports/` folder.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The folder `dir` (created when first written).
    pub fn at(dir: impl Into<PathBuf>) -> Store {
        Store { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where a native crash's minidump is written, and read at the next launch.
    pub fn dump_path(&self) -> PathBuf {
        self.dir.join(DUMP_FILE)
    }

    pub fn consent(&self) -> Consent {
        fs::read_to_string(self.dir.join(CONSENT_FILE))
            .map(|text| Consent::parse(&text))
            .unwrap_or_default()
    }

    /// Choose `consent`. The native handler follows at once; `Never` also deletes every
    /// waiting report and any dump a native crash left behind.
    pub fn set_consent(&self, consent: Consent) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        write_replacing(&self.dir.join(CONSENT_FILE), consent.as_str().as_bytes())?;
        crate::native::consent_changed(consent);
        if consent == Consent::Never {
            for pending in self.pending(SystemTime::now()) {
                self.remove(&pending);
            }
            let _ = fs::remove_file(self.dump_path());
        }
        Ok(())
    }

    /// Keep `report`, written at `now`, unless the person chose `Never`. The oldest
    /// reports past [`MAX_PENDING`] go.
    pub fn add(&self, report: &CrashReportRequest, now: SystemTime) -> io::Result<()> {
        if self.consent() == Consent::Never {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let ms = now
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!("{ms:013}-{}{REPORT_SUFFIX}", report.fingerprint);
        write_replacing(&self.dir.join(name), &to_bytes(report))?;
        let pending = self.pending(now);
        for old in pending
            .iter()
            .take(pending.len().saturating_sub(MAX_PENDING))
        {
            self.remove(old);
        }
        Ok(())
    }

    /// The reports waiting, oldest first. A report older than [`MAX_AGE`], bigger than
    /// a request may be, or unreadable is deleted rather than returned.
    pub fn pending(&self, now: SystemTime) -> Vec<Pending> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut found: Vec<Pending> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_str()?.to_owned();
                let stem = name.strip_suffix(REPORT_SUFFIX)?;
                let ms: u64 = stem.split_once('-')?.0.parse().ok()?;
                let written = UNIX_EPOCH + Duration::from_millis(ms);
                let fresh = now.duration_since(written).unwrap_or_default() <= MAX_AGE;
                let small = entry
                    .metadata()
                    .is_ok_and(|m| m.len() <= MAX_CRASH_REPORT_BYTES as u64);
                let read = (fresh && small)
                    .then(|| fs::read(&path).ok())
                    .flatten()
                    .and_then(|bytes| {
                        let report = serde_json::from_slice(&bytes).ok()?;
                        Some((bytes, report))
                    });
                match read {
                    Some((bytes, report)) => Some(Pending {
                        path,
                        bytes,
                        report,
                        written,
                    }),
                    None => {
                        let _ = fs::remove_file(&path);
                        None
                    }
                }
            })
            .collect();
        found.sort_by(|a, b| a.path.cmp(&b.path));
        found
    }

    /// Delete `pending` (sent, refused, or the person said Don't send).
    pub fn remove(&self, pending: &Pending) {
        let _ = fs::remove_file(&pending.path);
    }
}

/// Write `bytes` to `path` whole: a crash mid-write leaves the old file or none.
fn write_replacing(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_protocol::crash::CrashKind;

    fn report(fingerprint: &str) -> CrashReportRequest {
        CrashReportRequest {
            app_version: "0.0.3".into(),
            os: "macos".into(),
            arch: "aarch64".into(),
            kind: CrashKind::Panic,
            fingerprint: fingerprint.into(),
            summary: "boom".into(),
            location: None,
            thread: None,
            frames: Vec::new(),
        }
    }

    fn day(n: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_800_000_000 + n * 24 * 60 * 60)
    }

    fn fingerprints(store: &Store, now: SystemTime) -> Vec<String> {
        store
            .pending(now)
            .into_iter()
            .map(|p| p.report.fingerprint)
            .collect()
    }

    #[test]
    fn pending_reports_are_capped_and_expire() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path().join("crash-reports"));
        for n in 1..=6 {
            let fp = format!("{n:016x}");
            store
                .add(&report(&fp), day(n))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let kept = fingerprints(&store, day(6));
        assert_eq!(kept.len(), MAX_PENDING, "the oldest went");
        assert_eq!(kept[0], format!("{:016x}", 2));
        // 31 days after the second report, it's gone; the others are younger.
        assert_eq!(fingerprints(&store, day(33)).len(), 4);
        // A file over the size a request may be is deleted when read.
        let big = store.dir().join(format!("{:013}-{:016x}.json", 1, 9));
        fs::write(&big, vec![b' '; MAX_CRASH_REPORT_BYTES + 1]).unwrap_or_else(|e| panic!("{e}"));
        let _ = store.pending(day(33));
        assert!(!big.exists());
    }

    #[test]
    fn see_whats_sent_shows_the_exact_bytes() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        store
            .add(&report("00000000000000aa"), day(1))
            .unwrap_or_else(|e| panic!("{e}"));
        let pending = store.pending(day(1)).remove(0);
        assert_eq!(pending.bytes, to_bytes(&report("00000000000000aa")));
    }

    #[test]
    fn never_deletes_a_leftover_dump() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        fs::write(store.dump_path(), b"MDMP").unwrap_or_else(|e| panic!("{e}"));
        store
            .set_consent(Consent::Never)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(!store.dump_path().exists());
    }

    #[test]
    fn consent_starts_at_ask_and_never_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        assert_eq!(store.consent(), Consent::Ask);
        store
            .add(&report("00000000000000aa"), day(1))
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .set_consent(Consent::Never)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(store.pending(day(1)).is_empty(), "never deletes what waits");
        store
            .add(&report("00000000000000bb"), day(1))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(store.pending(day(1)).is_empty(), "and keeps nothing new");
        store
            .set_consent(Consent::Always)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.consent(), Consent::Always);
    }
}
