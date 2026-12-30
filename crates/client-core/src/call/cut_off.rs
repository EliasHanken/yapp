//! Whose voice stopped coming, though nothing says why: their connection is gone, or as good
//! as gone. Someone who is only quiet sends a packet now and then, about every 400 ms, and
//! someone muted says so. Their camera or share still coming, it's only their microphone.
//!
//! The media server says that too, but only 5 to 15 seconds later: it looks every five, and
//! tells every five (LiveKit 1.14). Your own connection may be at fault as well, and then
//! nothing at all comes: so it's only said of someone once other things have come meanwhile.
//! It counts samples, not time, as [`super::stats`]' contacts do.

use std::collections::{HashMap, HashSet};

use super::stats::MeasuredStats;

/// After so many samples in a row without a packet of theirs they're cut off: three seconds.
const SILENT: u32 = 3;
/// In so many of those something else has to have come: one may have been on its way already.
const OTHERS: u32 = 2;

/// Those whose voice should have come and didn't: by the media server's names.
#[derive(Debug, Default)]
pub(super) struct Unheard {
    /// Not since the last sample. That may be your own connection.
    pub(super) missed: HashSet<String>,
    /// For so long, though something else came, that they're cut off.
    pub(super) cut_off: HashSet<String>,
}

/// Follows each voice from sample to sample.
#[derive(Debug, Default)]
pub(super) struct CutOffs {
    arrived: Option<u64>,
    voices: HashMap<String, Voice>,
}

#[derive(Debug, Default)]
struct Voice {
    packets: u64,
    /// What else of theirs came ([`super::stats::MeasuredPerson::besides_voice`]).
    besides: u64,
    /// Samples in a row to which nothing of theirs came.
    silent: u32,
    /// And in how many of them something else did.
    others: u32,
}

