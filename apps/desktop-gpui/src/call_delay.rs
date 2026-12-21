//! Each person's delay in your call (fast voice slice 2b, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"): a quiet figure on each tile of your call's stage, and a "Delay to
//! you" section in Call details that shows what each figure is made of.
//!
//! On your own tile it's your round trip to the media server; on someone else's, about
//! how long their voice takes to reach you, network and buffer (client-core's
//! [`VoiceDelays`]). Coloured on `CallQuality`'s lines, said in words for screen
//! readers, and rounded on the tiles so the number doesn't tick every second. Nothing
//! shows on a server that doesn't pass round trips (`voice.ping.v1`), or for a figure
//! not measured yet.
//!
//! Figures come about once a second; the shell redraws for them only when what's on
//! screen of them changes ([`OnScreen`], noted each time the shell draws).

use std::time::Duration;

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::call::{CallPath, CallQuality, PersonDelay, VoiceDelays};
use yapp_domain::{ChannelId, UserId};

use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;
use crate::ui::tooltip::Tooltip;
use crate::voice::{Tone, signal, tone_color};

/// A figure on a tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TileDelay {
    /// As shown: "70 ms".
    pub text: String,
    /// Its dot's colour, from `CallQuality`'s lines.
    pub tone: Tone,
    /// What a screen reader adds to the tile's name: "delay about 70 milliseconds, good".
    pub words: String,
    /// What it's made of, on hover.
    pub hover: &'static str,
}

/// The figure on `user`'s tile from `delays`, if there's one to show: your own round
/// trip on yours (`me`), how long their voice takes to reach you on anyone else's.
pub(crate) fn tile_delay(delays: &VoiceDelays, user: UserId, me: UserId) -> Option<TileDelay> {
    if user == me {
        let rtt = calm(delays.round_trip?);
        return Some(TileDelay {
            text: short(rtt),
            tone: tone_of(rtt),
            words: format!("round trip {}, {}", spoken(rtt), quality_word(rtt)),
            hover: match delays.path {
                Some(CallPath::Direct { same_network: true }) => {
                    "Your round trip, direct on your network"
                }
                Some(CallPath::Direct { .. }) => "Your round trip, direct",
                Some(CallPath::Relay) | None => "Your round trip to the media server",
            },
        });
    }
    let person = delays.people.iter().find(|p| p.user == user)?;
    let delay = calm(person.delay?);
    Some(TileDelay {
        text: short(delay),
        tone: tone_of(delay),
        words: format!("delay about {}, {}", spoken(delay), quality_word(delay)),
        hover: match delays.path {
            Some(CallPath::Direct { .. }) => {
                "Half your round trip and your buffer; devices add more"
            }
            Some(CallPath::Relay) | None => {
                "Half their round trip, half yours and your buffer; devices add more"
            }
        },
    })
}

/// One person's row in Call details: about how long their voice takes to reach you,
/// and what that's made of, or what it still waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DelayRow {
    pub user: UserId,
    pub value: String,
    pub detail: String,
}

pub(crate) fn delay_row(delays: &VoiceDelays, person: &PersonDelay) -> DelayRow {
    let row = |value: String, detail: &str| DelayRow {
        user: person.user,
        value,
        detail: detail.to_owned(),
    };
    let direct = matches!(delays.path, Some(CallPath::Direct { .. }));
    let (yours, theirs, buffer) = (
        delays.round_trip,
        person.their_round_trip,
        person.jitter_buffer,
    );
    match (yours, theirs, buffer) {
        (Some(yours), _, Some(buffer)) if direct => {
            let (network, buffer) = (millis(yours / 2), millis(buffer));
            row(
                short_ms(network + buffer),
                &format!("Network {network} · buffer {buffer} ms"),
            )
        }
        (Some(yours), Some(theirs), Some(buffer)) => {
            let (theirs, yours, buffer) = (millis(theirs / 2), millis(yours / 2), millis(buffer));
            // The parts as shown add up to the total shown.
            row(
                short_ms(theirs + yours + buffer),
                &format!("Theirs {theirs} · yours {yours} · buffer {buffer} ms"),
            )
        }
        (_, None, None) if !direct => row(
            NOT_YET.to_owned(),
            "Waits for their round trip, and to hear them",
        ),
        (_, None, _) if !direct => row(NOT_YET.to_owned(), "Waits for their round trip"),
        (_, _, None) => row(NOT_YET.to_owned(), "Once you've heard them"),
        // All that's left without a figure: your own round trip.
        _ => row(NOT_YET.to_owned(), "Waits for your round trip"),
    }
}

