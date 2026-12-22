#![allow(clippy::unwrap_used, clippy::expect_used)]
use yapp_terminal::{Past, State, Took, View};

use super::*;

const SMALL: Size = Size { cols: 20, rows: 4 };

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
}

impl Pair {
    fn new(size: Size) -> Pair {
        let mut pair = Pair {
            grid: Grid::new(size),
            view: View::default(),
        };
        pair.tell();
        pair
    }

    fn tell(&mut self) {
        if let Some(update) = self.grid.update() {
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
    // Someone who comes during the pause sees what everyone sees.
    let mut during = View::default();
    give(&mut during, pair.grid.whole());
    assert_eq!(during.screen(), pair.view.screen());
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
fn a_program_that_never_finishes_drawing_holds_the_screen_only_briefly() {
    let mut pair = Pair::new(SMALL);
    pair.print(b"\x1b[?2026hhalf drawn");
    assert_eq!(pair.screen()[0], "");
    let until = pair.grid.held_until().unwrap();
    std::thread::sleep(until.saturating_duration_since(Instant::now()));
    pair.tell();
    assert_eq!(pair.screen()[0], "half drawn");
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

const PIECES: [&str; 40] = [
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
];

#[test]
fn a_viewer_has_the_sharers_screen_whatever_was_printed() {
    for seed in 1..300u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut pair = Pair::new(Size { cols: 23, rows: 7 });
        let mut late = View::default();
        for step in 0..150 {
            for _ in 0..random.below(30) {
                pair.grid
                    .feed(PIECES[random.below(PIECES.len())].as_bytes());
            }
            if random.below(40) == 0 {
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
                .map(|l| pair.grid.row(l))
                .collect();
            assert_eq!(pair.view.screen(), now, "seed {seed}, step {step}");
            assert_eq!(pair.view.cursor(), pair.grid.cursor());
            if step >= 70 {
                assert_eq!(late.screen(), now, "late, seed {seed}, step {step}");
            }
        }
    }
}
