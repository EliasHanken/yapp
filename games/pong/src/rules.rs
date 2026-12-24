//! Who is where, who scored and who won.

use crate::say::{Phase, State, Way, Wish};
use crate::size::{BALL, HIGH, LOWEST, MARGIN, PADDLE, SPEED, THICK, WIDE};

pub const TICKS: f32 = 30.0;
pub const TO_WIN: u8 = 5;
/// The ball's first speed sideways, how much faster each hit makes it, and the most.
const SERVE: f32 = 260.0;
const FASTER: f32 = 1.06;
const FASTEST: f32 = 560.0;
/// How fast the computer's paddle goes. Slower than a steep ball, so it can be beaten.
const COMPUTER: f32 = 170.0;
/// How long the ball waits in the middle, in ticks.
const BREATH: u32 = 24;

pub struct Rules {
    state: State,
    way: Way,
    /// Ticks until the ball goes.
    wait: u32,
    chance: u64,
}

impl Rules {
    pub fn new(seed: u64) -> Rules {
        let middle = LOWEST / 2.0;
        let state = State {
            ball: [WIDE / 2.0, HIGH / 2.0],
            paddles: [middle, middle],
            ..State::default()
        };
        Rules {
            state,
            way: Way::Still,
            wait: 0,
            // Zero would stay zero.
            chance: seed | 1,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn wish(&mut self, wish: Wish) {
        match wish {
            Wish::Go(way) => self.way = way,
            Wish::Start if self.state.phase != Phase::Playing => {
                self.state.points = [0, 0];
                self.state.phase = Phase::Playing;
                self.serve(1.0);
            }
            Wish::Start => {}
        }
    }

    /// One tick. True when it ended the round.
    pub fn tick(&mut self) -> bool {
        let state = &mut self.state;
        let step = SPEED / TICKS * self.way.sign();
        state.paddles[0] = (state.paddles[0] + step).clamp(0.0, LOWEST);
        if state.phase != Phase::Playing {
            return false;
        }
        self.follow();
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        self.fly()
    }

    /// The computer goes where the ball is, but not when it's as good as there: it would
    /// tremble.
    fn follow(&mut self) {
        let state = &mut self.state;
        let off = state.ball[1] - (state.paddles[1] + PADDLE / 2.0);
        if off.abs() > PADDLE / 6.0 {
            let step = off.clamp(-COMPUTER / TICKS, COMPUTER / TICKS);
            state.paddles[1] = (state.paddles[1] + step).clamp(0.0, LOWEST);
        }
    }

    fn fly(&mut self) -> bool {
        let state = &mut self.state;
        let half = BALL / 2.0;
        for axis in 0..2 {
            state.ball[axis] += state.speed[axis] / TICKS;
        }
        if state.ball[1] < half || state.ball[1] > HIGH - half {
            state.ball[1] = state.ball[1].clamp(half, HIGH - half);
            state.speed[1] = -state.speed[1];
        }
        let side = usize::from(state.speed[0] > 0.0);
        // Where the ball's middle is when it touches this side's paddle.
        let line = MARGIN + THICK + half;
        let (line, past) = match side {
            0 => (line, state.ball[0] <= line),
            _ => (WIDE - line, state.ball[0] >= WIDE - line),
        };
        if !past {
            return false;
        }
        let off = state.ball[1] - (state.paddles[side] + PADDLE / 2.0);
        let was_behind = (state.ball[0] - line).abs() > FASTEST / TICKS + THICK;
        if off.abs() <= PADDLE / 2.0 + half && !was_behind {
            state.ball[0] = line;
            let faster = (state.speed[0].abs() * FASTER).min(FASTEST);
            state.speed[0] = if side == 0 { faster } else { -faster };
            // The further from the paddle's middle, the steeper.
            state.speed[1] = off / (PADDLE / 2.0) * faster * 0.8;
            return false;
        }
        if (0.0..=WIDE).contains(&state.ball[0]) {
            return false;
        }
        let winner = 1 - side;
        state.points[winner] += 1;
        if state.points[winner] == TO_WIN {
            state.phase = Phase::Over;
            state.speed = [0.0, 0.0];
            return true;
        }
        // Towards whoever just lost the point.
        self.serve(if side == 0 { -1.0 } else { 1.0 });
        false
    }

    fn serve(&mut self, towards: f32) {
        // xorshift: any seed but zero goes through them all.
        self.chance ^= self.chance << 13;
        self.chance ^= self.chance >> 7;
        self.chance ^= self.chance << 17;
        let slope = (self.chance % 1000) as f32 / 1000.0 - 0.5;
        self.state.ball = [WIDE / 2.0, HIGH / 2.0];
        self.state.speed = [SERVE * towards, SERVE * slope];
        self.wait = BREATH;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Play until the round ends, choosing a way at each tick.
    fn play(seed: u64, choose: impl Fn(&State) -> Way) -> Vec<State> {
        let mut rules = Rules::new(seed);
        rules.wish(Wish::Start);
        let mut seen = Vec::new();
        for _ in 0..60 * 60 * 30 {
            rules.wish(Wish::Go(choose(&rules.state())));
            let over = rules.tick();
            seen.push(rules.state());
            if over {
                return seen;
            }
        }
        panic!("a round of an hour");
    }

    /// Someone who is always where the ball comes, and hits it with an end of the paddle.
    fn keen(state: &State) -> Way {
        let off = state.ball[1] - (state.paddles[0] + PADDLE * 0.9);
        match off {
            off if off < -8.0 => Way::Up,
            off if off > 8.0 => Way::Down,
            _ => Way::Still,
        }
    }

    #[test]
    fn nobody_plays_before_start() {
        let mut rules = Rules::new(1);
        rules.wish(Wish::Go(Way::Up));
        assert!((0..100).all(|_| !rules.tick()));
        let state = rules.state();
        assert_eq!((state.phase, state.ball), (Phase::Waiting, [320.0, 180.0]));
        assert_eq!(state.paddles[0], 0.0, "but you can try your paddle");
    }

    #[test]
    fn standing_still_loses_and_playing_well_wins() {
        let still = play(7, |_| Way::Still);
        assert_eq!(still.last().map(|s| s.points[1]), Some(TO_WIN));
        let won = (0..20).filter(|seed| {
            let last = play(*seed, keen).last().copied().unwrap_or_default();
            last.points[0] == TO_WIN
        });
        assert!(won.count() >= 15, "the computer can be beaten");
    }

    #[test]
    fn everything_stays_on_the_field() {
        for seed in 0..20 {
            for state in play(seed, keen) {
                assert!(state.paddles.iter().all(|y| (0.0..=LOWEST).contains(y)));
                assert!((0.0..=HIGH).contains(&state.ball[1]));
                assert!(state.points.iter().all(|p| *p <= TO_WIN));
            }
        }
    }

    #[test]
    fn the_same_seed_and_wishes_play_the_same_round() {
        assert_eq!(play(3, keen), play(3, keen));
        assert_ne!(play(3, keen), play(4, keen));
    }

    #[test]
    fn start_begins_again_after_a_round_but_not_in_one() {
        let mut rules = Rules::new(1);
        rules.wish(Wish::Start);
        while !rules.tick() {}
        assert_eq!(rules.state().phase, Phase::Over);
        rules.wish(Wish::Start);
        assert_eq!(rules.state().points, [0, 0]);
        rules.state.points = [1, 2];
        rules.wish(Wish::Start);
        assert_eq!(rules.state().points, [1, 2]);
    }
}
