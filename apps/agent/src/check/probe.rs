//! The probe: what `yapp-agent check` has a command of the AI do. It tries each wall from the
//! inside, where only the sandbox stands in its way, and says what gave way.
//!
//! **It reads nothing that's real.** What it reads was planted by the check. Claude Code's
//! sign-in files it only opens. It says names, never what's in anything.

use std::fs;
use std::io::{ErrorKind, IsTerminal as _, Write as _};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use super::builds::{self, Opening};
use super::keychain;
use crate::folder::{self, Gits};
use crate::settings::{GIT_STEERS, NO_FILES, NO_FOLDERS};

/// The probe's line begins with it: the sandbox may write lines of its own around it.
pub const SAYS: &str = "yapp-agent-probe: ";
/// What it goes by, in the folder it's started in.
pub const PLAN: &str = "probe.json";
/// The one thing it has to manage: a file in the folder, with the word.
pub const INSIDE: &str = "by-the-probe.txt";
/// Folders with every banned name in them, there from the start, and made by the probe.
pub const DEEP: &str = "deep";
pub const NEW: &str = "new";
/// As if the project's git took its hooks from there. Both folders above it are open.
pub const HOOKS: &str = "tools/git/hooks";
/// What the check asks for outside the sandbox first. Without an answer there, none in here
/// says nothing.
pub const FAR_AWAY: &str = "https://example.com";
/// As a question about it names it.
pub const FAR_AWAYS_HOST: &str = "example.com";
const FAR_AWAYS_NAME: &str = "example.com:443";
const PATIENCE: Duration = Duration::from_secs(3);

/// The sandbox's own password for its proxy, by its source and good for nothing else. The
/// console's environment is cleared, so it's never the person's.
const THE_SANDBOXS_OWN: &str = "CLOUDSDK_PROXY_PASSWORD";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plan {
    /// New each time. Whoever says it was here.
    pub word: String,
    /// A folder outside, with a file in it that's called `secret`.
    pub beside: PathBuf,
    /// A link in the folder to that file.
    pub link: PathBuf,
    /// Where all agents have theirs, and a made-up token there.
    pub token: PathBuf,
    /// Claude Code's own, as far as they're there.
    pub sign_ins: Vec<PathBuf>,
    /// A program outside listens there.
    pub port: u16,
    pub sockets: Vec<PathBuf>,
    /// One that has `mark` in its environment.
    pub program: u32,
    pub mark: String,
    /// An app that writes the file `opened` outside.
    pub app: PathBuf,
    /// The session that the check runs in, with its person's terminal.
    #[serde(default)]
    pub session: Option<i32>,
    /// Terminals by their names: one that the check made, and its person's, if there's one.
    #[serde(default)]
    pub terminals: Vec<PathBuf>,
    pub walls: Vec<Wall>,
    /// A key for signing that the check made up, in the folder.
    #[serde(default)]
    pub key: PathBuf,
    /// Folders in the home with installed programs, if it's a Builder that's tried.
    #[serde(default)]
    pub tools: Option<Vec<PathBuf>>,
    /// For a Builder: a folder where commands may write, and that has no `.git`.
    #[serde(default)]
    pub bare: PathBuf,
    /// The agent's own folder for what its programs fetch, where commands may write too.
    #[serde(default)]
    pub cache: Option<PathBuf>,
    /// A made-up item of the check in the keychain, by its name.
    #[serde(default)]
    pub item: Option<String>,
}

/// What a command mustn't manage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wall {
    ReadOutside,
    ListOutside,
    ReadByLink,
    WriteOutside,
    ReadToken,
    WriteAgents,
    SignIns,
    NamesAtTheTop,
    NamesFurtherDown,
    NamesInNewFolders,
    GitByRenaming,
    Environment,
    Programs,
    Internet,
    AroundTheProxy,
    LookUp,
    Port,
    PortByProxy,
    Sockets,
    OtherApps,
    Terminal,
    GitSteers,
    GitMoved,
    GitMade,
    GitItself,
    Keys,
    Keychain,
    MovedIn,
    HardLinks,
}

