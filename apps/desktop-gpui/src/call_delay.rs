//! Each person's delay in your call (fast voice slice 2b, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"): a quiet figure on each tile of your call's stage, and a "Delay to
//! you" section in Call details that shows what each figure is made of.
//!
//! On your own tile it's your round trip to the media server; on someone else's, about
//! how long their voice takes to reach you, network and buffer (client-core's
//! [`VoiceDelays`]). Coloured on `CallQuality`'s lines (read from the exact figure), said
//! in words for screen readers, and rounded on the tiles so the number doesn't tick
//! every second. Nothing shows on a server that doesn't pass round trips
//! (`voice.ping.v1`), or for a figure not measured yet.
//!
//! The call's numbers come about once a second (`CallStatsChanged`, then
//! `VoiceDelaysChanged`). What the shell draws from them is one snapshot, [`CallFigures`],
//! made once per draw and used by the stage and Call details: a new sample redraws the
//! shell only when that changes, so in a call on a steady network the shell stays still
//! (Call details, while open, shows the raw numbers and redraws with each sample).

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

/// Whose figure a tile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FigureKind {
    /// Your round trip, on your own tile.
    YourRoundTrip,
    /// How long their voice takes to reach you, on anyone else's.
    TheirDelay,
}

/// A figure on a tile, as drawn: rounded, with its quality read from the exact value
/// (152 ms is fair even though it shows as 150). Words are made only when drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Figure {
    pub kind: FigureKind,
    /// Rounded for the tile ([`calm`]).
    pub shown: Duration,
    pub quality: CallQuality,
}

/// The figure on `user`'s tile from `delays`, if there's one to show: your own round
/// trip on yours (`me`), how long their voice takes to reach you on anyone else's.
pub(crate) fn figure(delays: &VoiceDelays, user: UserId, me: UserId) -> Option<Figure> {
    let (kind, exact) = match user == me {
        true => (FigureKind::YourRoundTrip, delays.round_trip?),
        false => {
            let person = delays.people.iter().find(|p| p.user == user)?;
            (FigureKind::TheirDelay, person.delay?)
        }
    };
    Some(Figure {
        kind,
        shown: calm(exact),
        quality: CallQuality::of_delay(exact),
    })
}

impl Figure {
    /// As shown: "70 ms".
    pub fn text(&self) -> String {
        short(self.shown)
    }

    /// Its dot's colour.
    pub fn tone(&self) -> Tone {
        signal(self.quality).tone
    }

    /// What a screen reader adds to the tile's name: "delay about 70 milliseconds, good".
    pub fn words(&self) -> String {
        let quality = match self.quality {
            CallQuality::Good => "good",
            CallQuality::Fair => "fair",
            CallQuality::Poor => "poor",
        };
        match self.kind {
            FigureKind::YourRoundTrip => format!("round trip {}, {quality}", spoken(self.shown)),
            FigureKind::TheirDelay => format!("delay about {}, {quality}", spoken(self.shown)),
        }
    }

    /// What it's made of, on hover, over `path`.
    pub fn hover(&self, path: Option<CallPath>) -> &'static str {
        match (self.kind, path) {
            (FigureKind::YourRoundTrip, Some(CallPath::Direct { same_network: true })) => {
                "Your round trip, direct on your network"
            }
            (FigureKind::YourRoundTrip, Some(CallPath::Direct { .. })) => "Your round trip, direct",
            (FigureKind::YourRoundTrip, _) => "Your round trip to the media server",
            (FigureKind::TheirDelay, Some(CallPath::Direct { .. })) => {
                "Direct: half your round trip and your buffer; devices add more"
            }
            (FigureKind::TheirDelay, _) => {
                "Half their round trip, half yours and your buffer; devices add more"
            }
        }
    }
}

/// One person's row in Call details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DelayRow {
    pub user: UserId,
    pub figure: RowFigure,
}

/// About how long someone's voice takes to reach you and what that's made of, each part
/// in whole milliseconds (the total shown is their sum), or what it still waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowFigure {
    /// Through the media server: half their round trip, half yours, your buffer.
    Relay {
        theirs: u64,
        yours: u64,
        buffer: u64,
    },
    /// Device to device: half the pair's round trip, your buffer.
    Direct {
        network: u64,
        buffer: u64,
    },
    Waiting(Waiting),
}

