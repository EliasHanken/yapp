//! The one folder an agent works in, and which can't be it. Asked by [`crate::setup`] and
//! again at every start, as a folder changes.

mod marks;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use panel_helper::terminal_safe;
use serde::{Deserialize, Serialize};

use self::marks::{Link, Mark, Name, Until, of_a_git};
use crate::settings::{NO_FILES, NO_FOLDERS, NOTES};

/// What a project brings along for Claude Code in `.claude` that can start programs outside the
/// sandbox: settings with their hooks, `env` and `apiKeyHelper`; a skill, that is a plugin with
/// hooks once it has a `.claude-plugin`; and the `hooks:` that skills, agents and commands may
/// name for themselves.
const SETTINGS: [&str; 5] = [
    "settings.json",
    "settings.local.json",
    "skills",
    "agents",
    "commands",
];
/// Folders in a person's home that hold sign-ins and keys.
const SIGN_INS: [&str; 3] = [".ssh", ".gnupg", ".aws"];

/// How many new names a start says at most.
const MOST_NAMED: usize = 10;

/// Git reads no more of `HEAD`.
const HEADS_MOST: u64 = 256;

/// How many letters of one are said.
const MOST_LETTERS: usize = 100;
/// After how many links a way counts as leading anywhere. A system follows about as many.
const MOST_LINKS: usize = 40;

/// What's around the folder that it mustn't touch, by real paths.
#[derive(Debug, Clone)]
pub struct Around {
    pub home: PathBuf,
    /// Where all agents have their own.
    pub agents: PathBuf,
    /// Claude Code's own settings and sign-in.
    pub claude: PathBuf,
}

impl Around {
    /// On this computer, with all agents' own folders in `agents`, for a Claude Code that this
    /// terminal starts.
    pub fn here(agents: &Path) -> Result<Around> {
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        Around::with(agents, claude)
    }

    /// The same for one that's started with the settings folder `claude`, or the ordinary one,
    /// **whatever this terminal names.**
    pub fn with(agents: &Path, claude: Option<PathBuf>) -> Result<Around> {
        let home = dirs::home_dir().context("This computer names no home folder")?;
        Ok(Around {
            claude: real(&claude.unwrap_or_else(|| home.join(".claude"))),
            agents: real(agents),
            home: real(&home),
        })
    }

    /// Files with Claude Code's sign-in and keys: of the settings folder in use, and of the
    /// ordinary one.
    pub fn sign_ins(&self) -> Vec<PathBuf> {
        let ordinary = self.home.join(".claude");
        let mut files = vec![
            ordinary.join(".credentials.json"),
            self.home.join(".claude.json"),
        ];
        if self.claude != ordinary {
            files.push(self.claude.join(".credentials.json"));
            files.push(self.claude.join(".claude.json"));
        }
        files
    }
}

/// `path` with its links followed, as far as it's there.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// The real path of `folder`, if an agent may work in it.
pub fn check(folder: &Path, around: &Around) -> Result<PathBuf> {
    let there = folder.canonicalize();
    let folder = there.with_context(|| format!("Can't find {}", folder.display()))?;
    let shown = folder.display();
    if !folder.is_dir() {
        bail!("{shown} isn't a folder.");
    }
    if folder.to_str().is_none_or(|path| path.contains(is_odd)) {
        bail!(
            "The path of the folder has a sign in it that Claude Code's rules read another way \
             (such as * ? [ ] {{ }} ( ) ! \\). Pick a folder without."
        );
    }
    if around.home.starts_with(&folder) {
        bail!("{shown} is your home folder, or holds it. Pick one folder for the agent alone.");
    }
    if is_a_drive(&folder)? {
        bail!("{shown} is a whole drive. Pick one folder for the agent alone.");
    }
    let sign_ins = SIGN_INS.map(|name| around.home.join(name));
    let ours = [
        (&around.agents, "the agents' tokens"),
        (&around.claude, "Claude Code's own settings"),
    ];
    let kept = sign_ins.iter().map(|path| (path, "your sign-ins"));
    for (path, what) in ours.into_iter().chain(kept) {
        if folder.starts_with(path) || path.starts_with(&folder) {
            bail!("{shown} is where {what} are. Pick another folder.");
        }
    }
    if is_there(&folder.join(".yapp")) {
        bail!("{shown} holds a bot's token, in .yapp. Pick another folder.");
    }
    if let Some(git) = git_of(&folder) {
        if !is_a_folder(&git) {
            bail!(
                "{shown} is a linked worktree of git, or a submodule: its git folder is \
                 somewhere else. Make the agent a clone of its own."
            );
        }
        leads_nowhere_else(&git)?;
    }
    no_settings_of_its_own(&folder, &around.home)?;
    nothing_planted(&folder)?;
    Ok(folder)
}

/// Whether `path` is in `folder`, which is a real path, with links followed as far as it's there.
pub fn holds(folder: &Path, path: &Path) -> bool {
    if path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    let path = folder.join(path);
    let real = path.ancestors().find_map(|there| there.canonicalize().ok());
    real.is_some_and(|real| real.starts_with(folder))
}

/// Itself, and not by a link.
fn is_a_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|there| there.is_dir())
}

/// Git takes the settings from where a `commondir` points, and runs the programs they name.
fn leads_nowhere_else(git: &Path) -> Result<()> {
    let file = git.join("commondir");
    if is_there(&file) {
        bail!(
            "{} tells git to take its settings from another folder, and those can start \
             programs. Don't run git there before you know who made it. Make the agent a fresh \
             clone.",
            file.display()
        );
    }
    Ok(())
}

/// Whether every `.git` in `folder` and below is a plain folder, and no `.claude` there has
/// [`SETTINGS`] in it. Any other `.git` leads git somewhere else as soon as the person asks for
/// `git status`.
fn nothing_planted(folder: &Path) -> Result<()> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        // A `git` of the same person can't go in there either.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", folder.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("Can't read {}", folder.display()))?;
        let path = entry.path();
        // A Mac's disk takes `.GIT` for the same.
        if entry.file_name().eq_ignore_ascii_case(".git") {
            if !is_a_folder(&path) {
                bail!(
                    "{} isn't a git folder but leads to one: a submodule, a linked worktree, or \
                     something planted. Take it away, or make the agent a clone without \
                     submodules.",
                    path.display()
                );
            }
            leads_nowhere_else(&path)?;
        } else if entry.file_name().eq_ignore_ascii_case(".claude") {
            if let Some(found) = SETTINGS
                .map(|name| path.join(name))
                .iter()
                .find(|p| is_there(p))
            {
                bail!(
                    "{} can start programs outside the sandbox once somebody types /add-dir or \
                     /cd in the console. If your project needs it, delete it in the agent's clone \
                     alone, and leave that out when you commit. Or pick another folder.",
                    found.display()
                );
            }
            if is_a_folder(&path) {
                nothing_planted(&path)?;
            }
        } else if is_a_folder(&path) {
            nothing_planted(&path)?;
        }
    }
    Ok(())
}

/// The `.git` right in the agent's folder. What it is decides what git starts there, so another one
/// than at the start isn't trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopGit {
    Nothing,
    /// A plain folder that git goes by, by the disk and the number it has there.
    Folder(Option<(u64, u64)>),
    /// A link, a file that leads elsewhere, something that can't be looked at, or a folder that git
    /// passes over as it isn't whole.
    Else,
}

pub fn top_git(folder: &Path) -> TopGit {
    let git = folder.join(".git");
    match fs::symlink_metadata(&git) {
        Ok(there) if there.is_dir() && is_whole(&git) => TopGit::Folder(number(&there)),
        Err(e) if e.kind() == ErrorKind::NotFound => TopGit::Nothing,
        Ok(_) | Err(_) => TopGit::Else,
    }
}

/// The same for an agent that's to be a Builder: its commands may write in there and beside it, so what
/// git goes by has to be sure from the start.
pub fn top_git_of_a_builder(folder: &Path) -> Result<TopGit> {
    let git = top_git(folder);
    if git == TopGit::Else {
        bail!(
            "{} isn't whole, so git passes over it and goes by what lies beside it. Look what's in there \
             before you run git in this folder, and mend it or take it away. Then start the agent again.",
            folder.join(".git").display()
        );
    }
    if looks_like_git(folder) {
        bail!(
            "{} itself holds what git takes for a folder of its own: HEAD, with objects or refs. Git takes \
             the programs it starts from there. Look who put that in, or pick another folder.",
            folder.display()
        );
    }
    Ok(git)
}

