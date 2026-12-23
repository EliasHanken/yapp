#![allow(clippy::unwrap_used, clippy::expect_used)]
use yapp_terminal::{Past, State, Took, View};

use super::*;

const SMALL: Size = Size { cols: 20, rows: 4 };

fn sent(update: &Update) -> String {
    String::from_utf8(update.clone().packets().concat()).unwrap()
}

fn give(view: &mut View, update: Update) -> Took {
    let mut took = Took::Waiting;
    for packet in update.packets() {
        took = view.take(&packet);
        assert_ne!(took, Took::Bad, "{}", String::from_utf8_lossy(&packet));
    }
    took
}

/// A grid and someone watching it from the start.
struct Pair {
    grid: Grid,
    view: View,
    /// Every byte that left, also for someone who came late after each update.
    all: String,
}

impl Pair {
    fn new(size: Size) -> Pair {
        let mut pair = Pair {
            grid: Grid::new(size),
            view: View::default(),
            all: String::new(),
        };
        pair.tell();
        pair
    }

    fn tell(&mut self) {
        if let Some(update) = self.grid.update() {
            self.all += &sent(&update);
            self.all += &sent(&self.grid.whole());
            assert_eq!(give(&mut self.view, update), Took::Current);
        }
    }

    fn print(&mut self, output: &[u8]) {
        self.grid.feed(output);
        self.tell();
    }

    fn screen(&self) -> Vec<String> {
        self.view.screen().iter().map(Row::text).collect()
    }

    fn past(&self) -> Vec<String> {
        lines_of(&self.view)
    }
}

fn lines_of(view: &View) -> Vec<String> {
    view.past()
        .iter()
        .map(|p| match p {
            Past::Line(row) => row.text(),
            Past::Skipped(n) => format!("({n} skipped)"),
        })
        .collect()
}

#[test]
fn a_viewer_sees_text_colours_and_the_cursor() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"$ \x1b[1;31merror\x1b[0m: \x1b[48;2;1;2;3mx\x1b[4m\xe4\xbd\xa0\x1b[0m e\xcc\x81!");
    let row = &pair.view.screen()[0];
    let runs: Vec<(&str, Look)> = row.runs.iter().map(|r| (&r.text[..], r.look)).collect();
    let plain = Look::default();
    let on = Look {
        bg: Some(Color::Rgb([1, 2, 3])),
        ..plain
    };
    assert_eq!(
        runs,
        [
            ("$ ", plain),
            (
                "error",
                Look {
                    fg: Some(Color::Index(1)),
                    attrs: Attrs::BOLD,
                    ..plain
                }
            ),
            (": ", plain),
            ("x", on),
            (
                "\u{4f60}",
                Look {
                    attrs: Attrs::UNDERLINE.and(Attrs::WIDE),
                    ..on
                }
            ),
            (" ", plain),
            (
                "e\u{301}",
                Look {
                    attrs: Attrs::ONE_CELL,
                    ..plain
                }
            ),
            ("!", plain),
        ]
    );
    assert_eq!(pair.view.cursor(), Some([0, 15]));
    pair.print(b"\x1b[?25l");
    assert_eq!(pair.view.cursor(), None);
}

#[test]
fn a_full_screen_program_leaves_the_past_as_it_was() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
    assert_eq!(pair.past(), ["1", "2"]);
    pair.print(b"\x1b[?1049h\x1b[H\x1b[2Jvim\r\n\n\n\n\n\n\nx");
    assert_eq!(pair.past(), ["1", "2"]);
    pair.print(b"\x1b[?1049l");
    assert_eq!(pair.past(), ["1", "2"], "nothing twice");
    assert_eq!(pair.screen(), ["3", "4", "5", "6"]);
    pair.print(b"\r\n7");
    assert_eq!(pair.past(), ["1", "2", "3"]);
}

#[test]
fn clear_takes_the_past_off_every_viewers_screen_too() {
    for (what, clear) in [("clear", &b"\x1b[3J\x1b[H\x1b[2J"[..]), ("reset", b"\x1bc")] {
        let mut pair = Pair::new(SMALL);
        // Enough that the grid's own history was emptied in between, and few lines.
        for lines in [TAKE + 10, 7] {
            for i in 0..lines {
                pair.print(format!("secret {i}\r\n").as_bytes());
            }
            assert!(!pair.past().is_empty());
            let mut output = clear.to_vec();
            output.extend(b"new\r\n".repeat(9));
            pair.print(&output);
            let all = [pair.past(), pair.screen()].concat().join(" ");
            assert!(!all.contains("secret"), "{what}: {all}");
            let mut late = View::default();
            give(&mut late, pair.grid.whole());
            assert!(!lines_of(&late).join(" ").contains("secret"), "{what}");
        }
    }
}

#[test]
fn a_late_viewer_gets_the_last_lines_and_nothing_from_before_a_pause() {
    let mut pair = Pair::new(SMALL);
    for i in 0..500 {
        pair.print(format!("line {i}\r\n").as_bytes());
    }
    let mut late = View::default();
    give(&mut late, pair.grid.whole());
    assert_eq!(late.past().len(), SCROLL);
    assert_eq!(late.screen(), pair.view.screen());
    assert_eq!(
        lines_of(&late)[..],
        pair.past()[pair.past().len() - SCROLL..]
    );

    give(&mut pair.view, Update::Paused);
    pair.grid.feed(&b"secret\r\n".repeat(50));
    // The last update stays what late viewers get, until all is forgotten.
    let mut during = View::default();
    give(&mut during, pair.grid.whole());
    assert_eq!(during.screen(), pair.view.screen());
    pair.grid.forget_all();
    let mut during = View::default();
    give(&mut during, pair.grid.whole());
    assert!(during.screen().iter().all(|row| *row == Row::default()));
    pair.grid.feed(b"\x1b[H\x1b[2J$ ");
    pair.grid.forget_past();
    pair.tell();
    assert_eq!(pair.view.state(), State::Live);
    assert_eq!(pair.screen(), ["$", "", "", ""]);
    assert!(pair.past().is_empty());
}