impl DelayRow {
    /// The row as a screen reader says it, with `name` for whose it is.
    fn words(&self, name: &str) -> String {
        format!(
            "{name}, {}, {}",
            self.value,
            self.detail.replace(" · ", ", ")
        )
    }
}

const NOT_YET: &str = "Not measured yet";

/// What's on screen of the delays: the stage's figures and Call details' rows. A new
/// figure redraws the shell only if this changes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OnScreen {
    tiles: Vec<(UserId, Option<TileDelay>)>,
    rows: Vec<DelayRow>,
}

/// Rounded to the nearest millisecond.
fn millis(d: Duration) -> u64 {
    let ms = (d.as_micros() + 500) / 1000;
    u64::try_from(ms).unwrap_or(u64::MAX)
}

/// Rounded for a tile, so the figure moves only when the delay does: to the millisecond
/// under 20 ms, to 5 ms under a second, to a tenth of a second past that.
fn calm(d: Duration) -> Duration {
    let ms = millis(d);
    let step = match ms {
        0..20 => 1,
        20..1000 => 5,
        _ => 100,
    };
    Duration::from_millis((ms + step / 2) / step * step)
}

/// "70 ms", "<1 ms" under half a millisecond (a call on one machine), or "1.2 s" from a
/// second up.
fn short(d: Duration) -> String {
    short_ms(millis(d))
}

fn short_ms(ms: u64) -> String {
    match ms {
        0 => "<1 ms".to_owned(),
        1..1000 => format!("{ms} ms"),
        _ => format!("{} s", tenths(ms)),
    }
}

/// In words, for a screen reader: "70 milliseconds", "1.2 seconds".
fn spoken(d: Duration) -> String {
    match millis(d) {
        0 => "under a millisecond".to_owned(),
        1 => "1 millisecond".to_owned(),
        ms @ 2..1000 => format!("{ms} milliseconds"),
        1000..1050 => "1 second".to_owned(),
        ms => format!("{} seconds", tenths(ms)),
    }
}

/// Seconds to a tenth: "1.2", and "2" rather than "2.0".
fn tenths(ms: u64) -> String {
    let tenths = (ms + 50) / 100;
    match tenths % 10 {
        0 => format!("{}", tenths / 10),
        t => format!("{}.{t}", tenths / 10),
    }
}

fn tone_of(d: Duration) -> Tone {
    signal(CallQuality::of_delay(d)).tone
}

fn quality_word(d: Duration) -> &'static str {
    match CallQuality::of_delay(d) {
        CallQuality::Good => "good",
        CallQuality::Fair => "fair",
        CallQuality::Poor => "poor",
    }
}

/// A tile's figure: a small dot in its tone and the number, muted. Hover says what it's
/// made of.
pub(crate) fn render_tile_delay(user: UserId, d: &TileDelay, t: &Theme) -> AnyElement {
    let c = t.colors;
    div()
        .id(SharedString::from(format!("delay-{user}")))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .tooltip(Tooltip::builder(d.hover, *t))
        .child(
            div()
                .flex_none()
                .size(px(6.0))
                .rounded_full()
                .bg(tone_color(d.tone, &c)),
        )
        .child(d.text.clone())
        .into_any_element()
}

impl Shell {
    /// The delays to show: `None` without a call up on this device, and on a server that
    /// doesn't pass round trips (where nobody's figure but yours could ever come).
    pub(crate) fn shown_delays(&self) -> Option<VoiceDelays> {
        if !self.client.server_has_voice_pings() {
            return None;
        }
        self.client.voice_delays()
    }