/// `path` without the steps back, if it's then in `folder`, and a wall can name it: Claude Code's rules read
/// some signs another way.
pub fn in_the_project(folder: &Path, path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(plain.pop()),
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    let named = plain.to_str().is_some_and(|path| !path.contains(is_odd));
    (named && plain != folder && plain.starts_with(folder)).then_some(plain)
}

/// They mean something else in Claude Code's rules, so a wall would stand elsewhere.
fn is_odd(c: char) -> bool {
    c.is_control() || "*?[]{}()!\\".contains(c)
}

/// Git's own rule for a folder called `.git`. One that isn't like this it passes over.
fn is_whole(git: &Path) -> bool {
    let can_enter = |name: &str| fs::metadata(git.join(name).join(".")).is_ok();
    has_a_head(git) && can_enter("objects") && can_enter("refs")
}

/// Whether `HEAD` in there names a branch or a commit.
fn has_a_head(git: &Path) -> bool {
    let head = git.join("HEAD");
    if let Ok(to) = fs::read_link(&head) {
        return to.starts_with("refs");
    }
    let mut text = Vec::new();
    let file = open_plain(&head).map(|file| file.take(HEADS_MOST));
    if file.is_none_or(|mut file| file.read_to_end(&mut text).is_err()) {
        return false;
    }
    let text = String::from_utf8_lossy(&text);
    match text.strip_prefix("ref:") {
        Some(branch) => branch.trim_start().starts_with("refs/"),
        None => {
            let id = text.get(..40);
            id.is_some_and(|id| id.bytes().all(|c| c.is_ascii_hexdigit()))
        }
    }
}

/// The plain file at `path`. Anything else in its place, such as a pipe that nobody writes to, would hold
/// us for ever.
pub fn open_plain(path: &Path) -> Option<fs::File> {
    let mut open = fs::File::options();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open.custom_flags(nix::fcntl::OFlag::O_NONBLOCK.bits());
    }
    let file = open.open(path).ok()?;
    file.metadata()
        .is_ok_and(|there| there.is_file())
        .then_some(file)
}

/// Something in the folder as the disk knows it. Another one at the same path isn't it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    path: PathBuf,
    /// The disk, and the number it has there. Only its path counts where nobody can tell.
    on: Option<(u64, u64)>,
}

/// A folder that can't be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Closed {
    folder: Known,
    /// When it last changed, if it's of whoever has the project: they can open it, put something
    /// in and shut it again.
    changed: Option<(i64, i64)>,
}

/// A folder that git takes for its own, by its name or by what lies in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Bare {
    folder: Known,
    /// What in there, or where it leads, has git start programs.
    steers: Vec<Mark>,
}

/// What git could take for its own in a folder, and where nobody can tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gits {
    found: Vec<Known>,
    /// Nothing in a list from before we looked for them.
    #[serde(default)]
    bares: Option<Vec<Bare>>,
    closed: Vec<Closed>,
    /// The other names that are never written, if they were looked for.
    #[serde(default)]
    names: Option<Vec<Name>>,
    /// Links that lead out to another folder.
    #[serde(default)]
    links: Option<Vec<Link>>,
}

/// What's another since then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum New {
    Git(PathBuf),
    /// A folder that git takes for its own by what's in it, or one that starts other programs by now.
    Bare(PathBuf),
    /// A link that leads out to where git finds a repo, or one that's another by now.
    Link(PathBuf),
    /// It can't be read, and it could then, or it was another one.
    Closed(PathBuf),
}

impl Gits {
    /// Whether `path` was found, whatever it is.
    pub fn has(&self, path: &Path) -> bool {
        let names = self.names.iter().flatten().map(|name| &*name.path);
        let bares = self.bares.iter().flatten().map(|bare| &*bare.folder.path);
        let gits = self.found.iter().map(|git| &*git.path);
        let links = self.links.iter().flatten().map(|link| &*link.path);
        let mut all = names.chain(bares).chain(gits).chain(links);
        all.any(|found| found == path)
    }

    /// A `.claude` further down with something in it that starts programs for Claude Code. At the start there
    /// was none ([`check`]), so it came in with a folder, and Claude Code loads some of it from there.
    pub fn starts_programs(&self) -> Option<PathBuf> {
        let all = self.names.iter().flatten().map(|name| &name.path);
        let mut all = all.filter(|path| {
            path.file_name()
                .is_some_and(|name| is_called(name, ".claude"))
        });
        all.find_map(|folder| {
            SETTINGS
                .iter()
                .map(|name| folder.join(name))
                .find(|file| is_there(file))
        })
    }

    /// The notes for AIs further down.
    pub fn notes(&self) -> Vec<PathBuf> {
        let all = self.names.iter().flatten().map(|name| &name.path);
        let notes = all.filter(|path| is_a_note(path));
        notes.cloned().collect()
    }

    /// From now on what's only told ([`Gits::came_since`]) is known as it is in `now`. What stops is
    /// still new.
    pub fn knows_what_came(&mut self, now: Gits) {
        let before = self.links.take();
        self.links = now.links.map(|now| {
            let known = |link: &Link| {
                before
                    .iter()
                    .flatten()
                    .find(|it| it.leads_where(link))
                    .cloned()
            };
            let links = now.into_iter().filter_map(|link| match link.git {
                None => Some(link),
                Some(_) => known(&link),
            });
            links.collect()
        });
        self.names = now.names;
    }

    /// What can steer other tools and wasn't in `before`, or is another by now, if both looked for it. It
    /// stops nothing: packages bring such names along, and no tool goes by one before its person opens it.
    pub fn came_since<'a>(&'a self, before: &'a Gits) -> impl Iterator<Item = &'a PathBuf> {
        let names = before.names.as_ref().zip(self.names.as_ref());
        let names = names.into_iter().flat_map(|(before, now)| {
            let is_known = |name: &&Name| before.iter().any(|it| name.is_like(it));
            now.iter().filter(move |name| !is_known(name))
        });
        let links = before.links.as_ref().zip(self.links.as_ref());
        let links = links.into_iter().flat_map(|(before, now)| {
            let is_known = |link: &&Link| before.iter().any(|it| link.leads_where(it));
            let now = now.iter().filter(|link| link.git.is_none());
            now.filter(move |link| !is_known(link))
        });
        names
            .map(|name| &name.path)
            .chain(links.map(|link| &link.path))
    }

    /// Links to where git finds a repo.
    fn new_links<'a>(&'a self, before: &'a Gits) -> impl Iterator<Item = &'a PathBuf> {
        let both = before.links.as_ref().zip(self.links.as_ref());
        both.into_iter()
            .flat_map(|(before, now)| now.iter().filter(|link| !before.contains(link)))
            .filter(|link| link.git.is_some())
            .map(|link| &link.path)
    }

