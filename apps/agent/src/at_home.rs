//! The programs that an agent's commands can't start, since they lie in its person's home folder,
//! which is shut for them.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// Those that a project often needs, and that often lie there.
const NAMES: [&str; 25] = [
    "cargo", "rustc", "node", "npm", "npx", "pnpm", "yarn", "bun", "deno", "python3", "pip3", "uv",
    "poetry", "ruby", "bundle", "go", "java", "mvn", "gradle", "php", "composer", "dotnet",
    "swift", "flutter", "dart",
];

/// Where the usual installers put programs in a home folder, and what those need to run. None of these
/// has a sign-in in it: `.cargo` does, and so only its `bin` is here.
const FOLDERS: [&str; 20] = [
    ".asdf",
    ".bun/bin",
    ".cargo/bin",
    ".deno/bin",
    ".fnm",
    ".local/bin",
    ".local/share/fnm",
    ".local/share/mise",
    ".local/share/pnpm",
    ".local/share/uv",
    ".nvm",
    ".pyenv",
    ".rbenv",
    ".rustup",
    ".sdkman/candidates",
    ".swiftly",
    ".volta",
    "Library/pnpm",
    "go/bin",
    "flutter",
];

/// Those of [`FOLDERS`] that are there, for a Builder to read. One that a link leads elsewhere stays
/// shut: nobody said yes to what's there.
pub fn folders(home: &Path) -> Vec<PathBuf> {
    let Ok(home) = home.canonicalize() else {
        return Vec::new();
    };
    let there = folders_by_name(&home).into_iter();
    there
        .filter(|folder| folder.is_dir() && folder.canonicalize().is_ok_and(|real| real == *folder))
        .collect()
}

/// All of them in `home`, whether they're there or not.
pub fn folders_by_name(home: &Path) -> Vec<PathBuf> {
    FOLDERS.iter().map(|folder| home.join(folder)).collect()
}

/// The folder in `caches` where the programs of the agent in `own` keep what they fetch. It's made if
/// it isn't there, and never one that a link leads elsewhere: commands write in it.
pub fn cache_in(caches: &Path, own: &Path) -> Result<PathBuf> {
    let name = own
        .file_name()
        .context("An agent has a folder of its own")?;
    let cache = caches.join("yapp-agent").join(name);
    fs::create_dir_all(&cache).with_context(|| format!("Can't make {}", cache.display()))?;
    let real = cache.canonicalize()?;
    if real.parent() != Some(&caches.canonicalize()?.join("yapp-agent")) {
        bail!("{} is a link to elsewhere. Take it away.", cache.display());
    }
    Ok(real)
}

/// Where a Mac has such folders.
pub fn caches(home: &Path) -> PathBuf {
    home.join("Library/Caches")
}

/// A line about them for whoever has their `home` here, if there are some on the `path` that don't lie
/// in one of the `open` folders.
pub fn told(path: Option<&OsStr>, home: &Path, open: &[PathBuf]) -> Option<String> {
    let there = programs(path?, home, open);
    (!there.is_empty()).then(|| {
        format!(
            "Its commands won't be able to use these programs, as they lie in your home folder: {}.",
            there.join(", ")
        )
    })
}

/// If there's one elsewhere too, the shell takes that.
fn programs(path: &OsStr, home: &Path, open: &[PathBuf]) -> Vec<&'static str> {
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
    let is_at_home = |program: &Path| {
        let real = program.canonicalize();
        let is_open = |path: &Path| open.iter().any(|folder| path.starts_with(folder));
        if real.as_ref().is_ok_and(|real| is_open(real)) {
            return false;
        }
        program.starts_with(home) || real.is_ok_and(|real| real.starts_with(&real_home))
    };
    let is_shut = |name: &&str| {
        let places = std::env::split_paths(path).map(|place| place.join(name));
        let mut there = places.filter(|program| program.is_file()).peekable();
        there.peek().is_some() && there.all(|program| is_at_home(&program))
    };
    NAMES.into_iter().filter(is_shut).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn those_that_lie_only_at_home_are_named() {
        let all = tempfile::tempdir().unwrap();
        let [home, bin] = ["mira", "bin"].map(|name| all.path().join(name));
        let own = home.join(".cargo/bin");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir(&bin).unwrap();
        let path = std::env::join_paths([&own, &bin]).unwrap();
        assert_eq!(told(Some(&path), &home, &[]), None);
        for program in [
            own.join("cargo"),
            own.join("python3"),
            bin.join("python3"),
            bin.join("ruby"),
            own.join("node-20"),
        ] {
            fs::write(program, "").unwrap();
        }
        // A link elsewhere leads there.
        std::os::unix::fs::symlink(own.join("node-20"), bin.join("node")).unwrap();
        assert_eq!(programs(&path, &home, &[]), ["cargo", "node"]);
        let told = told(Some(&path), &home, &[]).unwrap();
        assert!(told.ends_with("cargo, node."), "{told}");
    }

    #[test]
    fn a_builder_reads_the_folders_of_installed_programs() {
        let all = tempfile::tempdir().unwrap();
        let home = all.path().canonicalize().unwrap().join("mira");
        for folder in [".cargo/bin", ".ssh", "elsewhere"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        fs::write(home.join(".cargo/bin/cargo"), "").unwrap();
        std::os::unix::fs::symlink("elsewhere", home.join(".nvm")).unwrap();
        let open = folders(&home);
        assert_eq!(open, [home.join(".cargo/bin")]);
        let path = std::env::join_paths([home.join(".cargo/bin")]).unwrap();
        assert!(told(Some(&path), &home, &[]).is_some());
        assert_eq!(told(Some(&path), &home, &open), None);
    }
}
