//! Says in the window's title that this terminal is shared, as the app's window may be
//! behind it. In the title and nowhere else: a line of our own would land in whatever
//! program is on the screen.
//!
//! The words are always the same. The app has no way to send text to a terminal
//! ([`yapp_terminal::local::Tell`]), and the room's name, which others choose, isn't worth one.
//!
//! What was there before waits on the terminal's own stack of titles (`22;2t`, `23;2t`).
//! One without a stack skips that, so the title is emptied first: it must never go on saying
//! "shared". Programs use the same stack, and what they put on it is counted.

/// Puts the title on the stack.
const KEEP: &str = "\x1b[22;2t";
const SET: &str = "\x1b]2;Shared in YAPP\x07";
/// Empties the title, which gives most terminals their usual one back.
const EMPTY: &str = "\x1b]2;\x07";
/// Takes the title off the stack.
const BACK: &str = "\x1b[23;2t";
/// Puts the title back after a program was cut off.
pub const RESET: &[u8] = b"\x1b]2;\x07\x1b[23;2t";

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Where in the output we are.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum At {
    /// Between two characters or sequences.
    #[default]
    Text,
    /// In a character that so many more bytes belong to.
    Character(u8),
    Escape,
    /// After `ESC [`, with the beginning of what follows.
    Control(Start),
    /// In a sequence that carries text. `osc`: it's an OSC, which a BEL ends too, and this
    /// is how it begins.
    Inside {
        osc: Option<Start>,
    },
}

/// The first bytes of a sequence: enough to know those about titles.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Start {
    bytes: [u8; 6],
    len: usize,
}

impl Start {
    fn add(&mut self, b: u8) {
        if let Some(place) = self.bytes.get_mut(self.len) {
            *place = b;
        }
        self.len += 1;
    }

    /// All of it, if it isn't longer than what is kept.
    fn whole(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }

    fn sets_a_title(&self) -> bool {
        self.bytes.starts_with(b"0;") || self.bytes.starts_with(b"2;")
    }
}

/// The title, and where the output stopped.
#[derive(Debug, Default)]
pub struct Title {
    at: At,
    /// It says "shared".
    shown: bool,
    /// The one from before is on the stack.
    kept: bool,
    /// Titles that programs put on the stack above it.
    above: u32,
    /// A program put another in its place.
    replaced: bool,
}

impl Title {
    /// Follows `output`, which the terminal was given.
    pub fn follow(&mut self, output: &[u8]) {
        let mut rest = output;
        while let Some((&b, after)) = rest.split_first() {
            rest = after;
            self.at = match (self.at, b) {
                (_, ESC) => {
                    self.inside_ends();
                    At::Escape
                }
                (At::Text | At::Character(_), 0xc2..=0xdf) => At::Character(1),
                (At::Text | At::Character(_), 0xe0..=0xef) => At::Character(2),
                (At::Text | At::Character(_), 0xf0..=0xf4) => At::Character(3),
                (At::Character(more @ 2..), 0x80..=0xbf) => At::Character(more - 1),
                (At::Text | At::Character(_), _) => {
                    // Most of what is printed.
                    let special = |b: &u8| *b == ESC || *b >= 0x80;
                    rest = &rest[rest.iter().position(special).unwrap_or(rest.len())..];
                    At::Text
                }
                (_, CAN | SUB) => At::Text,
                (At::Escape, b'[') => At::Control(Start::default()),
                (At::Escape, b']') => At::Inside {
                    osc: Some(Start::default()),
                },
                (At::Escape, b'P' | b'X' | b'^' | b'_') => At::Inside { osc: None },
                // More of it comes, or a control character that acts at once.
                (At::Escape, 0..0x30) => At::Escape,
                (At::Escape, _) => At::Text,
                (At::Control(start), 0x40..=0x7e) => {
                    if b == b't' {
                        self.stack(start.whole());
                    }
                    At::Text
                }
                (At::Control(mut start), _) => {
                    start.add(b);
                    At::Control(start)
                }
                (At::Inside { osc: Some(_) }, BEL) => {
                    self.inside_ends();
                    At::Text
                }
                (
                    At::Inside {
                        osc: Some(mut start),
                    },
                    _,
                ) => {
                    start.add(b);
                    At::Inside { osc: Some(start) }
                }
                (At::Inside { osc: None }, _) => self.at,
            };
        }
    }