    /// The call whose stage shows tiles large, if it's your call here.
    fn stage_with_delays(&self) -> Option<ChannelId> {
        let channel = self.channel?;
        let here = self.client.voice_here() == Some(channel);
        (here && self.stage_folded != Some(channel)).then_some(channel)
    }

    fn delays_on_screen(&self) -> OnScreen {
        let Some(delays) = self.shown_delays() else {
            return OnScreen::default();
        };
        let me = self.client.user_id();
        let tiles = match self.stage_with_delays() {
            Some(channel) => (self.client.voice_in(channel).into_iter())
                .map(|s| (s.user_id, tile_delay(&delays, s.user_id, me)))
                .collect(),
            None => Vec::new(),
        };
        let rows = match self.call_details.is_open() {
            true => (delays.people.iter())
                .map(|p| delay_row(&delays, p))
                .collect(),
            false => Vec::new(),
        };
        OnScreen { tiles, rows }
    }

    /// Note what's drawn of the delays, while drawing.
    pub(crate) fn note_delays_on_screen(&mut self) {
        self.delays_on_screen = self.delays_on_screen();
    }

    /// The delays changed: whether that changes anything on screen, as last drawn.
    pub(crate) fn delays_changed(&self) -> bool {
        self.delays_on_screen() != self.delays_on_screen
    }

