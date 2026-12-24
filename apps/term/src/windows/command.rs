//! Which program to start. Always by its whole path: Windows by itself looks into the
//! current folder first, where a download can lie that is called like a shell.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::parents;
use crate::quote;

/// The shells this knows how to start again.
const SHELLS: [&str; 5] = ["pwsh", "powershell", "cmd", "nu", "bash"];

/// A program to start and what it is given.
pub struct Program {
    pub path: PathBuf,
    arguments: Vec<OsString>,
}

impl Program {
    /// What Windows takes: path and arguments in one line, with a zero at the end.
    pub fn line(&self) -> Vec<u16> {
        let parts: Vec<Vec<u16>> = std::iter::once(self.path.as_os_str())
            .chain(self.arguments.iter().map(OsString::as_os_str))
            .map(|part| part.encode_wide().collect())
            .collect();
        let mut line = quote::line(&parts);
        line.push(0);
        line
    }
}

/// What to start for `command`; for none, the person's shell. The first that starts is it.
pub fn programs(command: &[OsString]) -> io::Result<Vec<Program>> {
    let [program, arguments @ ..] = command else {
        let bare = |path| Program {
            path,
            arguments: Vec::new(),
        };
        return Ok(shells().into_iter().map(bare).collect());
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    Ok(vec![Program {
        path: find(program, &path)?,
        arguments: arguments.to_vec(),
    }])
}

/// The shell this was started from, then Windows' own PowerShell, which is always there.
fn shells() -> Vec<PathBuf> {
    let mut shells = Vec::new();
    if let Some(shell) = parents::started_from().filter(|path| is_shell(path)) {
        // One from Microsoft's store may start only by its other name.
        let alias = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let alias = alias
            .filter(|dir| dir.is_absolute())
            .zip(shell.file_name())
            .map(|(dir, name)| dir.join(r"Microsoft\WindowsApps").join(name));
        let store = shell.components().any(|c| c.as_os_str() == "WindowsApps");
        shells.push(shell);
        shells.extend(alias.filter(|_| store));
    }
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let windows = windows.filter(|dir| dir.is_absolute());
    let windows = windows.unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    shells.push(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    shells
}

fn is_shell(path: &Path) -> bool {
    let name = path.file_stem().unwrap_or_default();
    SHELLS.iter().any(|shell| name.eq_ignore_ascii_case(shell))
}

/// Where `program` is: at the path it says, else in the folders of `path`.
fn find(program: &OsStr, path: &OsStr) -> io::Result<PathBuf> {
    let said = Path::new(program);
    let has_folder = said.components().count() > 1 || said.has_root();
    let folders: Vec<PathBuf> = if has_folder {
        vec![std::env::current_dir()?]
    } else {
        // One that depends on where the person is could be anyone's.
        std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .collect()
    };
    for folder in folders {
        // A whole path stays as it is.
        let path = folder.join(said);
        if let Some(found) = with_ending(&path) {
            return if is_script(&found) {
                Err(io::Error::other("it's a script: put `cmd /c` before it"))
            } else {
                Ok(found)
            };
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "there is no such program",
    ))
}

/// The file at `path`, or with an ending that programs have.
fn with_ending(path: &Path) -> Option<PathBuf> {
    if path.extension().is_some() && path.is_file() {
        return Some(path.to_owned());
    }
    ["exe", "com", "cmd", "bat"].iter().find_map(|ending| {
        let mut whole = path.as_os_str().to_owned();
        whole.push(".");
        whole.push(ending);
        Some(PathBuf::from(whole)).filter(|path| path.is_file())
    })
}

/// Windows starts these too, but takes their arguments apart in a way of its own.
fn is_script(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_program_is_looked_for_only_in_whole_paths() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["tool.exe", "script.cmd", "both.exe", "both.cmd"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let path = std::env::join_paths([Path::new("."), Path::new(""), dir.path()]).unwrap();
        for name in ["tool", "tool.exe"] {
            assert_eq!(
                find(name.as_ref(), &path).unwrap(),
                dir.path().join("tool.exe")
            );
        }
        assert_eq!(
            find("both".as_ref(), &path).unwrap(),
            dir.path().join("both.exe")
        );
        // This crate's folder is the current one, and has this file.
        assert!(Path::new("Cargo.toml").is_file());
        let e = find("Cargo.toml".as_ref(), &path).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(find(r".\Cargo.toml".as_ref(), &path).unwrap().is_absolute());
        let e = find("script".as_ref(), &path).unwrap_err();
        assert!(e.to_string().contains("cmd /c"), "{e}");
    }

    #[test]
    fn there_is_always_a_shell_to_start() {
        let shells = shells();
        assert!(
            shells
                .iter()
                .all(|shell| shell.is_absolute() && is_shell(shell))
        );
        assert!(shells.last().unwrap().is_file());
        assert!(!is_shell(Path::new(r"C:\Windows\explorer.exe")));
    }
}
