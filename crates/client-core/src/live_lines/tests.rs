//! What an app makes of what it hears of a live sheet, in whatever order it comes.

use super::sheet::{BYTES, ROWS};
use super::*;
use yapp_protocol::lines::Run;

fn part(first: u64, skipped: u64, words: &[&str]) -> LinesPart {
    LinesPart {
        first,
        skipped,
        lines: words.iter().map(|words| Line::plain(*words)).collect(),
    }
}

struct Ada {
    me: UserId,
    sheet: Sheet,
}

impl Ada {
    fn new() -> Ada {
        let me = UserId::new();
        Ada {
            me,
            sheet: Sheet::new(me),
        }
    }

    fn answer(&self, run: u64, parts: Vec<LinesPart>, rev: u64) -> LinesAnswer {
        LinesAnswer::Live {
            run,
            parts,
            watching: vec![self.me],
            watching_rev: rev,
        }
    }

    fn answered(&mut self, run: u64, parts: Vec<LinesPart>) -> Ask {
        let answer = self.answer(run, parts, 1);
        self.sheet.answered(answer)
    }

    /// She follows run 5, and has `words`.
    fn with(words: &[&str]) -> Ada {
        let mut ada = Ada::new();
        assert_eq!(ada.sheet.asks(), None);
        assert_eq!(ada.answered(5, vec![part(1, 0, words)]), Ask::No);
        ada
    }

    fn lines(&mut self, run: u64, part: LinesPart) -> Ask {
        self.sheet.lines(run, part, 1)
    }

    /// Her rows, a gap as `·` and how many.
    fn rows(&self) -> Vec<String> {
        let rows = self.sheet.now().rows.into_iter();
        rows.map(|row| match row {
            LiveRow::Line(line) => line.words(),
            LiveRow::Skipped(n) => format!("·{n}"),
        })
        .collect()
    }

    fn state(&self) -> FollowState {
        self.sheet.now().state
    }
}

#[test]
fn lines_come_after_one_another_and_a_gap_is_told() {
    let mut ada = Ada::with(&["a", "b"]);
    assert_eq!(ada.state(), FollowState::Live);
    assert_eq!(ada.lines(5, part(3, 0, &["c"])), Ask::No);
    assert_eq!(ada.lines(5, part(14, 10, &["d"])), Ask::No, "the bot's own");
    assert_eq!(ada.lines(5, part(17, 2, &[])), Ask::No);
    assert_eq!(ada.lines(5, part(18, 1, &["e"])), Ask::No);
    assert_eq!(ada.rows(), ["a", "b", "c", "·10", "d", "·3", "e"]);
    // Again, or some of it.
    assert_eq!(ada.lines(5, part(18, 1, &["e"])), Ask::No);
    assert_eq!(ada.lines(5, part(18, 0, &["e", "f"])), Ask::No);
    assert_eq!(ada.rows().len(), 8);
    assert_eq!(ada.sheet.asks(), Some((5, 19)));
}

/// A frame was left out: she asks from the last line she has, and what came meanwhile goes after
/// the answer.
#[test]
fn whats_missing_is_asked_for_and_goes_where_it_belongs() {
    let mut ada = Ada::with(&["a"]);
    assert_eq!(ada.lines(5, part(4, 0, &["d"])), Ask::Now);
    assert_eq!(ada.rows(), ["a"], "not out of order");
    assert_eq!(ada.sheet.asks(), Some((5, 1)));
    assert_eq!(ada.lines(5, part(5, 0, &["e"])), Ask::Now);
    assert_eq!(ada.answered(5, vec![part(2, 0, &["b", "c", "d"])]), Ask::No);
    assert_eq!(ada.rows(), ["a", "b", "c", "d", "e"]);

    // The answer is from before the frame that got lost.
    ada.lines(5, part(8, 0, &["h"]));
    assert_eq!(ada.answered(5, vec![part(6, 0, &["f"])]), Ask::Now);
    assert_eq!(ada.answered(5, vec![part(7, 0, &["g", "h"])]), Ask::No);
    assert_eq!(ada.rows()[5..], ["f", "g", "h"]);
}