/// What a figure not measured yet waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waiting {
    /// Their app hasn't sent a round trip (an older app never does), and they haven't
    /// been heard.
    TheirRoundTripAndHearing,
    TheirRoundTrip,
    /// Their buffer is measured only while you hear them.
    Hearing,
    YourRoundTrip,
}

pub(crate) fn delay_row(delays: &VoiceDelays, person: &PersonDelay) -> DelayRow {
    let direct = matches!(delays.path, Some(CallPath::Direct { .. }));
    let (yours, theirs, buffer) = (
        delays.round_trip,
        person.their_round_trip,
        person.jitter_buffer,
    );
    let figure = match (yours, theirs, buffer) {
        (Some(yours), _, Some(buffer)) if direct => RowFigure::Direct {
            network: millis(yours / 2),
            buffer: millis(buffer),
        },
        (Some(yours), Some(theirs), Some(buffer)) => RowFigure::Relay {
            theirs: millis(theirs / 2),
            yours: millis(yours / 2),
            buffer: millis(buffer),
        },
        (_, None, None) if !direct => RowFigure::Waiting(Waiting::TheirRoundTripAndHearing),
        (_, None, _) if !direct => RowFigure::Waiting(Waiting::TheirRoundTrip),
        (_, _, None) => RowFigure::Waiting(Waiting::Hearing),
        // All that's left without a figure: your own round trip.
        _ => RowFigure::Waiting(Waiting::YourRoundTrip),
    };
    DelayRow {
        user: person.user,
        figure,
    }
}

impl RowFigure {
    fn total(&self) -> Option<u64> {
        match *self {
            RowFigure::Relay {
                theirs,
                yours,
                buffer,
            } => Some(theirs + yours + buffer),
            RowFigure::Direct { network, buffer } => Some(network + buffer),
            RowFigure::Waiting(_) => None,
        }
    }

    /// The row's value: "72 ms", or "Not measured yet".
    pub fn value(&self) -> String {
        self.total()
            .map_or_else(|| "Not measured yet".to_owned(), short_ms)
    }

    /// The line under it.
    pub fn detail(&self) -> String {
        match *self {
            RowFigure::Relay {
                theirs,
                yours,
                buffer,
            } => format!("Their half {theirs} · your half {yours} · buffer {buffer} ms"),
            RowFigure::Direct { network, buffer } => {
                format!("Direct: half the round trip {network} · buffer {buffer} ms")
            }
            RowFigure::Waiting(w) => w.line().to_owned(),
        }
    }

    /// As a screen reader says it, for `name`, with units on every number.
    pub fn words(&self, name: &str) -> String {
        match *self {
            RowFigure::Relay {
                theirs,
                yours,
                buffer,
            } => format!(
                "{name}, {}: half their round trip {theirs} ms, half your round trip \
                 {yours} ms, buffer {buffer} ms",
                self.value()
            ),
            RowFigure::Direct { network, buffer } => format!(
                "{name}, {}, direct: half the round trip {network} ms, buffer {buffer} ms",
                self.value()
            ),
            RowFigure::Waiting(w) => {
                let line = w.line();
                let (first, rest) = line.split_at(1);
                format!("{name}, not measured yet: {}{rest}", first.to_lowercase())
            }
        }
    }
}

impl Waiting {
    fn line(self) -> &'static str {
        match self {
            Waiting::TheirRoundTripAndHearing => {
                "No round trip from their app yet, and not heard yet"
            }
            Waiting::TheirRoundTrip => "No round trip from their app yet",
            Waiting::Hearing => "Not heard yet",
            Waiting::YourRoundTrip => "Your round trip isn't measured yet",
        }
    }
}

/// The stage's figures, as drawn: the path (hovers say it) and each tile's figure, for
/// your call's stage when it shows tiles large and the server passes round trips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageFigures {
    pub path: Option<CallPath>,
    tiles: Vec<(UserId, Option<Figure>)>,
}

impl StageFigures {
    /// `user`'s figure, if they have one.
    pub fn of(&self, user: UserId) -> Option<Figure> {
        (self.tiles.iter())
            .find(|(u, _)| *u == user)
            .and_then(|(_, f)| *f)
    }
}

/// What the shell draws from the call's numbers: the voice bar's connection bars, the
/// stage's figures, and Call details' rows while it's open. Made once per draw.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct CallFigures {
    quality: Option<CallQuality>,
    pub stage: Option<StageFigures>,
    /// `None` while Call details is closed (or there's no one to list).
    rows: Option<Vec<DelayRow>>,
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