    fn inside_ends(&mut self) {
        if let At::Inside { osc: Some(start) } = self.at {
            self.replaced |= start.sets_a_title();
        }
    }

    /// A program moved a title on or off the stack.
    fn stack(&mut self, what: &[u8]) {
        match what {
            b"22" | b"22;0" | b"22;2" if self.kept => self.above += 1,
            b"23" | b"23;0" | b"23;2" => {
                // Without one above, it took ours.
                self.kept &= self.above > 0;
                self.above = self.above.saturating_sub(1);
                self.replaced = true;
            }
            _ => {}
        }
    }

    /// What the terminal has to be given now so that its title says whether it's `shared`.
    /// Empty if it does, or if a program is in the middle of something.
    pub fn say(&mut self, shared: bool) -> String {
        if self.at != At::Text {
            return String::new();
        }
        let was_shown = std::mem::replace(&mut self.shown, shared);
        let replaced = std::mem::take(&mut self.replaced);
        if shared {
            let keep = if self.kept { "" } else { KEEP };
            self.kept = true;
            return match was_shown && !replaced && keep.is_empty() {
                true => String::new(),
                false => format!("{keep}{SET}"),
            };
        }
        if self.kept && self.above == 0 {
            self.kept = false;
            return format!("{EMPTY}{BACK}");
        }
        // The one from before is below a program's. Until that comes off, it says nothing.
        String::from(if was_shown { EMPTY } else { "" })
    }

    /// Puts the title from before back, now that no program is left.
    pub fn finish(&mut self) -> String {
        match std::mem::take(&mut self.kept) {
            true => format!("{EMPTY}{}", BACK.repeat(self.above as usize + 1)),
            false => String::new(),
        }
    }
}

