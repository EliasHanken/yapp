//! A command that the AI would like to run outside its sandbox: what its person has to know of it
//! besides its words. **What it starts isn't all in the line.** A script, a build file or a hook of the
//! project goes along, and the agent may have written that. Those files of the project that we can name
//! are told, and have to be the same once the yes comes.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use ring::digest::{Context, SHA256};

/// By these programs the project's files run that stand beside them, if they're there.
const GO_BY: [(&[&str], &[&str]); 9] = [
    (
        &["npm", "npx", "pnpm", "yarn", "bun", "node"],
        &["package.json", ".npmrc", ".yarnrc.yml"],
    ),
    (&["make", "gmake"], &["Makefile", "makefile", "GNUmakefile"]),
    (
        &["cargo"],
        &[
            "Cargo.toml",
            "build.rs",
            ".cargo/config.toml",
            "rust-toolchain.toml",
        ],
    ),
    (
        &["swift", "xcodebuild", "xcrun", "pod", "fastlane"],
        &[
            "Package.swift",
            "Podfile",
            "fastlane/Fastfile",
            "project.yml",
        ],
    ),
    (&["direnv"], &[".envrc"]),
    (&["just"], &["justfile", "Justfile"]),
    (
        &["docker", "docker-compose"],
        &[
            "Dockerfile",
            "compose.yaml",
            "compose.yml",
            "docker-compose.yml",
        ],
    ),
    (
        &["gradle", "gradlew"],
        &["build.gradle", "build.gradle.kts", "gradlew"],
    ),
    (
        &["python", "python3", "pip", "uv"],
        &["setup.py", "pyproject.toml"],
    ),
];
/// So many are looked at, and so much of each.
const FILES: usize = 24;
const BYTES: u64 = 64 << 20;

/// The project's files that a command goes by, as they were when its person was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoesBy {
    folder: PathBuf,
    /// By its name in the folder, with what was in it.
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl GoesBy {
    /// As far as `command` names them, with the shell `at` a place in `folder`, or somewhere.
    pub fn look(command: &str, folder: &Path, at: Option<&Path>) -> GoesBy {
        let ends = |c: char| c.is_whitespace() || "'\"`;|&()<>={}$,\\".contains(c);
        let words: Vec<_> = command
            .split(ends)
            .filter(|word| !word.is_empty())
            .collect();
        let program = |word: &&str| word.rsplit('/').next().unwrap_or_default().to_owned();
        let programs: Vec<_> = words.iter().map(program).collect();
        let goes_by = GO_BY.iter().filter(|(names, _)| {
            let mut names = names.iter();
            names.any(|name| programs.iter().any(|program| program == name))
        });
        let more = goes_by.flat_map(|(_, files)| files.iter().copied());
        let mut from: Vec<_> = [at, Some(folder)]
            .into_iter()
            .flatten()
            .map(Path::to_owned)
            .collect();
        // It can go into one of these first.
        let further = words
            .iter()
            .filter_map(|word| folder.join(word).canonicalize().ok());
        from.extend(
            further
                .filter(|place| place.is_dir() && place.starts_with(folder))
                .take(FILES),
        );
        let mut files = Vec::new();
        for word in words.iter().copied().chain(more) {
            for from in &from {
                let Ok(file) = from.join(word).canonicalize() else {
                    continue;
                };
                let Ok(named) = file.strip_prefix(folder) else {
                    continue;
                };
                let is_new = !files.iter().any(|(there, _)| there == named);
                if file.is_file() && is_new && files.len() < FILES {
                    files.push((named.to_owned(), whats_in(&file)));
                }
            }
        }
        GoesBy {
            folder: folder.to_owned(),
            files,
        }
    }

    pub fn names(&self) -> Vec<String> {
        let names = self.files.iter();
        names.map(|(file, _)| file.display().to_string()).collect()
    }

    /// Whether each still is what it was. What can't be read isn't.
    pub fn is_still_so(&self) -> bool {
        let mut files = self.files.iter();
        files.all(|(file, was)| {
            let file = self.folder.join(file);
            // A link could lead elsewhere by now.
            let is_there = file.canonicalize().is_ok_and(|real| real == file);
            is_there && was.is_some() && whats_in(&file) == *was
        })
    }
}