/// A tile's figure: a small dot in its tone and the number, muted. Hover says what it's
/// made of over `path`.
pub(crate) fn render_figure(
    user: UserId,
    f: Figure,
    path: Option<CallPath>,
    t: &Theme,
) -> AnyElement {
    let c = t.colors;
    div()
        .id(SharedString::from(format!("delay-{user}")))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .tooltip(Tooltip::builder(f.hover(path), *t))
        .child(
            div()
                .flex_none()
                .size(px(6.0))
                .rounded_full()
                .bg(tone_color(f.tone(), &c)),
        )
        .child(f.text())
        .into_any_element()
}

impl Shell {
    /// The delays to show: `None` without a call up on this device, and on a server that
    /// doesn't pass round trips (where nobody's figure but yours could ever come).
    fn shown_delays(&self) -> Option<VoiceDelays> {
        if !self.client.server_has_voice_pings() {
            return None;
        }
        self.client.voice_delays()
    }

    /// The call whose stage shows tiles large, if it's your call here.
    fn stage_with_figures(&self) -> Option<ChannelId> {
        let channel = self.channel?;
        let here = self.client.voice_here() == Some(channel);
        (here && self.stage_folded != Some(channel)).then_some(channel)
    }

    /// What would be drawn from the call's numbers now.
    fn call_figures_now(&self) -> CallFigures {
        let quality = self.connection_quality();
        let Some(delays) = self.shown_delays() else {
            return CallFigures {
                quality,
                ..CallFigures::default()
            };
        };
        let me = self.client.user_id();
        let stage = self.stage_with_figures().map(|channel| StageFigures {
            path: delays.path,
            tiles: (self.client.voice_in(channel).into_iter())
                .map(|s| (s.user_id, figure(&delays, s.user_id, me)))
                .collect(),
        });
        let rows = (self.call_details.is_open() && !delays.people.is_empty()).then(|| {
            (delays.people.iter())
                .map(|p| delay_row(&delays, p))
                .collect()
        });
        CallFigures {
            quality,
            stage,
            rows,
        }
    }

    /// Made once as the shell draws, and read by the stage and Call details.
    pub(crate) fn make_call_figures(&mut self) {
        self.call_figures = self.call_figures_now();
    }

    /// The call's numbers changed: whether that changes anything drawn.
    pub(crate) fn call_figures_changed(&self) -> bool {
        self.call_figures_now() != self.call_figures
    }