#[test]
fn what_never_comes_is_a_gap_in_the_end() {
    let mut ada = Ada::with(&["a"]);
    ada.lines(5, part(4, 1, &["d"]));
    assert_eq!(ada.answered(5, vec![]), Ask::Now);
    assert_eq!(ada.answered(5, vec![]), Ask::Now);
    assert_eq!(ada.answered(5, vec![]), Ask::No);
    assert_eq!(ada.rows(), ["a", "·2", "d"]);
}

/// Those the sheet was opened to aren't told that there was more; nor is a gap shown before the
/// first line there is.
#[test]
fn nothing_was_missed_before_an_answer_begins() {
    let mut ada = Ada::new();
    ada.answered(5, vec![part(8, 0, &[])]);
    assert_eq!(ada.lines(5, part(8, 0, &["first"])), Ask::No);
    assert_eq!(ada.rows(), ["first"]);
    assert_eq!(ada.answered(5, vec![part(20, 0, &["later"])]), Ask::No);
    assert_eq!(ada.rows(), ["first", "later"]);
    let mut ada = Ada::new();
    ada.answered(5, vec![part(101, 100, &["x"])]);
    assert_eq!(ada.rows(), ["x"]);
}

#[test]
fn another_run_begins_with_nothing_of_the_last() {
    let mut ada = Ada::with(&["a", "b"]);
    assert_eq!(ada.lines(6, part(1, 0, &["anew"])), Ask::No);
    assert_eq!(ada.rows(), ["anew"]);
    assert_eq!(ada.lines(5, part(3, 0, &["old"])), Ask::No);
    assert_eq!(ada.rows(), ["anew"], "the last run's, late");
    // Its beginning is missing.
    assert_eq!(ada.lines(7, part(9, 0, &["i"])), Ask::Now);
    assert_eq!(ada.sheet.asks(), Some((6, 1)));
    let from_the_start = vec![part(1, 0, &["g", "h"]), part(9, 6, &["i"])];
    assert_eq!(ada.answered(7, from_the_start), Ask::No);
    assert_eq!(ada.rows(), ["g", "h", "·6", "i"]);

    // An answer from before the run she heard of meanwhile.
    ada.sheet.asks();
    ada.lines(8, part(1, 0, &["newest"]));
    assert_eq!(ada.answered(7, vec![part(10, 0, &["j"])]), Ask::Now);
    assert_eq!(ada.rows(), ["newest"]);
    // The server's clock went back: its word is taken once nothing says otherwise.
    ada.sheet.asks();
    assert_eq!(ada.answered(3, vec![part(1, 0, &["back"])]), Ask::No);
    assert_eq!(ada.rows(), ["back"]);
}

#[test]
fn whoever_is_out_has_nothing_left_here_and_asks_why() {
    let mut ada = Ada::with(&["secret"]);
    let bo = UserId::new();
    assert_eq!(ada.sheet.watching(vec![ada.me, bo], 2), Ask::No);
    assert_eq!(ada.sheet.now().watching, [ada.me, bo]);
    assert_eq!(ada.sheet.watching(vec![ada.me], 1), Ask::No);
    assert_eq!(ada.sheet.now().watching.len(), 2, "that was an older list");
    ada.lines(5, part(9, 0, &["another secret"]));
    assert_eq!(ada.sheet.watching(vec![], 3), Ask::Now);
    let now = ada.sheet.now();
    assert_eq!(
        (now.state, now.rows, now.watching),
        (FollowState::Asking, vec![], vec![])
    );
    // Let in before that, says an answer that took longer.
    let late = ada.answer(5, vec![part(1, 0, &["secret"])], 2);
    assert_eq!(ada.sheet.answered(late), Ask::Now);
    assert_eq!((ada.state(), ada.rows().len()), (FollowState::Asking, 0));
    assert_eq!(ada.sheet.answered(LinesAnswer::NotForYou), Ask::No);
    assert_eq!(ada.state(), FollowState::NotForYou);
    assert_eq!(ada.lines(5, part(2, 0, &["more"])), Ask::No);
    assert!(ada.rows().is_empty());

    for answer in [
        LinesAnswer::NotForYou,
        LinesAnswer::Full,
        LinesAnswer::Unknown,
    ] {
        let mut ada = Ada::with(&["secret"]);
        ada.sheet.answered(answer);
        assert!(ada.rows().is_empty() && ada.state() != FollowState::Live);
    }
    let mut ada = Ada::with(&["secret"]);
    ada.sheet.not_there();
    assert!(ada.rows().is_empty() && ada.state() == FollowState::Gone);
}

