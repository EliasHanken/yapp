//! The programs that an agent's commands can't start, since they lie in its person's home folder,
//! which is shut for them.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use crate::folder;

/// Those that a project often needs, and that often lie there.
const NAMES: [&str; 25] = [
    "cargo", "rustc", "node", "npm", "npx", "pnpm", "yarn", "bun", "deno", "python3", "pip3", "uv",
    "poetry", "ruby", "bundle", "go", "java", "mvn", "gradle", "php", "composer", "dotnet",
    "swift", "flutter", "dart",
];

/// Where the usual installers put programs in a home folder, and what those need to run. `*` stands for
/// each folder there. **Only these parts:** beside them some keep a sign-in, as uv does in `credentials`,
/// Cargo in `.cargo` and npm in the settings of an installed version, or whatever its person put there. What
/// is opened can't be shut again in part, as Claude Code lets a command read what's open.
const FOLDERS: [&str; 51] = [
    ".asdf/bin",
    ".asdf/installs/*/*",
    ".asdf/lib",
    ".asdf/libexec",
    ".asdf/plugins",
    ".asdf/shims",
    ".bun/bin",
    ".cargo/bin",
    ".deno/bin",
    ".fnm/aliases",
    ".fnm/node-versions/*/installation",
    ".local/share/fnm/aliases",
    ".local/share/fnm/node-versions/*/installation",
    ".local/share/mise/installs/*/*",
    ".local/share/mise/plugins",
    ".local/share/mise/shims",
    ".local/share/pnpm/.tools",
    ".local/share/pnpm/bin",
    ".local/share/pnpm/global",
    ".local/share/pnpm/nodejs/*",
    ".local/share/uv/python/*",
    ".local/share/uv/tools/*/bin",
    ".local/share/uv/tools/*/lib",
    ".local/share/uv/tools/*/pyvenv.cfg",
    ".nvm/alias",
    ".nvm/nvm.sh",
    ".nvm/versions/node/*",
    ".pyenv/bin",
    ".pyenv/libexec",
    ".pyenv/plugins",
    ".pyenv/shims",
    ".pyenv/version",
    ".pyenv/versions/*",
    ".rbenv/bin",
    ".rbenv/libexec",
    ".rbenv/plugins",
    ".rbenv/shims",
    ".rbenv/version",
    ".rbenv/versions/*",
    ".rustup/settings.toml",
    ".rustup/toolchains",
    ".sdkman/candidates/*/*",
    ".swiftly/bin",
    ".volta/bin",
    ".volta/tools/image/*/*",
    "Library/pnpm/.tools",
    "Library/pnpm/bin",
    "Library/pnpm/global",
    "Library/pnpm/nodejs/*",
    "flutter",
    "go/bin",
];
/// Here somebody's own scripts lie too, with whatever stands in them. So only programs that we know by name.
const MIXED: [&str; 3] = [".local/bin", ".local/share/pnpm", "Library/pnpm"];
/// Besides [`NAMES`].
const HELPERS: [&str; 5] = ["bunx", "corepack", "pip", "pnpx", "uvx"];
/// In an installed version these hold settings, and can hold a sign-in: npm's and pip's own docs name them.
/// One that has such a file stays shut as a whole.
const SETTINGS: [&str; 2] = ["etc/npmrc", "pip.conf"];

/// Those of [`FOLDERS`] that are there, for a Builder to read. One that a link leads elsewhere stays
/// shut: nobody said yes to what's there.
pub fn folders(home: &Path) -> Vec<PathBuf> {
    let Ok(home) = home.canonicalize() else {
        return Vec::new();
    };
    let is_itself = |path: &PathBuf| path.canonicalize().is_ok_and(|real| real == *path);
    let there = FOLDERS.iter().flat_map(|folder| each(&home, folder));
    let mut open: Vec<_> = there
        .filter(is_itself)
        .filter(|folder| {
            !SETTINGS
                .iter()
                .any(|file| folder::is_there(&folder.join(file)))
        })
        .collect();
    for program in MIXED
        .iter()
        .flat_map(|folder| programs_in(&home.join(folder)))
    {
        // A link to what's open anyway.
        let leads = program.canonicalize();
        let is_known = |real: PathBuf| open.iter().any(|folder| real.starts_with(folder));
        if is_itself(&program) || leads.is_ok_and(is_known) {
            open.push(program);
        }
    }
    open
}

/// What `pattern` stands for in `home`.
fn each(home: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut all = vec![home.to_owned()];
    for part in pattern.split('/') {
        all = match part {
            "*" => all.iter().flat_map(|folder| inside(folder)).collect(),
            part => all.iter().map(|folder| folder.join(part)).collect(),
        };
    }
    all
}

fn inside(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> = entries.map(|entry| entry.path()).collect();
    all.sort();
    all
}

fn programs_in(folder: &Path) -> Vec<PathBuf> {
    let is_known = |name: &str| {
        let version = name.strip_prefix("python3.");
        NAMES.iter().chain(&HELPERS).any(|known| *known == name)
            || version.is_some_and(|version| version.chars().all(|c| c.is_ascii_digit()))
    };
    let name = |path: &PathBuf| {
        path.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(is_known)
    };
    let all = inside(folder).into_iter();
    all.filter(name).filter(|path| path.is_file()).collect()
}

/// All of them in `home` as they're written, whether they're there or not.
pub fn folders_by_name(home: &Path) -> Vec<PathBuf> {
    let all = FOLDERS.iter().chain(&MIXED);
    all.map(|folder| home.join(folder)).collect()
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

    /// What stands beside the programs isn't opened with them.
    #[test]
    fn no_sign_in_is_opened_with_the_programs() {
        let all = tempfile::tempdir().unwrap();
        let home = all.path().canonicalize().unwrap();
        let put = |file: &str| {
            let file = home.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "x").unwrap();
            file
        };
        let secrets = [
            ".local/share/uv/credentials/credentials.toml",
            ".local/share/mise/other/x",
            ".cargo/credentials.toml",
            ".nvm/versions/node/v22/etc/npmrc",
            ".local/share/uv/python/cpython-3.12/pip.conf",
            ".asdf/installs/nodejs/20/etc/npmrc",
            "Library/pnpm/auth.ini",
            "Library/pnpm/store/v10/x",
            ".local/bin/deploy-with-my-key",
            ".local/bin/python3.x",
            ".volta/hooks.json",
            ".swiftly/config.json",
        ]
        .map(put);
        let programs = [
            ".local/share/uv/python/cpython-3.13/bin/python3.13",
            ".local/share/uv/tools/ruff/bin/ruff",
            ".local/share/uv/tools/ruff/pyvenv.cfg",
            ".nvm/versions/node/v24/bin/node",
            ".asdf/installs/ruby/3.4/bin/ruby",
            "Library/pnpm/pnpm",
            ".local/bin/uv",
            ".cargo/bin/cargo",
        ]
        .map(put);
        let linked = home.join(".local/bin/python3.13");
        std::os::unix::fs::symlink(&programs[0], &linked).unwrap();
        std::os::unix::fs::symlink(&secrets[0], home.join(".local/bin/node")).unwrap();
        let open = folders(&home);
        let is_open = |file: &PathBuf| open.iter().any(|folder| file.starts_with(folder));
        for secret in &secrets {
            assert!(!is_open(secret), "{secret:?}: {open:?}");
        }
        assert!(!is_open(&home.join(".local/bin/node")));
        for program in programs.iter().chain([&linked]) {
            assert!(is_open(program), "{program:?}: {open:?}");
        }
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
