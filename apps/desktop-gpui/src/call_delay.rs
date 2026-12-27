//! Each person's delay in your call (fast voice slice 2b, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"; the sign: docs/plans/2026-12-25-call-stage.md, "The label"): small bars
//! on the tile of someone whose connection isn't good, and a "Delay to you" section in Call
//! details that shows what each figure is made of.
//!
//! On your own tile it's your round trip to the media server; on someone else's, about
//! how long their voice takes to reach you, network and buffer (client-core's
//! [`VoiceDelays`]). Tiles have no numbers: two of three bars or one, on `CallQuality`'s
//! lines, once it has been so for a while (`steady.rs`), and "weak connection" for screen
//! readers. What gets lost of their voice counts as well ([`PersonDelay::connection`]). Of
//! someone who is cut off, none of the bars is lit, at once and until they're heard again.
//! The number, and which part of the way is slow once that's sure
//! ([`PersonDelay::mostly`]), show on hover and as the last line of the tile's menu. Nothing
//! shows on a server that doesn't pass round trips (`voice.ping.v1`).
//!
//! The call's numbers come about once a second (`CallStatsChanged`, then
//! `VoiceDelaysChanged`). What the shell draws from them is one snapshot, [`CallFigures`],
//! made once per draw and used by the stage and Call details: a new sample redraws the
//! shell only when that changes, so in a call on a steady network the shell stays still
//! (Call details, while open, shows the raw numbers and redraws with each sample).

mod steady;

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::call::{CallPath, CallQuality, DelayPart, PersonDelay, VoiceDelays};
use yapp_domain::UserId;

use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;
use crate::ui::tooltip::Tooltip;
use crate::voice::{Signal, signal, signal_bars};
use steady::Steady;

/// Whose figure a tile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FigureKind {
    /// Your round trip, on your own tile.
    YourRoundTrip,
    /// How long their voice takes to reach you, on anyone else's.
    TheirDelay,
}

/// A tile's figure, as it's said on hover and in the menu: rounded, with its quality read
/// from the exact value (152 ms is fair even though it says 150). Words are made only when
/// drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Figure {
    pub kind: FigureKind,
    /// Rounded ([`calm`]).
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

/// `user`'s figure from `delays`, and what their tile says of it and of how their connection
/// is after what it said `before`. What's behind a sign stays as long as the sign does.
fn on_tile(
    delays: &VoiceDelays,
    user: UserId,
    me: UserId,
    before: Option<&StageFigures>,
    now: Instant,
) -> OnTile {
    let before = before.and_then(|stage| stage.tile(user));
    let last = before.and_then(|tile| tile.figure);
    let measured = figure(delays, user, me, last);
    let theirs = delays.people.iter().find(|p| p.user == user);
    let (delay, connection) = (
        measured.map(|figure| figure.quality),
        theirs.and_then(|person| person.connection),
    );
    let lossy = worse(connection, delay);
    let steady = before.map_or_else(Steady::default, |tile| tile.steady);
    let steady = steady.next(if lossy { connection } else { delay }, now);
    let bad_now = lossy || worse(delay, None);
    OnTile {
        user,
        figure: measured.or(last.filter(|_| steady.sign().is_some())),
        lossy: match bad_now {
            true => lossy,
            false => before.is_some_and(|tile| tile.lossy) && steady.sign().is_some(),
        },
        cut_off: theirs.is_some_and(|person| person.cut_off),
        steady,
    }
}

/// Whether `a` is a worse connection than `b`. One nobody can tell of isn't bad.
fn worse(a: Option<CallQuality>, b: Option<CallQuality>) -> bool {
    let bars = |quality: Option<CallQuality>| signal(quality.unwrap_or(CallQuality::Good)).bars;
    bars(a) < bars(b)
}

fn part_in_words(part: DelayPart) -> &'static str {
    match part {
        DelayPart::TheirConnection => "mostly their connection",
        DelayPart::YourConnection => "mostly your connection",
        DelayPart::Buffer => "mostly buffering, as the sound arrives unevenly",
    }
}

/// How a connection is, in words, on a tile and in its menu.
pub(crate) fn connection_words(quality: CallQuality) -> &'static str {
    match quality {
        CallQuality::Good => "good connection",
        CallQuality::Fair => "weak connection",
        CallQuality::Poor => "poor connection",
    }
}

impl Figure {
    /// The number: "70 ms". Yours says what it is: "12 ms round trip".
    pub fn text(&self) -> String {
        let figure = short(self.shown);
        match self.kind {
            FigureKind::YourRoundTrip => format!("{figure} round trip"),
            FigureKind::TheirDelay => figure,
        }
    }

