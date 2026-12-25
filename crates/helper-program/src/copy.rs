//! `yapp-panel`, the helper that keeps a panel going (docs/plans/2026-12-23-app-panels.md,
//! section 7), in a place that lasts.
//!
//! It comes beside the app, but people start it themselves and leave it running for weeks. The
//! app's own folder is no place for that: an AppImage has another one each time, and on Windows
//! a program that runs is in the way of an update. So there's a copy in the app's data folder,
//! and that's the one the line in YAPP names.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Its file.
pub const PROGRAM: &str = if cfg!(windows) {
    "yapp-panel.exe"
} else {
    "yapp-panel"
};

/// Before a name, a file that isn't in place yet, or was.
const NEW: &str = ".new-";
const OLD: &str = ".old-";
/// How many set aside may still run.
const SPARE_NAMES: usize = 10;

/// Why there's no helper to start.
#[derive(Debug, thiserror::Error)]
pub enum NoHelper {
    /// An app that updated itself from a version without one doesn't have it.
    #[error("it didn't come with this app")]
    Missing,
    /// Somebody else could put a program of theirs there.
    #[error("others can write to {}", .0.display())]
    NotOurs(PathBuf),
    #[error("{0}")]
    Io(#[from] io::Error),
}

fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("panel-helper")
}

/// Where the copy is, for an app with this data folder.
pub fn place(data_dir: &Path) -> PathBuf {
    folder(data_dir).join(PROGRAM)
}

/// The copy, made or brought up to date from the one beside `app`. One that runs goes on as it
/// is, and notices by itself.
pub fn ready(app: &Path, data_dir: &Path) -> Result<PathBuf, NoHelper> {
    /// The app's start and a page may want it at the same moment.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let place = place(data_dir);
    let ours = match fs::read(app.with_file_name(PROGRAM)) {
        Ok(ours) => Some(ours),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if ours.is_none() && !place.exists() {
        return Err(NoHelper::Missing);
    }
    let folder = folder(data_dir);
    fs::create_dir_all(data_dir)?;
    keep_to_us(data_dir, &folder)?;
    remove_leftovers(&folder);
    let untouched = is_ours_alone(&place);
    let Some(ours) = ours else {
        // The one from before still works.
        return untouched.then_some(place).ok_or(NoHelper::Missing);
    };
    if untouched && fs::read(&place).is_ok_and(|there| there == ours) {
        return Ok(place);
    }
    let new = folder.join(format!("{NEW}{}", std::process::id()));
    let put = write_program(&new, &ours).and_then(|()| replace(&new, &place));
    if put.is_err() {
        let _ = fs::remove_file(&new);
    }
    put?;
    Ok(place)
}

/// Bring the copy up to date if there has been one. Its folder says so: an app that ended
/// halfway may have left that without the copy.
pub fn refresh(app: &Path, data_dir: &Path) -> Result<(), NoHelper> {
    match folder(data_dir).exists() {
        true => ready(app, data_dir).map(drop),
        false => Ok(()),
    }
}

/// Written anew and not copied as a file: it takes nothing along that the system noted of the
/// download.
fn write_program(path: &Path, program: &[u8]) -> io::Result<()> {
    let mut how = fs::File::options();
    how.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o700);
    let mut file = how.open(path)?;
    file.write_all(program)?;
    file.sync_all()
}

/// Windows doesn't replace a program that runs, but it may have another name.
fn replace(new: &Path, place: &Path) -> io::Result<()> {
    let Err(e) = fs::rename(new, place) else {
        return Ok(());
    };
    if !cfg!(windows) || !place.exists() {
        return Err(e);
    }
    let aside = (0..SPARE_NAMES)
        .map(|n| place.with_file_name(format!("{OLD}{n}")))
        .find(|aside| !aside.exists());
    let aside = aside.ok_or(e)?;
    fs::rename(place, &aside)?;
    fs::rename(new, place).inspect_err(|_| {
        let _ = fs::rename(&aside, place);
    })
}

