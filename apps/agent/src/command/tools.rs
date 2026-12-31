//! What the tools that people build with are for, by their usual words. It's no promise: a project's own
//! files say what its tests do, and whether `git` starts something more. So each is still asked about.

/// What somebody uses such a tool for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Use {
    /// It runs the project's tests.
    Tests,
    /// It runs the script of this name.
    Script(String),
    /// It looks at what changed, now or before.
    Looks,
    /// It puts changes into the history that's here.
    Keeps,
    /// It throws away changes that may be kept nowhere else.
    Discards,
    /// It sends what's here to where others get it.
    Sends { can_replace: bool },
}

/// Options of `git` that only say how it shows what it finds.
const SHOWS: [&str; 16] = [
    "-s",
    "-b",
    "-p",
    "-1",
    "-3",
    "-5",
    "-10",
    "--short",
    "--branch",
    "--stat",
    "--oneline",
    "--cached",
    "--staged",
    "--name-only",
    "--name-status",
    "--porcelain",
];

/// Nothing if we don't know it, or not with these `words`.
pub fn is_for(program: &str, words: &[String]) -> Option<Use> {
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    let (first, rest) = words.split_first().map_or(("", &[][..]), |(a, b)| (*a, b));
    let has_options = rest.iter().any(|word| word.starts_with('-'));
    match (program, first) {
        ("npm" | "pnpm" | "yarn", "test") | ("npm", "t") if rest.is_empty() => Some(Use::Tests),
        ("npm" | "pnpm" | "yarn", "run") => match rest {
            ["test"] => Some(Use::Tests),
            [script] if !has_options => Some(Use::Script((*script).to_owned())),
            _ => None,
        },
        ("node", "--test") | ("cargo" | "go", "test") if !has_options => Some(Use::Tests),
        ("pytest", _) if !first.starts_with('-') && !has_options => Some(Use::Tests),
        ("git", _) => git(first, rest),
        _ => None,
    }
}

fn git(first: &str, rest: &[&str]) -> Option<Use> {
    let mut options = rest.iter().filter(|word| word.starts_with('-'));
    let mut only = |known: &[&str]| options.all(|option| known.contains(option));
    match first {
        "status" | "diff" | "log" | "show" => only(&[&SHOWS[..], &["--"]].concat()),
        "add" => return only(&["-A", "--all", "-u", "--"]).then_some(Use::Keeps),
        "commit" => return only(&["-m", "-a", "-am"]).then_some(Use::Keeps),
        "restore" | "reset" | "clean" => return Some(Use::Discards),
        "checkout" if rest.first() == Some(&"--") => return Some(Use::Discards),
        "push" => {
            let is_plain = only(&["-u", "--set-upstream"]);
            let can_replace = !is_plain || rest.iter().any(|word| word.contains(['+', ':']));
            return Some(Use::Sends { can_replace });
        }
        _ => false,
    }
    .then_some(Use::Looks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_known_by_its_usual_words_alone() {
        let sends = |can_replace| Some(Use::Sends { can_replace });
        for (command, is) in [
            ("npm test", Some(Use::Tests)),
            ("npm run test", Some(Use::Tests)),
            ("npm run build", Some(Use::Script("build".into()))),
            ("node --test", Some(Use::Tests)),
            ("node --test test/price.test.js", Some(Use::Tests)),
            ("cargo test price", Some(Use::Tests)),
            ("pytest", Some(Use::Tests)),
            ("git status --short", Some(Use::Looks)),
            ("git diff -- src/price.js", Some(Use::Looks)),
            ("git log --oneline -5", Some(Use::Looks)),
            ("git add -A", Some(Use::Keeps)),
            ("git commit -m words", Some(Use::Keeps)),
            ("git restore src", Some(Use::Discards)),
            ("git reset --hard", Some(Use::Discards)),
            ("git checkout -- .", Some(Use::Discards)),
            ("git push -u origin main", sends(false)),
            ("git push --force", sends(true)),
            ("git push origin +main", sends(true)),
            ("git push origin :main", sends(true)),
            // These do something else, or more.
            ("npm", None),
            ("npm install", None),
            ("npm test --script-shell=x", None),
            ("npm run --prefix x", None),
            ("node a.js", None),
            ("node --test --import x", None),
            ("cargo test --config x", None),
            ("pytest -p x", None),
            ("git", None),
            ("git -c core.pager=x diff", None),
            ("git diff --output=a", None),
            ("git diff --ext-diff", None),
            ("git commit --amend", None),
            ("git checkout main", None),
            ("make test", None),
        ] {
            let mut words = command.split(' ').map(str::to_owned);
            let program = words.next().unwrap();
            assert_eq!(
                is_for(&program, &words.collect::<Vec<_>>()),
                is,
                "{command}"
            );
        }
    }
}
