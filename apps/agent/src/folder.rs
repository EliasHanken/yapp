//! The one folder an agent works in, and which can't be it. Asked by [`crate::setup`] and
//! again at every start, as a folder changes.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// Settings that a project brings along for Claude Code. Their hooks, `env` and
/// `apiKeyHelper` run outside the sandbox.
const SETTINGS: [&str; 2] = ["settings.json", "settings.local.json"];
/// Folders in a person's home that hold sign-ins and keys.
const SIGN_INS: [&str; 3] = [".ssh", ".gnupg", ".aws"];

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
    /// On this computer, with all agents' own folders in `agents`.
    pub fn here(agents: &Path) -> Result<Around> {
        let home = dirs::home_dir().context("This computer names no home folder")?;
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        Ok(Around {
            claude: real(&claude.unwrap_or_else(|| home.join(".claude"))),
            agents: real(agents),
            home: real(&home),
        })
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
    // They mean something else in Claude Code's rules, so a wall would stand elsewhere.
    let odd = |c: char| c.is_control() || "*?[]{}!\\".contains(c);
    if folder.to_str().is_none_or(|path| path.contains(odd)) {
        bail!(
            "The path of the folder has a sign in it that Claude Code's rules read another way \
             (such as * ? [ ] {{ }} ! \\). Pick a folder without."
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
    if let Some(git) = git_of(&folder)
        && !fs::symlink_metadata(&git).is_ok_and(|git| git.is_dir())
    {
        bail!(
            "{shown} is a linked worktree of git, or a submodule: its git folder is somewhere \
             else. Make the agent a clone of its own."
        );
    }
    no_settings_of_its_own(&folder, &around.home)?;
    Ok(folder)
}

/// Whether `folder`, or one it's in up to `home`, brings settings of its own for Claude Code.
pub fn no_settings_of_its_own(folder: &Path, home: &Path) -> Result<()> {
    let up = folder.ancestors().take_while(|above| *above != home);
    let mut files = up.flat_map(|above| SETTINGS.map(|file| above.join(".claude").join(file)));
    if let Some(file) = files.find(|file| is_there(file)) {
        bail!(
            "This project has settings of its own for Claude Code, and those can start programs \
             outside the sandbox: {}. Take the file away, or pick another folder.",
            file.display()
        );
    }
    Ok(())
}

/// Not whether `program` can be changed by whoever works in `folder`.
pub fn is_outside(program: &Path, folder: &Path) -> Result<()> {
    if program.starts_with(folder) || real(program).starts_with(folder) {
        bail!(
            "{} lies in the agent's folder, so the agent could change it. Pick another folder.",
            program.display()
        );
    }
    Ok(())
}

/// Also a link that leads nowhere. What can't be told counts as there.
fn is_there(path: &Path) -> bool {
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
    fn a_project_is_taken_by_its_real_path() {
        let home = Home::new();
        let shop = home.at("agents/shop");
        assert_eq!(home.check("agents/shop").unwrap(), shop);
        assert_eq!(home.check("agents/../agents/shop").unwrap(), shop);
        // Notes and skills are no settings.
        home.put("agents/shop/.claude/skills/x.md");
        fs::create_dir(home.at("agents/shop/.git")).unwrap();
        home.check("agents/shop").unwrap();
        home.check("agents/shop/src").unwrap();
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
        for name in ["a*", "a?", "[a]", "{a}", "!a", "a\\b", "a\nb"] {
            fs::create_dir(home.at("agents").join(name)).unwrap();
            home.refused(&format!("agents/{name}"), "another way");
        }
        for name in ["my shop", "shop (2)", "it's", "é"] {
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
    }
}
