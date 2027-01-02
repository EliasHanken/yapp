//! What the git of whoever sits here takes for a git folder. An agent can only write in its project, and the
//! person's own git reads there. They close that by a setting of theirs, which we never make for them.

use std::process::{Command, Stdio};
use std::time::Duration;

use crate::look::answer_of;

const PATIENCE: Duration = Duration::from_secs(5);

/// The line for their terminal.
pub const SETS_IT: &str = "git config --global safe.bareRepository explicit";

/// For the person of a Builder, if they haven't set it or git doesn't say.
pub fn word() -> Option<String> {
    let mut git = Command::new("git");
    (!is_explicit(&mut git)).then(|| {
        format!(
            "One step that only you can take, once: {SETS_IT}\n\
             Without it your own git, and a prompt that shows the branch, take any folder for one of git's \
             that looks like it, and start the programs that its settings name. An agent can write such a \
             folder. We look for them after each step, but by then it's there."
        )
    })
}

fn is_explicit(git: &mut Command) -> bool {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            git.env_remove(name);
        }
    }
    // In no project, so that none has a say.
    git.args(["config", "--get", "safe.bareRepository"])
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    answer_of(git, PATIENCE).is_some_and(|said| said.trim() == "explicit")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_their_own_word_counts() {
        let home = tempfile::tempdir().unwrap();
        let says = || {
            let mut git = Command::new("git");
            git.env("HOME", home.path()).env("GIT_CONFIG_NOSYSTEM", "1");
            git.env_remove("XDG_CONFIG_HOME");
            is_explicit(&mut git)
        };
        assert!(!says());
        for (value, is) in [("all", false), ("explicit", true)] {
            let text = format!("[safe]\n\tbareRepository = {value}\n");
            std::fs::write(home.path().join(".gitconfig"), text).unwrap();
            assert_eq!(says(), is, "{value}");
        }
    }
}
