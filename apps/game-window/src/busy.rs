//! A page that doesn't answer. An engine that prepares its graphics is silent for longer than
//! a page that hangs for good, and nobody can tell the two apart from outside. So after a
//! while somebody is asked, "The game is busy. Wait or close", and only one that never answers
//! is ended. Looks are counted and not a clock, as a clock goes on while the computer sleeps.

use std::time::Duration;

/// How often the window looks at its page: does it answer, and how big is it?
pub const LOOK: Duration = Duration::from_millis(250);
/// How many looks in a row the page may leave without an answer before somebody is asked:
/// 5 seconds.
pub const PATIENCE: u32 = 20;
/// How many it may leave before it's ended, whatever anybody answered: 3 minutes. That is
/// about five times the longest an engine took to start on a busy, fast computer.
pub const GIVES_UP: u32 = 720;

/// What a look at the page comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing new.
    AsBefore,
    /// It has been silent for too long: ask whether to wait or to close.
    Busy,
    /// It answers again: the question goes away by itself.
    Answers,
    /// It never answered: end it.
    Stuck,
}

/// How long a page has been silent, and whether somebody was asked about it.
#[derive(Debug, Default)]
pub struct Silence {
    busy: bool,
}

impl Silence {
    /// One look. `unanswered`: how many looks the page has left without an answer, `None` if
    /// it answered. `patience` and `gives_up` are in looks.
    pub fn look(&mut self, unanswered: Option<u32>, patience: u32, gives_up: u32) -> Verdict {
        let was_busy = self.busy;
        match unanswered {
            Some(looks) if looks >= gives_up => Verdict::Stuck,
            Some(looks) => {
                self.busy |= looks >= patience;
                match self.busy && !was_busy {
                    true => Verdict::Busy,
                    false => Verdict::AsBefore,
                }
            }
            None => {
                self.busy = false;
                match was_busy {
                    true => Verdict::Answers,
                    false => Verdict::AsBefore,
                }
            }
        }
    }

    /// Whether the page is silent now, and somebody was asked.
    pub fn is_busy(&self) -> bool {
        self.busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a page comes to that stays silent for `silent`, looked at as the window does, and
    /// then answers: every verdict but "as before", with the time it came at.
    fn watched(silent: Duration, then_looks: u32) -> Vec<(Duration, Verdict)> {
        let mut silence = Silence::default();
        let silent_looks = (silent.as_millis() / LOOK.as_millis()) as u32;
        let unanswered = (0..=silent_looks).map(Some);
        let answered = std::iter::repeat_n(None, then_looks as usize);
        let mut said = Vec::new();
        for (look, unanswered) in unanswered.chain(answered).enumerate() {
            let verdict = silence.look(unanswered, PATIENCE, GIVES_UP);
            if verdict != Verdict::AsBefore {
                said.push((LOOK * look as u32, verdict));
            }
            if verdict == Verdict::Stuck {
                break;
            }
        }
        said
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_page_that_answers_in_time_is_left_alone() {
        assert_eq!(watched(4 * SECOND, 10), []);
        assert_eq!(watched(Duration::ZERO, 1000), []);
    }

    #[test]
    fn one_silent_for_20_seconds_is_asked_about_once_and_goes_on() {
        let said = watched(20 * SECOND, 100);
        let right = [
            (5 * SECOND, Verdict::Busy),
            (20 * SECOND + LOOK, Verdict::Answers),
        ];
        assert_eq!(said, right);
    }

    #[test]
    fn one_silent_for_good_ends_after_3_minutes() {
        let said = watched(600 * SECOND, 0);
        let right = [(5 * SECOND, Verdict::Busy), (180 * SECOND, Verdict::Stuck)];
        assert_eq!(said, right);
        // A moment before that it's still there.
        let nearly = watched(180 * SECOND - LOOK, 1);
        assert_eq!(
            nearly.last().map(|(_, verdict)| *verdict),
            Some(Verdict::Answers)
        );
    }

    #[test]
    fn each_silence_is_asked_about_anew() {
        let mut silence = Silence::default();
        let mut said = Vec::new();
        for _ in 0..3 {
            let looks = (0..=PATIENCE + 5).map(Some).chain([None, None]);
            said.extend(looks.map(|unanswered| silence.look(unanswered, PATIENCE, GIVES_UP)));
        }
        said.retain(|verdict| *verdict != Verdict::AsBefore);
        assert_eq!(said, [Verdict::Busy, Verdict::Answers].repeat(3));
        assert!(!silence.is_busy());
    }

    #[test]
    fn a_page_that_loads_gets_more_patience_and_no_more_time() {
        let mut silence = Silence::default();
        let said: Vec<_> = (0..=GIVES_UP)
            .map(|looks| silence.look(Some(looks), PATIENCE * 4, GIVES_UP))
            .enumerate()
            .filter(|(_, verdict)| *verdict != Verdict::AsBefore)
            .collect();
        let right = [
            ((PATIENCE * 4) as usize, Verdict::Busy),
            (GIVES_UP as usize, Verdict::Stuck),
        ];
        assert_eq!(said, right);
    }
}