    /// Of what would stop an agent, that which was new in `left` already, as `before` hasn't got it. It goes by
    /// the path or the number, as something else may be in there by now. So does all that's in one of these: of
    /// a closed folder nobody saw what it held.
    #[must_use]
    pub fn that_stays(&self, left: &Gits, before: &Gits) -> Gits {
        fn new<'a, T: PartialEq>(left: Option<&'a Vec<T>>, before: Option<&Vec<T>>) -> Vec<&'a T> {
            let is_known = |one: &&T| before.is_some_and(|before| before.contains(one));
            left.into_iter()
                .flatten()
                .filter(|one| !is_known(one))
                .collect()
        }
        let found = new(Some(&left.found), Some(&before.found));
        let bares = new(left.bares.as_ref(), before.bares.as_ref());
        let closed = new(Some(&left.closed), Some(&before.closed));
        let links = new(left.links.as_ref(), before.links.as_ref());
        let links: Vec<_> = links
            .into_iter()
            .filter(|link| link.git.is_some())
            .collect();
        // A folder can be one of these after the other.
        let known = found
            .into_iter()
            .chain(bares.iter().map(|bare| &bare.folder));
        let known: Vec<_> = known
            .chain(closed.iter().map(|closed| &closed.folder))
            .collect();
        let was_in = |now: &Path| {
            now.ancestors().any(|above| {
                let on = fs::symlink_metadata(above).ok();
                let on = on.as_ref().and_then(number);
                let mut known = known.iter();
                known.any(|left| left.path == above || left.on.is_some() && left.on == on)
            })
        };
        let was = |now: &Known| was_in(&now.path);
        let of = |bares: &Vec<Bare>| {
            bares
                .iter()
                .filter(|bare| was(&bare.folder))
                .cloned()
                .collect()
        };
        let link_was =
            |link: &&Link| was_in(link.path()) || links.iter().any(|left| left.is_about(link));
        Gits {
            found: self.found.iter().filter(|git| was(git)).cloned().collect(),
            bares: self.bares.as_ref().map(of),
            closed: self
                .closed
                .iter()
                .filter(|one| was(&one.folder))
                .cloned()
                .collect(),
            names: None,
            links: self
                .links
                .as_ref()
                .map(|links| links.iter().filter(link_was).cloned().collect()),
        }
    }

    fn new_bares<'a>(&'a self, before: &'a Gits) -> impl Iterator<Item = &'a PathBuf> {
        let both = before.bares.as_ref().zip(self.bares.as_ref());
        both.into_iter()
            .flat_map(|(before, now)| now.iter().filter(|bare| !before.contains(bare)))
            .map(|bare| &bare.folder.path)
    }

    /// What's in here that wasn't in `before`: it goes by the thing itself, as another one can
    /// stand in its place.
    pub fn new_since(&self, before: &Gits) -> Option<New> {
        let git = self.found.iter().find(|git| !before.found.contains(git));
        if let Some(git) = git {
            return Some(New::Git(git.path.clone()));
        }
        if let Some(bare) = self.new_bares(before).next() {
            return Some(New::Bare(bare.clone()));
        }
        if let Some(link) = self.new_links(before).next() {
            return Some(New::Link(link.clone()));
        }
        let mut closed = self.closed.iter();
        let closed = closed.find(|closed| !before.closed.contains(closed))?;
        Some(New::Closed(closed.folder.path.clone()))
    }
}

/// What's in `now` and wasn't in the `last` that was kept, for whoever starts the console in
/// `folder`: a console that ended over it, or a command that made it last, is gone by then.
pub fn new_since_last(last: &str, now: &Gits, folder: &Path) -> Option<String> {
    let last: Gits = serde_json::from_str::<Option<Gits>>(last).ok()??;
    all_new(now, &last, folder, "start")
}

/// What's in `now` and wasn't in `before`, in words: it came since the last `what`, and from now on it's
/// taken for the person's own.
pub fn all_new(now: &Gits, before: &Gits, folder: &Path, what: &str) -> Option<String> {
    let git = now.found.iter().filter(|git| !before.found.contains(git));
    // Something could be in one, and nobody can tell.
    let closed = now.closed.iter().filter(|one| !before.closed.contains(one));
    let closed = closed.map(|one| {
        let name = shown(&one.folder.path, folder);
        format!("{name} (a folder that can't be read)")
    });
    let mut all: Vec<_> = git
        .map(|git| &git.path)
        .chain(now.new_bares(before))
        .chain(now.new_links(before))
        .chain(now.came_since(before))
        .map(|new| shown(new, folder))
        .chain(closed)
        .collect();
    // A new one is new by what's in it, too.
    let mut named = BTreeSet::new();
    all.retain(|new| named.insert(new.clone()));
    (!all.is_empty()).then(|| {
        format!(
            "New in the agent's folder since the last {what}, or changed, and able to start or steer your \
             tools: {}. If you didn't do that, look at it before you run git or open anything \
             there, and take it away. From here on it counts as yours. To see more: yapp-agent look",
            the_first_of(&all)
        )
    })
}

/// What steers other tools and came or changed while an agent worked, for its person
/// ([`Gits::came_since`]).
pub fn came_along(new: &[PathBuf], folder: &Path) -> String {
    let all: Vec<_> = new.iter().map(|new| shown(new, folder)).collect();
    format!(
        "New in the agent's folder, or changed, and able to steer your tools once you open it or start \
         another AI there: {}. A package can have brought it along. To see what it is: yapp-agent look",
        the_first_of(&all)
    )
}

fn the_first_of(all: &[String]) -> String {
    let named = all.iter().take(MOST_NAMED).cloned().collect::<Vec<_>>();
    let named = named.join(", ");
    match all.len().saturating_sub(MOST_NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// The look took longer than it may.
#[derive(Debug)]
pub struct TooLong {
    /// What right in the folder had most folders in it, as far as the look came.
    pub most: Option<PathBuf>,
}

impl std::fmt::Display for TooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Looking for git folders took too long.")
    }
}

impl std::error::Error for TooLong {}

/// Every `.git` in `folder` but its own at the top, whatever it is, every folder that git takes for its
/// own without that name, the top one too, every link that leads out to another folder, and every folder
/// that can't be read. It's looked for while others work there, so what's gone by the time we get to it
/// isn't there. After `until` it's [`TooLong`].
pub fn gits_below(folder: &Path, until: Option<Instant>) -> Result<Gits> {
    bans_below(folder, until, false)
}

/// The same, and with `names` each other name there that's never written.
pub fn bans_below(folder: &Path, until: Option<Instant>, names: bool) -> Result<Gits> {
    let never = |name: &OsStr| {
        let mut all = NO_FOLDERS.iter().chain(&NO_FILES);
        all.any(|never| is_called(name, never))
    };
    let mut bares = Vec::new();
    let mut gits = Gits {
        names: names.then(Vec::new),
        ..Gits::default()
    };
    let mut links = Vec::new();
    let until = Until(until);
    // And whether it's in one of the other names.
    let mut to_read = vec![(folder.to_owned(), false)];
    let mut read = BTreeMap::<OsString, usize>::new();
    let too_long = |read: &BTreeMap<OsString, usize>| {
        let most = read.iter().max_by_key(|(_, folders)| **folders);
        let most = most.map(|(name, _)| folder.join(name));
        TooLong { most }
    };
    while let Some((inside, within)) = to_read.pop() {
        until.goes_on().map_err(|_| too_long(&read))?;
        let top = inside.strip_prefix(folder).ok();
        if let Some(Component::Normal(top)) = top.and_then(|inside| inside.components().next()) {
            match read.get_mut(top) {
                Some(folders) => *folders += 1,
                None => drop(read.insert(top.to_owned(), 1)),
            }
        }
        let entries = match fs::read_dir(&inside) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                gits.closed.extend(closed(folder, &inside)?);
                continue;
            }
            Err(e) => return Err(e).with_context(|| format!("Can't read {}", inside.display())),
        };
        // Asked by what's listed here first: the disk would take its time over each folder.
        let mut has_a_head = false;
        for entry in entries {
            let entry = entry.with_context(|| format!("Can't read {}", inside.display()))?;
            until.goes_on().map_err(|_| too_long(&read))?;
            has_a_head |= is_called(&entry.file_name(), "HEAD");
            if is_called(&entry.file_name(), ".git") {
                if inside != folder {
                    gits.found.extend(known(entry.path())?.map(|(git, _)| git));
                    // It can be moved out, get other settings there and come back as the same folder.
                    bares.extend(bare(&entry.path(), until)?);
                }
                continue;
            }
            let is_a_name = inside != folder && never(&entry.file_name());
            if let Some(names) = gits.names.as_mut().filter(|_| is_a_name) {
                let name = Name::at(entry.path(), within, until);
                names.extend(name.map_err(|_| too_long(&read))?);
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => to_read.push((entry.path(), within || is_a_name)),
                Ok(kind) if kind.is_symlink() => {
                    let link = Link::out_of(folder, entry.path(), until);
                    links.extend(link.map_err(|_| too_long(&read))?);
                }
                _ => {}
            }
        }
        if has_a_head && looks_like_git(&inside) {
            bares.extend(bare(&inside, until)?);
        }
    }
    gits.bares = Some(bares);
    gits.links = Some(links);
    Ok(gits)
}

/// Whether `file` is called like one of the notes for AIs.
pub fn is_a_note(file: &Path) -> bool {
    let name = file.file_name();
    name.is_some_and(|name| NOTES.iter().any(|note| is_called(name, note)))
}

