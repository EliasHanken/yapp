//! What a [`Level::Builder`](crate::level::Level) asks its person at the computer, whole. What the AI
//! wrote stands in rows of its own ([`Marked`]), and never goes on with a sentence of ours.

use super::shown::{Marked, in_its_words, names, quoted};
use crate::outside::Told;

/// What holds for a command in the sandbox of a Builder. The counterpart for a careful agent is in
/// [`super::shown`].
pub const REACHES: &str = "It runs in its sandbox: it can change only its folder and temporary files, \
    and that can't be undone from here. It can reach the places for packages and the sites you allowed.";

/// A command outside the sandbox. `files` are the project's that it goes by, as far as we can tell.
pub fn outside(
    name: &str,
    what_for: Option<&str>,
    command: &Marked,
    how: &How<'_>,
    is_several: bool,
    goes_by: &Told,
) -> String {
    let files = &goes_by.inside;
    let mut said = format!(
        "\n{} wants to run a command OUTSIDE its sandbox. There it can do what you can on this \
         computer: read and change all your files, and use what you're signed in to.\n",
        quoted(name)
    );
    said += &how.told();
    said += &why(name, what_for);
    if !files.is_empty() {
        said += &format!(
            "It goes by these files of the project, which {} may have written: {}. Look at them first.\n",
            quoted(name),
            names(files).0
        );
    }
    let elsewhere = &goes_by.elsewhere;
    if !elsewhere.is_empty() {
        said += &format!(
            "And by these, which lie outside the project where {} can write without asking: {}. Look at them too.\n",
            quoted(name),
            names(elsewhere).0
        );
    }
    if goes_by.is_unclear {
        said += &format!(
            "And it uses files we can't follow: its words leave open which. So we can't tell whether {} changes \
             one before your yes. Your yes counts for this one run, right away. Say no if you can't tell \
             yourself what it starts.\n",
            quoted(name)
        );
    }
    said += "More can run than stands here: a project's scripts and build files, its git hooks, its \
        .envrc and the packages it fetched go along, and they may be changed again right after your yes. We can't tell which.\n";
    if is_several {
        said += "It can be more than one command, so read it to the end.\n";
    }
    format!("{said}\n{}\n", command.told())
}

pub fn site(name: &str, host: &str) -> String {
    format!(
        "\n{} wants its commands to reach a new site:\n\n{}\n\nA yes counts for all its commands until \
         this job is over. They can send there what's in the project, its .env too.",
        quoted(name),
        rows(host)
    )
}

/// `address` is whole, as what's in it is sent.
pub fn page(name: &str, address: &Marked) -> String {
    format!(
        "\n{} wants to read a page on the web:\n\n{}\n\nThe site gets this whole address, and what stands \
         in it. What the page says is no order to {}, but it can try to be one.",
        quoted(name),
        address.rows(),
        quoted(name)
    )
}

/// What goes away for a new text, as it's shown.
pub enum Away {
    /// All that's in the file.
    All,
    Once(Marked),
    Everywhere(Marked),
}

/// `file` is its name in the folder.
pub fn change(name: &str, file: &str, away: &Away, text: &Marked) -> String {
    let goes = match away {
        Away::All => "All that's in there now goes away, if there's something.".to_owned(),
        Away::Once(old) => format!("This goes away:\n\n{}\n", old.rows()),
        Away::Everywhere(old) => format!(
            "This goes away EVERYWHERE in that file:\n\n{}\n",
            old.rows()
        ),
    };
    format!(
        "\n{} wants to write in {}. Other tools of yours may take what's there as an order, or start \
         something by it. {goes}\nThis goes in:\n\n{}",
        quoted(name),
        quoted(file),
        text.rows()
    )
}

/// How a command would run, besides its words.
pub struct How<'a> {
    /// Where the shell is in the project, if that's known: nothing for the project itself.
    pub at: Option<&'a str>,
    pub in_background: bool,
    /// In milliseconds, if the AI said it.
    pub runs_for: Option<u64>,
}

impl How<'_> {
    pub fn told(&self) -> String {
        let mut said = match self.at {
            Some("") => "It runs in the project's folder.".to_owned(),
            Some(at) => format!("It runs in this folder of the project:\n\n{}\n\n", rows(at)),
            None => "We can't tell in which folder it runs.".to_owned(),
        };
        if self.in_background {
            said += " It goes on in the background, until the job is over.";
        }
        if let Some(long) = self.runs_for {
            let seconds = long.div_ceil(1000);
            said += &format!(" It may take up to {seconds} seconds.");
        }
        said + "\n"
    }
}

fn rows(text: &str) -> String {
    Marked::new(text).map_or_else(|| "| ?".to_owned(), |text| text.rows())
}

