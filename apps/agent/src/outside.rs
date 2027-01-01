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

/// These find a file by less than its whole name.
const FINDERS: [&str; 6] = ["node", "bun", "deno", "tsx", "ts-node", "nodemon"];
const ENDINGS: [&str; 11] = [
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".mts",
    ".cts",
    ".tsx",
    ".json",
    ".node",
    "/index.js",
    "/index.ts",
];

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
    /// There are more files, or folders it could go into, than [`FILES`].
    is_too_much: bool,
    is_unclear: bool,
}

/// What its person is told of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub inside: Vec<String>,
    pub elsewhere: Vec<String>,
    /// It goes by files that we can't name.
    pub is_unclear: bool,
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
        let in_temp: Vec<_> = raw_words(command).filter_map(in_temp).collect();
        let in_temp = in_temp.iter().flat_map(|name| {
            let others = writes.others.iter();
            others.map(move |place| place.join(name))
        });
        let in_temp: Vec<_> = in_temp.collect();
        // It can go into one of these first.
        let further = words.iter().map(|word| folder.join(word));
        let further = further
            .chain(in_temp.iter().cloned())
            .filter_map(|place| place.canonicalize().ok());
        let further = further.filter(|place| place.is_dir() && may_be_its(place));
        let further: BTreeSet<_> = further.collect();
        let too_many_folders = further.len() > FILES;
        from.extend(further.into_iter().take(FILES));
        let here = words.iter().copied().chain(more);
        let mut all: Vec<_> = here
            .flat_map(|word| from.iter().map(move |from| from.join(word)))
            .collect();
        let elsewhere = GO_BY_ELSEWHERE.iter().filter(|(names, _)| starts(names));
        let elsewhere = elsewhere.flat_map(|(_, files)| files.iter().copied());
        all.extend(
            elsewhere.flat_map(|file| writes.others.iter().map(move |place| place.join(file))),
        );
        all.extend(in_temp);
        let mut is_unclear = is_unclear(command, &programs);
        if starts(&FINDERS) {
            let whole = words.iter().flat_map(|word| {
                let word = word.trim_end_matches('/');
                ENDINGS.map(|ending| format!("{word}{ending}"))
            });
            let whole = whole.flat_map(|name| from.iter().map(move |from| from.join(&name)));
            let whole: Vec<_> = whole.filter(|file| file.is_file()).collect();
            is_unclear |= !whole.is_empty();
            all.extend(whole);
        }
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
            is_too_much: too_many_folders || found.len() > files.len(),
            files,
            is_unclear,
        }
    }

    /// For the question.
    pub fn told(&self) -> Told {
        Told {
            inside: self.names(),
            elsewhere: self.elsewhere(),
            is_unclear: self.is_unclear,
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

    /// Whether it names more than we look at. Nobody would read a question with all of that.
    pub fn is_too_much(&self) -> bool {
        self.is_too_much
    }

    /// Whether all of it is what it was: the same files by the same names, no more and no fewer, each with
    /// the same in it. What can't be read isn't.
    pub fn is_still_so(&self) -> bool {
        self.files.iter().all(|file| file.was.is_some())
            && GoesBy::look(&self.command, &self.writes, self.at.as_deref()) == *self
    }
}

/// The words of `command` with the signs that the shell makes something else of.
fn raw_words(command: &str) -> impl Iterator<Item = &str> {
    let ends = |c: char| c.is_whitespace() || "'\"`;|&()<>=,".contains(c);
    command.split(ends)
}

/// What `word` names in the folder for temporary files, if it begins with the variable for that. It's the one
/// variable that we know.
fn in_temp(word: &str) -> Option<&str> {
    let mut begins = ["$TMPDIR/", "${TMPDIR}/"].into_iter();
    begins.find_map(|begins| word.strip_prefix(begins))
}

/// Whether the shell makes other names of what stands in `command`, or is in a folder by then that we don't
/// follow it to. `programs` are its words without their folders.
fn is_unclear(command: &str, programs: &[String]) -> bool {
    let mut words = raw_words(command).map(|word| in_temp(word).unwrap_or(word));
    let becomes_another = |word: &str| {
        word.starts_with('~')
            || word.contains(['$', '*', '?', '[', '{'])
            // A line that goes on in the next is no name.
            || word.contains('\\') && word != "\\"
    };
    let goes = |name: &str| programs.iter().filter(|program| *program == name).count();
    command.contains('`')
        || words.any(becomes_another)
        || sets_names(command)
        || goes("cd") + goes("pushd") > 1
        || goes("popd") > 0
}

/// Whether `command` could give `TMPDIR` or another name a new meaning. We don't try to tell how: that name
/// may only stand where a path begins with it, and none of the words that set names may be in there.
fn sets_names(command: &str) -> bool {
    let plain: String = command.chars().filter(|c| !"'\"\\".contains(*c)).collect();
    let mut parts = plain.split("TMPDIR").peekable();
    while let Some(before) = parts.next() {
        let Some(after) = parts.peek() else { break };
        let is_a_path = before.ends_with('$') && after.starts_with('/')
            || before.ends_with("${") && after.starts_with("}/");
        // In single quotes it's only a name.
        if !is_a_path || command.contains('\'') {
            return true;
        }
    }
    let words: Vec<_> = raw_words(&plain).collect();
    let sets = ["eval", "export", "declare", "typeset", "read"];
    words.iter().any(|word| sets.contains(word))
        || words.contains(&"printf") && words.iter().any(|word| word.starts_with("-v"))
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

// A shell's line with a Mac's paths in it. No agent runs commands on Windows itself.
#[cfg(unix)]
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
        std::os::unix::fs::symlink("other.sh", &script).unwrap();
        assert!(!asked.is_still_so());
        // One that names none has nothing to change.
        assert!(GoesBy::look("git push", &only(&folder), None).is_still_so());
    }

    /// What's asked about is the whole: by which name, to which file, and that no other goes before it.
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
        for variable in ["$TMPDIR", "${TMPDIR}"] {
            for command in [
                format!("sh {variable}/x/go.sh"),
                format!("sh \"{variable}/x/go.sh\""),
                format!("cd {variable}/x && sh go.sh"),
            ] {
                fs::write(&script, "before").unwrap();
                let asked = GoesBy::look(&command, &writes, None);
                assert_eq!(asked.elsewhere(), in_words(&script), "{command}");
                assert!(!asked.told().is_unclear && asked.is_still_so(), "{command}");
                fs::write(&script, "after").unwrap();
                assert!(!asked.is_still_so(), "{command}");
            }
        }
        for elsewhere in [
            "TMPDIR=cache sh $TMPDIR/x/go.sh",
            "TMPDIR+=/x; sh $TMPDIR/go.sh",
            "export \"TMP\"DIR=x; sh $TMPDIR/go.sh",
            "env TM'PD'IR=x sh go.sh",
            "env TMP\\DIR=x sh go.sh",
            "unset TMPDIR; sh $TMPDIR/x/go.sh",
            "for TMPDIR in x; do sh $TMPDIR/go.sh; done",
            "sh ${TMPDIR:-x}/go.sh",
            "sh $TMPDIR2/go.sh",
            // That's a folder of its own called so.
            "sh '$TMPDIR/x/go.sh'",
            "eval x; sh $TMPDIR/x/go.sh",
            "\"export\" x; sh go.sh",
            "declare x; sh go.sh",
            "typeset x; sh go.sh",
            "echo x | read y; sh go.sh",
            "printf -v x y; sh go.sh",
            "printf -vx y; sh go.sh",
        ] {
            let told = GoesBy::look(elsewhere, &writes, None).told();
            assert!(told.is_unclear, "{elsewhere}");
        }
        assert!(
            !GoesBy::look("printf x; sh go.sh", &writes, None)
                .told()
                .is_unclear
        );
        let goes_in = format!("cd {} && sh go.sh", temp.join("x").display());
        assert_eq!(named(&goes_in), in_words(&script));
        assert!(named(&format!("sh {}", top.join("mine.sh").display())).is_empty());
        let asked = GoesBy::look("cargo publish", &writes, None);
        fs::write(&steers, "y").unwrap();
        assert!(!asked.is_still_so());
    }

    #[test]
    fn more_than_we_look_at_is_too_much() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        for n in 0..=FILES {
            fs::write(folder.join(format!("f{n}")), "").unwrap();
            fs::create_dir(folder.join(format!("d{n}"))).unwrap();
        }
        for kind in ["f", "d"] {
            let names: Vec<_> = (0..=FILES).map(|n| format!("{kind}{n}")).collect();
            let look = |names: &[String]| {
                GoesBy::look(&format!("cat {}", names.join(" ")), &only(&folder), None)
            };
            assert!(look(&names).is_too_much(), "{kind}");
            let fits = look(&names[1..]);
            assert!(!fits.is_too_much() && fits.is_still_so(), "{kind}");
        }
    }

    #[test]
    fn what_it_finds_by_less_than_a_name_is_unclear() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        fs::create_dir_all(folder.join("tools/all")).unwrap();
        for file in ["tools/deploy.js", "tools/go.sh", "tools/all/index.js"] {
            fs::write(folder.join(file), "x").unwrap();
        }
        let told = |command: &str| GoesBy::look(command, &only(&folder), None).told();
        for (command, file) in [
            ("node tools/deploy", "tools/deploy.js"),
            ("node tools/all", "tools/all/index.js"),
            ("node tools/all/", "tools/all/index.js"),
        ] {
            let told = told(command);
            assert!(told.is_unclear && told.inside == [file], "{told:?}");
        }
        for unclear in [
            "sh $X",
            "sh ${X}/go.sh",
            "sh tools/*.sh",
            "sh tools/g?.sh",
            "sh tools/[g]o.sh",
            "sh ~/go.sh",
            "X=~/go.sh",
            "sh tools/{go,no}.sh",
            "sh `which go`",
            "sh tools/g\\o.sh",
            "cd a && cd b && make",
            "pushd a; popd; make",
        ] {
            assert!(told(unclear).is_unclear, "{unclear}");
        }
        for clear in [
            "node tools/deploy.js",
            "sh tools/go.sh",
            "cd tools && sh go.sh",
            "sh \"$TMPDIR/go.sh\"",
            "git push \\\n origin main",
            "git reset HEAD~1",
        ] {
            assert!(!told(clear).is_unclear, "{clear}");
        }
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
