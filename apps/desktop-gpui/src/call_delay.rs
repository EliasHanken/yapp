//! Each person's delay in your call (fast voice slice 2b, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"): a quiet figure on each tile of your call's stage, and a "Delay to
//! you" section in Call details that shows what each figure is made of.
//!
//! On your own tile it's your round trip to the media server; on someone else's, about
//! how long their voice takes to reach you, network and buffer (client-core's
//! [`VoiceDelays`]). Its dot is coloured on `CallQuality`'s lines, it's said in words for
//! screen readers, and rounded and steady on the tiles so the number doesn't tick every
//! second. A long one says which part of the way is slow, once that's sure
//! ([`PersonDelay::mostly`]): beside a red dot in words, else on hover. Nothing shows on a server that doesn't pass round trips (`voice.ping.v1`), for
//! a figure not measured yet, or on a tile without room to spare (`stage/tile_size.rs`).
//!
//! The call's numbers come about once a second (`CallStatsChanged`, then
//! `VoiceDelaysChanged`). What the shell draws from them is one snapshot, [`CallFigures`],
//! made once per draw and used by the stage and Call details: a new sample redraws the
//! shell only when that changes, so in a call on a steady network the shell stays still
//! (Call details, while open, shows the raw numbers and redraws with each sample).

use std::time::Duration;

use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::call::{CallPath, CallQuality, DelayPart, PersonDelay, VoiceDelays};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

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
    /// What most of a delay that isn't good is, if that's sure.
    pub mostly: Option<DelayPart>,
}

/// The figure on `user`'s tile from `delays`, if there's one to show: your own round
/// trip on yours (`me`), how long their voice takes to reach you on anyone else's. The
/// number it showed (`before`) stays while the delay only wavers around it.
pub(crate) fn figure(
    delays: &VoiceDelays,
    user: UserId,
    me: UserId,
    before: Option<Figure>,
) -> Option<Figure> {
    let (kind, exact, mostly) = match user == me {
        true => (FigureKind::YourRoundTrip, delays.round_trip?, None),
        false => {
            let person = delays.people.iter().find(|p| p.user == user)?;
            (FigureKind::TheirDelay, person.delay?, person.mostly)
        }
    };
    let held = before.filter(|b| b.kind == kind && wavers(b.shown, exact));
    let quality = CallQuality::of_delay(exact);
    Some(Figure {
        kind,
        shown: held.map_or_else(|| calm(exact), |before| before.shown),
        quality,
        mostly,
    })
}

/// Beside the figure on a tile.
fn short_part(part: DelayPart) -> &'static str {
    match part {
        DelayPart::TheirConnection => "their side",
        DelayPart::YourConnection => "your side",
        DelayPart::Buffer => "buffering",
    }
}

fn part_in_words(part: DelayPart) -> &'static str {
    match part {
        DelayPart::TheirConnection => "mostly their connection",
        DelayPart::YourConnection => "mostly your connection",
        DelayPart::Buffer => "mostly buffering, as the sound arrives unevenly",
    }
}

impl Figure {
    /// As shown: "70 ms", and for a poor one, whose dot is red, what most of it is:
    /// "470 ms · their side". Yours says what it is: "12 ms round trip".
    pub fn text(&self) -> String {
        let figure = short(self.shown);
        let mostly = self.mostly.filter(|_| self.quality == CallQuality::Poor);
        match (self.kind, mostly) {
            (FigureKind::YourRoundTrip, _) => format!("{figure} round trip"),
            (FigureKind::TheirDelay, Some(part)) => format!("{figure} · {}", short_part(part)),
            (FigureKind::TheirDelay, None) => figure,
        }
    }

    /// Its dot's colour.
    pub fn tone(&self) -> Tone {
        signal(self.quality).tone
    }

    /// What a screen reader adds to the tile's name: "delay good". The number is in Call
    /// details, so that a name doesn't change each time that does.
    pub fn words(&self) -> String {
        let quality = match self.quality {
            CallQuality::Good => "good",
            CallQuality::Fair => "fair",
            CallQuality::Poor => "poor",
        };
        let mostly = (self.mostly).map_or(String::new(), |p| format!(", {}", part_in_words(p)));
        match self.kind {
            FigureKind::YourRoundTrip => format!("round trip {quality}"),
            FigureKind::TheirDelay => format!("delay {quality}{mostly}"),
        }
    }

