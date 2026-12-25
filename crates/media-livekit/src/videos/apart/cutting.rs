//! Leaving out what a file says isn't to be seen or heard, such as what an encoder puts before
//! the sound to get going. Windows' versions differ in whether they do that, so the copy the
//! decoder reads says nothing of it, and it's done here with what comes out.

use std::time::Duration;

use yapp_video_file::{Cut, Cuts};

use crate::videos::{Decoder, Frame, Refused, Sound};

/// Decoders round, and so do files: a picture that's due this much before it's wanted is.
const SLACK: Duration = Duration::from_millis(1);
/// AAC sounds right only from the second of its stretches on, and one is 128 ms at most.
const LEAD: Duration = Duration::from_millis(128);

/// A decoder of all there is in a file, as what's wanted of it.
pub(super) struct Cutting {
    decoder: Box<dyn Decoder>,
    pictures: Cut,
    /// Where in the video its first picture shows.
    begins: Duration,
    /// The last one before that: it's there still, unless the next is due right then.
    before: Option<Frame>,
    /// That next one, while the one before it is handed out.
    next: Option<Frame>,
    sound: Option<Count>,
}

/// Where in its track something is that's to be seen or heard at a time in the video.
fn place(cut: &Cut, at: Duration) -> Duration {
    cut.begins.saturating_add(at.saturating_sub(cut.after))
}

/// Where in its file a video is to be opened to play it `from` there.
pub(super) fn opens_at(cuts: &Cuts, from: Duration) -> Duration {
    place(&cuts.pictures, from)
        .min(place(&cuts.sound, from))
        .saturating_sub(LEAD)
}

impl Cutting {
    /// `decoder` was opened [there](opens_at) or before, with its sound at `rate`.
    pub(super) fn new(
        decoder: Box<dyn Decoder>,
        cuts: Cuts,
        from: Duration,
        rate: Option<u32>,
    ) -> Cutting {
        Cutting {
            decoder,
            pictures: cuts.pictures,
            begins: from.max(cuts.pictures.after),
            before: None,
            next: None,
            sound: rate.map(|rate| Count::new(cuts.sound, from, rate)),
        }
    }
}

impl Decoder for Cutting {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        if let Some(next) = self.next.take() {
            return Ok(Some(next));
        }
        let (cut, begins) = (self.pictures, self.begins);
        let is_over = |at: Duration| {
            let since = at.saturating_add(SLACK).saturating_sub(cut.after);
            cut.length.is_some_and(|length| since >= length)
        };
        if is_over(begins) {
            return Ok(None);
        }
        let first = place(&cut, begins);
        while let Some(frame) = self.decoder.frame()? {
            if frame.at.saturating_add(SLACK) < first {
                self.before = Some(frame);
                continue;
            }
            let at = (cut.after).saturating_add(frame.at.saturating_sub(cut.begins));
            if is_over(at) {
                break;
            }
            let on_time = frame.at <= first.saturating_add(SLACK);
            let at = at.max(begins);
            let frame = Frame { at, ..frame };
            match self.before.take() {
                Some(before) if !on_time => {
                    self.next = Some(frame);
                    return Ok(Some(Frame {
                        at: begins,
                        ..before
                    }));
                }
                _ => return Ok(Some(frame)),
            }
        }
        Ok(self.before.take().map(|before| Frame {
            at: begins,
            ..before
        }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        let Some(count) = &mut self.sound else {
            return Ok(None);
        };
        while !count.is_over()
            && let Some(sound) = self.decoder.sound()?
        {
            if let Some(heard) = count.heard(sound) {
                return Ok(Some(heard));
            }
        }
        Ok(None)
    }

    fn goes_on(&self) -> bool {
        self.decoder.goes_on()
    }
}

/// Sound counted in samples of each channel. A decoder's times are rounded, so by them alone a
/// stretch could seem to begin before the last one ends, or something be left over at a cut.
struct Count {
    rate: u32,
    /// The samples of the file that are wanted: from the first, and not the last.
    from: i128,
    to: i128,
    /// How much later in the video each of them is.
    later: i128,
    /// Where the next stretch begins if nothing is missing.
    next: i128,
}

impl Count {
    /// This many samples off is rounding. More, and its time is taken as it's said.
    const ROUNDING: u128 = 2;

    fn new(cut: Cut, from: Duration, rate: u32) -> Count {
        let sample = |time| Count::sample(time, rate);
        let begins = sample(cut.begins);
        let later = sample(cut.after) - begins;
        Count {
            rate,
            from: begins.max(sample(from) - later),
            to: (cut.length).map_or(i128::MAX, |length| begins + sample(length)),
            later,
            next: i128::MIN,
        }
    }

    /// The sample nearest to a time.
    fn sample(time: Duration, rate: u32) -> i128 {
        const SECOND: u128 = 1_000_000_000;
        // Neither is near what would be too much for it: 2^94 and 2^32.
        ((time.as_nanos() * u128::from(rate) + SECOND / 2) / SECOND) as i128
    }

    /// Nothing that comes now is wanted.
    fn is_over(&self) -> bool {
        self.next >= self.to
    }

    /// What's wanted of the next stretch, and when it's due in the video.
    fn heard(&mut self, sound: Sound) -> Option<Sound> {
        let said = Count::sample(sound.at, self.rate);
        let at = match self.next.abs_diff(said) <= Count::ROUNDING {
            true => self.next,
            false => said,
        };
        let mut samples = sound.samples;
        let there = (samples.len() / 2) as i128;
        self.next = at + there;
        let within = |sample: i128| (sample - at).clamp(0, there) as usize * 2;
        samples.truncate(within(self.to));
        samples.drain(..within(self.from).min(samples.len()));
        let begins = u64::try_from(at.max(self.from) + self.later).ok()?;
        let nanos = u128::from(begins) * 1_000_000_000 / u128::from(self.rate.max(1));
        let at = Duration::from_nanos(u64::try_from(nanos).ok()?);
        (!samples.is_empty()).then_some(Sound { at, samples })
    }
}

#[cfg(test)]
mod tests;