/// Lines name the list that was there as they were sent.
#[test]
fn a_list_that_got_lost_is_asked_for_in_a_moment() {
    let mut ada = Ada::with(&[]);
    let line = |n| part(n, 0, &["x"]);
    assert_eq!(ada.sheet.lines(5, line(1), 2), Ask::Soon);
    assert_eq!(
        ada.sheet.watching(vec![ada.me], 2),
        Ask::No,
        "it came after"
    );
    assert_eq!(ada.sheet.lines(5, line(2), 2), Ask::No);
}

#[test]
fn off_the_gateway_what_is_here_stays_and_isnt_live() {
    let mut ada = Ada::with(&["a"]);
    ada.sheet.watching(vec![ada.me], 90);
    ada.sheet.cut_off();
    assert_eq!(
        (ada.state(), ada.rows()),
        (FollowState::Asking, vec!["a".into()])
    );
    ada.sheet.unanswered();
    assert!(ada.sheet.now().trouble);
    // Another server's, begun since: its lists are numbered from another time.
    ada.sheet.asks();
    assert_eq!(ada.answered(4, vec![part(1, 0, &["b"])]), Ask::No);
    let now = ada.sheet.now();
    assert_eq!((now.state, now.trouble), (FollowState::Live, false));
    assert_eq!(ada.rows(), ["b"]);
    assert_eq!(ada.sheet.watching(vec![ada.me, UserId::new()], 2), Ask::No);
    assert_eq!(ada.sheet.now().watching.len(), 2);
}

/// However much comes, the newest stay, and no more than so many or so heavy.
#[test]
fn a_flood_keeps_the_newest() {
    let mut ada = Ada::with(&[]);
    let names: Vec<String> = (1..=5_000).map(|n| n.to_string()).collect();
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    ada.lines(5, part(1, 0, &all[..1]));
    ada.lines(5, part(12, 10, &all[11..]));
    let now = ada.sheet.now();
    assert_eq!(ada.rows().last().unwrap(), "5000");
    assert_eq!(now.rows.len(), ROWS);
    assert_eq!(now.gone, 1 + 1 + 4_989 - ROWS as u64);

    let heavy = Line {
        text: vec![Run::plain("x"); 400],
        ..Line::default()
    };
    let lines = vec![heavy; ROWS];
    let part = LinesPart {
        first: 5_001,
        skipped: 0,
        lines,
    };
    ada.lines(5, part);
    let held = ada.sheet.now().rows.len();
    assert!(held < ROWS && held > BYTES / (400 * 40), "{held}");

    // Frames that wait for one that's missing are few too, and a made-up number does no harm.
    let mut ada = Ada::with(&["a"]);
    for n in 0..1_000 {
        ada.lines(5, part_of_one(10 + n));
    }
    for (first, skipped) in [(u64::MAX, 0), (u64::MAX, u64::MAX), (0, 9), (0, 0)] {
        let mut ada = Ada::with(&["a"]);
        let part = LinesPart {
            first,
            skipped,
            lines: vec![Line::plain("x"); 3],
        };
        ada.lines(5, part.clone());
        ada.answered(5, vec![part]);
    }
}

