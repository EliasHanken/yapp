//! Made-up videos for tests: ten pictures a second and a tone.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use yapp_client_core::call::{Picture, ShareFrame};
use yapp_media_livekit::videos::{Decoder, Frame, Refused, Sound};

const PICTURE: Duration = Duration::from_millis(100);
const SOUND: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trouble {
    /// It's found damaged before anything shows.
    Damaged,
    /// Nothing here decodes it.
    NotHere,
    /// Something is wrong here just now.
    Fails,
    /// Its pictures stop making sense this far in.
    BreaksOffAt(Duration),
    /// Its last picture is due an hour after its end.
    LastIsLate,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Film {
    pub(super) length: Duration,
    pub(super) has_sound: bool,
    /// Its sound is silence between these.
    pub(super) quiet: (Duration, Duration),
    pub(super) trouble: Option<Trouble>,
    /// Each picture takes a while, and its decoders are counted.
    pub(super) counted: Option<&'static Counted>,
}

/// How many decoders there are, and the most there were at once.
#[derive(Debug, Default)]
pub(super) struct Counted {
    open: AtomicUsize,
    pub(super) most: AtomicUsize,
}

impl Counted {
    fn opened(&self) {
        let open = self.open.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(open, Ordering::SeqCst);
    }
}

thread_local! {
    static IN_THIS_TEST: Cell<Film> = const { Cell::new(Film {
        length: Duration::from_secs(24),
        has_sound: true,
        quiet: (Duration::ZERO, Duration::ZERO),
        trouble: None,
        counted: None,
    }) };
}

impl Film {
    /// What this test's thread gets, changed by `change`.
    pub(super) fn in_this_test(change: impl FnOnce(&mut Film)) {
        let mut film = IN_THIS_TEST.get();
        change(&mut film);
        IN_THIS_TEST.set(film);
    }

    pub(super) fn wanted() -> Option<Film> {
        Some(IN_THIS_TEST.get())
    }

    pub(super) fn prepared(self) -> Result<Film, Refused> {
        match self.trouble {
            Some(Trouble::Damaged) => Err(Refused::Damaged("asked for".into())),
            _ => Ok(self),
        }
    }

    pub(super) fn open(
        self,
        from: Duration,
        rate: Option<u32>,
    ) -> Result<Box<dyn Decoder>, Refused> {
        if self.trouble == Some(Trouble::NotHere) {
            return Err(Refused::Here("asked for".into()));
        }
        if self.trouble == Some(Trouble::Fails) {
            return Err(Refused::Failed("asked for"));
        }
        if let Some(counted) = self.counted {
            counted.opened();
        }
        let picture = from.as_millis().div_ceil(PICTURE.as_millis()) as u32;
        Ok(Box::new(Reel {
            film: self,
            picture: PICTURE * picture,
            sound: from,
            rate: rate.filter(|_| self.has_sound),
        }))
    }
}

struct Reel {
    film: Film,
    picture: Duration,
    sound: Duration,
    rate: Option<u32>,
}

impl Drop for Reel {
    fn drop(&mut self) {
        if let Some(counted) = self.film.counted {
            counted.open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Decoder for Reel {
    /// Each picture is as wide as its number, and one more.
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        if self.film.counted.is_some() {
            std::thread::sleep(PICTURE);
        }
        let at = self.picture;
        self.picture += PICTURE;
        if let Some(Trouble::BreaksOffAt(end)) = self.film.trouble
            && at >= end
        {
            return Err(Refused::Damaged("asked for".into()));
        }
        let late = self.film.trouble == Some(Trouble::LastIsLate);
        let at = match late && at == self.film.length {
            true => at + Duration::from_secs(3_600),
            false => at,
        };
        let is_there = at < self.film.length || at >= Duration::from_secs(3_600);
        let width = (at.as_millis() / PICTURE.as_millis()) as u32 + 1;
        Ok(is_there.then(|| Frame {
            at,
            picture: ShareFrame {
                width,
                height: 1,
                picture: Picture::Bgra(Arc::new(vec![7; width as usize * 4])),
            },
        }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        let (at, Some(rate)) = (self.sound, self.rate) else {
            return Ok(None);
        };
        self.sound += SOUND;
        let samples = rate as usize / 50 * 2;
        let (from, to) = self.film.quiet;
        let loud = if (from..to).contains(&at) { 0.0 } else { 0.1 };
        Ok((at < self.film.length).then(|| Sound {
            at,
            samples: vec![loud; samples],
        }))
    }

    fn goes_on(&self) -> bool {
        false
    }
}