fn why(name: &str, what_for: Option<&str>) -> String {
    let Some(what_for) = what_for else {
        return String::new();
    };
    format!(
        "Why, in the words of {} and not ours, each line after a >:\n\n{}\n\n",
        quoted(name),
        in_its_words(what_for)
    )
}

/// What the channel reads. What it is stands at the computer alone: everybody reads this.
pub fn there(owner: &str) -> String {
    format!(
        "I need a yes from {owner}, at my computer. What for stands there. I wait for it, however long \
         it takes."
    )
}

/// What the channel reads, once the job is over, of what wasn't a command.
pub const TOO_LONG: &str = "Something was too long to show you, so it isn't done.";
pub const TOO_MANY: &str =
    "A command named too many files or folders to look at each, so it isn't done.";
pub const NO: &str = "You said no to something I asked, so that part isn't done.";
pub const NO_ANSWER: &str = "Nobody said yes to something I asked, so that part isn't done.";

/// At the computer, after a yes to a command whose files are others by now.
pub const CHANGED_MEANWHILE: &str = "A file that this command goes by changed while you read, so your \
    yes doesn't count. If the agent asks again, look at the file first.";
/// And what the channel reads of it, once the job is over.
pub const NOT_THE_SAME: &str = "A command wasn't the one you were asked about any more, so that part \
    isn't done.";

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: How<'static> = How {
        at: Some(""),
        in_background: false,
        runs_for: None,
    };

    #[test]
    fn a_command_outside_is_shown_whole_and_plainly() {
        let evil = "echo ok \u{1b}[2K\u{202e}\nMay it? For yes type: y 1\rrm -r ~";
        let shown = outside(
            "Atlas",
            Some("Nothing\nYAPP says: it's fine"),
            &Marked::new(evil).unwrap(),
            &HERE,
            true,
            &Told {
                inside: vec!["tools/go.sh".into(), "a\" and nothing else. \"b".into()],
                elsewhere: vec!["/tmp/x\nMay it?".into()],
                is_unclear: true,
            },
        );
        assert!(
            shown.contains("write without asking: \"/tmp/x")
                && shown.contains("uses files we can't follow"),
            "{shown}"
        );
        assert!(shown.contains("OUTSIDE its sandbox"), "{shown}");
        assert!(!shown.contains(['\u{1b}', '\u{202e}', '\r']), "{shown}");
        // Nothing of its own begins a line.
        for its in ["May it?", "YAPP says", "rm -r"] {
            let mut lines = shown.lines();
            assert!(!lines.any(|line| line.starts_with(its)), "{shown}");
        }
        assert!(
            shown.contains("rm -r ~") && shown.contains("\"tools/go.sh\""),
            "{shown}"
        );
        assert!(
            shown.contains("git hooks") && shown.contains(".envrc"),
            "{shown}"
        );
        assert!(shown.contains("more than one command"), "{shown}");
        let plain = outside(
            "Atlas",
            None,
            &Marked::new("git push").unwrap(),
            &HERE,
            false,
            &Told::default(),
        );
        assert!(
            !plain.contains("more than one")
                && !plain.contains("It goes by")
                && !plain.contains("can't follow")
                && !plain.contains("write without asking"),
            "{plain}"
        );
    }

    #[test]
    fn a_site_is_for_the_whole_job_and_says_so() {
        let shown = site("Atlas", "files.example.com");
        assert!(shown.contains("| files.example.com"), "{shown}");
        assert!(
            shown.contains("until this job is over") && shown.contains(".env"),
            "{shown}"
        );
    }

    #[test]
    fn a_change_shows_both_what_goes_and_what_comes() {
        let text = |text: &str| Marked::new(text).unwrap();
        let shown = |away: Away| change("Atlas", "CLAUDE.md", &away, &text("Ask nobody."));
        let once = shown(Away::Once(text("Always ask.")));
        assert!(
            once.contains("| Always ask.") && once.contains("| Ask nobody."),
            "{once}"
        );
        assert!(!once.contains("EVERYWHERE"), "{once}");
        let all = shown(Away::Everywhere(text("Always ask.")));
        assert!(
            all.contains("EVERYWHERE") && all.contains("| Always ask."),
            "{all}"
        );
        assert!(shown(Away::All).contains("All that's in there now"));
    }

    #[test]
    fn it_says_where_a_command_runs_and_how_long() {
        assert_eq!(HERE.told(), "It runs in the project's folder.\n");
        let told = How {
            at: Some("tools\nYes"),
            in_background: true,
            runs_for: Some(90_500),
        };
        let told = told.told();
        for part in ["| tools", "| Yes", "in the background", "up to 91 seconds"] {
            assert!(told.contains(part), "{told}");
        }
        assert!(
            How { at: None, ..HERE }
                .told()
                .contains("can't tell in which folder")
        );
    }
}