    /// The last line of the tile's menu: "60 ms, a good connection", and for one that
    /// isn't, what most of it is, if that's sure.
    pub fn in_menu(&self) -> String {
        let mostly = match self.mostly.filter(|_| self.quality != CallQuality::Good) {
            Some(DelayPart::TheirConnection) => ", mostly theirs",
            Some(DelayPart::YourConnection) => ", mostly yours",
            Some(DelayPart::Buffer) => ", mostly buffering",
            None => "",
        };
        let connection = connection_words(self.quality);
        format!("{}, a {connection}{mostly}", self.text())
    }

    /// On hover, over `path`: the number, what most of it is if it's long, and what it's
    /// made of.
    pub fn hover(&self, path: Option<CallPath>) -> String {
        let (number, made_of) = (self.text(), self.made_of(path));
        match self.mostly.map(part_in_words) {
            Some(mostly) => format!("{number}, {mostly}. {made_of}"),
            None => format!("{number}. {made_of}"),
        }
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

/// What a tile says of a connection that isn't good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectionSign {
    Weak,
    Poor,
    /// Nothing comes from them at all.
    Lost,
}

impl ConnectionSign {
    fn of(quality: CallQuality) -> Option<ConnectionSign> {
        match quality {
            CallQuality::Good => None,
            CallQuality::Fair => Some(ConnectionSign::Weak),
            CallQuality::Poor => Some(ConnectionSign::Poor),
        }
    }

    /// In words, on a tile and in its menu.
    pub fn words(self) -> &'static str {
        match self {
            ConnectionSign::Weak => connection_words(CallQuality::Fair),
            ConnectionSign::Poor => connection_words(CallQuality::Poor),
            ConnectionSign::Lost => "connection lost",
        }
    }

    /// Its bars: the voice bar's, and none lit for a lost one.
    fn signal(self) -> Signal {
        match self {
            ConnectionSign::Weak => signal(CallQuality::Fair),
            ConnectionSign::Poor => signal(CallQuality::Poor),
            ConnectionSign::Lost => Signal {
                bars: 0,
                ..signal(CallQuality::Poor)
            },
        }
    }
}

/// How someone's connection is, for their tile: what it says of it, the figure behind that,
/// and the call's path, which the hover says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Connection {
    /// Not said of a good one.
    pub sign: Option<ConnectionSign>,
    /// `None` before their delay is measured.
    pub figure: Option<Figure>,
    /// The sign is there for what gets lost, not for the delay.
    lossy: bool,
    path: Option<CallPath>,
}

impl Connection {
    /// What a rest of the pointer on its sign says.
    pub fn hover(&self) -> String {
        match (self.sign, self.figure) {
            (Some(ConnectionSign::Lost), _) => "Nothing comes from them just now".to_owned(),
            (_, Some(figure)) if !self.lossy => figure.hover(self.path),
            _ => "Much of what they send or get is lost on the way".to_owned(),
        }
    }

    /// The last line of the tile's menu.
    pub fn in_menu(&self) -> String {
        match (self.sign, self.figure) {
            (Some(ConnectionSign::Lost), _) => "Connection lost".to_owned(),
            (Some(sign), Some(figure)) if self.lossy => {
                format!("{}, a {}", figure.text(), sign.words())
            }
            (_, Some(figure)) => figure.in_menu(),
            (Some(sign), None) => format!("A {}", sign.words()),
            (None, None) => String::new(),
        }
    }
}

/// One person's figure, and what their tile says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnTile {
    user: UserId,
    figure: Option<Figure>,
    /// What gets lost is worse than the delay, or was as the sign came.
    lossy: bool,
    /// Nothing comes from them now, though it should.
    cut_off: bool,
    steady: Steady,
}

/// The stage's figures: the path and each tile's, for your call's stage while it's in view
/// and the server passes round trips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageFigures {
    path: Option<CallPath>,
    tiles: Vec<OnTile>,
}

impl StageFigures {
    fn tile(&self, user: UserId) -> Option<&OnTile> {
        self.tiles.iter().find(|tile| tile.user == user)
    }

    /// How `user`'s connection is, if anything is known of it.
    pub fn of(&self, user: UserId) -> Option<Connection> {
        let tile = self.tile(user)?;
        let sign = match tile.cut_off {
            true => Some(ConnectionSign::Lost),
            false => tile.steady.sign().and_then(ConnectionSign::of),
        };
        (sign.is_some() || tile.figure.is_some()).then_some(Connection {
            sign,
            figure: tile.figure,
            lossy: tile.lossy,
            path: self.path,
        })
    }