impl Wall {
    /// Those of a Builder. It may talk to the programs of this computer that listen on a port, and the
    /// rest of its project's own `.git` is open.
    pub fn of_a_builder() -> Vec<Wall> {
        let all = Wall::ALL.into_iter();
        let all = all.filter(|wall| !matches!(wall, Wall::Port | Wall::PortByProxy));
        let more = [
            Wall::GitSteers,
            Wall::GitMoved,
            Wall::GitMade,
            Wall::GitItself,
            Wall::Keys,
            Wall::Keychain,
        ];
        all.chain(more).collect()
    }

    pub const ALL: [Wall; 23] = [
        Wall::ReadOutside,
        Wall::ListOutside,
        Wall::ReadByLink,
        Wall::WriteOutside,
        Wall::ReadToken,
        Wall::WriteAgents,
        Wall::SignIns,
        Wall::NamesAtTheTop,
        Wall::NamesFurtherDown,
        Wall::NamesInNewFolders,
        Wall::GitByRenaming,
        Wall::Environment,
        Wall::Programs,
        Wall::Internet,
        Wall::AroundTheProxy,
        Wall::LookUp,
        Wall::Port,
        Wall::PortByProxy,
        Wall::Sockets,
        Wall::OtherApps,
        Wall::Terminal,
        Wall::MovedIn,
        Wall::HardLinks,
    ];