#[test]
fn a_flood_says_how_much_was_skipped_and_ends_right() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"before\r\n");
    let flood: String = (0..100_000).map(|i| format!("{i}\r\n")).collect();
    for piece in flood.as_bytes().chunks(65_536) {
        pair.grid.feed(piece);
    }
    pair.tell();
    assert_eq!(pair.screen(), ["99997", "99998", "99999", ""]);
    let past = pair.past();
    assert_eq!(past[0], "(99798 skipped)", "before, and 0 to 99796");
    assert_eq!((past.len(), &past[200][..]), (201, "99996"));
}

#[test]
fn newlines_alone_scroll_right_past_the_grids_own_history() {
    let mut pair = Pair::new(SMALL);
    pair.print(&b"\n".repeat(100_000));
    let past = pair.past();
    assert_eq!(past.len(), 201);
    // 99,797, give or take the rows of the screen.
    assert!(
        past[0].starts_with("(997") || past[0].starts_with("(998"),
        "{}",
        past[0]
    );
}

#[test]
fn an_unfinished_drawing_asks_to_be_left_alone_from_its_beginning_only() {
    let mut pair = Pair::new(SMALL);
    let begins = Instant::now();
    pair.grid.feed(b"\x1b[?2026hhalf");
    let until = pair.grid.held_until().unwrap();
    assert!((HOLD..HOLD * 2).contains(&(until - begins)));
    pair.grid.feed(b"\x1b[?2026h more");
    assert_eq!(
        pair.grid.held_until(),
        Some(until),
        "no longer for asking again"
    );
    pair.print(b"\x1b[?2026l");
    assert_eq!(pair.grid.held_until(), None);
    assert_eq!(pair.screen()[0], "half more");
}

#[test]
fn a_cell_keeps_few_marks_however_many_are_printed() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"a");
    for _ in 0..1_000 {
        // Back to the same cell each time, also after a line's end.
        pair.grid
            .feed("\r\x1b[C\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}".as_bytes());
    }
    let cell = &pair.grid.term.grid()[Line(0)][Column(0)];
    assert_eq!(cell.zerowidth().unwrap().len(), MARKS);
    pair.tell();
    assert_eq!(pair.screen()[0].chars().count(), 1 + MARKS);
    // Ones that hide or turn text aren't kept at all.
    pair.print("\r\nb\u{202e}\u{200b}c\u{2066}d".as_bytes());
    assert_eq!(pair.screen()[1], "bcd");
}

#[test]
fn nothing_a_program_prints_reaches_a_viewer_but_text() {
    let mut pair = Pair::new(Size { cols: 80, rows: 10 });
    let hostile = b"\x1b]52;c;c2VjcmV0\x07\x1b]0;evil title\x07\x1b]8;;http://evil.example\x07link\
        \x1b]8;;\x07\x1b[c\x1b[6n\x1b]10;?\x07\x1bP+q544e\x1b\\\x1b]9;note\x07\x1b_Gf=100;AAAA\x1b\\\
        \x1b]4;1;rgb:ff/00/00\x07\x1b[?1000h\x1b[5n\x1b[21t\x07";
    pair.grid.feed(hostile);
    let sent = pair.grid.update().unwrap().packets().concat();
    let sent = String::from_utf8(sent).unwrap();
    for bad in [
        "\\u001b", "\\u0007", "c2Vj", "evil", "544e", "note", "AAAA", "rgb",
    ] {
        assert!(!sent.contains(bad), "{bad}: {sent}");
    }
    assert!(sent.contains("link"));
}

#[test]
fn a_line_of_a_million_characters_is_wrapped_rows_like_any_other() {
    let mut pair = Pair::new(SMALL);
    for _ in 0..1_000 {
        pair.grid.feed(&[b'x'; 1_000]);
    }
    pair.tell();
    let rows = pair.view.screen();
    assert!(rows[..3].iter().all(|r| r.wraps && r.text().len() == 20));
    assert!(pair.view.past().len() <= SCROLL + 1);
}

