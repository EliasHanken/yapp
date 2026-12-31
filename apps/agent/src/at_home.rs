//! The programs that an agent's commands can't start, since they lie in its person's home folder,
//! which is shut for them.

use std::ffi::OsStr;
use std::path::Path;

/// Those that a project often needs, and that often lie there.
const NAMES: [&str; 25] = [
    "cargo", "rustc", "node", "npm", "npx", "pnpm", "yarn", "bun", "deno", "python3", "pip3", "uv",
    "poetry", "ruby", "bundle", "go", "java", "mvn", "gradle", "php", "composer", "dotnet",
    "swift", "flutter", "dart",
];

/// A line about them for whoever has their `home` here, if there are some on the `path`.
pub fn told(path: Option<&OsStr>, home: &Path) -> Option<String> {
    let there = programs(path?, home);
    (!there.is_empty()).then(|| {
        format!(
            "Its commands won't be able to use these programs, as they lie in your home folder: {}.",
            there.join(", ")
        )
    })
}

/// If there's one elsewhere too, the shell takes that.
fn programs(path: &OsStr, home: &Path) -> Vec<&'static str> {
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
    let is_at_home = |program: &Path| {
        let real = program.canonicalize();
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
    use std::fs;

    use super::*;

    #[test]
    fn those_that_lie_only_at_home_are_named() {
        let all = tempfile::tempdir().unwrap();
        let [home, bin] = ["mira", "bin"].map(|name| all.path().join(name));
        let own = home.join(".cargo/bin");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir(&bin).unwrap();
        let path = std::env::join_paths([&own, &bin]).unwrap();
        assert_eq!(told(Some(&path), &home), None);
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
        assert_eq!(programs(&path, &home), ["cargo", "node"]);
        let told = told(Some(&path), &home).unwrap();
        assert!(told.ends_with("cargo, node."), "{told}");
    }
}