/// What an app that ended halfway left there, and helpers that don't run any more.
fn remove_leftovers(folder: &Path) {
    let ours = format!("{NEW}{}", std::process::id());
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(OLD) || (name.starts_with(NEW) && name != ours) {
            // It can't be on Windows while it runs.
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `folder` for this user alone, in `data_dir`, where nobody else can put another in its place.
#[cfg(unix)]
fn keep_to_us(data_dir: &Path, folder: &Path) -> Result<(), NoHelper> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};

    let around = fs::metadata(data_dir)?;
    if others_may_write(around.mode(), around.uid(), around.gid()) {
        return Err(NoHelper::NotOurs(data_dir.to_owned()));
    }
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    // It may be a link to elsewhere. Only its owner can change what may be done with it.
    let about = fs::symlink_metadata(folder)?;
    let ours =
        about.is_dir() && fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).is_ok();
    match (ours, around.uid() == about.uid()) {
        (true, true) => Ok(()),
        (true, false) => Err(NoHelper::NotOurs(data_dir.to_owned())),
        (false, _) => Err(NoHelper::NotOurs(folder.to_owned())),
    }
}

/// Whether more than its owner may write to what has this mode, owner and group. Where each
/// user has a group of their own, as on most Linux systems, it has the user's number. All of a
/// Mac's users are in one.
#[cfg(unix)]
fn others_may_write(mode: u32, owner: u32, group: u32) -> bool {
    let others = if owner == group { 0o002 } else { 0o022 };
    mode & others != 0
}

/// Whether nobody else can have changed `copy`, or still may: through another name for it, or
/// a file they opened while they could.
#[cfg(unix)]
fn is_ours_alone(copy: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let folder = copy.parent().and_then(|folder| fs::metadata(folder).ok());
    let (Ok(about), Some(folder)) = (fs::symlink_metadata(copy), folder) else {
        return false;
    };
    let kept = about.mode() & 0o7777 == 0o700 && about.uid() == folder.uid();
    about.is_file() && kept && about.nlink() == 1
}

#[cfg(not(unix))]
fn is_ours_alone(copy: &Path) -> bool {
    fs::symlink_metadata(copy).is_ok_and(|about| about.is_file())
}