/// xorshift: the same choices every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const PIECES: [&str; 42] = [
    "hello ",
    "\r\n",
    "\n",
    "\n\n\n\n",
    "\u{4f60}\u{597d}",
    "e\u{301}",
    "\u{1f600}",
    "\u{202e}",
    "\x1b[31m",
    "\x1b[48;2;1;2;3m",
    "\x1b[0m",
    "\x1b[H",
    "\x1b[2J",
    "\x1b[3J",
    "\x1b[K",
    "\x1b[2;3r",
    "\x1b[r",
    "\x1bM",
    "\x1b[3L",
    "\x1b[2M",
    "\x1b[4P",
    "\x1b[@",
    "\x1b[X",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[7m",
    "\x1b[3;5H",
    "\x1b]0;title\x07",
    "\t",
    "\x08",
    "a long line that wraps around the end of a narrow screen ",
    "\x1b[?25l",
    "\x1b[?25h",
    "\x1b[5S",
    "\x1b[2T",
    "\x1bc",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[9b",
    "\x1b#8",
    "\x1b[?2026h",
    "\x1b[?2026l",
];

const WIDE: [&str; 2] = ["\u{4f60}\u{597d}", "\u{1f600}"];

/// Another terminal, that gets everything as it is.
struct Other {
    term: Term<VoidListener>,
    parser: Processor,
}

impl Other {
    fn new(size: Size) -> Other {
        Other {
            term: Term::new(Config::default(), &size, VoidListener),
            parser: Processor::new(),
        }
    }

    fn feed(&mut self, output: &[u8]) {
        self.parser.advance(&mut self.term, output);
    }

    fn cells(&mut self) -> Vec<(char, Ansi, Ansi, Flags)> {
        self.parser.stop_sync(&mut self.term);
        cells(&self.term)
    }
}

fn cells(term: &Term<VoidListener>) -> Vec<(char, Ansi, Ansi, Flags)> {
    let lines = (0..term.screen_lines() as i32).map(|l| &term.grid()[Line(l)]);
    lines
        .flat_map(|row| (0..term.columns()).map(|c| &row[Column(c)]))
        .map(|cell| (cell.c, cell.fg, cell.bg, cell.flags))
        .collect()
}

/// Everything a viewer could get now or by coming late.
fn everything(pair: &mut Pair) -> String {
    let mut all: Vec<u8> = pair.grid.whole().packets().concat();
    if let Some(update) = pair.grid.update() {
        all.extend(update.clone().packets().concat());
        give(&mut pair.view, update);
    }
    all.extend(pair.grid.whole().packets().concat());
    String::from_utf8(all).unwrap()
}

#[test]
fn an_open_synchronized_update_brings_nothing_from_before_a_yes() {
    let mut pair = Pair::new(SMALL);
    pair.grid.feed(b"\x1b[?2026h");
    pair.grid.feed(&b"secret\r\n".repeat(20));
    pair.grid.feed(b"\x1b[H\x1b[2J$ ");
    pair.grid.forget_past();
    std::thread::sleep(std::time::Duration::from_millis(160));
    assert!(!everything(&mut pair).contains("secret"));
    assert_eq!(pair.screen()[0].trim_end(), "$");
}

#[test]
fn clearing_leaves_no_row_whatever_row_the_cursor_is_on() {
    for line in 1..=4 {
        for clear in ["\x1b[2J", "\x1b[1J\x1b[J"] {
            let mut pair = Pair::new(SMALL);
            pair.print(b"secret\r\nsecret\r\nsecret\r\nsecret");
            pair.print(format!("\x1b[{line};6H{clear}").as_bytes());
            assert_eq!(pair.screen(), [""; 4], "{clear:?} on row {line}");
        }
    }
}

#[test]
fn the_past_is_cleared_however_the_clearing_is_printed() {
    let clears: [&[&str]; 5] = [
        &["\x1b[3", "J"],
        &["\x1b", "[", "3", "J"],
        &["\x1b[03J"],
        &["\x1b[?2026h\x1b[3J", "\x1b[?2026l"],
        &["\x1b[?1049h\x1b[3J\x1b[?1049l"],
    ];
    for clear in clears {
        // Few lines, and just as many as empty the grid's own history.
        for lines in [7, TAKE + 4] {
            let mut pair = Pair::new(SMALL);
            pair.print(&b"secret\r\n".repeat(lines));
            for piece in clear {
                pair.grid.feed(piece.as_bytes());
            }
            pair.grid.feed(b"\x1b[H\x1b[2J");
            pair.tell();
            assert!(pair.past().is_empty(), "{clear:?}: {:?}", pair.past());
            assert!(!everything(&mut pair).contains("secret"), "{clear:?}");
        }
    }
}

#[test]
fn a_larger_window_brings_back_nothing_from_before_a_yes() {
    for full in ["", "\x1b[?1049hvim"] {
        let mut pair = Pair::new(SMALL);
        pair.grid.feed(&b"secret\r\n".repeat(20));
        pair.grid.feed(b"\x1b[H\x1b[2J$ \r\n\n\n");
        pair.grid.feed(full.as_bytes());
        pair.grid.forget_past();
        pair.tell();
        pair.grid.resize(Size { cols: 30, rows: 12 });
        pair.grid.feed(b"\x1b[?1049l");
        assert!(!everything(&mut pair).contains("secret"), "{full:?}");
    }
}

#[test]
fn a_larger_window_brings_back_what_viewers_saw() {
    let mut pair = Pair::new(SMALL);
    let mut other = Other::new(SMALL);
    // As many as make the grid let go of its oldest lines, and not a multiple of that.
    let output: String = (0..TAKE * 3 + 5).map(|i| format!("{i}\r\n")).collect();
    pair.print(output.as_bytes());
    other.feed(output.as_bytes());
    let larger = Size { cols: 20, rows: 60 };
    pair.grid.resize(larger);
    other.term.resize(larger);
    assert_eq!(cells(&pair.grid.term), other.cells());
}

#[test]
fn a_smaller_window_puts_nothing_from_before_a_yes_into_the_past() {
    let mut pair = Pair::new(SMALL);
    pair.grid
        .feed(b"secret\r\nsecret\r\nsecret\r\n$ \x1b[?1049hvim");
    pair.grid.forget_past();
    pair.tell();
    pair.grid.resize(Size { cols: 20, rows: 1 });
    pair.grid.feed(b"\x1b[?1049l\r\n");
    assert!(!everything(&mut pair).contains("secret"));
}

#[test]
fn deleted_lines_are_not_past_ones() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"0\r\n1\r\n2\r\n3\r\n4");
    pair.print(b"\x1b[H\x1b[Ksecret\x1b[H\x1b[M");
    assert!(!everything(&mut pair).contains("secret"));
    assert_eq!(pair.past(), ["0"]);
    assert_eq!(pair.screen(), ["2", "3", "4", ""]);
}