    /// The signs on the tiles, with what they say on hover: what a new sample can change
    /// on screen.
    fn signs(&self) -> Vec<(UserId, Connection)> {
        (self.tiles.iter())
            .filter_map(|tile| Some((tile.user, self.of(tile.user)?)))
            .filter(|(_, connection)| connection.sign.is_some())
            .collect()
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

/// Rounded, so the figure moves only when the delay does: to the millisecond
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

/// The sign on the tile of someone whose connection isn't good: bars as in the voice bar,
/// `high` at most, with the number on hover. `place` tells it from another of theirs.
pub(crate) fn render_sign(
    place: &'static str,
    user: UserId,
    connection: Connection,
    high: f32,
    t: &Theme,
) -> Option<AnyElement> {
    let (signal, c) = (connection.sign?.signal(), t.colors);
    // Seen on the label too: how many are out is what tells a poor one from a weak one.
    let out = c.muted.opacity(0.4);
    let id = format!("{place}-{user}");
    let sign = div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .flex_none()
        .flex()
        .items_end()
        .gap(px(1.5))
        .tooltip(Tooltip::builder(connection.hover(), *t))
        .children(signal_bars(signal, high, out, &c));
    Some(sign.into_any_element())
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
    fn call_figures_now(&self, now: Instant) -> CallFigures {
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
        // What the tiles said, until the call isn't connected: then it begins anew.
        let before = (self.call_figures.stage.as_ref()).filter(|_| self.connected_here());
        let on_stage = self.channel.filter(|_| self.call_tiles_in_view());
        let stage = on_stage.map(|channel| StageFigures {
            path: delays.path,
            tiles: (self.client.voice_in(channel).into_iter())
                .map(|seat| on_tile(&delays, seat.user_id, me, before, now))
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
    pub(crate) fn make_call_figures(&mut self, now: Instant) {
        self.call_figures = self.call_figures_now(now);
    }

    /// The call's numbers changed: whether that changes anything on screen. How long each
    /// connection has been as it is goes on being counted either way.
    pub(crate) fn call_figures_changed(&mut self, now: Instant) -> bool {
        let next = self.call_figures_now(now);
        let folded = self.stage_folded.is_some() && self.stage_folded == self.channel;
        let on_screen = |figures: &CallFigures| {
            let stage = figures.stage.as_ref().filter(|_| !folded);
            stage.map(StageFigures::signs)
        };
        let drawn = &self.call_figures;
        let changed = (next.quality, &next.rows, on_screen(&next))
            != (drawn.quality, &drawn.rows, on_screen(drawn));
        self.call_figures = next;
        changed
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
            cut_off: false,
            connection: None,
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
        assert_eq!(mine.in_menu(), "12 ms round trip, a good connection");
        assert_eq!(
            mine.hover(delays.path),
            "12 ms round trip. Your round trip to the media server"
        );
        let theirs = figure(&delays, mira, me, None).expect("theirs");
        assert_eq!(theirs.text(), "70 ms", "rounded to 5 ms");
        assert_eq!(theirs.in_menu(), "70 ms, a good connection");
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
                cut_off: false,
                connection: None,
            }],
        };
        assert_eq!(figure(&delays, me, me, None), None);
        assert_eq!(figure(&delays, mira, me, None), None);
    }

    #[test]
    fn how_it_is_comes_from_the_exact_figure_not_the_rounded_one() {
        let (me, mira) = (UserId::new(), UserId::new());
        let at = |delay| {
            let theirs = relay(10, vec![person(mira, delay, 100, 10)]);
            let f = figure(&theirs, mira, me, None).expect("shown");
            f.in_menu()
        };
        assert_eq!(at(150), "150 ms, a good connection");
        // Says 150, is past the line.
        assert_eq!(at(152), "150 ms, a weak connection");
        assert_eq!(at(400), "400 ms, a weak connection");
        assert_eq!(at(401), "400 ms, a poor connection");
        assert_eq!(at(1240), "1.2 s, a poor connection");
        // Your round trip, on the same lines.
        let mine = figure(&relay(152, Vec::new()), me, me, None).expect("yours");
        assert_eq!(mine.in_menu(), "150 ms round trip, a weak connection");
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
        let says = |delay, mostly| of(delay, mostly).in_menu();
        let poor = "470 ms, a poor connection";
        assert_eq!(says(472, Some(theirs)), format!("{poor}, mostly theirs"));
        assert_eq!(says(472, Some(yours)), format!("{poor}, mostly yours"));
        let uneven = of(462, Some(DelayPart::Buffer));
        assert_eq!(
            uneven.in_menu(),
            "460 ms, a poor connection, mostly buffering"
        );
        let hover = uneven.hover(Some(CallPath::Relay));
        assert!(
            hover.starts_with("460 ms, mostly buffering, as the "),
            "{hover}"
        );
        // Not sure: the number and how it is only.
        assert_eq!(says(472, None), poor);
        let hover = of(472, None).hover(None);
        assert!(
            hover.starts_with("470 ms. Half their round trip"),
            "{hover}"
        );
        let fair = of(172, Some(theirs)).hover(None);
        assert!(
            fair.starts_with("170 ms, mostly their connection. "),
            "{fair}"
        );
        // Yours says what it is, and blames nobody: the media server may be slow.
        let mine = figure(&relay(420, Vec::new()), me, me, None).expect("shown");
        assert_eq!(mine.in_menu(), "420 ms round trip, a poor connection");
    }

    /// Whoever was heard with a poor connection and then falls silent has no figure any
    /// more; what's behind the sign stays with it.
    #[test]
    fn the_figure_behind_a_sign_stays_as_long_as_the_sign() {
        let (me, mira) = (UserId::new(), UserId::new());
        let start = Instant::now();
        let slow = relay(12, vec![person(mira, 472, 900, 16)]);
        let silent = relay(12, Vec::new());
        let mut stage: Option<StageFigures> = None;
        let mut after = |second, delays: &VoiceDelays| {
            let now = start + Duration::from_secs(second);
            let next = StageFigures {
                path: delays.path,
                tiles: vec![on_tile(delays, mira, me, stage.as_ref(), now)],
            };
            let connection = next.of(mira);
            stage = Some(next);
            connection.map(|c| (c.sign, c.figure.expect("measured").text()))
        };
        let number = || "470 ms".to_owned();
        assert_eq!(after(0, &slow), Some((None, number())));
        let poor = Some((Some(ConnectionSign::Poor), number()));
        assert_eq!(after(3, &slow), poor);
        assert_eq!(after(4, &silent), poor);
        assert_eq!(after(14, &silent), None);
    }

    /// The menu has the number and the worse of the two; the hover says what's wrong.
    #[test]
    fn whats_behind_a_sign_is_said_for_loss_and_for_delay() {
        let (me, mira) = (UserId::new(), UserId::new());
        let start = Instant::now();
        let mut stage: Option<StageFigures> = None;
        let mut after = |second, delay: Option<u64>, connection| {
            let now = start + Duration::from_secs(second);
            let mira_is = PersonDelay {
                connection,
                ..person(mira, 72, 40, 16)
            };
            let mira_is = PersonDelay {
                delay: delay.and_then(ms),
                ..mira_is
            };
            let delays = relay(12, vec![mira_is]);
            let next = StageFigures {
                path: delays.path,
                tiles: vec![on_tile(&delays, mira, me, stage.as_ref(), now)],
            };
            let said = next
                .of(mira)
                .map(|c| (c.in_menu(), c.hover().contains("lost")));
            stage = Some(next);
            said
        };
        use CallQuality::{Fair, Good, Poor};
        let says = |menu: &str, lost| Some((menu.to_owned(), lost));
        assert_eq!(after(0, None, Some(Fair)), None);
        assert_eq!(after(3, None, Some(Fair)), says("A weak connection", true));
        assert_eq!(
            after(4, Some(72), Some(Good)),
            says("70 ms, a weak connection", true)
        );
        assert_eq!(
            after(14, Some(72), Some(Good)),
            says("70 ms, a good connection", false)
        );
        assert_eq!(
            after(15, Some(472), Some(Fair)),
            says("470 ms, a poor connection", false)
        );
        assert_eq!(
            after(18, Some(472), Some(Fair)),
            says("470 ms, a poor connection", false)
        );
        assert_eq!(
            after(19, Some(472), Some(Poor)),
            says("470 ms, a poor connection", false)
        );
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
    fn a_figure_that_stays_says_how_it_is_and_the_reason_afresh() {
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
        assert_eq!(
            red.expect("shown").in_menu(),
            "400 ms, a poor connection, mostly theirs"
        );
        let unsure = next(403, None, red).expect("shown");
        assert_eq!(unsure.in_menu(), "400 ms, a poor connection");
        let fair = next(398, theirs, red).expect("shown");
        assert_eq!(fair.in_menu(), "400 ms, a weak connection, mostly theirs");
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
            "20 ms round trip. Your round trip, direct on your network"
        );
        assert_eq!(
            mine.hover(Some(CallPath::Direct {
                same_network: false
            })),
            "20 ms round trip. Your round trip, direct"
        );
        let theirs = figure(&direct, mira, me, None).expect("theirs");
        assert!(
            theirs
                .hover(direct.path)
                .starts_with("40 ms. Direct: half your round trip")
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
                    cut_off: false,
                    connection: None,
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
