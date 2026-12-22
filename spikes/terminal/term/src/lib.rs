//! The terminal spike: a screen as state (`grid`), what is sent (`wire`), a viewer's copy
//! (`view`), and what a suggestion may contain (`check`). Throwaway, not shipped.
pub mod check;
pub mod grid;
pub mod wire;
pub mod view;
pub mod outer;

#[cfg(test)]
mod tests {
    use crate::grid::{Grid, Size};
    use crate::view::{Took, View};
    use crate::wire::{Msg, PACKET, encode};

    fn give(view: &mut View, msg: &Msg) -> Took {
        let mut took = Took::Waiting;
        for p in encode(msg) {
            assert!(p.len() <= PACKET, "{} bytes", p.len());
            took = view.take(&p);
        }
        took
    }

    /// xorshift: the same bytes every run.
    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    const PIECES: [&[u8]; 28] = [
        b"hello ", b"\r\n", b"\n", b"\n\n\n\n", "\u{4f60}\u{597d}".as_bytes(), "e\u{301}".as_bytes(), "\u{1f600}".as_bytes(), b"\x1b[31m", b"\x1b[48;2;1;2;3m",
        b"\x1b[0m", b"\x1b[H", b"\x1b[2J", b"\x1b[3J", b"\x1b[K", b"\x1b[5;10r", b"\x1b[r", b"\x1bM", b"\x1b[3L", b"\x1b[2M", b"\x1b[4P",
        b"\x1b[?1049h", b"\x1b[?1049l", b"\x1b[7m", b"\x1b[10;5H", b"\x1b]0;title\x07", b"\t", b"\x08", b"a long line that wraps around the end of a narrow screen ",
    ];

    #[test]
    fn a_viewer_ends_with_the_sharers_screen_whatever_was_printed() {
        for seed in 1..400 {
            let mut r = Random(seed * 7919);
            let mut grid = Grid::new(Size { cols: 40, rows: 12 });
            let (mut view, mut late) = (View::default(), View::default());
            give(&mut view, &grid.whole());
            for step in 0..200 {
                for _ in 0..r.below(30) {
                    grid.feed(PIECES[r.below(PIECES.len())]);
                }
                if r.below(40) == 0 {
                    grid.resize(Size { cols: 20 + r.below(60), rows: 5 + r.below(20) });
                }
                if let Some(msg) = grid.update() {
                    assert_eq!(give(&mut view, &msg), Took::Current, "seed {seed} step {step}");
                    if step > 100 {
                        give(&mut late, &msg);
                    }
                }
                if step == 100 {
                    give(&mut late, &grid.whole());
                }
                assert_eq!(view.text(), grid.text(), "seed {seed} step {step}");
                if step >= 100 {
                    assert_eq!(late.text(), grid.text(), "late, seed {seed} step {step}");
                }
            }
        }
    }

    #[test]
    fn a_lost_update_is_noticed_and_a_fresh_screen_mends_it() {
        let mut grid = Grid::new(Size { cols: 40, rows: 5 });
        let mut view = View::default();
        give(&mut view, &grid.whole());
        for i in 0..10 {
            grid.feed(format!("line {i}\r\n").as_bytes());
            let msg = grid.update().unwrap();
            if i == 5 {
                continue;
            }
            let took = give(&mut view, &msg);
            assert_eq!(took == Took::Current, i < 5, "{i}: {took:?}");
            assert_eq!(took == Took::Gap, i == 6, "{i}: {took:?}");
        }
        assert_eq!(give(&mut view, &grid.whole()), Took::Current);
        assert_eq!(view.text(), grid.text());
    }

    #[test]
    fn nothing_a_program_prints_reaches_a_viewer_as_a_code() {
        let mut grid = Grid::new(Size { cols: 80, rows: 10 });
        grid.feed(b"\x1b]52;c;c2VjcmV0\x07\x1b]0;evil title\x07\x1b]8;;http://evil.example\x07link\x1b]8;;\x07\x1b[c\x1b[6n\x1b]10;?\x07\x1bP+q544e\x1b\\\x9b31mx\x1b]9;note\x07");
        let sent: Vec<u8> = encode(&grid.update().unwrap()).concat();
        let sent = String::from_utf8(sent).unwrap();
        for bad in ["\\u001b", "\u{1b}", "secret", "c2Vj", "evil", "note", "544e"] {
            assert!(!sent.contains(bad), "{bad}: {sent}");
        }
        assert!(sent.contains("link"));
    }
}