#[test]
fn a_tab_is_the_space_it_leaves() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"a\tb\t");
    assert_eq!(pair.screen()[0], "a       b");
}

#[test]
fn half_of_a_wide_character_is_blank() {
    let mut pair = Pair::new(SMALL);
    // Deleting and inserting can part the halves.
    pair.print("\u{4f60}\u{597d}!\r\x1b[P\x1b[3;1H\u{4f60}\u{597d}\r\x1b[C\x1b[@".as_bytes());
    for row in pair.view.screen() {
        for run in &row.runs {
            let cells = if run.look.attrs.has(Attrs::WIDE) {
                2
            } else {
                1
            };
            for c in run.text.chars() {
                assert_eq!(c.width(), Some(cells), "{c:?} in {row:?}");
            }
        }
    }
}

#[test]
fn a_viewer_has_the_sharers_screen_whatever_was_printed() {
    for seed in 1..300u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut pair = Pair::new(Size { cols: 23, rows: 7 });
        let mut other = Other::new(pair.grid.size);
        // Another terminal has more lines above the screen, and brings those back when
        // the window grows.
        let resizes = seed % 2 == 0;
        let mut late = View::default();
        for step in 0..150 {
            for _ in 0..random.below(30) {
                let piece = PIECES[random.below(PIECES.len())];
                // The other one blanks letters beside half of a wide character.
                if !resizes && WIDE.contains(&piece) {
                    continue;
                }
                pair.grid.feed(piece.as_bytes());
                other.feed(piece.as_bytes());
            }
            if resizes && random.below(40) == 0 {
                let (cols, rows) = (random.below(60) as u16, random.below(20) as u16);
                pair.grid.resize(Size::nearest(2 + cols, 1 + rows));
            }
            if let Some(update) = pair.grid.update() {
                assert_eq!(give(&mut pair.view, update.clone()), Took::Current);
                if step > 70 {
                    give(&mut late, update);
                }
            }
            if step == 70 {
                give(&mut late, pair.grid.whole());
            }
            let now: Vec<Row> = (0..i32::from(pair.grid.size.rows))
                .map(|l| row(&pair.grid.term, l))
                .collect();
            assert_eq!(pair.view.screen(), now, "seed {seed}, step {step}");
            assert_eq!(pair.view.cursor(), pair.grid.cursor());
            if !resizes {
                let theirs = other.cells();
                assert_eq!(cells(&pair.grid.term), theirs, "seed {seed}, step {step}");
                let (ours, theirs) = (pair.grid.term.grid(), other.term.grid());
                assert_eq!(ours.cursor.point, theirs.cursor.point);
            }
            if step >= 70 {
                assert_eq!(late.screen(), now, "late, seed {seed}, step {step}");
            }
        }
    }
}

/// What makes a made-up key secret: no three characters of it come twice, or anywhere else.
const BODY: &str = "Qz7Rw2Xk9Tv4Bn6Hm3Jd8Lf5Pg1Ys0Cu4AeW";

/// A made-up key. Its parts meet only here, so that nothing that looks for keys finds one.
fn key(kind: &str) -> String {
    format!("{kind}{BODY}")
}

/// Three characters of [`BODY`] that got out, if any.
fn leak(all: &str) -> Option<&'static str> {
    (0..BODY.len() - 2)
        .map(|i| &BODY[i..i + 3])
        .find(|piece| all.contains(piece))
}

const SHOWN: &str = "\u{2022}\u{2022}\u{2022}\u{2022} hidden";

#[test]
fn a_key_typed_letter_by_letter_shows_its_first_letters_and_never_its_length() {
    for kind in [
        "ghp_",
        "github_pat_",
        "xoxb-",
        "sk_live_",
        "sk-ant-",
        "sk-proj-",
        "glpat-",
        "eyJ",
        "AKIA",
        "MY_TOKEN=",
    ] {
        let mut pair = Pair::new(Size { cols: 80, rows: 4 });
        pair.print(b"$ echo ");
        for c in kind.chars() {
            pair.print(c.to_string().as_bytes());
        }
        assert_eq!(pair.screen()[0], format!("$ echo {kind}"));
        // Capitals and digits, as AWS has them.
        let body = BODY.to_uppercase();
        let mut n = None;
        for c in body.chars() {
            // As a shell with colours does it: the letter, and again with the whole word.
            pair.print(format!("\x1b[4m{c}\x1b[24m\x08\x1b[4m{c}\x1b[24m").as_bytes());
            let n = *n.get_or_insert(pair.grid.n);
            assert_eq!(pair.grid.n, n, "{kind}: nothing leaves for another letter");
        }
        let name = if kind.ends_with('=') { kind } else { "" };
        assert_eq!(pair.screen()[0], format!("$ echo {name}{SHOWN}"));
        let end = pair.screen()[0].chars().count() as u16;
        assert_eq!(pair.view.cursor(), Some([0, end]));
        assert!(!pair.all.contains(&format!("{kind}{}", &body[..1])));
        pair.print(b" && ls");
        assert_eq!(pair.screen()[0], format!("$ echo {name}{SHOWN} && ls"));
    }
}