/// Whether this terminal knows titles; one that doesn't might print them.
pub fn known() -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    // Every console on Windows has one, and none says what it is.
    cfg!(windows) || !matches!(term.as_str(), "" | "dumb" | "linux")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use alacritty_terminal::event::{Event, EventListener};
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::grid::Size;

    const SIZE: Size = Size { cols: 20, rows: 5 };
    const SHARED: &str = "Shared in YAPP";

    /// The title of a window, as told by its terminal.
    #[derive(Clone, Default)]
    struct Told(Arc<Mutex<String>>);

    impl EventListener for Told {
        fn send_event(&self, event: Event) {
            *self.0.lock().unwrap() = match event {
                Event::Title(title) => title,
                Event::ResetTitle => String::new(),
                _ => return,
            };
        }
    }

    /// A window, and what goes on in it.
    struct Window {
        term: Term<Told>,
        parser: Processor,
        told: Told,
        title: Title,
    }

    impl Window {
        fn new() -> Window {
            let told = Told::default();
            Window {
                term: Term::new(Config::default(), &SIZE, told.clone()),
                parser: Processor::new(),
                told,
                title: Title::default(),
            }
        }

        /// A program prints `output`; the terminal is `shared` by the end of it.
        fn prints(&mut self, output: &[u8], shared: bool) -> String {
            self.parser.advance(&mut self.term, output);
            self.title.follow(output);
            let say = self.title.say(shared);
            self.parser.advance(&mut self.term, say.as_bytes());
            self.told.0.lock().unwrap().clone()
        }

        fn ends(&mut self) -> String {
            let last = self.title.finish();
            self.parser.advance(&mut self.term, last.as_bytes());
            self.told.0.lock().unwrap().clone()
        }

        fn screen(&self) -> String {
            let grid = self.term.grid();
            let cells = (0..grid.screen_lines()).flat_map(|line| {
                let row = &grid[Line(line as i32)];
                (0..grid.columns()).map(move |column| &row[Column(column)])
            });
            format!("{:?} {:?}", grid.cursor.point, cells.collect::<Vec<_>>())
        }
    }

    #[test]
    fn the_title_says_it_while_its_shared_and_is_put_back() {
        let mut w = Window::new();
        assert_eq!(w.prints(b"\x1b]0;mine\x07$ ", false), "mine");
        assert_eq!(w.prints(b"", true), SHARED);
        assert_eq!(w.prints(b"$ ls\r\n", true), SHARED);
        assert_eq!(w.prints(b"", false), "mine");
        assert_eq!(w.prints(b"\x1b]2;other\x1b\\", false), "other");
        assert_eq!(w.prints(b"", true), SHARED);
        assert_eq!(w.ends(), "other");
        assert_eq!(w.ends(), "other", "once");
    }

    #[test]
    fn it_says_nothing_to_a_terminal_that_was_never_shared() {
        let mut title = Title::default();
        title.follow(b"\x1b]2;mine\x07\x1b[22;2t\x1b[23;2t$ ");
        assert_eq!((title.say(false), title.finish()), Default::default());
    }

    /// Prompts and editors set titles all the time.
    #[test]
    fn a_program_that_sets_a_title_doesnt_hide_that_its_shared() {
        for set in ["\x1b]0;zsh\x07", "\x1b]2;zsh\x1b\\", "\x1b]2;zsh\x1b[m"] {
            let mut w = Window::new();
            w.prints(b"\x1b]2;mine\x07", true);
            assert_eq!(w.prints(set.as_bytes(), true), SHARED, "{set:?}");
            assert_eq!(w.prints(b"", false), "mine", "{set:?}");
        }
    }

    /// An editor keeps the title on the same stack while it runs.
    #[test]
    fn it_never_says_shared_afterwards_whatever_programs_do_with_the_stack() {
        let (opens, closes) = (b"\x1b[22;0t\x1b]2;vim\x07", b"\x1b[23;0t");
        // Stopped while it's open.
        let mut w = Window::new();
        w.prints(b"\x1b]2;mine\x07", true);
        assert_eq!(w.prints(opens, true), SHARED);
        assert_eq!(w.prints(b"", false), "", "not shared, whatever else");
        assert_eq!(w.prints(closes, false), "mine");
        // Shared again while it's still open.
        w.prints(b"", true);
        w.prints(opens, false);
        assert_eq!(w.prints(b"", true), SHARED);
        assert_eq!(w.prints(closes, true), SHARED);
        assert_eq!(w.prints(b"", false), "mine");
        // Cut off while it's open.
        w.prints(b"", true);
        w.prints(opens, true);
        assert_eq!(w.ends(), "mine");
        // One that takes more off than it put there.
        let mut w = Window::new();
        w.prints(b"\x1b]2;mine\x07", true);
        assert_eq!(w.prints(closes, true), SHARED);
        assert_eq!(w.prints(b"", false), "mine");
    }

    /// Wherever the output is when the person says yes or stops: the screen stays as the
    /// program drew it.
    #[test]
    fn it_never_lands_in_the_middle_of_what_a_program_prints() {
        let output = "a\x1b[1;31mb\x1b(0q\x1b(B\u{e9}\u{4f60}\u{1f600}e\u{301}\x1b]8;;http://x\x07l\x1b]8;;\x07\
             \x1bP$q\"p\x1b\\\x1b[2;3Hc\x1b[?1049h\x1b[38;2;1;2;3mfull\x1b[3\x18x\x1b]2;t\x07\x1b7y\x1b8"
            .as_bytes();
        let plain = {
            let mut w = Window::new();
            w.parser.advance(&mut w.term, output);
            w.screen()
        };
        for yes in 0..=output.len() {
            for stop in [yes + 1, yes + 3, output.len()] {
                let stop = stop.clamp(yes, output.len());
                let mut w = Window::new();
                w.prints(&output[..yes], true);
                w.prints(&output[yes..stop], false);
                w.prints(&output[stop..], false);
                assert_eq!(w.screen(), plain, "yes at {yes}, stop at {stop}");
                assert_ne!(*w.told.0.lock().unwrap(), SHARED);
            }
        }
    }
}