    /// Call details' "Delay to you": a row per person with their figure and its parts,
    /// and a note that devices aren't in it. Nothing without anyone else in the call, or
    /// on a server that doesn't pass round trips.
    pub(crate) fn render_call_delays(&self) -> Option<AnyElement> {
        let rows = self.call_figures.rows.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let list = rows.iter().fold(property_list(&t), |list, row| {
            let name = crate::calls::person_name(self.client.known_user(row.user).as_ref());
            let words = row.figure.words(&name);
            let value = div()
                .flex()
                .flex_col()
                .child(div().truncate().child(row.figure.value()))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(row.figure.detail()),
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

    fn relay(round_trip: u64, people: Vec<PersonDelay>) -> VoiceDelays {
        VoiceDelays {
            round_trip: ms(round_trip),
            path: Some(CallPath::Relay),
            people,
        }
    }

    #[test]
    fn your_tile_shows_your_round_trip_and_theirs_their_delay() {
        let (me, mira) = (UserId::new(), UserId::new());
        let delays = relay(12, vec![person(mira, 72, 100, 16)]);
        let mine = figure(&delays, me, me).expect("yours");
        assert_eq!(mine.text(), "12 ms");
        assert_eq!(mine.words(), "round trip 12 milliseconds, good");
        assert_eq!(
            mine.hover(delays.path),
            "Your round trip to the media server"
        );
        let theirs = figure(&delays, mira, me).expect("theirs");
        assert_eq!(theirs.text(), "70 ms", "rounded to 5 ms on a tile");
        assert_eq!(theirs.words(), "delay about 70 milliseconds, good");
        assert!(theirs.hover(delays.path).contains("devices add more"));
        assert_eq!(figure(&delays, UserId::new(), me), None, "not in it");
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
        assert_eq!(figure(&delays, me, me), None);
        assert_eq!(figure(&delays, mira, me), None);
    }

    #[test]
    fn colour_and_words_come_from_the_exact_figure_not_the_rounded_one() {
        let (me, mira) = (UserId::new(), UserId::new());
        let at = |delay| {
            let f = figure(&relay(10, vec![person(mira, delay, 10, 10)]), mira, me).expect("shown");
            (f.text(), f.tone(), f.words())
        };
        assert_eq!(
            at(150),
            (
                "150 ms".into(),
                Tone::Good,
                "delay about 150 milliseconds, good".into()
            )
        );
        assert_eq!(
            at(152),
            (
                "150 ms".into(),
                Tone::Warn,
                "delay about 150 milliseconds, fair".into()
            ),
            "shows 150, is past the line"
        );
        assert_eq!(at(400).1, Tone::Warn);
        assert_eq!(
            at(401),
            (
                "400 ms".into(),
                Tone::Bad,
                "delay about 400 milliseconds, poor".into()
            )
        );
        assert_eq!(at(1240).2, "delay about 1.2 seconds, poor");
        // Your round trip, on the same lines.
        let mine = figure(&relay(152, Vec::new()), me, me).expect("yours");
        assert_eq!((mine.text(), mine.tone()), ("150 ms".into(), Tone::Warn));
    }

    #[test]
    fn direct_says_so_on_hover_and_in_the_row() {
        let (me, mira) = (UserId::new(), UserId::new());
        let direct = VoiceDelays {
            path: Some(CallPath::Direct { same_network: true }),
            ..relay(21, vec![person(mira, 41, 500, 30)])
        };
        let mine = figure(&direct, me, me).expect("yours");
        assert_eq!(
            mine.hover(direct.path),
            "Your round trip, direct on your network"
        );
        assert_eq!(
            mine.hover(Some(CallPath::Direct {
                same_network: false
            })),
            "Your round trip, direct"
        );
        let theirs = figure(&direct, mira, me).expect("theirs");
        assert!(
            theirs
                .hover(direct.path)
                .starts_with("Direct: half your round trip")
        );
        let row = delay_row(&direct, &direct.people[0]);
        assert_eq!(
            row.figure,
            RowFigure::Direct {
                network: 11,
                buffer: 30
            },
            "their figure to the media server doesn't count"
        );
        assert_eq!(row.figure.value(), "41 ms");
        assert_eq!(
            row.figure.detail(),
            "Direct: half the round trip 11 · buffer 30 ms"
        );
        assert_eq!(
            row.figure.words("Mira"),
            "Mira, 41 ms, direct: half the round trip 11 ms, buffer 30 ms"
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
    fn details_show_what_a_delay_is_made_of_with_units_for_screen_readers() {
        let mira = UserId::new();
        let delays = relay(21, vec![person(mira, 71, 61, 30)]);
        let row = delay_row(&delays, &delays.people[0]);
        assert_eq!(
            row.figure,
            RowFigure::Relay {
                theirs: 31,
                yours: 11,
                buffer: 30
            }
        );
        assert_eq!(
            row.figure.value(),
            "72 ms",
            "the parts as shown add up (71 exactly)"
        );
        assert_eq!(
            row.figure.detail(),
            "Their half 31 · your half 11 · buffer 30 ms"
        );
        assert_eq!(
            row.figure.words("Mira"),
            "Mira, 72 ms: half their round trip 31 ms, half your round trip 11 ms, \
             buffer 30 ms"
        );
    }

    #[test]
    fn details_say_what_a_missing_figure_waits_for() {
        let mira = UserId::new();
        let waiting = |yours, theirs, buffer| {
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
            assert_eq!(row.figure.value(), "Not measured yet");
            row.figure
        };
        assert_eq!(
            waiting(ms(20), None, None),
            RowFigure::Waiting(Waiting::TheirRoundTripAndHearing)
        );
        assert_eq!(
            waiting(ms(20), None, ms(30)),
            RowFigure::Waiting(Waiting::TheirRoundTrip)
        );
        assert_eq!(
            waiting(ms(20), ms(40), None),
            RowFigure::Waiting(Waiting::Hearing)
        );
        assert_eq!(
            waiting(None, ms(40), ms(30)),
            RowFigure::Waiting(Waiting::YourRoundTrip)
        );
        let no_round_trip = RowFigure::Waiting(Waiting::TheirRoundTrip);
        assert_eq!(no_round_trip.detail(), "No round trip from their app yet");
        assert_eq!(
            no_round_trip.words("Mira"),
            "Mira, not measured yet: no round trip from their app yet"
        );
    }
}