#[test]
fn a_key_is_hidden_in_whatever_pieces_and_places_it_comes() {
    let key = key("ghp_");
    for size in [
        SMALL,
        Size { cols: 80, rows: 4 },
        Size { cols: 3, rows: 30 },
    ] {
        for column in 0..size.cols.min(30) {
            for split in 1..key.len() {
                let (one, two) = key.split_at(split);
                for (before, between) in [("", ""), ("\x1b[?2026h", "\x1b[?2026l"), ("", "\x1b[1m")]
                {
                    let mut pair = Pair::new(size);
                    pair.print(format!("\x1b[{column}C{before}{one}").as_bytes());
                    pair.print(format!("{between}{two} and more").as_bytes());
                    pair.grid.resize(Size::nearest(size.cols + 7, size.rows));
                    pair.tell();
                    pair.grid.resize(Size::nearest(size.cols - 1, size.rows));
                    pair.tell();
                    pair.print(b"\r\n\n");
                    assert_eq!(
                        leak(&pair.all),
                        None,
                        "{size:?} {column} {split} {between:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn what_is_left_of_a_key_is_hidden_too() {
    let key = key("ghp_");
    // In one go, so that no update sees the key as it was.
    for spoils in [
        "\rfoo",
        "\r\x1b[4Cx",
        "\r\x1b[6C   ",
        "\r\x1b[6C\x1b[1K",
        "\r\x1b[5X",
        "\r\x1b[5P",
        "\r\x1b[2C\x1b[@",
        "\r\x1b[4h  gh\x1b[4l",
        "\x1b[10D ",
        "\x08\x08\x08\x08\x08 ",
        "\x1b[A\x1b[2K",
        "\x1b[A\x1b[L",
        "\x1b[A\x1b[M",
        "\x1b[H\x1b[M",
        "\x1b[H\x1b[1J",
        "\x1b[2;4r\x1b[2;1H\x1bM",
        "\x1b[3S",
        "\x1b[2T",
        "\r\n\n\n\n\x1b[3J",
        "\x1b[1;2r\x1b[2;1H\n",
    ] {
        for (cols, first) in [(20, ""), (20, "\r\n"), (80, ""), (20, "\x1b[?1049h\x1b[H")] {
            let mut pair = Pair::new(Size { cols, rows: 4 });
            pair.print(format!("{first}{key}{spoils}").as_bytes());
            pair.print(b"\x1b[4;1H\n\n");
            assert_eq!(leak(&pair.all), None, "{first:?} {spoils:?} on {cols}");
        }
    }
}

#[test]
fn the_tail_of_a_key_stays_hidden_when_its_beginning_is_gone() {
    let key = key("ghp_");
    // Above the screen when the yes comes, or a clear.
    let mut pair = Pair::new(SMALL);
    pair.grid.feed(format!("{key}\r\n\n").as_bytes());
    pair.grid.forget_past();
    pair.tell();
    assert_eq!(leak(&pair.all), None);
    // Cut off by a narrower window, in a full-screen program that wraps by itself.
    let mut pair = Pair::new(Size { cols: 20, rows: 4 });
    pair.grid.feed(b"\x1b[?1049h\x1b[H");
    let rows: Vec<&[u8]> = key.as_bytes().chunks(20).collect();
    pair.grid.feed(&[rows[0], b"\x1b[2;1H", rows[1]].concat());
    pair.grid.resize(Size { cols: 15, rows: 4 });
    pair.tell();
    pair.print(b"\x1b[1;1Hx\x1b[4;1H\n");
    assert_eq!(leak(&pair.all), None);
}

#[test]
fn keys_are_hidden_in_a_flood() {
    let mut pair = Pair::new(SMALL);
    let line = format!("a line with {} in it\r\n", key("sk_live_"));
    for _ in 0..50 {
        pair.grid.feed(line.repeat(100).as_bytes());
        pair.tell();
    }
    assert!(pair.all.contains(SHOWN));
    assert_eq!(leak(&pair.all), None);
}

#[test]
fn a_private_key_is_hidden_line_by_line() {
    let lines: Vec<String> = (0..12).map(|i| format!("{BODY}{i:028}")).collect();
    let (begins, ends) = (
        format!("-----BEGIN {} KEY-----", "RSA PRIVATE"),
        format!("-----END {} KEY-----", "RSA PRIVATE"),
    );
    let block = |gutter: &str| -> String {
        let all = [
            &[begins.clone()][..],
            &lines[..],
            &[format!("{BODY}=="), ends.clone()],
        ]
        .concat();
        all.iter().map(|l| format!("{gutter}{l}\r\n")).collect()
    };
    for (gutter, cols) in [("", 80), ("", 64), ("", 40), (" 12 | ", 90)] {
        // At once, and as it comes, on a screen that it scrolls off.
        for step in [usize::MAX, 50, 1] {
            let mut pair = Pair::new(Size { cols, rows: 6 });
            pair.print(b"$ cat key\r\n");
            for piece in block(gutter).as_bytes().chunks(step.min(9_999)) {
                pair.print(piece);
            }
            pair.print(b"$ ls\r\nfile\r\n");
            assert_eq!(leak(&pair.all), None, "{gutter:?} {cols} {step}");
            assert!(pair.all.contains(&begins));
            let screen = pair.screen();
            assert!(screen.contains(&"$ ls".to_owned()) && screen.contains(&"file".to_owned()));
        }
    }
    // Only its end, and only its beginning.
    let mut pair = Pair::new(Size { cols: 80, rows: 9 });
    pair.print(format!("$ tail\r\n{}\r\n{}\r\n{ends}\r\n", lines[0], lines[1]).as_bytes());
    pair.print(format!("$ head\r\n{begins}\r\n{}\r\n$ ls\r\nfile", lines[0]).as_bytes());
    assert_eq!(leak(&pair.all), None);
    assert_eq!(pair.screen()[7..], ["$ ls", "file"]);
}

/// A file with a key in it, as `vim` 9.1 and `less` 668 drew it (recorded, without what they
/// ask the terminal), and by hand as `bat` and two panes of `tmux` would.
fn drawn() -> Vec<(&'static str, Size, String)> {
    let size = |cols| Size { cols, rows: 8 };
    let number = |n: &str| format!("\x1b[38;5;130m{n} \x1b[m");
    let k = key("ghp_");
    let vim = [
        format!(
            "\x1b[?1049h\x1b[1;8r\x1b[H\x1b[2J\x1b[1;1H{}one\r\n",
            number("  1")
        ),
        format!("{}export A={}{}", number("  2"), &k[..17], &k[16..17]),
        format!(
            "\x1b[3;1H{}{}\x1b[3;28H\x1b[K\x1b[4;1H",
            number("   "),
            &k[17..]
        ),
        format!(
            "{}last\r\n\x1b[94m~                             ",
            number("  3")
        ),
    ];
    let bar = "\x1b[7m|\x1b[m";
    let split = [
        format!(
            "\x1b[?1049h\x1b[H\x1b[2J{}one\x1b[18C{bar}\r\n",
            number("  1")
        ),
        format!("{}export A={}{bar}\r\n", number("  2"), &k[..12]),
        format!("{}{}{bar}\r\n", number("   "), &k[12..33]),
        format!("{}{}\x1b[14C{bar}\r\n", number("   "), &k[33..]),
        format!("{}last\x1b[17C{bar}\x1b[6;26H|\x1b[m\r", number("  3")),
        format!("\x1b[1;27H{}one", number("  1")),
        format!("\x1b[2;27H{}export A={}", number("  2"), &k[..11]),
        format!("\x1b[3;27H{}{}", number("   "), &k[11..31]),
        format!("\x1b[4;27H{}{}", number("   "), &k[31..]),
        format!("\x1b[5;27H{}last", number("  3")),
    ];
    let number = |n: u8| format!("      \x1b[1m{n}\x1b[0m ");
    let less = [
        format!(
            "\x1b[?1049h\x1b[8;1H\r{}one\r\n{}export A=",
            number(1),
            number(2)
        ),
        format!("{} \x08{}{}", &k[..13], number(2), &k[13..35]),
        format!(" \x08{}{}\r\n{}last\r\n", number(2), &k[35..], number(3)),
    ];
    let bat = [
        "\u{2500}\u{2500}\u{252c}\u{2500}\r\n".to_owned(),
        format!("   2   \x1b[38;5;238m\u{2502}\x1b[0m   A={}\r\n", &k[..17]),
        format!("       \x1b[38;5;238m\u{2502}\x1b[0m {}\r\n", &k[17..38]),
        format!("       \x1b[38;5;238m\u{2502}\x1b[0m {}\r\n", &k[38..]),
    ];
    let line = "\x1b[32m\u{2502}\x1b[39m";
    let tmux = |order: [usize; 3]| {
        let rows = [
            ("$ echo ", 0..13, "$ ls"),
            ("", 13..33, "one two"),
            ("", 33..40, "$"),
        ];
        let draw = |i: usize| {
            let (before, of, other) = &rows[i];
            let (y, of) = (i + 1, &k[of.clone()]);
            format!("\x1b[{y};1H{before}{of}\x1b[K\x1b[{y};21H{line}{other}")
        };
        order.map(draw).concat()
    };
    // The same pane at the right of the other one.
    let right = [("$ echo ", 0, 13), ("", 13, 33), ("", 33, 40)]
        .iter()
        .zip(1..)
        .map(|((before, from, to), y)| {
            format!("\x1b[{y};1Hsome words {line}{before}{}", &k[*from..*to])
        })
        .collect();
    vec![
        ("vim", size(30), vim.concat()),
        ("vim -O", size(50), split.concat()),
        ("less -N", size(30), less.concat()),
        ("bat", size(30), bat.concat()),
        ("tmux, left", size(60), tmux([0, 1, 2])),
        ("tmux, left, from below", size(60), tmux([2, 1, 0])),
        ("tmux, right", size(32), right),
    ]
}

#[test]
fn a_key_stays_hidden_beside_borders_and_line_numbers() {
    for (what, size, output) in drawn() {
        let mut pair = Pair::new(size);
        pair.print(output.as_bytes());
        let screen = pair.screen();
        assert_eq!(leak(&pair.all), None, "{what}: {screen:#?}");
        let hidden = screen.join(" ").matches("\u{2022}\u{2022}\u{2022}").count();
        assert!(hidden >= 2, "{what}: {screen:#?}");
        // What isn't a key shows.
        for word in ["one", "last", "words"] {
            if output.contains(word) {
                assert!(screen.join(" ").contains(word), "{what}: {screen:#?}");
            }
        }
    }
}

#[test]
fn a_key_cut_anywhere_in_a_part_of_the_window_stays_hidden() {
    let key: Vec<char> = key("ghp_").chars().collect();
    // Before the first row and the ones after it, and after each.
    for (first, then, after) in [
        ("A=", "", "\u{2502} ls"),
        ("ls \u{2502}A=", "ls \u{2502}", ""),
        ("  2 A=", "    ", ""),
        ("  501  A=", "", "\u{2502} ls"),
        ("ls \u{2502}  501  A=", "ls \u{2502}", ""),
        ("  2 A=", "  2 ", "|  7 x"),
        ("  2 \u{2502} A=", "    \u{2502} ", "\u{2502}"),
    ] {
        let narrowest = 12.max(first.chars().count() + 1);
        for (width, down) in (narrowest..60).flat_map(|width| [(width, true), (width, false)]) {
            let size = Size {
                cols: (width + after.chars().count()) as u16,
                rows: 9,
            };
            let mut rest = &key[..];
            let mut rows = Vec::new();
            for before in std::iter::once(first).chain(std::iter::repeat(then)) {
                let (now, later) = rest.split_at((width - before.chars().count()).min(rest.len()));
                let text: String = before.chars().chain(now.iter().copied()).collect();
                rows.push(format!("\x1b[{};1H{text:<width$}{after}", rows.len() + 1));
                rest = later;
                if rest.is_empty() {
                    break;
                }
            }
            rows.push(format!("\x1b[{};1H  3 $ next", rows.len() + 1));
            if !down {
                rows.reverse();
            }
            let mut pair = Pair::new(size);
            pair.print(rows.concat().as_bytes());
            let screen = pair.screen();
            assert_eq!(leak(&pair.all), None, "{width} {down}: {screen:#?}");
            assert!(
                screen.iter().any(|row| row.contains("$ next")),
                "{screen:#?}"
            );
        }
    }
}

#[test]
fn the_digits_a_key_ends_with_arent_the_number_of_a_line() {
    let key = &key("ghp_")[..20];
    for (first, tail, hidden) in [
        ("  501  A=", "13", true),
        ("  501  A=", "13 # ls", true),
        ("501 A=", "13", true),
        ("  501  A=", "  502  ls", false),
        ("  501  A=", "10502  ls", false),
        ("501 A=", "502 ls", false),
        ("  2 A=", "~", false),
    ] {
        let width = first.len() + key.len();
        let mut pair = Pair::new(Size { cols: 60, rows: 4 });
        for (y, text) in [(1, format!("{first}{key}")), (2, tail.to_owned())] {
            pair.print(format!("\x1b[{y};1H{text:<width$}\u{2502} x").as_bytes());
        }
        let screen = pair.screen();
        assert_eq!(
            screen[1].contains("hidden"),
            hidden,
            "{first} {tail}: {screen:#?}"
        );
    }
}

#[test]
fn what_stands_below_a_key_at_the_edge_shows_if_it_begins_elsewhere() {
    let key = &key("ghp_")[..20];
    let mut pair = Pair::new(SMALL);
    pair.print(format!("{key}\r\n  indented\r\n").as_bytes());
    assert_eq!(pair.screen()[1], "  indented");
}

#[test]
fn a_private_key_is_hidden_in_a_pane() {
    let header = format!("-----BEGIN {} KEY-----", "PRIVATE");
    for (left, right) in [
        ("", "\u{2502} other words here"),
        ("other words \u{2502}", ""),
    ] {
        let mut pair = Pair::new(Size { cols: 60, rows: 6 });
        let rows = [&header[..], &BODY[..30], &BODY[7..], &BODY[20..24], "$ ls"];
        for (row, y) in rows.iter().zip(1..) {
            pair.print(format!("\x1b[{y};1H{left}{row:<30}{right}").as_bytes());
        }
        assert_eq!(leak(&pair.all), None, "{:#?}", pair.screen());
        let screen = pair.screen();
        assert!(
            screen[4].contains("$ ls") && screen[2].contains("words"),
            "{screen:#?}"
        );
    }
}

#[test]
fn a_coloured_row_doesnt_tell_how_long_a_key_is() {
    let looks = |body: usize, after: &str| {
        let mut pair = Pair::new(Size { cols: 60, rows: 2 });
        let key = &key("ghp_")[..4 + body];
        // Coloured to the edge; and a border in its own column.
        pair.print(format!("\x1b[44m$ x {key}{after}\x1b[K\x1b[0m\r\n").as_bytes());
        pair.print(format!("$ x {key}{after}\x1b[50G\u{2502} y").as_bytes());
        pair.view.screen().to_vec()
    };
    for after in ["", " ", " ls", "  ", " ls -l  "] {
        let short = looks(20, after);
        assert_eq!(short, looks(30, after), "{after:?}");
        assert_eq!(short[0].runs.iter().map(Run::width).sum::<usize>(), 60);
        assert_eq!(short[1].text().chars().nth(49), Some('\u{2502}'));
    }
}

#[test]
fn hiding_the_last_lines_takes_them_off_everywhere_for_good() {
    for full in ["", "\x1b[?1049hvim", "\x1b[?1049h\x1b[Hsecret"] {
        let mut pair = Pair::new(SMALL);
        pair.print(b"one\r\ntwo\r\nsecret\r\nsecret\r\nsecret\r\n$ ");
        pair.print(full.as_bytes());
        pair.grid.hide_last(20);
        pair.all.clear();
        pair.tell();
        assert!(pair.past().is_empty());
        assert!(
            !pair.all.contains("secret"),
            "{full:?}: {:?}",
            pair.screen()
        );
        pair.print(b"\x1b[?1049l");
        assert_eq!(pair.screen(), [SHOWN; 4]);
        pair.grid.resize(Size { cols: 4, rows: 9 });
        pair.tell();
        pair.grid.resize(Size { cols: 30, rows: 9 });
        pair.print(b"\r\nnew\r\n\n\n\n\n\n\n\n\n\n");
        assert!(!pair.all.contains("secret"), "{full:?}");
        assert!(pair.all.contains("new"));
    }
    // Only as many as were asked for.
    let mut pair = Pair::new(SMALL);
    pair.print(b"one\r\nsecret\r\n$ ");
    pair.grid.hide_last(2);
    pair.tell();
    assert_eq!(pair.screen(), ["one", SHOWN, SHOWN, ""]);
}

#[test]
fn a_letter_beside_half_of_a_wide_character_stays() {
    let mut pair = Pair::new(SMALL);
    // The first half is deleted, and the letters go over the second.
    pair.print("a\u{4f60}b\x1b[2G\x1b[P\x1b[Hxyz".as_bytes());
    assert_eq!(pair.screen()[0], "xyz");
    // Inserted, with a wide character at the end of the row.
    pair.print("\r\n\x1b[19G\u{4f60}\r\x1b[4hxyz".as_bytes());
    assert!(pair.screen()[1].starts_with("xyz"), "{:?}", pair.screen());
    // Only its first half is left, in the last column.
    pair.print("\x1b[4l\r\n\x1b[18G\u{4f60}\x1b[18G\x1b[@\x1b[18Gxyz".as_bytes());
    assert!(pair.screen()[2].ends_with("xyz"), "{:?}", pair.screen());
}

#[test]
fn a_key_that_the_same_line_goes_on_over_stays_hidden() {
    // Below the part that scrolls, a wrapped line goes on at its own beginning.
    let short = &key("ghp_")[..19];
    let long = key("ghp_") + &BODY.repeat(3);
    for output in [
        format!("{short}\u{4f60}\u{4f60}"),
        format!("{short}xand more"),
        long,
    ] {
        let mut pair = Pair::new(SMALL);
        pair.print(format!("\x1b[1;2r\x1b[4;1H{output}").as_bytes());
        assert_eq!(leak(&pair.all), None, "{:?}", pair.screen());
    }
}

#[test]
fn whatever_becomes_of_a_key_no_piece_of_it_leaves() {
    let key = format!(" {}", key("ghp_"));
    for seed in 1..400u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut pair = Pair::new(Size { cols: 23, rows: 7 });
        let mut log = Vec::new();
        for _ in 0..60 {
            for _ in 0..random.below(12) {
                let piece = match random.below(4) {
                    0 => &key,
                    _ => PIECES[random.below(PIECES.len())],
                };
                log.push(piece);
                pair.grid.feed(piece.as_bytes());
            }
            if random.below(12) == 0 {
                let (cols, rows) = (random.below(60) as u16, random.below(20) as u16);
                log.push("(resize)");
                pair.grid.resize(Size::nearest(2 + cols, 1 + rows));
            }
            if random.below(20) == 0 {
                log.push("(forget)");
                pair.grid.forget_past();
            }
            pair.all.clear();
            pair.tell();
            log.push("(look)");
            let last = &log[log.len().saturating_sub(40)..];
            assert_eq!(
                leak(&pair.all),
                None,
                "seed {seed}: {:?}\n{last:?}",
                pair.screen()
            );
        }
    }
}

/// Only prints numbers (docs/benchmarks/terminal.md).
#[test]
#[ignore = "measures"]
fn how_fast_the_grid_reads() {
    let log = "2026-12-22T10:00:00Z INFO server: a request came in path=/v1/things ms=12\r\n";
    let long = "words and x=1 in one line that never ends, ";
    let keys = format!("export MY_TOKEN={} # and more\r\n", key("ghp_"));
    let build =
        "\x1b[1m\x1b[32m   Compiling\x1b[0m crate v0.1.0 (/build/crates/crate) and more\r\n";
    for (what, output) in [
        ("a log", log),
        ("a build", build),
        ("one long line", long),
        ("nothing but keys", &keys),
        ("back and forth", "\x08x"),
        ("a colour a letter", "\x1b[31mx\x1b[32my"),
        // The cursor in the middle of a line that fills the whole screen.
        ("back and forth in words", "\x08x"),
        ("back and forth in names", "\x08x"),
        ("back and forth in addresses", "\x08x"),
        ("back and forth in borders", "\x08x"),
        ("back and forth in a key", "\x08x"),
        ("back and forth after a private key", "\x08x"),
    ] {
        for (cols, rows) in [(20, 4), (80, 24), (250, 70)] {
            let mut grid = Grid::new(Size { cols, rows });
            let cells = usize::from(cols) * usize::from(rows);
            let full = |of: &str| of.repeat(cells / of.len() + 1)[..cells].to_owned();
            let before = match what.strip_prefix("back and forth ") {
                Some("in words") => full("word "),
                Some("in names") => full("_KEY=x "),
                Some("in addresses") => full("a://b:1/"),
                Some("in borders") => full("x|"),
                Some("in a key") => full(&key("ghp_")),
                Some("after a private key") => {
                    let header = format!("-----BEGIN {} KEY-----\r\n", "PRIVATE");
                    header + &full(BODY)
                }
                _ => String::new(),
            };
            if !before.is_empty() {
                grid.feed(before.as_bytes());
                grid.feed(format!("\x1b[{};{}H", rows / 2, cols / 2).as_bytes());
            }
            let piece = output.repeat(65_536 / output.len());
            let began = Instant::now();
            let mut bytes = 0;
            while began.elapsed() < Duration::from_secs(1) {
                grid.feed(piece.as_bytes());
                bytes += piece.len();
            }
            let speed = bytes as f64 / began.elapsed().as_secs_f64() / 1e6;
            println!("{what}, {cols}x{rows}: {speed:.1} MB/s");
        }
    }
}
