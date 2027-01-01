//! A command that the AI would like to run outside its sandbox: what its person has to know of it
//! besides its words. **What it starts isn't all in the line.** A script, a build file or a hook of the
//! project goes along, and the agent may have written that. Those files of the project that we can name
//! are told, and have to be the same once the yes comes.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use ring::digest::{Context, SHA256};

use crate::folder::open_plain;

/// By these programs the project's files run that stand beside them, if they're there.
const GO_BY: [(&[&str], &[&str]); 10] = [
    (
        &["npm", "npx", "pnpm", "yarn", "bun", "node"],
        &["package.json", ".npmrc", ".yarnrc.yml"],
    ),
    // By its own settings it goes by more, and those can't be changed from the sandbox.
    (
        &["git", "gh"],
        &[
            "lefthook.yml",
            "lefthook.yaml",
            ".lefthook.yml",
            ".lefthook.yaml",
            ".pre-commit-config.yaml",
            ".gitattributes",
            ".gitmodules",
            ".husky/pre-commit",
            ".husky/commit-msg",
            ".husky/pre-push",
        ],
    ),
    (&["make", "gmake"], &["GNUmakefile", "makefile", "Makefile"]),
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
/// The same in the agent's own folder for what its programs fetch: they go by it outside the sandbox as well,
/// and its commands write there.
const GO_BY_ELSEWHERE: [(&[&str], &[&str]); 2] = [
    (&["cargo"], &["cargo/config.toml", "cargo/config"]),
    (&["npm", "npx", "pnpm", "yarn"], &["npmrc"]),
];
/// So many are looked at, and so much of each.
const FILES: usize = 24;
const BYTES: u64 = 64 << 20;

/// Where the agent can write, by real paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writes {
    pub folder: PathBuf,
    /// Its cache, and folders for what's temporary.
    pub others: Vec<PathBuf>,
}

/// The files that a command goes by and the agent may have written, as they were when its person was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoesBy {
    command: String,
    at: Option<PathBuf>,
    writes: Writes,
    files: Vec<Named>,
    /// How many there were, also past [`FILES`].
    found: usize,
}

/// What its person is told of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub inside: Vec<String>,
    pub elsewhere: Vec<String>,
    pub more: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Named {
    /// As the command finds it. A link there can be turned.
    by: PathBuf,
    real: PathBuf,
    was: Option<Vec<u8>>,
}

impl GoesBy {
    /// As far as `command` names them, with the shell `at` a place in the folder, or somewhere.
    pub fn look(command: &str, writes: &Writes, at: Option<&Path>) -> GoesBy {
        let folder = &writes.folder;
        let ends = |c: char| c.is_whitespace() || "'\"`;|&()<>={}$,\\".contains(c);
        let words: Vec<_> = command
            .split(ends)
            .filter(|word| !word.is_empty())
            .collect();
        let program = |word: &&str| word.rsplit('/').next().unwrap_or_default().to_owned();
        let programs: Vec<_> = words.iter().map(program).collect();
        let starts = |names: &[&str]| {
            let mut names = names.iter();
            names.any(|name| programs.iter().any(|program| program == name))
        };
        let more = GO_BY.iter().filter(|(names, _)| starts(names));
        let more = more.flat_map(|(_, files)| files.iter().copied());
        let may_be_its = |real: &Path| {
            let mut all = writes.others.iter().chain([folder]);
            all.any(|place| real.starts_with(place))
        };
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
                .filter(|place| place.is_dir() && may_be_its(place))
                .take(FILES),
        );
        let here = words.iter().copied().chain(more);
        let mut all: Vec<_> = here
            .flat_map(|word| from.iter().map(move |from| from.join(word)))
            .collect();
        let elsewhere = GO_BY_ELSEWHERE.iter().filter(|(names, _)| starts(names));
        let elsewhere = elsewhere.flat_map(|(_, files)| files.iter().copied());
        // And by the variable that leads there.
        let elsewhere =
            elsewhere.chain(words.iter().filter_map(|word| word.strip_prefix("TMPDIR/")));
        all.extend(
            elsewhere.flat_map(|file| writes.others.iter().map(move |place| place.join(file))),
        );
        let (mut files, mut found) = (Vec::<Named>::new(), BTreeSet::new());
        for by in all {
            let Some(real) = by.canonicalize().ok().filter(|real| may_be_its(real)) else {
                continue;
            };
            if real.is_file() && found.insert(real.clone()) && files.len() < FILES {
                let was = whats_in(&real);
                files.push(Named { by, real, was });
            }
        }
        GoesBy {
            command: command.to_owned(),
            at: at.map(Path::to_owned),
            writes: writes.clone(),
            files,
            found: found.len(),
        }
    }

    /// For the question.
    pub fn told(&self) -> Told {
        Told {
            inside: self.names(),
            elsewhere: self.elsewhere(),
            more: self.more(),
        }
    }

    /// Those of the project, by their names in it.
    fn names(&self) -> Vec<String> {
        let files = self.files.iter();
        let inside = files.filter_map(|file| file.real.strip_prefix(&self.writes.folder).ok());
        inside.map(|file| file.display().to_string()).collect()
    }

    /// The others, which lie elsewhere and where the agent can write too.
    fn elsewhere(&self) -> Vec<String> {
        let files = self.files.iter().map(|file| &file.real);
        let others = files.filter(|file| !file.starts_with(&self.writes.folder));
        others.map(|file| file.display().to_string()).collect()
    }

    /// How many more there are than we look at.
    fn more(&self) -> usize {
        self.found - self.files.len()
    }

    /// Whether all of it is what it was: the same files by the same names, no more and no fewer, each with
    /// the same in it. What can't be read isn't.
    pub fn is_still_so(&self) -> bool {
        self.files.iter().all(|file| file.was.is_some())
            && GoesBy::look(&self.command, &self.writes, self.at.as_deref()) == *self
    }
}