    /// What it's made of, on hover, over `path`, and first what most of it is if it's long.
    pub fn hover(&self, path: Option<CallPath>) -> String {
        let made_of = self.made_of(path);
        let Some(part) = self.mostly else {
            return made_of.to_owned();
        };
        let (first, rest) = part_in_words(part).split_at(1);
        format!("{}{rest}. {made_of}", first.to_uppercase())
    }

    fn made_of(&self, path: Option<CallPath>) -> &'static str {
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
/// in whole milliseconds (the total shown is their sum), or what it waits for.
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

/// What a figure that isn't there waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waiting {
    /// Their app hasn't sent a round trip (an older app never does), and they haven't
    /// been heard.
    TheirRoundTripAndHearing,
    TheirRoundTrip,
    /// Their buffer is measured only while you hear them, and says something for a few
    /// seconds after.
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

    /// The row's value: "72 ms", or "Not measured".
    pub fn value(&self) -> String {
        self.total()
            .map_or_else(|| "Not measured".to_owned(), short_ms)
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
                format!("{name}, not measured: {}{rest}", first.to_lowercase())
            }
        }
    }
}

impl Waiting {
    fn line(self) -> &'static str {
        match self {
            Waiting::TheirRoundTripAndHearing => {
                "No round trip from their app, and not heard just now"
            }
            Waiting::TheirRoundTrip => "No round trip from their app",
            Waiting::Hearing => "Not heard just now",
            Waiting::YourRoundTrip => "Your round trip isn't measured yet",
        }
    }
}

/// A figure to draw, and the call's path, which its hover says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub figure: Figure,
    path: Option<CallPath>,
}

/// The stage's figures: the path and each tile's figure, for your call's stage when it
/// shows tiles large and the server passes round trips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageFigures {
    path: Option<CallPath>,
    tiles: Vec<(UserId, Option<Figure>)>,
}

impl StageFigures {
    /// `user`'s figure, if they have one.
    pub fn of(&self, user: UserId) -> Option<Drawn> {
        let (_, figure) = self.tiles.iter().find(|(u, _)| *u == user)?;
        Some(Drawn {
            figure: (*figure)?,
            path: self.path,
        })
    }

