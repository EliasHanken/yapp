//! Where Windows looks for a program. What runs keeps the PATH it was started with, so a Python
//! that was installed since is only in the one Windows gives whoever starts next.

use std::ffi::OsString;
use std::path::PathBuf;

/// Our own PATH, with what was added to Windows' since. That comes first: what an installer puts
/// before the `python` that only opens the Store has to stay before it.
#[cfg(windows)]
pub fn now() -> OsString {
    let has = std::env::var_os("PATH").unwrap_or_default();
    with_new(windows::all(), &has)
}

fn with_new(all: impl Iterator<Item = OsString>, has: &OsString) -> OsString {
    // Windows doesn't mind small letters, nor a slash at the end.
    let plain = |folder: &PathBuf| {
        let folder = folder.to_string_lossy().to_lowercase();
        folder.trim_end_matches(['\\', '/']).to_owned()
    };
    let had: Vec<PathBuf> = std::env::split_paths(has).collect();
    let known: Vec<String> = had.iter().map(plain).collect();
    let all: Vec<PathBuf> = (all.flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>()))
        // Any other would be looked for from the folder it's started in.
        .filter(|folder| folder.is_absolute() && !known.contains(&plain(folder)))
        .collect();
    std::env::join_paths(all.into_iter().chain(had)).unwrap_or_else(|_| has.clone())
}

#[cfg(windows)]
#[allow(unsafe_code)] // Win32; the block says why it is sound.
mod windows {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::core::{PCWSTR, w};

    /// The most a variable may have, with the 0 at its end.
    const LONGEST: usize = 32 * 1024;

    /// Everybody's, then this person's, as Windows puts them together: `python` that only opens
    /// the Store is in the second.
    pub(super) fn all() -> impl Iterator<Item = OsString> {
        let everybodys = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
        [
            read(HKEY_LOCAL_MACHINE, everybodys),
            read(HKEY_CURRENT_USER, w!("Environment")),
        ]
        .into_iter()
        .flatten()
    }

    /// `Path` in `key`, with `%USERPROFILE%` and the like filled in.
    fn read(root: HKEY, key: PCWSTR) -> Option<OsString> {
        let mut value = vec![0_u16; LONGEST];
        let mut bytes = (LONGEST * size_of::<u16>()) as u32;
        // SAFETY: the names end in a 0, and Windows writes at most `bytes` into `value`, which
        // has that many.
        let done = unsafe {
            RegGetValueW(
                root,
                key,
                w!("Path"),
                RRF_RT_REG_SZ,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let end = value.iter().position(|&unit| unit == 0)?;
        (done == ERROR_SUCCESS).then(|| OsString::from_wide(&value[..end]))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Those from `/` on are on a drive, where there are drives.
    fn joined(folders: &[&str]) -> OsString {
        let drive = if cfg!(windows) { "C:" } else { "" };
        let on_it = |folder: &&str| match folder.starts_with('/') {
            true => format!("{drive}{folder}"),
            false => (*folder).to_owned(),
        };
        std::env::join_paths(folders.iter().map(on_it)).unwrap()
    }

    #[test]
    fn what_was_installed_since_comes_first_and_nothing_twice() {
        let has = joined(&["/Windows", "/Store/"]);
        let everybodys = joined(&["/WINDOWS/", "/new/python"]);
        let theirs = joined(&["/new/tools", "/store"]);
        assert_eq!(
            with_new([everybodys, theirs].into_iter(), &has),
            joined(&["/new/python", "/new/tools", "/Windows", "/Store/"])
        );
        assert_eq!(with_new(std::iter::empty(), &has), has);
    }

    /// They'd be looked up from wherever it's started.
    #[test]
    fn a_folder_that_isnt_a_whole_path_is_left_out() {
        let has = joined(&["/Windows"]);
        let everybodys = joined(&[".", "bin", r"%NOT_SET%\bin", "/new/python"]);
        assert_eq!(
            with_new([everybodys].into_iter(), &has),
            joined(&["/new/python", "/Windows"])
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_says_where_it_looks() {
        let all = windows::all().map(|path| path.to_string_lossy().to_lowercase());
        let all: Vec<String> = all.collect();
        assert!(
            all.iter().any(|path| path.contains(r"\system32")),
            "{all:?}"
        );
        assert!(
            !all.iter().any(|path| path.contains("%systemroot%")),
            "{all:?}"
        );
    }
}