/// A mark of all that's in `file`. Nothing if it can't be read, or there's too much.
fn whats_in(file: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(file).ok()?.take(BYTES + 1);
    let (mut all, mut read) = (Context::new(&SHA256), 0);
    let mut some = vec![0; 64 << 10];
    loop {
        match file.read(&mut some).ok()? {
            0 => break,
            n => {
                all.update(some.get(..n)?);
                read += n as u64;
            }
        }
    }
    (read <= BYTES).then(|| all.finish().as_ref().to_vec())
}

/// Whether `command` names this program or the folder with the agents' tokens and settings, which is
/// called like it. **A brake and no wall:** outside the sandbox a script reaches both all the same.
pub fn touches_ours(command: &str) -> bool {
    let plain: String = command.chars().filter(|c| !"'\"\\".contains(*c)).collect();
    plain.to_ascii_lowercase().contains("yapp-agent")
}

/// Whether it could be more than one command.
pub fn is_several(command: &str) -> bool {
    command.trim().contains(['\n', ';', '|', '&', '`']) || command.contains("$(")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_projects_files_that_it_goes_by_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("shop");
        fs::create_dir_all(folder.join("tools")).unwrap();
        fs::write(dir.path().join("elsewhere.sh"), "x").unwrap();
        for file in ["package.json", "tools/go.sh", "notes.txt"] {
            fs::write(folder.join(file), "before").unwrap();
        }
        let names = |command: &str, at: &str| {
            GoesBy::look(command, &folder, Some(&folder.join(at))).names()
        };
        assert_eq!(names("npm run deploy", ""), ["package.json"]);
        assert_eq!(names("cd tools && sh './go.sh'", ""), ["tools/go.sh"]);
        assert_eq!(names("sh './go.sh'", "tools"), ["tools/go.sh"]);
        assert_eq!(
            names("X=1 tools/go.sh>notes.txt", "tools"),
            ["tools/go.sh", "notes.txt"]
        );
        assert_eq!(names("sh ../elsewhere.sh", ""), Vec::<String>::new());
        assert_eq!(names("open -a Simulator", ""), Vec::<String>::new());
    }

    /// Between the question and the yes.
    #[test]
    fn a_file_that_changed_since_the_question_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let script = folder.join("go.sh");
        let look = || {
            fs::write(&script, "echo one").unwrap();
            GoesBy::look("sh go.sh", &folder, None)
        };
        let asked = look();
        assert!(asked.is_still_so());
        // As long as before, with the time it had, too.
        fs::write(&script, "echo two").unwrap();
        assert!(!asked.is_still_so());
        let asked = look();
        fs::remove_file(&script).unwrap();
        assert!(!asked.is_still_so());
        let asked = look();
        fs::rename(&script, folder.join("other.sh")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("other.sh", &script).unwrap();
            assert!(!asked.is_still_so());
        }
        // One that names none has nothing to change.
        assert!(GoesBy::look("git push", &folder, None).is_still_so());
    }

    #[test]
    fn our_own_program_and_its_folder_are_known() {
        for ours in [
            "yapp-agent level atlas --builder",
            "cat ~/Library/Application\\ Support/yapp-agent/atlas-bot/agent.toml",
            "cat \"$HOME/Library/Application Support/YAPP-Agent\"/x",
            "y'app-ag'ent level",
        ] {
            assert!(touches_ours(ours), "{ours}");
        }
        assert!(!touches_ours("gh pr create") && !touches_ours("yapp-cli channels"));
    }

    #[test]
    fn more_than_one_command_is_told() {
        for several in [
            "a; b",
            "a && b",
            "a | b",
            "a\nb",
            "echo $(b)",
            "echo `b`",
            "a & b",
        ] {
            assert!(is_several(several), "{several}");
        }
        assert!(!is_several("git push origin main\n"));
    }
}