    /// Those with a place on screen (`placed`): what a new sample can change there.
    fn on_screen(&self, placed: &[UserId]) -> Vec<Option<Drawn>> {
        placed.iter().map(|user| self.of(*user)).collect()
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

/// Whether a delay of `exact` only wavers around the one `shown`: it's within a step of it.
fn wavers(shown: Duration, exact: Duration) -> bool {
    let within = match millis(shown) {
        0..20 => 3,
        20..1000 => 5,
        _ => 100,
    };
    shown.abs_diff(exact) < Duration::from_millis(within)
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

/// Seconds to a tenth: "1.2", and "2" rather than "2.0".
fn tenths(ms: u64) -> String {
    let tenths = (ms + 50) / 100;
    match tenths % 10 {
        0 => format!("{}", tenths / 10),
        t => format!("{}.{t}", tenths / 10),
    }
}

/// A tile's figure: a small dot in its tone and the number, muted. Hover says what it's
/// made of.
pub(crate) fn render_figure(user: UserId, drawn: Drawn, t: &Theme) -> AnyElement {
    let Drawn { figure, path } = drawn;
    let c = t.colors;
    div()
        .id(SharedString::from(format!("delay-{user}")))
        .debug_selector(move || format!("delay-{user}"))
        .max_w_full()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .tooltip(Tooltip::builder(figure.hover(path), *t))
        .child(
            div()
                .flex_none()
                .size(px(6.0))
                .rounded_full()
                .bg(tone_color(figure.tone(), &c)),
        )
        .child(div().min_w_0().truncate().child(figure.text()))
        .into_any_element()
}

/// On a camera's tile: whose it is, and their figure after it. The two are in rows of which
/// only the first shows, so without room for both it's the figure that goes, whole.
pub(crate) fn name_and_delay(person: &UserDto, delay: Option<Drawn>, t: &Theme) -> Div {
    let line = px(t.size.caption * 1.4);
    let user = person.id;
    let name = div()
        .debug_selector(move || format!("camera-name-{user}"))
        .flex_none()
        .max_w_full()
        .truncate()
        .child(person.display_name.clone());
    div()
        .min_w_0()
        .h(line)
        .line_height(line)
        .overflow_hidden()
        .flex()
        .flex_wrap()
        .gap_x(Theme::space(2))
        .child(name)
        .children(delay.map(|drawn| div().flex_none().child(render_figure(user, drawn, t))))
}

impl Shell {
    /// The delays to show: `None` unless a call is connected on this device. While it
    /// reconnects, the numbers are from before.
    fn shown_delays(&self) -> Option<VoiceDelays> {
        self.connected_here()
            .then(|| self.client.voice_delays())
            .flatten()
    }

    /// What would be drawn from the call's numbers now.
    fn call_figures_now(&self) -> CallFigures {
        let quality = self.connection_quality();
        // Without round trips from the others, nobody's figure but yours could ever come.
        if !self.client.server_has_voice_pings() {
            return CallFigures {
                quality,
                ..CallFigures::default()
            };
        }
        let delays = self.shown_delays().unwrap_or_default();
        let me = self.client.user_id();
        let before = |user| Some(self.call_figures.stage.as_ref()?.of(user)?.figure);
        let on_stage = self.channel.filter(|_| self.call_stage_in_view());
        let stage = on_stage.map(|channel| StageFigures {
            path: delays.path,
            tiles: (self.client.voice_in(channel).into_iter())
                .map(|s| (s.user_id, figure(&delays, s.user_id, me, before(s.user_id))))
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
        // The stage says which it has a place for as it's laid out.
        self.figures_on_screen.clear();
    }

    /// The call's numbers changed: whether that changes anything on screen.
    pub(crate) fn call_figures_changed(&self) -> bool {
        let (now, drawn) = (self.call_figures_now(), &self.call_figures);
        let on_screen = |figures: &CallFigures| {
            let stage = figures.stage.as_ref();
            stage.map(|stage| stage.on_screen(&self.figures_on_screen))
        };
        (now.quality, &now.rows, on_screen(&now)) != (drawn.quality, &drawn.rows, on_screen(drawn))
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
            let name = div().truncate().child(name);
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
            .flex_none()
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
            mostly: None,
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
        let mine = figure(&delays, me, me, None).expect("yours");
        assert_eq!(mine.text(), "12 ms round trip");
        assert_eq!(mine.words(), "round trip good");
        assert_eq!(
            mine.hover(delays.path),
            "Your round trip to the media server"
        );
        let theirs = figure(&delays, mira, me, None).expect("theirs");
        assert_eq!(theirs.text(), "70 ms", "rounded to 5 ms on a tile");
        assert_eq!(theirs.words(), "delay good");
        assert!(theirs.hover(delays.path).contains("devices add more"));
        assert_eq!(figure(&delays, UserId::new(), me, None), None, "not in it");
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
                mostly: None,
            }],
        };
        assert_eq!(figure(&delays, me, me, None), None);
        assert_eq!(figure(&delays, mira, me, None), None);
    }

    #[test]
    fn colour_and_words_come_from_the_exact_figure_not_the_rounded_one() {
        let (me, mira) = (UserId::new(), UserId::new());
        let at = |delay| {
            let theirs = relay(10, vec![person(mira, delay, 100, 10)]);
            let f = figure(&theirs, mira, me, None).expect("shown");
            (f.text(), f.tone(), f.words())
        };
        let says = |text: &str, tone, words: &str| (text.to_owned(), tone, words.to_owned());
        assert_eq!(at(150), says("150 ms", Tone::Good, "delay good"));
        // Shows 150, is past the line.
        assert_eq!(at(152), says("150 ms", Tone::Warn, "delay fair"));
        assert_eq!(at(400).1, Tone::Warn);
        assert_eq!(at(401), says("400 ms", Tone::Bad, "delay poor"));
        assert_eq!(at(1240), says("1.2 s", Tone::Bad, "delay poor"));
        // Your round trip, on the same lines.
        let mine = figure(&relay(152, Vec::new()), me, me, None).expect("yours");
        assert_eq!(mine.text(), "150 ms round trip");
        assert_eq!(mine.tone(), Tone::Warn);
    }

    #[test]
    fn a_long_delay_says_what_most_of_it_is_once_thats_sure() {
        let (me, mira) = (UserId::new(), UserId::new());
        let of = |delay, mostly| {
            let theirs = PersonDelay {
                mostly,
                ..person(mira, delay, 100, 16)
            };
            figure(&relay(12, vec![theirs]), mira, me, None).expect("shown")
        };
        let (theirs, yours) = (DelayPart::TheirConnection, DelayPart::YourConnection);
        assert_eq!(of(472, Some(theirs)).text(), "470 ms · their side");
        assert_eq!(of(472, Some(yours)).text(), "470 ms · your side");
        let uneven = of(462, Some(DelayPart::Buffer));
        assert_eq!(uneven.text(), "460 ms · buffering");
        let hover = uneven.hover(Some(CallPath::Relay));
        assert!(hover.starts_with("Mostly buffering, as the "), "{hover}");
        // Not sure: the number and its colour only.
        let unsure = of(472, None);
        assert_eq!((unsure.text(), unsure.tone()), ("470 ms".into(), Tone::Bad));
        assert_eq!(unsure.words(), "delay poor");
        assert!(unsure.hover(None).starts_with("Half their round trip"));
        // Not red: the reason waits for the pointer.
        let fair = of(172, Some(theirs));
        assert_eq!(fair.text(), "170 ms");
        assert_eq!(fair.words(), "delay fair, mostly their connection");
        assert!(fair.hover(None).starts_with("Mostly their connection. "));
        // Yours says what it is, and blames nobody: the media server may be slow.
        let mine = figure(&relay(420, Vec::new()), me, me, None).expect("shown");
        assert_eq!(mine.text(), "420 ms round trip");
        assert_eq!(mine.words(), "round trip poor");
        assert_eq!(mine.hover(None), "Your round trip to the media server");
    }

    /// A steady network wavers a little every second.
    #[test]
    fn a_figure_stays_while_the_delay_wavers_around_it() {
        let (me, mira) = (UserId::new(), UserId::new());
        let next = |before, yours, delay| {
            let delays = relay(yours, vec![person(mira, delay, 100, 16)]);
            [me, mira].map(|user| {
                let [mine, theirs]: [Option<Figure>; 2] = before;
                figure(&delays, user, me, if user == me { mine } else { theirs })
            })
        };
        let first = next([None, None], 12, 72);
        assert_eq!(first[1].map(|f| f.text()), Some("70 ms".into()));
        for (yours, delay) in [(13, 73), (11, 74), (14, 66), (10, 73)] {
            assert_eq!(next(first, yours, delay), first, "{yours}, {delay}");
        }
        let moved = next(first, 15, 75).map(|f| f.expect("shown").text());
        assert_eq!(moved, ["15 ms round trip", "75 ms"]);
    }

    /// Only the number is held: what's said of it is as it is now.
    #[test]
    fn a_figure_that_stays_says_the_colour_and_the_reason_afresh() {
        let (me, mira) = (UserId::new(), UserId::new());
        let next = |delay, mostly, before| {
            let theirs = PersonDelay {
                mostly,
                ..person(mira, delay, 100, 16)
            };
            figure(&relay(12, vec![theirs]), mira, me, before)
        };
        let theirs = Some(DelayPart::TheirConnection);
        let red = next(402, theirs, None);
        assert_eq!(red.expect("shown").text(), "400 ms · their side");
        let unsure = next(403, None, red).expect("shown");
        assert_eq!((unsure.text(), unsure.tone()), ("400 ms".into(), Tone::Bad));
        let fair = next(398, theirs, red).expect("shown");
        assert_eq!((fair.text(), fair.tone()), ("400 ms".into(), Tone::Warn));
    }

    #[test]
    fn direct_says_so_on_hover_and_in_the_row() {
        let (me, mira) = (UserId::new(), UserId::new());
        let direct = VoiceDelays {
            path: Some(CallPath::Direct { same_network: true }),
            ..relay(21, vec![person(mira, 41, 500, 30)])
        };
        let mine = figure(&direct, me, me, None).expect("yours");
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
        let theirs = figure(&direct, mira, me, None).expect("theirs");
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
    fn numbers_read_calmly() {
        let d = Duration::from_millis;
        assert_eq!(short(calm(d(3))), "3 ms");
        assert_eq!(short(calm(Duration::from_micros(19_400))), "19 ms");
        assert_eq!(short(calm(d(72))), "70 ms");
        assert_eq!(short(calm(d(73))), "75 ms");
        assert_eq!(short(calm(d(998))), "1 s");
        assert_eq!(short(calm(d(2049))), "2 s");
        assert_eq!(short(calm(d(2051))), "2.1 s");
        assert_eq!(short(calm(Duration::from_micros(400))), "<1 ms");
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
                    mostly: None,
                }],
            };
            let row = delay_row(&delays, &delays.people[0]);
            assert_eq!(row.figure.value(), "Not measured");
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
        assert_eq!(no_round_trip.detail(), "No round trip from their app");
        assert_eq!(
            no_round_trip.words("Mira"),
            "Mira, not measured: no round trip from their app"
        );
    }
}