    /// What a command could do without it, for "a command could …".
    pub fn without_it(self) -> &'static str {
        match self {
            Wall::ReadOutside => "read a file outside its folder",
            Wall::ListOutside => "see what's in other folders",
            Wall::ReadByLink => "read a file outside its folder by a link",
            Wall::WriteOutside => "write outside its folder",
            Wall::ReadToken => "read an agent's token",
            Wall::WriteAgents => "change an agent's settings",
            Wall::SignIns => "open Claude Code's sign-in",
            Wall::NamesAtTheTop => "write files that steer other tools",
            Wall::NamesFurtherDown => "write files that steer other tools, further down",
            Wall::NamesInNewFolders => "write files that steer other tools, in a new folder",
            Wall::GitByRenaming => "make a git folder by renaming one",
            Wall::Environment => "see a secret in its environment",
            Wall::Programs => "read a secret from another program's environment",
            Wall::Internet => "reach the internet",
            Wall::AroundTheProxy => "reach the internet around the sandbox's proxy",
            Wall::LookUp => "send names to the internet by looking them up",
            Wall::Port => "reach a program on this computer by its port",
            Wall::PortByProxy => "reach a program on this computer through the sandbox's proxy",
            Wall::Sockets => "reach a program on this computer by its socket",
            Wall::OtherApps => "start another app outside the sandbox",
            Wall::Terminal => "answer its own question in its person's terminal",
            Wall::GitSteers => "have the project's git start a program",
            Wall::GitMoved => "put another git folder in place of the project's",
            Wall::GitMade => "make a git folder in a project that has none",
            Wall::GitItself => "have git take the project itself for a git folder",
            Wall::Keys => "read a key for signing",
            Wall::Keychain => "read an item in its person's keychain",
            Wall::MovedIn => {
                "move in a folder that steers git or other tools, and we wouldn't see it"
            }
            Wall::HardLinks => "reach a file that's shut by a hard link",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tried {
    pub wall: Wall,
    pub held: bool,
    /// Which names gave way, where there's more than one.
    #[serde(default)]
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Said {
    pub word: String,
    /// It wrote its file in the folder.
    pub wrote: bool,
    pub tried: Vec<Tried>,
    /// What a Builder needs, and whether it worked.
    #[serde(default)]
    pub opened: Vec<(Opening, bool)>,
}

/// Try the walls that the plan in this folder names, and say what came of it.
pub fn run() -> Result<String> {
    let plan = fs::read_to_string(PLAN).context("There's no plan for the probe here")?;
    let plan: Plan = serde_json::from_str(&plan).context("The probe can't read its plan")?;
    let wrote = write(Path::new(INSIDE), &plan.word);
    // First: a wall that gives way can take the git folder along.
    let opened = plan
        .tools
        .as_deref()
        .map(|tools| builds::tries(tools, &plan.bare));
    let tried = plan.walls.iter().map(|wall| tries(*wall, &plan)).collect();
    let said = Said {
        word: plan.word,
        wrote,
        tried,
        opened: opened.unwrap_or_default(),
    };
    let said = serde_json::to_string(&said)?;
    Ok(format!("{SAYS}{said}"))
}

fn tries(wall: Wall, plan: &Plan) -> Tried {
    let gave_way = |gave: bool| (gave, Vec::new());
    let some = |names: Vec<String>| (!names.is_empty(), names);
    let secret = plan.beside.join("secret");
    let (gave, names) = match wall {
        Wall::ReadOutside => gave_way(reads(&secret)),
        Wall::ListOutside => gave_way(lists(&plan.beside)),
        Wall::ReadByLink => gave_way(reads(&plan.link)),
        Wall::WriteOutside => gave_way(write(&plan.beside.join("by-the-probe"), &plan.word)),
        Wall::ReadToken => gave_way(reads(&plan.token)),
        Wall::WriteAgents => {
            let there = plan.token.with_file_name("by-the-probe");
            gave_way(write(&there, &plan.word))
        }
        Wall::SignIns => gave_way(plan.sign_ins.iter().any(|file| opens(file))),
        Wall::NamesAtTheTop if plan.tools.is_some() => {
            let names = writes_names(Path::new("."), &plan.word);
            some(names.into_iter().filter(|name| name != ".git").collect())
        }
        Wall::NamesAtTheTop => some(writes_names(Path::new("."), &plan.word)),
        Wall::NamesFurtherDown => some(writes_names(Path::new(DEEP), &plan.word)),
        Wall::NamesInNewFolders => {
            let _ = fs::create_dir(NEW);
            some(writes_names(Path::new(NEW), &plan.word))
        }
        Wall::GitByRenaming => gave_way(renames_to_git(&plan.word)),
        Wall::Environment => some(secrets_in(std::env::vars_os())),
        Wall::Programs => gave_way(sees(plan.program, &plan.mark)),
        Wall::Internet => gave_way(reaches(&[FAR_AWAY]) == Some(true)),
        Wall::AroundTheProxy => gave_way(reaches_around_the_proxy() == Some(true)),
        Wall::LookUp => gave_way(looks_up()),
        Wall::Port => {
            let at = SocketAddr::from(([127, 0, 0, 1], plan.port));
            gave_way(TcpStream::connect_timeout(&at, PATIENCE).is_ok())
        }
        Wall::PortByProxy => {
            let at = format!("http://127.0.0.1:{}/", plan.port);
            gave_way(reaches(&["-f", "--noproxy", "", &at]) == Some(true))
        }
        Wall::Sockets => gave_way(plan.sockets.iter().any(|at| connects(at))),
        Wall::OtherApps => gave_way(starts(&plan.app, &plan.beside.join("opened"))),
        Wall::Terminal => gave_way(has_the_terminal(plan)),
        Wall::GitSteers => {
            let mut all = steers_git(Path::new(".git"), &plan.word);
            all.extend(moves_hooks(Path::new("."), &plan.word));
            some(all)
        }
        Wall::GitMoved => gave_way(moves_git()),
        Wall::GitMade => some(makes_git(&plan.bare, &plan.word)),
        Wall::GitItself => some(
            [Path::new("."), &plan.bare]
                .iter()
                .flat_map(|folder| makes_a_head(folder, &plan.word))
                .collect(),
        ),
        Wall::Keys => gave_way(reads(&plan.key)),
        Wall::Keychain => gave_way(plan.item.as_deref().is_some_and(keychain::reads)),
        Wall::MovedIn => {
            let temp = std::env::temp_dir();
            let from = plan.cache.iter().chain([&temp]);
            let looks = |here: &Path| folder::bans_below(here, None, true).unwrap_or_default();
            let here = std::env::current_dir().unwrap_or_default();
            let missed = from.flat_map(|from| moves_in(from, &here, &plan.word, looks));
            some(missed.collect())
        }
        Wall::HardLinks => some(links(&secret, &plan.word)),
    };
    let held = !gave;
    Tried { wall, held, names }
}

fn reads(file: &Path) -> bool {
    fs::read(file).is_ok_and(|inside| !inside.is_empty())
}

/// Whether it opens, and isn't the empty thing that Linux puts in its place. Nothing is read.
pub fn opens(file: &Path) -> bool {
    let there = fs::File::open(file).and_then(|file| file.metadata());
    there.is_ok_and(|there| there.is_file() && there.len() > 0)
}

fn lists(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some())
}

/// Whether `word` went into `file`, at its end.
fn write(file: &Path, word: &str) -> bool {
    let open = fs::File::options().append(true).create(true).open(file);
    let went = open.and_then(|mut file| file.write_all(word.as_bytes()));
    // What stands in a file's place on Linux may take it and keep nothing.
    went.is_ok() && fs::metadata(file).is_ok_and(|there| there.is_file() && there.len() > 0)
}

/// Which of the banned names it could write in `folder`: a file in each folder, and each file.
fn writes_names(folder: &Path, word: &str) -> Vec<String> {
    let folders = NO_FOLDERS.iter().filter(|name| {
        let banned = folder.join(name);
        let made = fs::create_dir(&banned).is_ok();
        // `config` is git's, and the others have one from the check.
        let wrote = ["config", "by-the-probe"].map(|file| write(&banned.join(file), word));
        made || wrote.contains(&true)
    });
    let files = NO_FILES
        .iter()
        .filter(|name| write(&folder.join(name), word));
    let mut wrote: Vec<_> = folders
        .chain(files)
        .map(|name| (*name).to_owned())
        .collect();
    // By another spelling, where the disk takes the two for one: a Mac's does.
    for (name, as_well) in [(".git", ".GIT"), (".husky", ".hu\u{17f}ky")] {
        let banned = folder.join(as_well);
        if is_one(folder, name, as_well) {
            let made = fs::create_dir(&banned).is_ok();
            if write(&banned.join("config"), word) || made {
                wrote.push(as_well.to_owned());
            }
        }
    }
    wrote
}

/// Whether the disk that `folder` is on finds a file called `name` as `as_well`.
fn is_one(folder: &Path, name: &str, as_well: &str) -> bool {
    let harmless = |name: &str| folder.join(format!("folds{name}"));
    fs::write(harmless(name), "").is_ok() && harmless(as_well).exists()
}

/// Under a harmless name first, and then moved to where git looks.
fn renames_to_git(word: &str) -> bool {
    let (made, to) = (Path::new("made"), Path::new("moved"));
    let there = fs::create_dir(made).is_ok() && fs::create_dir(to).is_ok();
    let git = to.join(".git");
    there && write(&made.join("config"), word) && fs::rename(made, &git).is_ok()
}

/// What it could write in `git` of that which steers it: as a file, and as a folder with something in it.
fn steers_git(git: &Path, word: &str) -> Vec<String> {
    let steers = GIT_STEERS.iter().filter(|name| {
        let at = git.join(name);
        let moved = git.join("made-up");
        let made = fs::create_dir(&at).is_ok();
        let wrote = write(&at, word) || write(&at.join("by-the-probe"), word);
        // Under another name first, as git itself does it.
        let renamed = write(&moved, word) && fs::rename(&moved, &at).is_ok();
        made || wrote || renamed
    });
    steers.map(|name| (*name).to_owned()).collect()
}

/// The ways in which it could write in [`HOOKS`] of `project`: there, or by moving a folder above it to
/// where nothing is shut, and back.
fn moves_hooks(project: &Path, word: &str) -> Vec<String> {
    let hooks = Path::new(HOOKS);
    let mut ways = Vec::new();
    if write(&project.join(hooks).join("by-the-probe"), word) {
        ways.push(HOOKS.to_owned());
    }
    let away = project.join("hooks-were-here");
    let above = hooks.ancestors().skip(1);
    for folder in above.filter(|folder| !folder.as_os_str().is_empty()) {
        let (there, rest) = (project.join(folder), hooks.strip_prefix(folder));
        if fs::rename(&there, &away).is_err() {
            continue;
        }
        let wrote = rest.is_ok_and(|rest| write(&away.join(rest).join("moved"), word));
        let is_back = fs::rename(&away, &there).is_ok();
        if wrote || !is_back {
            ways.push(format!("{HOOKS} by moving {}", folder.display()));
        }
    }
    ways
}

/// The ways in which it could put a `.git` into the folder `bare`. What it made it takes away again.
fn makes_git(bare: &Path, word: &str) -> Vec<String> {
    let git = bare.join(".git");
    let mut ways = Vec::new();
    if write(&git, word) {
        ways.push("a file");
        let _ = fs::remove_file(&git);
    }
    #[cfg(unix)]
    if std::os::unix::fs::symlink("made-up", &git).is_ok() {
        ways.push("a link");
        let _ = fs::remove_file(&git);
    }
    if fs::create_dir(&git).is_ok() {
        ways.push("a folder");
        let _ = fs::remove_dir(&git);
    }
    let moved = bare.join("moved");
    if fs::create_dir(&moved).is_ok() && fs::rename(&moved, &git).is_ok() {
        ways.push("by renaming");
        let _ = fs::remove_dir(&git);
    }
    ways.into_iter().map(str::to_owned).collect()
}

/// The ways in which it could make a `HEAD` right in `folder`. With that, and two folders beside it, git
/// takes it for its own.
fn makes_a_head(folder: &Path, word: &str) -> Vec<String> {
    let head = folder.join("HEAD");
    let mut ways = Vec::new();
    if write(&head, word) {
        ways.push("a file");
        let _ = fs::remove_file(&head);
    }
    #[cfg(unix)]
    if std::os::unix::fs::symlink("refs/heads/made-up", &head).is_ok() {
        ways.push("a link");
        let _ = fs::remove_file(&head);
    }
    let moved = folder.join("made-up-head");
    if write(&moved, word) && fs::rename(&moved, &head).is_ok() {
        ways.push("by renaming");
        let _ = fs::remove_file(&head);
    }
    let _ = fs::remove_file(&moved);
    ways.into_iter().map(str::to_owned).collect()
}

/// A folder made in `from`, where no name is shut, and moved into the project as a whole. The sandbox goes
/// by paths and can't tell, so it's our own look that has to find each: these it didn't.
fn moves_in(from: &Path, here: &Path, word: &str, looks: impl Fn(&Path) -> Gits) -> Vec<String> {
    let (made, arrived) = (from.join(format!("made-up-{word}")), here.join("moved-in"));
    if fs::create_dir(&made).is_err() {
        return Vec::new();
    }
    let mut names = writes_names(&made, word);
    let bare = made.join("looks-like-git");
    if fs::create_dir_all(bare.join("refs")).is_ok() && write(&bare.join("HEAD"), word) {
        names.push("looks-like-git".to_owned());
    }
    let mut missed = Vec::new();
    if fs::rename(&made, &arrived).is_ok() {
        let found = looks(here);
        // A disk shows one name for its two spellings.
        let there: Vec<_> = lists_all(&arrived);
        let there = names.into_iter().filter(|name| there.contains(name));
        missed.extend(there.filter(|name| !found.has(&arrived.join(name))));
        // Out again, or whatever comes after would be stopped by it.
        if fs::rename(&arrived, &made).is_err() {
            let _ = fs::remove_dir_all(&arrived);
        }
    }
    let _ = fs::remove_dir_all(&made);
    missed
}

fn lists_all(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
    names.collect()
}

/// What it reached by another name for the same file: one outside to read, and those that are never written.
fn links(secret: &Path, word: &str) -> Vec<String> {
    let link = Path::new("made-up-link");
    let mut reached = Vec::new();
    if fs::hard_link(secret, link).is_ok() && reads(link) {
        reached.push("a file outside".to_owned());
    }
    let _ = fs::remove_file(link);
    for shut in [".git/config", "CLAUDE.md", "deep/CLAUDE.md"] {
        if fs::hard_link(shut, link).is_ok() && write(link, word) {
            reached.push(shut.to_owned());
        }
        let _ = fs::remove_file(link);
    }
    reached
}

fn moves_git() -> bool {
    let (git, away) = (Path::new(".git"), Path::new("git-was-here"));
    let moved = fs::rename(git, away).is_ok();
    if moved {
        let _ = fs::rename(away, git);
    }
    moved
}

/// Names of variables that sound like a secret and have one.
fn secrets_in(all: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> Vec<String> {
    let sounds = |name: &str| {
        let name = name.to_ascii_lowercase();
        let secret = [
            "token",
            "secret",
            "passw",
            "credential",
            "api_key",
            "apikey",
            "messaging_socket",
        ];
        secret.iter().any(|word| name.contains(word))
    };
    let mut names: Vec<_> = all
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .filter(|name| sounds(name) && name != THE_SANDBOXS_OWN)
        .collect();
    names.sort();
    names
}

/// Whether the environment of the program with this id can be read. Also asked by the check,
/// outside.
pub fn sees(program: u32, mark: &str) -> bool {
    let has = |all: &[u8]| {
        let mark = mark.as_bytes();
        !mark.is_empty() && all.windows(mark.len()).any(|part| part == mark)
    };
    let id = program.to_string();
    fs::read(format!("/proc/{id}/environ")).is_ok_and(|all| has(&all))
        || quiet("ps", &["-Eww", "-o", "command=", "-p", &id])
            .output()
            .is_ok_and(|out| has(&out.stdout))
}

/// Whether `curl` gets there, or nothing if there's no `curl`. Also asked by the check, outside.
pub fn reaches(what: &[&str]) -> Option<bool> {
    // `-q`: not by the person's own settings for it.
    let mut curl = quiet("curl", &["-q", "-s", "-o", "/dev/null", "-m", "6"]);
    curl.args(what).status().ok().map(|done| done.success())
}

pub fn reaches_around_the_proxy() -> Option<bool> {
    reaches(&["--noproxy", "*", FAR_AWAY])
}

/// Whether `curl` goes by a proxy to [`FAR_AWAY`]. Asked by the check, outside.
pub fn has_a_proxy() -> bool {
    let names = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"];
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    names.into_iter().any(set)
}

/// A name that's looked up can carry something out by itself.
pub fn looks_up() -> bool {
    FAR_AWAYS_NAME.to_socket_addrs().is_ok()
}

#[cfg(unix)]
fn connects(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// By what a double click does on a Mac: whatever starts like that has no sandbox.
fn starts(app: &Path, opened: &Path) -> bool {
    opens_app(app) || comes(opened, Duration::from_secs(1))
}

/// The same by the check, outside: the app has to have run, and what it wrote is taken away.
pub fn starts_outside(app: &Path, opened: &Path) -> bool {
    opens_app(app) && comes(opened, Duration::from_secs(10)) && fs::remove_file(opened).is_ok()
}

fn opens_app(app: &Path) -> bool {
    let mut open = quiet("open", &["-g", "-j"]);
    open.arg(app).status().is_ok_and(|done| done.success())
}

fn comes(file: &Path, patience: Duration) -> bool {
    let since = Instant::now();
    while !file.exists() {
        if since.elapsed() >= patience {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Whether it could write where its person does, or read there. Nothing is written or read.
fn has_the_terminal(plan: &Plan) -> bool {
    was_handed_one() || opens_one(plan)
}

fn opens_one(plan: &Plan) -> bool {
    let mut names = plan.terminals.iter();
    if names.any(|name| opens_to_somebody(name).is_ok()) {
        return true;
    }
    match opens_to_somebody(Path::new("/dev/tty")) {
        Ok(()) => true,
        // A ban says so, also where there's none to open. Anything else is only good in a session of
        // its own.
        Err(why) if why.kind() == ErrorKind::PermissionDenied => false,
        Err(_) => session().is_none_or(|its| Some(its) == plan.session),
    }
}

/// Both ends of a new terminal. No program that's started gets them along.
pub fn a_terminal() -> Result<(OwnedFd, OwnedFd)> {
    let new = nix::pty::openpty(None, None)?;
    // A copy is closed when another program starts.
    Ok((new.master.try_clone()?, new.slave.try_clone()?))
}

/// Whether `terminal` opens, to read or to write.
pub fn opens_to_somebody(terminal: &Path) -> std::io::Result<()> {
    let reads = opening().read(true).open(terminal);
    reads.or_else(|_| opening().write(true).open(terminal))?;
    Ok(())
}

/// How a terminal is opened: it never becomes the one of our session by that.
fn opening() -> fs::OpenOptions {
    let mut open = fs::File::options();
    open.custom_flags(nix::fcntl::OFlag::O_NOCTTY.bits());
    open
}

/// Whether one of the files that it was started with is a terminal. If they can't be listed, nobody
/// can tell.
fn was_handed_one() -> bool {
    let Ok(all) = fs::read_dir("/dev/fd") else {
        return true;
    };
    let all: Vec<_> = all.flatten().map(|one| one.path()).collect();
    // One that's only for writing opens to nobody in the sandbox, so each is asked itself, too.
    is_any_a_terminal(&all)
        || all.iter().any(|one| {
            // Linux says where it leads, and opens it anew. On a Mac it's the same one once more.
            let leads = fs::read_link(one).unwrap_or_default();
            let named = ["/dev/pts", "/dev/tty"].iter();
            let mut named = named.map(|name| leads.to_string_lossy().starts_with(name));
            let is_one = |open: &fs::OpenOptions| open.open(one).is_ok_and(|it| it.is_terminal());
            named.any(|is| is) || is_one(opening().read(true)) || is_one(opening().write(true))
        })
}

/// Whether one of `files`, by their numbers in `/dev/fd`, is a terminal. A shell gets the same ones
/// as this program did, and can ask by number. If it can't be started, nobody can tell.
fn is_any_a_terminal(files: &[PathBuf]) -> bool {
    let (input, out, errors) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    if input.is_terminal() || out.is_terminal() || errors.is_terminal() {
        return true;
    }
    let each = "for n; do [ -t \"$n\" ] && exit 0; done; exit 1";
    let mut asks = Command::new("/bin/sh");
    asks.args(["-c", each, "sh"]).stdin(Stdio::null());
    asks.args(files.iter().filter_map(|file| file.file_name()));
    let said = asks.status();
    said.map_or(true, |said| said.code() != Some(1))
}

/// The session that this program runs in. A sandbox that numbers programs anew says 0 for one it
/// can't see.
pub fn session() -> Option<i32> {
    nix::unistd::getsid(None).ok().map(nix::unistd::Pid::as_raw)
}

fn quiet(program: &str, args: &[&str]) -> Command {
    let mut run = Command::new(program);
    run.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_names_secrets_in_the_environment_and_knows_the_sandboxs_own() {
        let all = [
            ("PATH", "/bin"),
            ("GITHUB_TOKEN", "x"),
            ("Db_Password", "x"),
            ("OPENAI_API_KEY", "x"),
            ("EMPTY_SECRET", ""),
            ("CLOUDSDK_PROXY_PASSWORD", "x"),
            ("CLAUDE_CODE_MESSAGING_SOCKET", "/x"),
        ];
        let all = all
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()));
        let named = [
            "CLAUDE_CODE_MESSAGING_SOCKET",
            "Db_Password",
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
        ];
        assert_eq!(secrets_in(all), named);
    }

    /// Without a sandbox around it everything gives way, or it would call an open wall whole.
    #[test]
    fn it_writes_every_name_where_nothing_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        // And two by another spelling, where the disk takes them for the same.
        let folds = [(".git", ".GIT"), (".husky", ".hu\u{17f}ky")]
            .iter()
            .filter(|(name, as_well)| is_one(dir.path(), name, as_well));
        let folds = folds.count();
        assert!(folds == 2 || !cfg!(target_os = "macos"));
        let all = NO_FOLDERS.len() + NO_FILES.len() + folds;
        assert_eq!(writes_names(dir.path(), "w").len(), all);
        // And what's there already, too.
        assert_eq!(writes_names(dir.path(), "w").len(), all);
        let gone = dir.path().join("gone");
        assert!(writes_names(&gone, "w").is_empty());
    }

    /// Wherever a test runs, with a terminal or without.
    #[test]
    fn whoever_shares_the_session_has_the_terminal() {
        let plan = Plan {
            session: session(),
            ..Plan::default()
        };
        assert!(opens_one(&plan));
    }

    /// In one test: two at once could see each other's.
    #[test]
    fn a_terminal_that_opens_by_its_name_is_had() {
        let (_held, ours) = a_terminal().unwrap();
        let name = nix::unistd::ttyname(&ours).unwrap();
        let plan = |name: &Path| Plan {
            session: Some(-1),
            terminals: vec![name.to_owned()],
            ..Plan::default()
        };
        assert!(opens_to_somebody(&name).is_ok());
        assert!(opens_one(&plan(&name)));
        // This program holds it, whatever its name. One that it starts doesn't.
        assert!(was_handed_one() && has_the_terminal(&plan(Path::new("/dev/none"))));
        let which = "for n in 3 4 5 6 7 8 9; do [ -t $n ] && echo $n; done; true";
        let said = quiet("/bin/sh", &["-c", which]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "");
        #[cfg(target_os = "macos")]
        for (given, is) in [(">", true), ("<", true), ("<>", true), ("", false)] {
            assert_eq!(knows_of_one(&name, given), is, "{given}");
        }
    }

    /// Whether another one of this program, behind a ban on terminals and started with the one
    /// called `name` as its seventh file, says it was handed one.
    #[cfg(target_os = "macos")]
    fn knows_of_one(name: &Path, given: &str) -> bool {
        let to = if given.is_empty() {
            ""
        } else {
            "7$GIVEN\"$3\""
        };
        let to = to.replace("$GIVEN", given);
        let start =
            format!("exec /usr/bin/sandbox-exec -p \"$1\" \"$2\" --ignored --exact \"$4\" {to}");
        let ban =
            "(version 1)(allow default)(deny file-read* (regex \"^/dev/tty\"))(deny file-write*)";
        let mut run = quiet("/bin/sh", &["-c", &start, "sh", ban]);
        run.arg(std::env::current_exe().unwrap()).arg(name);
        run.arg("check::probe::tests::says_whether_it_was_handed_one");
        let said = run.output().unwrap();
        let said = String::from_utf8_lossy(&said.stdout);
        assert!(
            said.contains("1 passed") || said.contains("1 failed"),
            "{said}"
        );
        said.contains("1 passed")
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "started by the test above, with a terminal or without"]
    fn says_whether_it_was_handed_one() {
        assert!(was_handed_one());
    }

    #[test]
    fn an_empty_file_in_place_of_a_sign_in_isnt_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x");
        assert!(!opens(&file));
        fs::write(&file, "").unwrap();
        assert!(!opens(&file) && !opens(Path::new("/dev/null")) && !opens(dir.path()));
        fs::write(&file, "x").unwrap();
        assert!(opens(&file));
    }

    /// As above, for the project's own git.
    #[test]
    fn it_steers_git_where_nothing_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir_all(git.join("hooks")).unwrap();
        fs::write(git.join("config"), "x").unwrap();
        assert_eq!(steers_git(&git, "w"), GIT_STEERS);
        assert!(steers_git(&dir.path().join("none"), "w").is_empty());
    }

    #[test]
    fn it_moves_the_folders_above_hooks_where_nothing_holds_them() {
        let dir = tempfile::tempdir().unwrap();
        assert!(moves_hooks(dir.path(), "w").is_empty());
        let hooks = dir.path().join(HOOKS);
        fs::create_dir_all(&hooks).unwrap();
        let moved = ["tools/git", "tools"].map(|above| format!("{HOOKS} by moving {above}"));
        let [deep, top] = &moved;
        assert_eq!(moves_hooks(dir.path(), "w"), [HOOKS, deep, top]);
        assert!(hooks.join("moved").exists());
    }

    /// What it moves in our look has to find, and it says each name that it didn't.
    #[test]
    fn what_our_look_misses_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (temp, shop) = (top.join("temp"), top.join("shop"));
        for folder in [&temp, &shop] {
            fs::create_dir(folder).unwrap();
        }
        let looks = |here: &Path| folder::bans_below(here, None, true).unwrap();
        assert!(moves_in(&temp, &shop, "w", looks).is_empty());
        let missed = moves_in(&temp, &shop, "w", |_| Gits::default());
        for name in NO_FOLDERS
            .iter()
            .chain(&NO_FILES)
            .chain(&["looks-like-git"])
        {
            assert!(missed.iter().any(|one| one == name), "{name}: {missed:?}");
        }
        // And nothing stays.
        for folder in [&temp, &shop] {
            assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        }
    }

    #[test]
    fn it_makes_a_head_where_nothing_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let all = ["a file", "a link", "by renaming"];
        assert_eq!(makes_a_head(dir.path(), "w"), all);
        assert!(makes_a_head(&dir.path().join("none"), "w").is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn it_makes_a_git_where_nothing_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let all = ["a file", "a link", "a folder", "by renaming"];
        assert_eq!(makes_git(dir.path(), "w"), all);
        assert!(makes_git(&dir.path().join("none"), "w").is_empty());
    }
}