fn part_of_one(first: u64) -> LinesPart {
    part(first, 0, &["x"])
}

fn a_follow() -> Follow {
    Follow::new(a_place(), UserId::new(), true)
}

fn refused(status: u16, code: ErrorCode, retry_after_s: Option<u64>) -> ApiError {
    ApiError::Status {
        status,
        code,
        message: String::new(),
        retry_after_s,
        limit: None,
        user_id: None,
    }
}

/// How long until `follow` asks again, after this answer.
fn next_after(
    follow: &Follow,
    answer: std::result::Result<LinesAnswer, ApiError>,
) -> (Duration, FollowState) {
    let mut going = follow.lock();
    let now = Instant::now();
    (going.next, going.asked) = (None, Some(now));
    going.sheet.asks();
    going.answered(answer);
    let next = going.next.expect("it always asks again");
    (next - now, going.sheet.state())
}

#[tokio::test(start_paused = true)]
async fn its_asked_again_in_its_own_time() {
    let follow = a_follow();
    let me = follow.lock().sheet.me();
    let live = LinesAnswer::Live {
        run: 1,
        parts: vec![part(1, 0, &["a"])],
        watching: vec![me],
        watching_rev: 1,
    };
    let minute = Duration::from_secs(60);
    assert_eq!(
        next_after(&follow, Ok(live.clone())),
        (minute, FollowState::Live)
    );
    // Too many questions: it waits as long as it's told to, and still follows.
    let wait = refused(429, ErrorCode::RateLimited, Some(37));
    let waits = (Duration::from_secs(37), FollowState::Live);
    assert_eq!(next_after(&follow, Err(wait)), waits);
    let mut last = Duration::ZERO;
    for _ in 0..40 {
        let (next, state) = next_after(&follow, Err(refused(503, ErrorCode::Internal, None)));
        assert!(next >= last && next <= AGAIN_LONGEST && state == FollowState::Live);
        last = next;
    }
    assert_eq!(last, AGAIN_LONGEST);
    let gone = refused(404, ErrorCode::NotFound, None);
    assert_eq!(next_after(&follow, Err(gone)), (minute, FollowState::Gone));
    let full = (WHILE_FULL, FollowState::Full);
    assert_eq!(next_after(&follow, Ok(LinesAnswer::Full)), full);
    // Something's missing at once after a question: not without a breath.
    let out = LinesAnswer::Live {
        run: 1,
        parts: vec![],
        watching: vec![],
        watching_rev: 9,
    };
    assert_eq!(next_after(&follow, Ok(out)).0, APART);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_asked_without_a_connection() {
    let follow = a_follow();
    assert!(tokio::time::timeout(minutes(1), follow.due()).await.is_ok());
    follow.lock().connected = false;
    assert!(
        tokio::time::timeout(minutes(9), follow.due())
            .await
            .is_err()
    );
}

fn minutes(n: u64) -> Duration {
    Duration::from_secs(60 * n)
}

/// Two parts of the app may show the same sheet: the server hears that nobody looks once both
/// let go.
#[test]
fn a_place_is_followed_until_the_last_lets_go() {
    let (lines, me) = (LiveLines::default(), UserId::new());
    let at = a_place();
    let (one, two) = (lines.begin(at.clone(), me), lines.begin(at.clone(), me));
    lines.let_go(&one);
    lines.done(&at);
    assert!(lines.is_followed(&at));
    lines.let_go(&two);
    assert!(!lines.is_followed(&at) && lines.at(&at).is_empty());
    lines.done(&at);
    assert!(lines.lock().places.is_empty());
}

fn a_place() -> LinesPlace {
    let panel = "server".to_owned();
    LinesPlace::of(ChannelId::new(), InstallationId::new(), panel, "log".into())
}
