//! What Pong looks like. It draws, and decides nothing: the rules' word comes 30 times a
//! second, and in between things go on as they went.

use crate::say::{Phase, State, Way, Wish};
use crate::size::{BALL, HIGH, LOWEST, MARGIN, PADDLE, SPEED, THICK, WIDE};

/// The controls, by their numbers in `yapp-game.toml`.
const UP: u8 = 0;
const DOWN: u8 = 1;
const START: u8 = 2;

/// Longer than this and the ball waits for the rules.
const GUESS: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Default)]
pub struct Screen {
    name: String,
    state: State,
    /// Seconds since the rules' last word.
    since: f32,
    up: bool,
    down: bool,
    way: Way,
    /// Where your paddle is drawn: where you moved it, not where the rules last saw it.
    mine: f32,
    /// How many wishes went out.
    sent: u32,
    out: Vec<Wish>,
    /// What to say to somebody who can't see the points change.
    aloud: Option<String>,
}

impl Screen {
    pub fn named(&mut self, name: String) {
        self.name = name;
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn control(&mut self, number: u8, down: bool) {
        match number {
            UP => self.up = down,
            DOWN => self.down = down,
            START if down => self.wish(Wish::Start),
            _ => {}
        }
        let way = match (self.up, self.down) {
            (true, false) => Way::Up,
            (false, true) => Way::Down,
            _ => Way::Still,
        };
        if way != self.way {
            self.way = way;
            self.wish(Wish::Go(way));
        }
    }

    fn wish(&mut self, wish: Wish) {
        self.out.push(wish);
        self.sent += 1;
    }

    /// The rules' word, and the last wish they had heard then.
    pub fn shown(&mut self, state: State, heard: u32) {
        let before = std::mem::replace(&mut self.state, state);
        self.since = 0.0;
        // While a wish is on its way they can't know where your paddle is.
        if heard == self.sent {
            let off = state.paddles[0] - self.mine;
            self.mine += if off.abs() > PADDLE { off } else { off * 0.2 };
        }
        let (mine, theirs) = (state.points[0], state.points[1]);
        let said = match (before.phase, state.phase) {
            (_, Phase::Playing) if state.points == before.points => None,
            (_, Phase::Playing) if mine > before.points[0] => Some("You scored"),
            (_, Phase::Playing) if theirs > before.points[1] => Some("The computer scored"),
            (Phase::Playing, Phase::Over) if mine > theirs => Some("You won"),
            (Phase::Playing, Phase::Over) => Some("The computer won"),
            _ => None,
        };
        if let Some(said) = said {
            self.aloud = Some(format!("{said}. {mine} to {theirs}"));
        }
    }

    /// Time goes on by `seconds`.
    pub fn pass(&mut self, seconds: f32) {
        self.since += seconds;
        self.mine = (self.mine + self.way.sign() * SPEED * seconds).clamp(0.0, LOWEST);
    }

    pub fn wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.out)
    }

    pub fn aloud(&mut self) -> Option<String> {
        self.aloud.take()
    }

    /// The paddles and the ball, where they are now.
    pub fn moving(&self) -> Vec<Rect> {
        let paddle = |x, y| Rect {
            x,
            y,
            w: THICK,
            h: PADDLE,
        };
        let mut all = vec![
            paddle(MARGIN, self.mine),
            paddle(WIDE - MARGIN - THICK, self.state.paddles[1]),
        ];
        if self.state.phase == Phase::Playing {
            let [x, y] = self.ball();
            all.push(Rect {
                x: x - BALL / 2.0,
                y: y - BALL / 2.0,
                w: BALL,
                h: BALL,
            });
        }
        all
    }

    /// The ball flies on until the rules say where it is, but never through a paddle's line:
    /// only they know whether it was hit.
    fn ball(&self) -> [f32; 2] {
        let State { ball, speed, .. } = self.state;
        let middle = ball == [WIDE / 2.0, HIGH / 2.0];
        let ahead = if middle { 0.0 } else { self.since.min(GUESS) };
        let line = MARGIN + THICK + BALL / 2.0;
        let [x, y] = [ball[0] + speed[0] * ahead, ball[1] + speed[1] * ahead];
        let x = if (line..=WIDE - line).contains(&ball[0]) {
            x.clamp(line, WIDE - line)
        } else {
            x
        };
        [x, y.clamp(BALL / 2.0, HIGH - BALL / 2.0)]
    }

    pub fn points(&self) -> [u8; 2] {
        self.state.points
    }

    /// The line under the points, when nobody plays.
    pub fn line(&self) -> Option<&'static str> {
        let [mine, theirs] = self.state.points;
        match self.state.phase {
            Phase::Playing => None,
            Phase::Waiting => Some("Start when you're ready. First to 5"),
            Phase::Over if mine > theirs => Some("You won! Start plays again"),
            Phase::Over => Some("The computer won. Start plays again"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing() -> State {
        State {
            phase: Phase::Playing,
            ball: [300.0, 100.0],
            speed: [200.0, 0.0],
            paddles: [100.0, 100.0],
            points: [0, 0],
        }
    }

    #[test]
    fn your_paddle_moves_at_once_and_the_rules_put_it_right() {
        let mut screen = Screen::default();
        screen.shown(playing(), 0);
        assert_eq!(screen.mine, 100.0);
        screen.control(DOWN, true);
        screen.pass(0.1);
        assert_eq!(screen.mine, 132.0);
        // Said before they heard: it doesn't jump back.
        screen.shown(playing(), 0);
        assert_eq!(screen.mine, 132.0);
        screen.shown(playing(), 1);
        assert!(screen.mine < 132.0 && screen.mine > 120.0);
    }

    #[test]
    fn a_wish_goes_out_only_when_something_changed() {
        let mut screen = Screen::default();
        screen.control(UP, true);
        screen.control(UP, true);
        screen.control(DOWN, true);
        screen.control(START, true);
        screen.control(START, false);
        let wishes = [Wish::Go(Way::Up), Wish::Go(Way::Still), Wish::Start];
        assert_eq!(screen.wishes(), wishes);
        assert_eq!(screen.wishes(), []);
    }

    #[test]
    fn the_ball_flies_on_but_never_through_a_paddles_line() {
        let mut screen = Screen::default();
        screen.shown(playing(), 0);
        screen.pass(0.05);
        assert_eq!(screen.ball(), [310.0, 100.0]);
        screen.pass(5.0);
        assert_eq!(screen.ball(), [320.0, 100.0], "not for ever");
        let near = State {
            ball: [595.0, 100.0],
            ..playing()
        };
        screen.shown(near, 0);
        screen.pass(0.1);
        assert_eq!(screen.ball(), [600.0, 100.0]);
    }

    #[test]
    fn points_are_said_aloud_once() {
        let mut screen = Screen::default();
        screen.shown(playing(), 0);
        assert_eq!(screen.aloud(), None);
        let scored = State {
            points: [1, 0],
            ..playing()
        };
        screen.shown(scored, 0);
        assert_eq!(screen.aloud().as_deref(), Some("You scored. 1 to 0"));
        screen.shown(scored, 0);
        assert_eq!(screen.aloud(), None);
        let over = State {
            phase: Phase::Over,
            points: [1, 5],
            ..playing()
        };
        screen.shown(over, 0);
        assert_eq!(screen.aloud().as_deref(), Some("The computer won. 1 to 5"));
        assert!(screen.line().is_some());
    }
}
