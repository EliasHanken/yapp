//! Text in letters of one width on a page: code, a log, what a program printed.

mod ansi;

use yapp_protocol::lines::{self, Ink, LineMark, Run};

/// A file or a log on a page ([`super::PanelPage::lines`]). With two or more, each gets a tab.
///
/// ```
/// # use yapp_bot::{Line, PanelPage, Sheet, types::{Ink, LineMark}};
/// let change = Sheet::new("change", "server.rs")
///     .line(Line::new("let seats = 8;").number(41).mark(LineMark::Removed))
///     .line(Line::default().ink("let", Ink::Purple).text(" seats = 10;").number(41).mark(LineMark::Added));
/// let build = Sheet::new("build", "Build").lines(["Compiling", "Done"]);
/// assert!(PanelPage::new().lines([change, build]).problems().is_empty());
/// ```
///
/// - **At most** 8 sheets in a block, and 200 lines of 400 characters on a page: show the last
///   ones, or the part that matters.
/// - **Everyone who sees the panel can read it.** Leave out keys, passwords and addresses:
///   nothing looks for them on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet(pub(super) lines::Sheet);

impl Sheet {
    /// `id` is your own name for it, once on the page and without spaces: people stay on
    /// the tab they're reading by it. `title` is what the tab says, up to 40 characters.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Sheet {
        Sheet(lines::Sheet {
            id: id.into(),
            title: title.into(),
            ..lines::Sheet::default()
        })
    }

    /// A sheet whose lines come live: none stand on the page, and nothing of them is kept.
    /// People follow them as your bot writes them ([`crate::LiveLines`], with the same `id`),
    /// while somebody looks. Don't give it lines here: the server refuses a page that has them.
    ///
    /// Only for a bot that [runs](crate::Bot::run) on the gateway: one behind webhooks can't
    /// hear that somebody looks.
    pub fn live(id: impl Into<String>, title: impl Into<String>) -> Sheet {
        let mut sheet = Sheet::new(id, title);
        sheet.0.live = true;
        sheet
    }

    /// One more line, under those it has: words, or a [`Line`].
    pub fn line(mut self, line: impl Into<Line>) -> Sheet {
        self.0.lines.push(line.into().0);
        self
    }

    /// One more for each of `lines`.
    pub fn lines<L: Into<Line>>(self, lines: impl IntoIterator<Item = L>) -> Sheet {
        lines.into_iter().fold(self, Sheet::line)
    }
}

/// A line of a [`Sheet`], built from left to right.
///
/// Spaces before the words stay, and a tab becomes spaces. A line too long is cut, and what
/// nobody could see in it is written out, like `‹U+202E›`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line(pub(super) lines::Line);

impl Line {
    pub fn new(text: impl Into<String>) -> Line {
        Line::default().text(text)
    }

    /// A line as a program prints it for a terminal. Its colours stay as [`Ink`]s, bold as
    /// [`Ink::Strong`]; whatever else it tells a terminal to do is left out.
    pub fn from_ansi(printed: &str) -> Line {
        Line(lines::Line {
            text: ansi::runs(printed),
            ..lines::Line::default()
        })
    }

    /// More words after those it has.
    pub fn text(self, text: impl Into<String>) -> Line {
        self.with(Run::plain(text))
    }

    /// The same, in a colour. It only decorates: what matters about a line is its
    /// [`mark`](Self::mark).
    pub fn ink(self, text: impl Into<String>, ink: Ink) -> Line {
        self.with(Run {
            text: text.into(),
            ink: Some(ink).filter(|ink| *ink != Ink::Unknown),
        })
    }

    /// Its number in the file.
    pub fn number(mut self, n: u32) -> Line {
        self.0.n = Some(n);
        self
    }

    /// What matters about it: a sign before it, which is read aloud too.
    pub fn mark(mut self, mark: LineMark) -> Line {
        self.0.mark = Some(mark).filter(|mark| *mark != LineMark::Unknown);
        self
    }

    fn with(mut self, run: Run) -> Line {
        self.0.text.push(run);
        self
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Line {
        Line::new(text)
    }
}

impl From<String> for Line {
    fn from(text: String) -> Line {
        Line::new(text)
    }
}