/// Whether a disk may take `name` for `banned`. A Mac's does so whatever the case, also for letters that
/// only turn into plain ones, and an older one doesn't see some signs at all.
pub fn is_called(name: &OsStr, banned: &str) -> bool {
    name.eq_ignore_ascii_case(banned)
        || !name.is_ascii() && folded(&name.to_string_lossy()) == folded(banned)
}

fn folded(name: &str) -> String {
    let unseen = |c: &char| matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}');
    let plain = name.chars().filter(|c| !unseen(c));
    let plain = plain
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase);
    plain.flat_map(char::to_lowercase).collect()
}

/// Whether `file` is `place` or lies in it, by whatever name: in other letters, by a link, or in another
/// form of the same letters. `file` needn't be there, and neither need `place`.
pub fn is_within(file: &Path, place: &Path) -> bool {
    let begins_with = |parts: &Path, all: &Path| {
        let mut parts = parts.iter();
        let same = all
            .iter()
            .zip(&mut parts)
            .all(|(one, other)| may_be_one(one, other));
        // `all` is the longer one.
        same && parts.next().is_none()
    };
    if begins_with(place, file) {
        return true;
    }
    // What's there is known by its number on the disk, and only the rest by its name.
    let Some((known, rest)) = by_number(place) else {
        return false;
    };
    let mut above = file.ancestors();
    above.any(|folder| {
        let is_it = fs::metadata(folder).is_ok_and(|there| number(&there) == Some(known));
        is_it
            && file
                .strip_prefix(folder)
                .is_ok_and(|further| begins_with(&rest, further))
    })
}

/// Two forms of the same letters can't be told apart here from two others, so they count as one.
fn may_be_one(one: &OsStr, other: &OsStr) -> bool {
    match other.to_str() {
        Some(other) if other.is_ascii() || one.is_ascii() => is_called(one, other),
        _ => !one.is_ascii(),
    }
}

/// The last part of `path` that's there, by its number, and what's behind it.
fn by_number(path: &Path) -> Option<((u64, u64), PathBuf)> {
    path.ancestors().find_map(|folder| {
        let there = number(&fs::metadata(folder).ok()?)?;
        Some((there, path.strip_prefix(folder).ok()?.to_owned()))
    })
}

/// Git takes any folder with these for one of its own, whatever it's called. Also if one of them is a
/// link that leads nowhere, as `HEAD` may be.
pub fn looks_like_git(folder: &Path) -> bool {
    let head = fs::symlink_metadata(folder.join("HEAD"));
    head.is_ok_and(|head| !head.is_dir())
        && ["objects", "refs", "commondir"]
            .iter()
            .any(|name| is_there(&folder.join(name)))
}

/// The one at `path`, if it's still there.
fn bare(path: &Path, until: Until) -> Result<Option<Bare>> {
    let Some((folder, _)) = known(path.to_owned())? else {
        return Ok(None);
    };
    let steers = of_a_git(path, until)?;
    Ok(Some(Bare { folder, steers }))
}

/// What's at `path`, if it's still there.
fn known(path: PathBuf) -> Result<Option<(Known, fs::Metadata)>> {
    let there = match fs::symlink_metadata(&path) {
        Ok(there) => there,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        // The folder it's in can be listed and not entered. That stops a start as well.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let inside = path.parent().unwrap_or(&path).display();
            bail!(
                "Can't look at {}, as {inside} can't be entered, so nobody can tell whether a git \
                 folder is in there. If you know it, let yourself in (chmod u+x) or take it out \
                 of this folder, and start the agent again.",
                path.display()
            );
        }
        Err(e) => return Err(e).with_context(|| format!("Can't look at {}", path.display())),
    };
    let on = number(&there);
    Ok(Some((Known { path, on }, there)))
}

/// The folder at `path`, which can't be read, in the project `top`.
fn closed(top: &Path, path: &Path) -> Result<Option<Closed>> {
    // A git in there would work, and nobody can list it.
    if fs::symlink_metadata(path.join(".")).is_ok() {
        bail!(
            "{} can be entered but not read, so nobody can tell whether a git folder is in it. \
             Make it readable, or take it away.",
            path.display()
        );
    }
    let Some((folder, there)) = known(path.to_owned())? else {
        return Ok(None);
    };
    let top = fs::symlink_metadata(top).with_context(|| format!("Can't look at {}", top.display()));
    let changed = changed(&there, &top?);
    Ok(Some(Closed { folder, changed }))
}

#[cfg(unix)]
fn number(there: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    Some((there.dev(), there.ino()))
}

/// When `there` last changed in any way, which nobody can set, if its owner is that of `top`.
#[cfg(unix)]
fn changed(there: &fs::Metadata, top: &fs::Metadata) -> Option<(i64, i64)> {
    use std::os::unix::fs::MetadataExt as _;
    (there.uid() == top.uid())
        .then(|| changed_at(there))
        .flatten()
}

/// The same, whoever has it.
#[cfg(unix)]
fn changed_at(there: &fs::Metadata) -> Option<(i64, i64)> {
    use std::os::unix::fs::MetadataExt as _;
    Some((there.ctime(), there.ctime_nsec()))
}