/// A user's own folders are theirs alone through their ACLs. One that `YAPP_DATA_DIR` names
/// elsewhere has whatever rights it has.
#[cfg(not(unix))]
fn keep_to_us(_: &Path, folder: &Path) -> Result<(), NoHelper> {
    fs::create_dir_all(folder)?;
    match fs::symlink_metadata(folder)?.is_dir() {
        true => Ok(()),
        false => Err(NoHelper::NotOurs(folder.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app with `helper` beside it, and a data folder.
    fn app_with(helper: Option<&str>) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let at = tempfile::tempdir().unwrap();
        let (app, data) = (at.path().join("YAPP"), at.path().join("data é"));
        if let Some(helper) = helper {
            fs::write(app.with_file_name(PROGRAM), helper).unwrap();
        }
        (at, app, data)
    }

    fn files(data: &Path) -> Vec<String> {
        let there = fs::read_dir(place(data).parent().unwrap()).unwrap();
        let mut names: Vec<String> = there
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_copy_is_made_when_its_asked_for_and_follows_the_app() {
        let (_at, app, data) = app_with(Some("one"));
        refresh(&app, &data).unwrap();
        assert!(!data.exists(), "nobody asked for a helper yet");
        let copy = ready(&app, &data).unwrap();
        assert_eq!(copy, place(&data));
        assert_eq!(fs::read_to_string(&copy).unwrap(), "one");

        fs::write(app.with_file_name(PROGRAM), "two").unwrap();
        fs::write(copy.with_file_name(".new-1"), "half").unwrap();
        refresh(&app, &data).unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), "two");
        assert_eq!(files(&data), [PROGRAM]);
    }

    /// An update of the app may not have brought one.
    #[test]
    fn without_one_beside_the_app_the_copy_still_works() {
        let (_at, app, data) = app_with(None);
        assert!(matches!(ready(&app, &data), Err(NoHelper::Missing)));
        assert!(!data.exists());
        fs::write(app.with_file_name(PROGRAM), "from before").unwrap();
        ready(&app, &data).unwrap();
        fs::remove_file(app.with_file_name(PROGRAM)).unwrap();
        assert_eq!(ready(&app, &data).unwrap(), place(&data));
        assert_eq!(fs::read_to_string(place(&data)).unwrap(), "from before");
    }

    /// On Windows the app may end after one is set aside and before the next has its name.
    #[test]
    fn a_copy_that_lost_its_place_comes_back() {
        let (_at, app, data) = app_with(Some("one"));
        let copy = ready(&app, &data).unwrap();
        fs::rename(&copy, copy.with_file_name(".old-0")).unwrap();
        refresh(&app, &data).unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), "one");
        assert_eq!(files(&data), [PROGRAM]);
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Without one beside the app there's nothing to hold it against, so it's as strict.
    #[cfg(unix)]
    #[test]
    fn a_copy_from_before_is_kept_from_others_too() {
        let (_at, app, data) = app_with(Some("one"));
        let copy = ready(&app, &data).unwrap();
        fs::remove_file(app.with_file_name(PROGRAM)).unwrap();
        let folder = copy.parent().unwrap();
        set_mode(folder, 0o777);
        ready(&app, &data).unwrap();
        assert_eq!(mode(folder), 0o700);

        set_mode(&data, 0o777);
        assert!(matches!(ready(&app, &data), Err(NoHelper::NotOurs(at)) if at == data));
        set_mode(&data, 0o700);
        // Others could have changed what's in it.
        set_mode(&copy, 0o722);
        assert!(matches!(ready(&app, &data), Err(NoHelper::Missing)));
    }

    /// The right bytes aren't enough: whoever could write to it still may.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_others_have_a_hand_on_is_written_anew() {
        use std::os::unix::fs::MetadataExt as _;
        let (at, app, data) = app_with(Some("one"));
        let copy = ready(&app, &data).unwrap();
        let same = |before: u64| fs::metadata(&copy).unwrap().ino() == before;
        let first = fs::metadata(&copy).unwrap().ino();
        ready(&app, &data).unwrap();
        assert!(same(first), "nothing was wrong with it");

        let linked = at.path().join("linked");
        fs::hard_link(&copy, &linked).unwrap();
        ready(&app, &data).unwrap();
        fs::write(&linked, "theirs").unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), "one");

        let second = fs::metadata(&copy).unwrap().ino();
        set_mode(&copy, 0o777);
        ready(&app, &data).unwrap();
        assert_eq!(mode(&copy), 0o700);
        assert!(
            !same(second),
            "an open file would still be the one from before"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_group_is_no_other_only_if_its_the_users_own() {
        for (mode, owner, group, may) in [
            (0o755, 501, 20, false),
            (0o775, 501, 20, true),
            (0o775, 1000, 1000, false),
            (0o775, 1000, 100, true),
            (0o757, 1000, 1000, true),
        ] {
            let said = others_may_write(mode, owner, group);
            assert_eq!(said, may, "{mode:o} {owner} {group}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_can_put_a_program_there() {
        let (at, app, data) = app_with(Some("one"));
        let copy = ready(&app, &data).unwrap();
        let folder = copy.parent().unwrap().to_owned();
        assert_eq!((mode(&folder), mode(&copy)), (0o700, 0o700));
        // Loosened since.
        set_mode(&folder, 0o777);
        ready(&app, &data).unwrap();
        assert_eq!(mode(&folder), 0o700);

        set_mode(&data, 0o777);
        assert!(matches!(ready(&app, &data), Err(NoHelper::NotOurs(at)) if at == data));
        set_mode(&data, 0o700);
        fs::remove_dir_all(&folder).unwrap();
        let elsewhere = at.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
        assert!(matches!(ready(&app, &data), Err(NoHelper::NotOurs(at)) if at == folder));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}
