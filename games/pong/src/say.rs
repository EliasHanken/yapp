//! What the screen tells the rules, and what they tell it.

/// Which way your paddle goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Way {
    #[default]
    Still,
    Up,
    Down,
}

impl Way {
    pub fn sign(self) -> f32 {
        match self {
            Way::Still => 0.0,
            Way::Up => -1.0,
            Way::Down => 1.0,
        }
    }
}

/// From the screen, one byte each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    Go(Way),
    Start,
}

impl Wish {
    const ALL: [Wish; 4] = [
        Wish::Go(Way::Still),
        Wish::Go(Way::Up),
        Wish::Go(Way::Down),
        Wish::Start,
    ];

    pub fn write(self) -> Vec<u8> {
        let at = Self::ALL.iter().position(|w| *w == self).unwrap_or(0);
        vec![at as u8]
    }

    /// `None` for anything the screen never says: whoever plays could say it themselves.
    pub fn read(bytes: &[u8]) -> Option<Wish> {
        let [at] = bytes else { return None };
        Self::ALL.get(usize::from(*at)).copied()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    /// Nobody pressed Start yet.
    #[default]
    Waiting,
    Playing,
    /// Somebody won.
    Over,
}

/// How things stand, 30 times a second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct State {
    pub phase: Phase,
    /// The ball's middle, and how far it goes in a second.
    pub ball: [f32; 2],
    pub speed: [f32; 2],
    /// The tops of the paddles: yours and the computer's.
    pub paddles: [f32; 2],
    pub points: [u8; 2],
}

impl State {
    const LENGTH: usize = 6 * 4 + 3;

    pub fn write(&self) -> Vec<u8> {
        let phase = match self.phase {
            Phase::Waiting => 0,
            Phase::Playing => 1,
            Phase::Over => 2,
        };
        let numbers = [self.ball, self.speed, self.paddles].concat();
        let mut bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        bytes.extend([self.points[0], self.points[1], phase]);
        bytes
    }

    pub fn read(bytes: &[u8]) -> Option<State> {
        if bytes.len() != Self::LENGTH {
            return None;
        }
        let (numbers, rest) = bytes.split_at(6 * 4);
        let mut n = [0.0; 6];
        for (to, from) in n.iter_mut().zip(numbers.as_chunks().0) {
            *to = f32::from_le_bytes(*from);
        }
        Some(State {
            phase: match rest[2] {
                0 => Phase::Waiting,
                1 => Phase::Playing,
                _ => Phase::Over,
            },
            ball: [n[0], n[1]],
            speed: [n[2], n[3]],
            paddles: [n[4], n[5]],
            points: [rest[0], rest[1]],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_heard_and_nothing_else() {
        for wish in Wish::ALL {
            assert_eq!(Wish::read(&wish.write()), Some(wish));
        }
        for odd in [&[][..], &[4], &[0, 0]] {
            assert_eq!(Wish::read(odd), None);
        }
        let state = State {
            phase: Phase::Over,
            ball: [1.0, 2.0],
            speed: [-3.0, 4.5],
            paddles: [5.0, 6.0],
            points: [5, 3],
        };
        assert_eq!(State::read(&state.write()), Some(state));
        assert_eq!(State::read(&state.write()[1..]), None);
    }
}