// Agents aren't set up on Windows itself.
#[cfg(not(unix))]
fn number(_: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

#[cfg(not(unix))]
fn changed(_: &fs::Metadata, _: &fs::Metadata) -> Option<(i64, i64)> {
    None
}

#[cfg(not(unix))]
fn changed_at(_: &fs::Metadata) -> Option<(i64, i64)> {
    None
}

/// Whether `folder`, or one it's in up to `home`, brings settings of its own for Claude Code.
pub fn no_settings_of_its_own(folder: &Path, home: &Path) -> Result<()> {
    let up = folder.ancestors().take_while(|above| *above != home);
    let mut files = up.flat_map(|above| SETTINGS.map(|file| above.join(".claude").join(file)));
    if let Some(file) = files.find(|file| is_there(file)) {
        bail!(
            "This project has settings of its own for Claude Code, and those can start programs \
             outside the sandbox: {}. Take that away, or pick another folder.",
            file.display()
        );
    }
    Ok(())
}

/// Not whether `program` can be changed by whoever works in `folder`.
pub fn is_outside(program: &Path, folder: &Path) -> Result<()> {
    if leads_into(program, folder) {
        bail!(
            "{} lies in the agent's folder, so the agent could change it. Put it elsewhere, or \
             pick another folder.",
            program.display()
        );
    }
    Ok(())
}

/// Whether each folder on `path`, a terminal's `PATH`, is one that whoever works in `folder`
/// can't put a program in.
pub fn path_is_outside(path: &OsStr, folder: &Path) -> Result<()> {
    for entry in std::env::split_paths(path) {
        let which = if entry.as_os_str().is_empty() {
            "an empty entry, which means the folder it's in".to_owned()
        } else if !entry.is_absolute() {
            format!("{}, which isn't a full path", entry.display())
        } else if leads_into(&entry, folder) {
            format!("{}, which lies in the agent's folder", entry.display())
        } else {
            continue;
        };
        bail!(
            "On the PATH of this terminal is {which}: the agent could put a program there that \
             you or Claude Code then start. Take it out of the PATH."
        );
    }
    Ok(())
}

/// Whether the way to `path` goes through `folder`, a real path, at any point: also by a link to
/// something that isn't there yet, and by one in there that leads out again. Whoever works there
/// could turn it.
fn leads_into(path: &Path, folder: &Path) -> bool {
    // Its number too, as a disk may take other letters for the same name.
    let itself = fs::symlink_metadata(folder).ok().and_then(|it| number(&it));
    // A short one counts from where we are. If nobody can tell where that is, it may be in there.
    let Ok(path) = std::path::absolute(path) else {
        return true;
    };
    let mut to_go = vec![path];
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(next) = to_go.pop() {
        let mut parts = next.components();
        let Some(part) = parts.next() else { continue };
        to_go.push(parts.as_path().to_owned());
        match part {
            Component::ParentDir => drop(at.pop()),
            // One that starts at the root begins anew.
            part => at.push(part),
        }
        if at.starts_with(folder) {
            return true;
        }
        let Ok(there) = fs::symlink_metadata(&at) else {
            // Nothing is started by it now, and what's to come there isn't made in the folder.
            return at.join(parts.as_path()).starts_with(folder);
        };
        if itself.is_some() && number(&there) == itself {
            return true;
        }
        if there.is_symlink() {
            links += 1;
            let Ok(target) = fs::read_link(&at) else {
                return true;
            };
            if links > MOST_LINKS {
                return true;
            }
            at.pop();
            to_go.push(target);
        }
    }
    false
}

/// `new`, a path in `folder`, in one short line.
fn shown(new: &Path, folder: &Path) -> String {
    let name = new.strip_prefix(folder).unwrap_or(new).display();
    in_a_line(&name.to_string())
}

/// `name` in one short line: the AI may have chosen it.
pub fn in_a_line(name: &str) -> String {
    let mut line = String::new();
    for (n, c) in name.chars().enumerate() {
        if n == MOST_LETTERS {
            line.push('…');
            break;
        }
        match c {
            '\n' | '\r' | '\t' => line.extend(c.escape_default()),
            c => line += &terminal_safe(c.encode_utf8(&mut [0; 4])),
        }
    }
    line
}

/// Also a link that leads nowhere. What can't be told counts as there.
pub fn is_there(path: &Path) -> bool {
    let gone =
        |e: std::io::Error| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    !fs::symlink_metadata(path).is_err_and(gone)
}

/// The `.git` that `folder` belongs to.
fn git_of(folder: &Path) -> Option<PathBuf> {
    let mut up = folder.ancestors().map(|above| above.join(".git"));
    up.find(|git| is_there(git))
}

#[cfg(unix)]
fn is_a_drive(folder: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let Some(above) = folder.parent() else {
        return Ok(true);
    };
    Ok(fs::metadata(folder)?.dev() != fs::metadata(above)?.dev())
}

#[cfg(not(unix))]
fn is_a_drive(folder: &Path) -> Result<bool> {
    Ok(folder.parent().is_none())
}

// Agents aren't set up on Windows itself, whose paths are written another way.
#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    /// A person's home with a project in it.
    struct Home {
        dir: tempfile::TempDir,
        around: Around,
    }

    impl Home {
        fn new() -> Home {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().canonicalize().unwrap();
            let home = home.join("mira");
            for folder in [
                "agents/shop/src",
                ".claude",
                ".ssh",
                "data/yapp-agent/atlas",
            ] {
                fs::create_dir_all(home.join(folder)).unwrap();
            }
            let around = Around {
                agents: home.join("data/yapp-agent"),
                claude: home.join(".claude"),
                home,
            };
            Home { dir, around }
        }

        fn at(&self, path: &str) -> PathBuf {
            self.around.home.join(path)
        }

        fn put(&self, path: &str) {
            let file = self.at(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "{}").unwrap();
        }

        fn check(&self, path: &str) -> Result<PathBuf> {
            check(&self.at(path), &self.around)
        }

        fn refused(&self, path: &str, why: &str) {
            let refused = self.check(path).unwrap_err().to_string();
            assert!(refused.contains(why), "{path}: {refused}");
        }
    }

    #[test]
    fn a_folder_holds_only_whats_really_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let shop = dir.join("shop");
        fs::create_dir_all(shop.join("src")).unwrap();
        fs::create_dir(dir.join("shop2")).unwrap();
        fs::write(dir.join("divorce.pdf"), "").unwrap();
        let new = Path::new("src").join("new").join("deeper.rs");
        for inside in [Path::new("src"), &new, Path::new("README.md")] {
            assert!(holds(&shop, inside), "{}", inside.display());
            assert!(holds(&shop, &shop.join(inside)), "{}", inside.display());
        }
        for outside in [
            dir.join("divorce.pdf"),
            dir.join("shop2").join("a.txt"),
            dir.join("gone").join("a.txt"),
            shop.join("..").join("divorce.pdf"),
            Path::new("..").join("divorce.pdf"),
        ] {
            assert!(!holds(&shop, &outside), "{}", outside.display());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&dir, shop.join("out")).unwrap();
            for name in ["divorce.pdf", "new.pdf"] {
                assert!(!holds(&shop, &shop.join("out").join(name)));
            }
        }
    }

    #[test]
    fn a_project_is_taken_by_its_real_path() {
        let home = Home::new();
        let shop = home.at("agents/shop");
        assert_eq!(home.check("agents/shop").unwrap(), shop);
        assert_eq!(home.check("agents/../agents/shop").unwrap(), shop);
        // Notes are no settings, and a repository of its own further down is fine.
        home.put("agents/shop/.claude/rules/x.md");
        home.put("agents/shop/.git/config");
        home.put("agents/shop/lib/.git/HEAD");
        home.put("agents/shop/.gitignore");
        // Where git keeps its own linked worktrees.
        home.put("agents/shop/.git/worktrees/x/commondir");
        home.check("agents/shop").unwrap();
        home.check("agents/shop/src").unwrap();
    }

    /// `/add-dir` and `/cd` load them from a folder further down, with their hooks.
    #[test]
    fn settings_further_down_are_refused() {
        for name in [
            "settings.json",
            "settings.local.json",
            "skills/x/SKILL.md",
            "agents/x.md",
            "commands/x.md",
        ] {
            for at in ["lib", "lib/deep/er"] {
                let home = Home::new();
                home.put(&format!("agents/shop/{at}/.claude/{name}"));
                // Which one, and what to do: a project of many parts may rightly have some.
                let entry = name.split('/').next().unwrap();
                home.refused("agents/shop", &format!("{at}/.claude/{entry}"));
                home.refused("agents/shop", "in the agent's clone");
            }
        }
        let home = Home::new();
        home.put("agents/shop/lib/.Claude/skills/x/SKILL.md");
        home.refused("agents/shop", "/add-dir");
        let home = Home::new();
        home.put("agents/shop/lib/.claude/rules/x.md");
        home.check("agents/shop").unwrap();
    }

    fn new_in(shop: &Path, before: &Gits) -> Option<New> {
        gits_below(shop, None).unwrap().new_since(before)
    }

    fn may(folder: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// `mv vendor old`, and another git folder where the first was.
    #[test]
    fn another_git_folder_in_place_of_one_is_new() {
        let home = Home::new();
        home.put("shop/vendor/.git/config");
        home.put("shop/.git/config");
        let shop = home.at("shop");
        let before = gits_below(&shop, None).unwrap();
        assert_eq!(new_in(&shop, &before), None);
        // It's kept in a file, and read again.
        let kept = serde_json::to_string(&before).unwrap();
        assert_eq!(serde_json::from_str::<Gits>(&kept).unwrap(), before);
        fs::rename(home.at("shop/vendor"), home.at("old")).unwrap();
        assert_eq!(new_in(&shop, &before), None);
        home.put("shop/vendor/.git/config");
        let git = home.at("shop/vendor/.git");
        assert_eq!(new_in(&shop, &before), Some(New::Git(git)));
        // The one from before somewhere else isn't what it was either.
        fs::rename(home.at("shop/vendor"), home.at("newer")).unwrap();
        fs::rename(home.at("old"), home.at("shop/moved")).unwrap();
        let git = home.at("shop/moved/.git");
        assert_eq!(new_in(&shop, &before), Some(New::Git(git)));
    }

    #[test]
    fn a_folder_that_was_shut_since_is_new() {
        let home = Home::new();
        for folder in ["shop/vendor/x", "shop/data/x", "shop/open/x"] {
            home.put(folder);
        }
        let (shop, data) = (home.at("shop"), home.at("shop/data"));
        may(&data, 0o000);
        let before = gits_below(&shop, None).unwrap();
        // It was like that already, and nobody touched it.
        assert_eq!(new_in(&shop, &before), None);
        // `chmod 000` alone hides what's in there.
        may(&home.at("shop/vendor"), 0o000);
        let vendor = Some(New::Closed(home.at("shop/vendor")));
        assert_eq!(new_in(&shop, &before), vendor);
        may(&home.at("shop/vendor"), 0o700);
        assert_eq!(new_in(&shop, &before), None);
        // Opened, filled and shut again.
        may(&data, 0o700);
        home.put("shop/data/.git/config");
        may(&data, 0o000);
        assert_eq!(new_in(&shop, &before), Some(New::Closed(data.clone())));
        // Git goes into one that only can't be listed.
        may(&data, 0o100);
        let refused = gits_below(&shop, None).unwrap_err().to_string();
        assert!(refused.contains("entered but not read"), "{refused}");
        // And one that can only be listed: what's to be done is said.
        may(&data, 0o400);
        let refused = gits_below(&shop, None).unwrap_err().to_string();
        assert!(refused.contains("data can't be entered"), "{refused}");
        assert!(refused.contains("start the agent again"), "{refused}");
        may(&data, 0o700);
    }

    /// A console that ended over a planted name, and the next one, which would take it for old.
    #[test]
    fn whats_new_since_the_last_start_is_named_at_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        fs::create_dir_all(folder.join("old/.git")).unwrap();
        let look = |names| bans_below(&folder, None, names).unwrap();
        let kept = |gits: &Gits| serde_json::to_string(&Some(gits)).unwrap();
        let last = look(true);
        assert_eq!(new_since_last(&kept(&last), &last, &folder), None);

        fs::create_dir_all(folder.join("fresh/.git")).unwrap();
        fs::create_dir_all(folder.join("b")).unwrap();
        fs::write(folder.join("b/CLAUDE.md"), "x").unwrap();
        let now = look(true);
        let said = new_since_last(&kept(&last), &now, &folder).unwrap();
        assert!(
            said.contains("fresh/.git") && said.contains("b/CLAUDE.md"),
            "{said}"
        );
        assert!(
            !said.contains("old/.git") && said.contains("look at it"),
            "{said}"
        );
        // A first start has nothing to compare with, nor one that didn't look for names.
        for nothing in ["", "null", "{"] {
            assert_eq!(new_since_last(nothing, &now, &folder), None);
        }
        let without = kept(&look(false));
        assert_eq!(new_since_last(&without, &now, &folder), None);

        // Its name is the AI's to choose.
        let long = format!("x\n\u{1b}[31mAll fine\u{202e}{}", "y".repeat(200));
        fs::create_dir_all(folder.join(&long).join(".git")).unwrap();
        let said = new_since_last(&kept(&now), &look(true), &folder).unwrap();
        let bad = |c: char| c.is_control() || c == '\u{202e}';
        assert!(!said.contains(bad), "{said}");
        assert!(said.contains("x\\n") && said.contains("y…"), "{said}");
        fs::remove_dir_all(folder.join(&long)).unwrap();
        // One that nobody can read may have anything in it.
        fs::create_dir(folder.join("shut")).unwrap();
        let mode = |mode| {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(folder.join("shut"), fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let said = new_since_last(&kept(&now), &look(true), &folder);
        mode(0o755);
        assert!(said.unwrap().contains("shut (a folder that can't be read)"));

        for n in 0..12 {
            fs::create_dir_all(folder.join(format!("n{n}/.git"))).unwrap();
        }
        let said = new_since_last(&kept(&now), &look(true), &folder).unwrap();
        assert!(said.contains("and 2 more"), "{said}");
    }

    /// By git's own rule, and it's asked so that this stays true.
    #[test]
    fn a_folder_that_git_takes_for_its_own_is_found_without_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let found = || {
            let bares = gits_below(&folder, None).unwrap().bares.unwrap();
            let paths = bares.into_iter().map(|bare| bare.folder.path);
            let mut paths: Vec<_> = paths.collect();
            paths.sort();
            paths
        };
        fs::create_dir(folder.join("lib")).unwrap();
        for inside in [folder.clone(), folder.join("lib")] {
            assert!(found().is_empty());
            for part in ["objects", "refs"] {
                fs::create_dir(inside.join(part)).unwrap();
            }
            assert!(found().is_empty(), "these alone are nothing to git");
            // It follows no branch that's there, and that's enough.
            std::os::unix::fs::symlink("refs/heads/none", inside.join("HEAD")).unwrap();
            let asked = std::process::Command::new("git")
                .args(["-c", "safe.bareRepository=all", "rev-parse", "--git-dir"])
                .current_dir(&inside)
                .env("GIT_CEILING_DIRECTORIES", dir.path())
                .output()
                .unwrap();
            assert!(asked.status.success(), "{asked:?}");
            assert_eq!(found(), std::slice::from_ref(&inside));
            fs::remove_file(inside.join("HEAD")).unwrap();
        }
    }

    /// Many a Linux counts the times of its files in steps of a few milliseconds.
    fn a_moment_later() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    /// One that was there is known, until what it starts is another.
    #[test]
    fn a_known_one_is_new_once_what_it_starts_changed() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let bare = folder.join("tests/made-up");
        for part in ["objects", "refs", "hooks"] {
            fs::create_dir_all(bare.join(part)).unwrap();
        }
        for file in ["HEAD", "config", "hooks/post-checkout"] {
            fs::write(bare.join(file), "x").unwrap();
        }
        let look = || gits_below(&folder, None).unwrap();
        let before = look();
        fs::write(bare.join("objects/x"), "more").unwrap();
        fs::write(bare.join("HEAD"), "more").unwrap();
        assert_eq!(look().new_since(&before), None);
        for file in ["config", "hooks/post-checkout", "hooks/post-merge"] {
            let before = look();
            a_moment_later();
            fs::write(bare.join(file), "y").unwrap();
            assert_eq!(
                look().new_since(&before),
                Some(New::Bare(bare.clone())),
                "{file}"
            );
        }
        let away = folder.join("away");
        let before = look();
        fs::rename(&bare, &away).unwrap();
        assert_eq!(look().new_since(&before), Some(New::Bare(away)));
    }

    #[test]
    fn a_git_folder_that_was_away_and_came_back_another_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (folder, away) = (top.join("shop"), top.join("away"));
        let lib = folder.join("lib");
        fs::create_dir_all(lib.join(".git")).unwrap();
        fs::write(lib.join(".git/config"), "").unwrap();
        let before = gits_below(&folder, None).unwrap();
        fs::rename(&lib, &away).unwrap();
        fs::rename(&away, &lib).unwrap();
        assert_eq!(gits_below(&folder, None).unwrap().new_since(&before), None);
        fs::rename(&lib, &away).unwrap();
        fs::write(away.join(".git/config"), "[core]").unwrap();
        fs::rename(&away, &lib).unwrap();
        let new = gits_below(&folder, None).unwrap().new_since(&before);
        assert_eq!(new, Some(New::Bare(lib.join(".git"))));
    }

    /// A start has to read what the one before it kept.
    #[test]
    fn names_kept_as_paths_alone_are_still_known() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        fs::create_dir_all(folder.join("lib/.vscode")).unwrap();
        fs::write(folder.join("lib/CLAUDE.md"), "x").unwrap();
        let names = ["lib/.vscode", "lib/CLAUDE.md"].map(|name| folder.join(name));
        let old = serde_json::json!({ "found": [], "bares": [], "closed": [], "names": names });
        let now = bans_below(&folder, None, true).unwrap();
        assert_eq!(new_since_last(&old.to_string(), &now, &folder), None);
        let kept = serde_json::to_string(&now).unwrap();
        assert_eq!(serde_json::from_str::<Gits>(&kept).unwrap(), now);
        fs::write(folder.join("lib/.vscode/tasks.json"), "x").unwrap();
        fs::write(folder.join("lib/GEMINI.md"), "x").unwrap();
        let now = bans_below(&folder, None, true).unwrap();
        let said = new_since_last(&kept, &now, &folder).unwrap();
        assert!(
            said.contains("lib/.vscode") && said.contains("lib/GEMINI.md"),
            "{said}"
        );
        assert!(!said.contains("CLAUDE.md"), "{said}");
    }

    /// Each of these has the person's git start something, by a file that isn't in the folder's own list.
    #[test]
    fn whatever_a_git_further_down_leads_to_counts() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let folder = top.join("shop");
        let put = |file: &str, text: &str| {
            let file = top.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        for git in [
            "shop/lib/.git",
            "shop/lib/.git/modules/x/y",
            "real",
            "linked",
            "common",
        ] {
            for part in ["HEAD", "config", "objects/x", "refs/x", "hooks/x"] {
                put(&format!("{git}/{part}"), "x");
            }
        }
        put("shop/sub/.git", "gitdir: ../../real\n");
        put("real/commondir", "../common\n");
        fs::create_dir(folder.join("other")).unwrap();
        std::os::unix::fs::symlink(top.join("linked"), folder.join("other/.git")).unwrap();
        let look = || gits_below(&folder, None).unwrap();
        for (file, git) in [
            ("shop/lib/.git/modules/x/y/config", "lib/.git"),
            ("shop/lib/.git/modules/x/y/hooks/x", "lib/.git"),
            ("shop/lib/.git/modules/x/y/modules/z/HEAD", "lib/.git"),
            ("shop/lib/.git/rebase-merge/git-rebase-todo", "lib/.git"),
            ("shop/sub/.git", "sub/.git"),
            ("real/config", "sub/.git"),
            ("common/config", "sub/.git"),
            ("linked/hooks/new", "other/.git"),
        ] {
            put("shop/lib/.git/modules/x/y/modules/z/refs/x", "x");
            let before = look();
            assert_eq!(look().new_since(&before), None, "{file}");
            a_moment_later();
            put(file, "gitdir: ../../real\n");
            let new = Some(New::Bare(folder.join(git)));
            assert_eq!(look().new_since(&before), new, "{file}");
        }
    }

    #[test]
    fn a_link_out_is_told_until_git_finds_something_there() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (folder, out) = (top.join("shop"), top.join("out/deep"));
        for made in [&folder, &out, &folder.join("src")] {
            fs::create_dir_all(made).unwrap();
        }
        fs::write(top.join("a-file"), "").unwrap();
        let look = || gits_below(&folder, None).unwrap();
        let mut known = look();
        for (name, to) in [
            ("vendor", &*out),
            ("inside", &folder.join("src")),
            ("file", &top.join("a-file")),
            ("none", Path::new("nowhere")),
        ] {
            std::os::unix::fs::symlink(to, folder.join(name)).unwrap();
        }
        let vendor = folder.join("vendor");
        let now = look();
        assert_eq!(now.new_since(&known), None);
        assert_eq!(now.came_since(&known).collect::<Vec<_>>(), [&vendor]);
        known.knows_what_came(now);
        assert_eq!(look().came_since(&known).count(), 0);
        // Above where it leads.
        fs::create_dir(top.join("out/.git")).unwrap();
        let now = look();
        let new = Some(New::Link(vendor.clone()));
        assert_eq!(now.new_since(&known), new);
        // To be told is no yes to that.
        known.knows_what_came(now);
        assert_eq!(look().new_since(&known), new);
        assert!(
            all_new(&look(), &known, &folder, "order")
                .unwrap()
                .contains("vendor")
        );
        let known = look();
        assert_eq!(look().new_since(&known), None);
        fs::write(top.join("out/.git/config"), "x").unwrap();
        assert_eq!(look().new_since(&known), new);
    }

    /// The Mac's sandbox goes by paths, and asks nothing about what's in a folder that's moved.
    #[cfg(target_os = "macos")]
    #[test]
    fn what_comes_in_with_a_folder_thats_moved_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (shop, temp) = (top.join("shop"), top.join("temp"));
        fs::create_dir(&shop).unwrap();
        let before = bans_below(&shop, None, true).unwrap();
        let shut = shop.display();
        let rules = format!(
            "(version 1)(allow default)(deny file-write* \
             (regex #\"^{shut}/(.*/)?\\.git(/.*)?$\") (regex #\"^{shut}/(.*/)?CLAUDE\\.md$\"))"
        );
        let runs = |command: &str| {
            let mut run = std::process::Command::new("/usr/bin/sandbox-exec");
            run.args(["-p", &rules, "/bin/sh", "-c", command]);
            run.current_dir(&shop).stderr(std::process::Stdio::null());
            run.status().unwrap().success()
        };
        assert!(!runs("mkdir .git") && !runs("touch CLAUDE.md"));
        for (makes, is_git) in [("mkdir .git", true), ("touch CLAUDE.md", false)] {
            fs::create_dir(&temp).unwrap();
            assert!(runs(&format!("cd {temp:?} && {makes}")));
            assert!(runs(&format!("mv {temp:?} lib")));
            let now = bans_below(&shop, None, true).unwrap();
            let came: Vec<_> = now.came_since(&before).cloned().collect();
            match is_git {
                true => {
                    let git = New::Git(shop.join("lib/.git"));
                    assert_eq!(now.new_since(&before), Some(git));
                }
                false => {
                    assert_eq!(now.new_since(&before), None);
                    assert_eq!(came, [shop.join("lib/CLAUDE.md")]);
                }
            }
            fs::remove_dir_all(shop.join("lib")).unwrap();
        }
    }

    #[test]
    fn two_letters_that_a_disk_takes_for_others_are_known() {
        for (name, banned) in [(".GIT", ".git"), (".v\u{17f}code", ".vscode")] {
            assert!(is_called(OsStr::new(name), banned), "{name}");
        }
        assert!(!is_called(OsStr::new(".vécode"), ".vscode"));
    }

    fn whole(git: &Path) {
        for part in ["objects", "refs"] {
            fs::create_dir_all(git.join(part)).unwrap();
        }
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    /// Git is asked each time, so that our rule stays its own.
    #[test]
    fn a_git_folder_that_isnt_whole_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let git = folder.join(".git");
        whole(&git);
        let gits_word = || {
            let asked = std::process::Command::new("git")
                .args(["rev-parse", "--git-dir"])
                .current_dir(&folder)
                .env("GIT_CEILING_DIRECTORIES", &folder)
                .output();
            asked.unwrap().status.success()
        };
        let head = git.join("HEAD");
        let is_whole = || matches!(top_git(&folder), TopGit::Folder(_));
        for (text, goes) in [
            ("ref: refs/heads/main\n", true),
            ("ref:refs/heads/x", true),
            (&*"a1".repeat(20), true),
            ("ref: heads/main", false),
            ("main", false),
            ("", false),
        ] {
            fs::write(&head, text).unwrap();
            assert_eq!((is_whole(), gits_word()), (goes, goes), "{text:?}");
            assert_eq!(top_git_of_a_builder(&folder).is_ok(), goes);
        }
        fs::remove_file(&head).unwrap();
        assert!(!is_whole() && !gits_word());
        for (to, goes) in [("refs/heads/none", true), ("config", false)] {
            std::os::unix::fs::symlink(to, &head).unwrap();
            assert_eq!((is_whole(), gits_word()), (goes, goes), "{to}");
            fs::remove_file(&head).unwrap();
        }
        nix::unistd::mkfifo(&head, nix::sys::stat::Mode::S_IRWXU).unwrap();
        assert!(!is_whole(), "and it doesn't wait for a word");
        fs::remove_file(&head).unwrap();
        for part in ["objects", "refs"] {
            whole(&git);
            let may = |mode| {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = fs::Permissions::from_mode(mode);
                fs::set_permissions(git.join(part), mode).unwrap();
            };
            may(0o000);
            assert!(!is_whole() && !gits_word(), "{part}");
            may(0o755);
            assert!(is_whole() && gits_word());
        }
        // Beside it, and then git may go by that.
        whole(&folder);
        let why = top_git_of_a_builder(&folder).unwrap_err().to_string();
        assert!(why.contains("itself holds"), "{why}");
    }

    #[test]
    fn a_look_that_takes_too_long_says_so() {
        let home = Home::new();
        home.put("shop/x");
        let late = gits_below(&home.at("shop"), Some(Instant::now())).unwrap_err();
        assert!(late.is::<TooLong>(), "{late}");
    }

    #[test]
    fn a_folder_thats_too_wide_is_refused() {
        let home = Home::new();
        home.refused("", "your home folder");
        home.refused("..", "your home folder");
        for wide in ["/", home.dir.path().to_str().unwrap()] {
            assert!(check(Path::new(wide), &home.around).is_err(), "{wide}");
        }
        // It's a file system of its own on a Mac and on Linux, as a drive is.
        home.refused("/dev", "a whole drive");
        home.refused("nothing", "Can't find");
        home.put("a-file");
        home.refused("a-file", "isn't a folder");
    }

    #[test]
    fn a_folder_with_a_secret_is_refused() {
        let home = Home::new();
        for within in ["data", "data/yapp-agent", "data/yapp-agent/atlas"] {
            home.refused(within, "agents' tokens");
        }
        home.refused(".claude", "Claude Code's own settings");
        home.refused(".ssh", "your sign-ins");
        home.put("agents/bot/.yapp/bot-token");
        home.refused("agents/bot", "holds a bot's token");
    }

    #[test]
    fn a_link_doesnt_hide_where_it_leads() {
        use std::os::unix::fs::symlink;
        let home = Home::new();
        symlink(home.at("data/yapp-agent"), home.at("agents/link")).unwrap();
        home.refused("agents/link", "agents' tokens");
        symlink("/nowhere", home.at("agents/shop/.claude")).unwrap();
        home.check("agents/shop").unwrap();
        fs::remove_file(home.at("agents/shop/.claude")).unwrap();
        fs::create_dir(home.at("agents/shop/.claude")).unwrap();
        symlink("/nowhere", home.at("agents/shop/.claude/settings.json")).unwrap();
        home.refused("agents/shop", "settings of its own");
    }

    #[test]
    fn a_project_with_settings_of_its_own_is_refused() {
        for file in ["settings.json", "settings.local.json"] {
            let home = Home::new();
            home.put(&format!("agents/shop/.claude/{file}"));
            home.refused("agents/shop", file);
            // And from a folder further down, as Claude Code may look above.
            home.refused("agents/shop/src", file);
        }
        // The person's own aren't the project's: they stay out by the start line.
        let home = Home::new();
        home.put(".claude/settings.json");
        home.check("agents/shop").unwrap();
    }

    /// Each can start programs without a settings file: a skill is a plugin with hooks once it
    /// has a `.claude-plugin`, and all three can name hooks of their own.
    #[test]
    fn a_project_with_skills_agents_or_commands_is_refused() {
        for what in ["skills", "agents", "commands"] {
            let home = Home::new();
            home.put(&format!("agents/shop/.claude/{what}/x/SKILL.md"));
            home.refused("agents/shop", &format!(".claude/{what}"));
            home.refused("agents/shop/src", &format!(".claude/{what}"));
            // The person's own aren't the project's.
            let home = Home::new();
            home.put(&format!(".claude/{what}/x/SKILL.md"));
            home.check("agents/shop").unwrap();
        }
    }

    /// Plain `git status` of the person goes where these lead, and runs what the config there
    /// says.
    #[test]
    fn a_git_folder_that_leads_elsewhere_is_refused() {
        for file in [".git/commondir", "deep/er/.git/commondir"] {
            let home = Home::new();
            home.put("agents/shop/.git/config");
            home.put(&format!("agents/shop/{file}"));
            home.refused("agents/shop", "commondir");
        }
        // Also in the folder above that it belongs to.
        let home = Home::new();
        home.put("agents/shop/.git/commondir");
        home.refused("agents/shop/src", "commondir");
        // A Mac's disk doesn't tell capitals apart.
        for file in ["lib/.git", "deep/er/.git", "lib/.GIT"] {
            let home = Home::new();
            home.put("agents/shop/.git/config");
            home.put(&format!("agents/shop/{file}"));
            home.refused("agents/shop", file);
        }
        let home = Home::new();
        std::os::unix::fs::symlink(home.at("agents"), home.at("agents/shop/src/.git")).unwrap();
        home.refused("agents/shop", "src/.git");
    }

    #[test]
    fn a_path_the_agent_could_put_a_program_on_is_refused() {
        let home = Home::new();
        let shop = home.at("agents/shop");
        let refused = |path: &str, why: &str| {
            let said = path_is_outside(OsStr::new(path), &shop).unwrap_err();
            assert!(said.to_string().contains(why), "{path}: {said}");
        };
        let shop_bin = shop.join("bin");
        path_is_outside(OsStr::new("/usr/bin:/bin:/not/there"), &shop).unwrap();
        for empty in ["", ":/bin", "/bin:", "/bin::/usr/bin"] {
            refused(empty, "an empty entry");
        }
        for relative in [".", "node_modules/.bin", "~/bin"] {
            refused(&format!("/bin:{relative}"), relative);
        }
        // Whether it's there already or not.
        refused(
            &format!("/bin:{}", shop_bin.display()),
            shop_bin.to_str().unwrap(),
        );
        let link = home.at("bin");
        std::os::unix::fs::symlink(&shop, &link).unwrap();
        refused(&format!("/bin:{}", link.display()), link.to_str().unwrap());
    }

    #[test]
    fn the_sign_ins_are_those_in_use_and_the_ordinary_ones() {
        let mut around = Home::new().around;
        let home = around.home.clone();
        let ordinary = [
            home.join(".claude/.credentials.json"),
            home.join(".claude.json"),
        ];
        assert!(ordinary.iter().all(|file| around.sign_ins().contains(file)));
        around.claude = home.join(".claude-work");
        let sign_ins = around.sign_ins();
        for file in [
            &ordinary[0],
            &ordinary[1],
            &home.join(".claude-work/.credentials.json"),
            &home.join(".claude-work/.claude.json"),
        ] {
            assert!(sign_ins.contains(file), "{}: {sign_ins:?}", file.display());
        }
    }

    /// Claude Code makes it itself in a folder it works in, and the next order has to go in.
    #[test]
    fn what_claude_code_leaves_there_itself_is_no_setting() {
        let home = Home::new();
        fs::create_dir_all(home.at("agents/shop/.claude/.cc-writes")).unwrap();
        home.check("agents/shop").unwrap();
        for file in SETTINGS {
            let at = home.at("agents/shop/.claude").join(file);
            fs::write(&at, "").unwrap();
            home.refused("agents/shop", &format!(".claude/{file}"));
            fs::remove_file(&at).unwrap();
        }
    }

    #[test]
    fn a_linked_worktree_is_refused() {
        let home = Home::new();
        home.put("agents/shop/.git");
        home.refused("agents/shop", "linked worktree");
        home.refused("agents/shop/src", "linked worktree");
    }

    #[test]
    fn a_path_that_rules_read_another_way_is_refused() {
        let home = Home::new();
        for name in [
            "a*", "a?", "[a]", "{a}", "!a", "a\\b", "a\nb", "(a)", "a (2)",
        ] {
            fs::create_dir(home.at("agents").join(name)).unwrap();
            home.refused(&format!("agents/{name}"), "another way");
        }
        for name in ["my shop", "it's", "é"] {
            fs::create_dir(home.at("agents").join(name)).unwrap();
            home.check(&format!("agents/{name}")).unwrap();
        }
    }

    #[test]
    fn a_program_the_agent_could_change_is_refused() {
        let home = Home::new();
        let shop = home.at("agents/shop");
        is_outside(&home.at("bin/claude"), &shop).unwrap();
        assert!(is_outside(&shop.join("bin/claude"), &shop).is_err());
        {
            home.put("agents/shop/theirs");
            std::os::unix::fs::symlink(shop.join("theirs"), home.at("claude")).unwrap();
            assert!(is_outside(&home.at("claude"), &shop).is_err());
        }
        let link = |to: PathBuf, name: &str| {
            std::os::unix::fs::symlink(to, home.at(name)).unwrap();
            home.at(name)
        };
        // Not there yet, and a way that goes through the project and out again.
        let later = link(shop.join("later"), "later");
        assert!(is_outside(&later, &shop).is_err());
        link(home.at("bin"), "agents/shop/out");
        let through = link(shop.join("out/claude"), "through");
        assert!(is_outside(&through, &shop).is_err());
        let back = shop.join("../../bin/claude");
        assert!(is_outside(&back, &shop).is_err());
        let round = link(home.at("round"), "round");
        assert!(is_outside(&round, &shop).is_err());
        // Beside it, and links elsewhere, are fine.
        let elsewhere = link(PathBuf::from("bin/../bin/claude"), "elsewhere");
        is_outside(&elsewhere, &shop).unwrap();
        is_outside(&home.at("agents/shop-2/claude"), &shop).unwrap();
        is_outside(Path::new("/not/there"), &shop).unwrap();
        // A short one, as a person types it, counts from where they are.
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert!(is_outside(Path::new("Cargo.toml"), &here).is_err());
        assert!(is_outside(Path::new("not-there"), &here).is_err());
        is_outside(Path::new("Cargo.toml"), &shop).unwrap();
        if cfg!(target_os = "macos") {
            assert!(is_outside(&home.at("agents/SHOP/claude"), &shop).is_err());
        }
    }
}