impl CutOffs {
    /// Who isn't heard as of `sample`.
    pub(super) fn after(&mut self, sample: &MeasuredStats) -> Unheard {
        let more = match (self.arrived, sample.arrived) {
            (Some(before), Some(now)) => now > before,
            _ => false,
        };
        self.arrived = sample.arrived;
        let mut before = std::mem::take(&mut self.voices);
        for person in &sample.people {
            let Some(packets) = person.voice else {
                continue;
            };
            let besides = person.besides_voice;
            let voice = match before.remove(&person.identity) {
                Some(was) if (was.packets, was.besides) == (packets, besides) => Voice {
                    packets,
                    besides,
                    silent: was.silent.saturating_add(1),
                    others: was.others.saturating_add(u32::from(more)),
                },
                _ => Voice {
                    packets,
                    besides,
                    ..Voice::default()
                },
            };
            self.voices.insert(person.identity.clone(), voice);
        }
        let those = |is: fn(&Voice) -> bool| {
            let voices = self.voices.iter().filter(move |(_, voice)| is(voice));
            voices.map(|(who, _)| who.clone()).collect()
        };
        Unheard {
            missed: those(|voice| voice.silent >= 1),
            cut_off: those(|voice| voice.silent >= SILENT && voice.others >= OTHERS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::stats::MeasuredPerson;
    use super::*;

    /// What a second brought: all that arrived until then, and Ada's packets, `None` while
    /// there is nothing to hear of her.
    type Second = (u64, Option<u64>);
    /// And what came of her camera.
    type WithCamera = (u64, Option<u64>, u64);

    /// Whether Ada is cut off after each of `seconds`.
    fn cut_off(seconds: &[Second]) -> Vec<bool> {
        let seconds = seconds.iter().map(|(arrived, voice)| (*arrived, *voice, 0));
        cut_off_on_camera(&seconds.collect::<Vec<_>>())
    }

    fn cut_off_on_camera(seconds: &[WithCamera]) -> Vec<bool> {
        let mut cut_offs = CutOffs::default();
        let after = |(arrived, voice, besides): &WithCamera| {
            let ada = MeasuredPerson {
                identity: "ada".into(),
                voice: *voice,
                besides_voice: *besides,
                reception: Default::default(),
            };
            let unheard = cut_offs.after(&MeasuredStats {
                arrived: Some(*arrived),
                people: vec![ada],
                ..MeasuredStats::default()
            });
            unheard.cut_off.contains("ada")
        };
        seconds.iter().map(after).collect()
    }

    #[test]
    fn who_isnt_heard_for_three_seconds_while_others_are_is_cut_off_until_heard_again() {
        let seconds = [
            (100, Some(50)),
            (150, Some(50)),
            (200, Some(50)),
            (250, Some(50)),
            (300, Some(50)),
            (350, Some(51)),
        ];
        assert_eq!(cut_off(&seconds), [false, false, false, true, true, false]);
    }

    /// Alone with them, only the server's answers come, every two or three seconds.
    #[test]
    fn with_nobody_else_in_the_call_it_takes_a_little_longer() {
        let seconds = [100, 101, 101, 102, 102].map(|arrived| (arrived, Some(50)));
        assert_eq!(cut_off(&seconds), [false, false, false, true, true]);
        let seconds = [100, 100, 101, 101, 101, 102].map(|arrived| (arrived, Some(50)));
        assert_eq!(cut_off(&seconds)[3..], [false, false, true]);
    }

    /// The media server's word on them may be late then, whoever was gone.
    #[test]
    fn a_second_without_someone_is_told_even_if_nothing_else_came() {
        let mut cut_offs = CutOffs::default();
        let mut missed = |arrived, voice| {
            let ada = MeasuredPerson {
                identity: "ada".into(),
                voice: Some(voice),
                besides_voice: 0,
                reception: Default::default(),
            };
            let unheard = cut_offs.after(&MeasuredStats {
                arrived: Some(arrived),
                people: vec![ada],
                ..MeasuredStats::default()
            });
            unheard.missed.contains("ada")
        };
        let seconds = [(100, 50), (150, 60), (200, 60), (200, 60), (250, 70)];
        let missed = seconds.map(|(arrived, voice)| missed(arrived, voice));
        assert_eq!(missed, [false, false, true, true, false]);
    }

    /// Their microphone stopped working, say: nothing is wrong with their connection.
    #[test]
    fn someone_whose_camera_still_comes_isnt_cut_off_until_that_stops_too() {
        let mut seconds: Vec<_> = (0..6).map(|s| (100 + s * 50, Some(50), s * 900)).collect();
        let last = 5 * 900;
        seconds.extend((6..10).map(|s| (100 + s * 50, Some(50), last)));
        let mut told = [false; 10];
        told[8..].fill(true);
        assert_eq!(cut_off_on_camera(&seconds), told);
    }

    #[test]
    fn your_own_connection_gone_nobody_else_is_cut_off() {
        let mut seconds = vec![(100, Some(50)), (110, Some(50))];
        seconds.extend([(110, Some(50)); 20]);
        // Back again, with all of them.
        seconds.push((200, Some(60)));
        assert_eq!(cut_off(&seconds), [false; 23]);
    }

    #[test]
    fn someone_quiet_or_muted_isnt_cut_off() {
        let quiet: Vec<_> = (0..20).map(|s| (s * 50, Some(s * 2))).collect();
        assert_eq!(cut_off(&quiet), [false; 20]);
        let mut muted = vec![(100, Some(50))];
        muted.extend((1..20).map(|s| (100 + s * 50, None)));
        // Unmuted, the first packet takes a moment, and the seconds before don't count.
        muted.push((2000, Some(50)));
        assert_eq!(cut_off(&muted), [false; 21]);
    }

    /// The engine published their voice anew, and counts from the start.
    #[test]
    fn a_count_that_starts_over_is_a_sign_of_life() {
        let seconds = [(100, 50), (150, 50), (200, 50), (250, 3)].map(|(a, v)| (a, Some(v)));
        assert_eq!(cut_off(&seconds), [false; 4]);
    }
}