/// A mark of all that's in `file`. Nothing if it can't be read, or there's too much.
fn whats_in(file: &Path) -> Option<Vec<u8>> {
    let mut file = open_plain(file)?.take(BYTES + 1);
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
    let within = ["$(", "<(", ">("].iter();
    command.trim().contains(['\n', ';', '|', '&', '`'])
        || within.into_iter().any(|one| command.contains(one))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn only(folder: &Path) -> Writes {
        Writes {
            folder: folder.to_owned(),
            others: Vec::new(),
        }
    }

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
            GoesBy::look(command, &only(&folder), Some(&folder.join(at))).names()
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
            GoesBy::look("sh go.sh", &only(&folder), None)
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
        assert!(GoesBy::look("git push", &only(&folder), None).is_still_so());
    }

    /// What's asked about is the whole: by which name, to which file, and that no other goes before it.
    #[cfg(unix)]
    #[test]
    fn a_link_that_turned_or_a_file_that_came_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        for file in ["one.sh", "two.sh", "Makefile"] {
            fs::write(folder.join(file), "echo same").unwrap();
        }
        let link = folder.join("go.sh");
        std::os::unix::fs::symlink("one.sh", &link).unwrap();
        let asked = GoesBy::look("sh go.sh", &only(&folder), None);
        assert!(asked.is_still_so());
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("two.sh", &link).unwrap();
        assert!(!asked.is_still_so());

        let asked = GoesBy::look("make deploy", &only(&folder), None);
        assert!(asked.is_still_so());
        fs::write(folder.join("GNUmakefile"), "deploy:").unwrap();
        assert!(!asked.is_still_so());
        // A script by the name of a word, too.
        let asked = GoesBy::look("sh release", &only(&folder), None);
        fs::write(folder.join("release"), "").unwrap();
        assert!(!asked.is_still_so());
    }

    /// The agent's commands write in there without a question.
    #[test]
    fn files_elsewhere_that_it_can_write_are_named_too() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (folder, cache, temp) = (top.join("shop"), top.join("cache"), top.join("temp"));
        for place in [&folder, &cache.join("cargo"), &temp.join("x")] {
            fs::create_dir_all(place).unwrap();
        }
        let writes = Writes {
            folder,
            others: vec![cache.clone(), temp.clone()],
        };
        let (steers, script) = (cache.join("cargo/config.toml"), temp.join("x/go.sh"));
        for file in [&steers, &script, &cache.join("npmrc"), &top.join("mine.sh")] {
            fs::write(file, "x").unwrap();
        }
        let named = |command: &str| GoesBy::look(command, &writes, None).elsewhere();
        let in_words = |file: &Path| vec![file.display().to_string()];
        assert_eq!(named("cargo publish"), in_words(&steers));
        assert_eq!(named("npm publish"), in_words(&cache.join("npmrc")));
        assert_eq!(
            named(&format!("sh {}", script.display())),
            in_words(&script)
        );
        assert_eq!(named("sh \"$TMPDIR/x/go.sh\""), in_words(&script));
        let goes_in = format!("cd {} && sh go.sh", temp.join("x").display());
        assert_eq!(named(&goes_in), in_words(&script));
        assert!(named(&format!("sh {}", top.join("mine.sh").display())).is_empty());
        let asked = GoesBy::look("cargo publish", &writes, None);
        fs::write(&steers, "y").unwrap();
        assert!(!asked.is_still_so());
    }

    #[test]
    fn more_files_than_we_look_at_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let all: Vec<_> = (0..FILES + 3).map(|n| format!("f{n}")).collect();
        for file in &all {
            fs::write(folder.join(file), "").unwrap();
        }
        let asked = GoesBy::look(&format!("cat {}", all.join(" ")), &only(&folder), None);
        assert_eq!((asked.names().len(), asked.more()), (FILES, 3));
        assert!(asked.is_still_so());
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
            "diff <(b) c",
            "a > >(b)",
        ] {
            assert!(is_several(several), "{several}");
        }
        assert!(!is_several("git push origin main\n"));
    }
}