    /// Call details' "Delay to you": a row per person with their figure and its parts,
    /// and a note that devices aren't in it. Nothing without anyone else in the call, or
    /// on a server that doesn't pass round trips.
    pub(crate) fn render_call_delays(&self) -> Option<AnyElement> {
        let delays = self.shown_delays()?;
        if delays.people.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let list = delays
            .people
            .iter()
            .fold(property_list(&t), |list, person| {
                let row = delay_row(&delays, person);
                let name = crate::calls::person_name(self.client.known_user(row.user).as_ref());
                let words = row.words(&name);
                let value = div()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(row.value))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(row.detail),
                    );
                list.child(
                    property_row(name, value, &t)
                        .id(SharedString::from(format!("delay-row-{}", row.user)))
                        .role(Role::ListItem)
                        .aria_label(SharedString::from(words)),
                )
            });
        let list = list
            .id("call-delays")
            .role(Role::List)
            .aria_label("Delay to you");
        let element = div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .pt(Theme::space(3))
            .border_t_1()
            .border_color(c.line)
            .child(section_label("Delay to you", &t))
            .child(list)
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child("Network and buffer. Microphones and speakers add more."),
            );
        Some(element.into_any_element())
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Option<Duration> {
        Some(Duration::from_millis(v))
    }

    fn person(user: UserId, delay: u64, theirs: u64, buffer: u64) -> PersonDelay {
        PersonDelay {
            user,
            delay: ms(delay),
            their_round_trip: ms(theirs),
            jitter_buffer: ms(buffer),
        }
    }

    #[test]
    fn your_tile_shows_your_round_trip_and_theirs_their_delay() {
        let (me, mira) = (UserId::new(), UserId::new());
        let delays = VoiceDelays {
            round_trip: ms(12),
            path: Some(CallPath::Relay),
            people: vec![person(mira, 72, 100, 16)],
        };
        let mine = tile_delay(&delays, me, me).expect("yours");
        assert_eq!(mine.text, "12 ms");
        assert_eq!(mine.words, "round trip 12 milliseconds, good");
        assert_eq!(mine.hover, "Your round trip to the media server");
        let theirs = tile_delay(&delays, mira, me).expect("theirs");
        assert_eq!(theirs.text, "70 ms", "rounded to 5 ms on a tile");
        assert_eq!(theirs.words, "delay about 70 milliseconds, good");
        assert!(theirs.hover.contains("devices add more"));
        assert_eq!(tile_delay(&delays, UserId::new(), me), None, "not in it");
    }

    #[test]
    fn a_figure_not_measured_yet_isnt_shown() {
        let (me, mira) = (UserId::new(), UserId::new());
        let delays = VoiceDelays {
            round_trip: None,
            path: None,
            people: vec![PersonDelay {
                user: mira,
                delay: None,
                their_round_trip: ms(40),
                jitter_buffer: None,
            }],
        };
        assert_eq!(tile_delay(&delays, me, me), None);
        assert_eq!(tile_delay(&delays, mira, me), None);
    }

    #[test]
    fn tiles_colour_on_the_call_quality_lines() {
        let (me, mira) = (UserId::new(), UserId::new());
        let tone = |delay| {
            let delays = VoiceDelays {
                round_trip: ms(10),
                path: Some(CallPath::Relay),
                people: vec![person(mira, delay, 10, 10)],
            };
            let d = tile_delay(&delays, mira, me).expect("shown");
            (d.tone, d.words)
        };
        assert_eq!(
            tone(150),
            (Tone::Good, "delay about 150 milliseconds, good".into())
        );
        assert_eq!(
            tone(160),
            (Tone::Warn, "delay about 160 milliseconds, fair".into())
        );
        assert_eq!(tone(400).0, Tone::Warn);
        assert_eq!(
            tone(1240),
            (Tone::Bad, "delay about 1.2 seconds, poor".into())
        );
    }

    #[test]
    fn numbers_read_calmly_and_in_words() {
        let d = Duration::from_millis;
        assert_eq!(short(calm(d(3))), "3 ms");
        assert_eq!(short(calm(Duration::from_micros(19_400))), "19 ms");
        assert_eq!(short(calm(d(72))), "70 ms");
        assert_eq!(short(calm(d(73))), "75 ms");
        assert_eq!(short(calm(d(998))), "1 s");
        assert_eq!(short(calm(d(2049))), "2 s");
        assert_eq!(short(calm(d(2051))), "2.1 s");
        assert_eq!(spoken(d(1)), "1 millisecond");
        assert_eq!(short(calm(Duration::from_micros(400))), "<1 ms");
        assert_eq!(spoken(Duration::from_micros(400)), "under a millisecond");
        assert_eq!(spoken(d(1000)), "1 second");
        assert_eq!(spoken(d(2500)), "2.5 seconds");
    }

    #[test]
    fn details_show_what_a_delay_is_made_of() {
        let mira = UserId::new();
        let relay = VoiceDelays {
            round_trip: ms(21),
            path: Some(CallPath::Relay),
            people: vec![person(mira, 71, 61, 30)],
        };
        assert_eq!(
            delay_row(&relay, &relay.people[0]),
            DelayRow {
                user: mira,
                value: "72 ms".into(),
                detail: "Theirs 31 · yours 11 · buffer 30 ms".into(),
            },
            "to the millisecond here, and the parts as shown add up (71 exactly)"
        );
        let direct = VoiceDelays {
            path: Some(CallPath::Direct { same_network: true }),
            ..relay.clone()
        };
        let row = delay_row(&direct, &direct.people[0]);
        assert_eq!(
            (row.value.as_str(), row.detail.as_str()),
            ("41 ms", "Network 11 · buffer 30 ms")
        );
    }

    #[test]
    fn details_say_what_a_missing_figure_waits_for() {
        let mira = UserId::new();
        let detail = |yours, theirs, buffer| {
            let delays = VoiceDelays {
                round_trip: yours,
                path: Some(CallPath::Relay),
                people: vec![PersonDelay {
                    user: mira,
                    delay: None,
                    their_round_trip: theirs,
                    jitter_buffer: buffer,
                }],
            };
            let row = delay_row(&delays, &delays.people[0]);
            assert_eq!(row.value, "Not measured yet");
            row.detail
        };
        assert_eq!(
            detail(ms(20), None, None),
            "Waits for their round trip, and to hear them"
        );
        assert_eq!(detail(ms(20), None, ms(30)), "Waits for their round trip");
        assert_eq!(detail(ms(20), ms(40), None), "Once you've heard them");
        assert_eq!(detail(None, ms(40), ms(30)), "Waits for your round trip");
    }
}
