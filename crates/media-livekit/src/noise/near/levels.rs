//! How loud talk is, from its voiced frames.

/// What silence measures, in dBFS.
pub(super) const SILENCE: f32 = -90.0;

/// How loud one person's louder moments are: about one voiced frame in ten is louder.
/// Follows them within a second, and a shout moves it only a little.
#[derive(Debug, Clone, Copy)]
pub(super) struct Loudness {
    db: f32,
    /// How many frames it comes from.
    frames: f32,
}

/// Frames until it's worth something: a third of a second of voice. And until it's
/// settled.
const FIRST: f32 = 30.0;
const SETTLED: f32 = 60.0;
/// The most a frame lifts it after that, in dB, so half a second of shouting isn't you.
const LIFT: f32 = 0.15;
/// How much a softer frame lowers it, in dB, and how much softer still counts as the same
/// voice.
const LOWER: f32 = 0.01;
const SAME: f32 = 12.0;

impl Loudness {
    pub(super) const UNKNOWN: Loudness = Loudness {
        db: SILENCE,
        frames: 0.0,
    };

    /// Known from before to be `db`.
    pub(super) fn known(db: f32) -> Loudness {
        Loudness {
            db,
            frames: 1_000.0,
        }
    }

    /// Found to be `db` by now: it settles again soon.
    pub(super) fn anew(db: f32) -> Loudness {
        Loudness { db, frames: 100.0 }
    }

    pub(super) fn db(&self) -> f32 {
        self.db
    }

    pub(super) fn frames(&self) -> f32 {
        self.frames
    }

    pub(super) fn is_known(&self) -> bool {
        self.frames >= FIRST
    }

    pub(super) fn hear(&mut self, db: f32) {
        self.frames += 1.0;
        if self.frames < 1.5 {
            self.db = db;
        } else if db > self.db {
            let up = (db - self.db) * (1.0 / self.frames).max(0.05);
            self.db += if self.frames < SETTLED {
                up
            } else {
                up.min(LIFT)
            };
        } else if db > self.db - SAME {
            self.db -= LOWER;
        }
    }
}

/// How loud the people around you are together: how often each decibel was heard, the
/// last half minute of talk weighing most.
#[derive(Debug)]
pub(super) struct Crowd {
    /// Full scale first, a decibel each.
    heard: [f32; 90],
    frames: f32,
}

/// What's left of a frame's weight after each later one.
const FADES: f32 = 0.9998;
/// Their louder moments: one frame in ten is louder.
const LOUDER: f32 = 0.1;

impl Default for Crowd {
    fn default() -> Self {
        Crowd {
            heard: [0.0; 90],
            frames: 0.0,
        }
    }
}

impl Crowd {
    pub(super) fn hear(&mut self, db: f32) {
        for weight in &mut self.heard {
            *weight *= FADES;
        }
        self.heard[(-db).clamp(0.0, 89.0) as usize] += 1.0;
        self.frames = self.frames * FADES + 1.0;
    }

    pub(super) fn frames(&self) -> f32 {
        self.frames
    }

    /// How loud their louder moments are, in dBFS.
    pub(super) fn db(&self) -> f32 {
        let mut louder = self.frames * LOUDER;
        for (down, weight) in self.heard.iter().enumerate() {
            louder -= weight;
            if louder <= 0.0 {
                return -(down as f32) - 0.5;
            }
        }
        SILENCE
    }
}
