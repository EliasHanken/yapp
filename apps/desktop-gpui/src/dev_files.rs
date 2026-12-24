//! Made-up answers of the system's file dialogs, for dev builds only: with `YAPP_TEST_PICK`
//! or `YAPP_TEST_SAVE` set no panel opens, so whatever needs a file can be walked without
//! one. Release builds don't read them.
//!
//! - `YAPP_TEST_PICK=/a.wav:/b.png`: the files that are picked (`;` between them on
//!   Windows). What takes several gets all of them; what takes one gets the next of them each
//!   time, and the first again after the last. Empty is a dialog that's closed.
//! - `YAPP_TEST_SAVE=/dir`: everything is saved there, under the name that was offered.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const PICK: &str = "YAPP_TEST_PICK";
const SAVE: &str = "YAPP_TEST_SAVE";

/// The files that are "picked", or `None` to ask the system.
pub(crate) fn picked(several: bool) -> Option<Vec<PathBuf>> {
    /// How often one file was asked for.
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let listed = std::env::var_os(PICK)?;
    let turn = (!several).then(|| ASKED.fetch_add(1, Ordering::Relaxed));
    Some(answer(&listed, turn))
}

/// Where `name` is "saved", or `None` to ask the system.
pub(crate) fn saved_as(name: &str) -> Option<PathBuf> {
    place(std::env::var_os(SAVE), name)
}

/// All of the files in `listed`, or the one whose `turn` it is.
fn answer(listed: &OsString, turn: Option<usize>) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::env::split_paths(listed)
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    match turn {
        Some(turn) if !paths.is_empty() => vec![paths.swap_remove(turn % paths.len())],
        _ => paths,
    }
}

fn place(dir: Option<OsString>, name: &str) -> Option<PathBuf> {
    let dir = dir.filter(|dir| !dir.is_empty())?;
    Some(PathBuf::from(dir).join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time_in_turns_or_all_at_once() {
        let files = ["a.wav", "b c.png", "d.mp3"].map(PathBuf::from);
        let listed = std::env::join_paths(&files).unwrap();
        assert_eq!(answer(&listed, None), files);
        for (turn, file) in [(0, 0), (1, 1), (2, 2), (3, 0), (7, 1)] {
            assert_eq!(answer(&listed, Some(turn)), [files[file].clone()]);
        }
    }

    #[test]
    fn an_empty_list_is_a_dialog_that_was_closed() {
        assert!(answer(&OsString::new(), None).is_empty());
        assert!(answer(&OsString::new(), Some(4)).is_empty());
    }

    #[test]
    fn what_is_saved_goes_into_the_folder_under_its_name() {
        let there = place(Some("out".into()), "cat.png");
        assert_eq!(there, Some(PathBuf::from("out").join("cat.png")));
        assert_eq!(place(None, "cat.png"), None);
        assert_eq!(place(Some(OsString::new()), "cat.png"), None);
    }
}
