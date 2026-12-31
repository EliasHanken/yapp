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
    /// It deletes the files that `git` doesn't keep. With `ignored` also those it was told to leave out.
    Cleans { ignored: bool },
    /// It sends what's here to where the project's settings say.
    Sends { can_replace: bool },
}

/// What's known of where it runs.
pub trait Place {
    /// Whether `file` is in the project.
    fn has(&self, file: &str) -> bool;
    /// Whether `git` can take `name` for no folder, wherever it looks: that could bring its own programs.
    fn is_no_folder(&self, name: &str) -> bool;
}

/// Options of `git` that only say how it shows what it finds.
const SHOWS: [&str; 17] = [
    "--",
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
pub fn is_for(program: &str, words: &[String], place: &impl Place) -> Option<Use> {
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
        ("cargo", "test") if !has_options => Some(Use::Tests),
        ("node", "--test") if !has_options && rest.iter().all(|file| place.has(file)) => {
            Some(Use::Tests)
        }
        // Any other word is the name of a package, from anywhere.
        ("go", "test") if matches!(rest, [] | ["./..."]) => Some(Use::Tests),
        ("pytest", _)
            if words
                .iter()
                .all(|file| !file.starts_with('-') && place.has(file)) =>
        {
            Some(Use::Tests)
        }
        ("git", _) => git(first, rest, place),
        _ => None,
    }
}

/// Every option that it's known with is named here: others can start a program.
fn git(first: &str, rest: &[&str], place: &impl Place) -> Option<Use> {
    let options: Vec<_> = rest.iter().filter(|word| word.starts_with('-')).collect();
    let only = |known: &[&str]| options.iter().all(|option| known.contains(option));
    let has = |some: &[&str]| options.iter().any(|option| some.contains(option));
    match first {
        "status" | "diff" | "log" | "show" => {
            // Of two files anywhere it says how they differ.
            let leads_out =
                |word: &&str| word.starts_with('/') || word.split('/').any(|w| w == "..");
            (only(&SHOWS) && !rest.iter().any(leads_out)).then_some(Use::Looks)
        }
        "add" => only(&["-A", "--all", "-u", "--"]).then_some(Use::Keeps),
        "commit" => only(&["-m", "-a", "-am"]).then_some(Use::Keeps),
        "restore" => only(&["-W", "--worktree", "--"]).then_some(Use::Discards),
        "reset" => (only(&["--hard"]) && has(&["--hard"])).then_some(Use::Discards),
        "clean" => {
            let all = ["-f", "-d", "-x", "-fd", "-df", "-fx", "-fdx", "-dfx"];
            let ignored = options.iter().any(|option| option.contains('x'));
            (only(&all) && !options.is_empty()).then_some(Use::Cleans { ignored })
        }
        "checkout" => (rest.first() == Some(&"--")).then_some(Use::Discards),
        "push" => {
            let plain = ["-u", "--set-upstream", "--tags", "--all"];
            let replaces = ["--force", "-f", "--force-with-lease", "--delete", "-d"];
            let mut names = rest.iter().filter(|word| !word.starts_with('-'));
            // Where it goes stands in the project's settings. An address could start a program.
            let is_a_name = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            let to = names.next().unwrap_or(&"origin");
            let is_named = to.chars().all(is_a_name) && place.is_no_folder(to);
            let what: Vec<_> = names.collect();
            let is_known = only(&[plain.as_slice(), &replaces].concat());
            let can_replace = has(&replaces) || what.iter().any(|one| one.contains(['+', ':']));
            let is_plain = what.iter().all(|one| !one.contains("::"));
            (is_known && is_named && is_plain).then_some(Use::Sends { can_replace })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Anywhere;

    impl Place for Anywhere {
        fn has(&self, _: &str) -> bool {
            true
        }

        fn is_no_folder(&self, name: &str) -> bool {
            name != "folder"
        }
    }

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
            ("git push -u origin feat/a:feat/a", sends(true)),
            ("git push --force-with-lease", sends(true)),
            ("git push -d origin old", sends(true)),
            ("git push --tags", sends(false)),
            ("git clean -fd", Some(Use::Cleans { ignored: false })),
            ("git clean -fdx", Some(Use::Cleans { ignored: true })),
            ("git clean -f -x", Some(Use::Cleans { ignored: true })),
            ("git push folder main", None),
            // These start a program, by an option or by the address.
            ("git push --receive-pack=./x origin", None),
            ("git push --receive-pack ./x origin", None),
            ("git push --exec=./x origin", None),
            ("git push --force --exec=./x", None),
            ("git push ext::sh", None),
            ("git push -u ext::sh main", None),
            ("git push --repo=ext::sh", None),
            ("git push origin ext::sh", None),
            // One that nobody named, and where it leads stands in the command alone.
            ("git push https://evil.example/a main", None),
            ("git push git@evil.example:a", None),
            ("git push ../a", None),
            ("git push -o x", None),
            ("git fetch", None),
            ("git fetch --upload-pack=./x origin", None),
            ("git fetch ext::sh", None),
            ("git pull --upload-pack ./x", None),
            ("git clone -u ./x a", None),
            ("git clone ext::sh", None),
            ("git ls-remote --upload-pack=./x", None),
            ("git -c core.sshCommand=./x push", None),
            ("git --config-env=core.sshCommand=X push", None),
            ("git --exec-path=. status", None),
            ("git --exec-path . status", None),
            ("git -C /tmp push", None),
            ("git -p diff", None),
            ("git reset --soft", None),
            ("git restore --staged a", None),
            ("git clean -i", None),
            ("git restore --pathspec-from-file=a", None),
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
            ("git diff /etc/hosts a", None),
            ("git diff ../a b", None),
            ("git diff main..HEAD", Some(Use::Looks)),
            ("git commit --amend", None),
            ("git checkout main", None),
            ("make test", None),
        ] {
            let mut words = command.split(' ').map(str::to_owned);
            let program = words.next().unwrap();
            assert_eq!(
                is_for(&program, &words.collect::<Vec<_>>(), &Anywhere),
                is,
                "{command}"
            );
        }
    }
}
