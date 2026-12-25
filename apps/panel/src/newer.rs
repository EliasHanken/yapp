//! The app puts a newer helper in place of this one while it runs. This one goes on, as nobody
//! may be there to start another, and says so in its window.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::Output;

/// How often to look.
const LOOK: Duration = Duration::from_secs(60);

const THERES_A_NEWER_ONE: &str = "There's a newer helper from YAPP. This one goes on until you \
     change to it: stop this one with Ctrl-C, then start the panel again with the line in YAPP, \
     on the app's page.";

/// A program's file as it is now.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    written: SystemTime,
    bytes: u64,
}

impl Seen {
    /// `None` while there's no file: it's being replaced, or was removed.
    fn at(path: &Path) -> Option<Seen> {
        let about = std::fs::metadata(path).ok()?;
        Some(Seen {
            written: about.modified().ok()?,
            bytes: about.len(),
        })
    }
}

/// Say it once, when it happens, and never end.
pub(crate) async fn tell(out: Output) -> Infallible {
    // Before it's replaced: after that some systems have another name for the running one.
    let program = std::env::current_exe();
    watch(program.unwrap_or_default(), LOOK, out).await
}

async fn watch(program: PathBuf, every: Duration, out: Output) -> Infallible {
    if let Some(this) = Seen::at(&program) {
        loop {
            tokio::time::sleep(every).await;
            if Seen::at(&program).is_some_and(|now| now != this) {
                break out(THERES_A_NEWER_ONE.to_owned());
            }
        }
    }
    std::future::pending().await
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[tokio::test]
    async fn a_newer_one_in_its_place_is_said_once() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("yapp-panel");
        fs::write(&program, "one").unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let hears = Arc::clone(&said);
        let out: Output = Arc::new(move |line| hears.lock().unwrap().push(line));
        let every = Duration::from_millis(10);
        let watching = tokio::spawn(watch(program.clone(), every, out));
        let a_while = || tokio::time::sleep(Duration::from_millis(200));
        a_while().await;
        assert!(said.lock().unwrap().is_empty());

        fs::remove_file(&program).unwrap();
        a_while().await;
        assert!(said.lock().unwrap().is_empty(), "there's none to start");
        for newer in ["newer", "newest one"] {
            let new = folder.path().join("new");
            fs::write(&new, newer).unwrap();
            fs::rename(&new, &program).unwrap();
            a_while().await;
            assert_eq!(*said.lock().unwrap(), [THERES_A_NEWER_ONE]);
        }
        assert!(!watching.is_finished());
        watching.abort();
    }
}
