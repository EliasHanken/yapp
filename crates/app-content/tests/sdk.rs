//! `yapp-bot` can't use this crate (it's Apache or MIT), so it says by itself what's wrong
//! with a page before it's sent. Here made-up pages go through both: they must say the same,
//! or a bot would be told that a page is fine and hear otherwise from the server.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use serde_json::Value;
use time::OffsetDateTime;
use yapp_app_content::blocks::{self, Field, Holds};
use yapp_app_content::page;
use yapp_app_content::tree::{Live, MAX_PROBLEMS};
use yapp_bot::types::{ChannelId, Ink, LineMark, PageProblem, RowIcon, RowTone, UserId};
use yapp_bot::{Chart, Line, PanelPage, Row, Sheet};

fn servers(page: &PanelPage) -> Vec<PageProblem> {
    // As it gets there: written out, and read again.
    let sent = serde_json::to_string(&page.clone().into_request()).unwrap();
    let body = serde_json::from_str(&sent).unwrap();
    // As for a bot that stays connected: its lines may come live.
    page::read_with(&body, Live::Can).err().unwrap_or_default()
}

/// Whether a block has a number the server can't read. Asked of the page: where much else is
/// wrong, nobody is told of it.
fn any_unread(page: &Value) -> bool {
    fn each(all: &Value, unread: impl Fn(&Value) -> bool) -> bool {
        all.as_array().is_some_and(|all| all.iter().any(unread))
    }
    fn block(block: &Value) -> bool {
        let kind = block["type"].as_str().and_then(blocks::block);
        kind.is_some_and(|kind| fields(block, kind.fields))
    }
    fn fields(of: &Value, fields_there: &[Field]) -> bool {
        fields_there.iter().any(|field| match field.holds {
            Holds::Number(least, most) => {
                let fits = |n| (u64::from(least)..=u64::from(most)).contains(&n);
                of[field.name].as_u64().is_some_and(|n| !fits(n))
            }
            Holds::Each(its) | Holds::Lines(its) => each(&of[field.name], |one| fields(one, its)),
            Holds::One(its) => fields(&of[field.name], its),
            Holds::Blocks => each(&of[field.name], block),
            _ => false,
        })
    }
    each(&page["content"], block)
}

fn both_say_the_same(page: &PanelPage) -> Result<(), TestCaseError> {
    let (mut sdks, mut servers) = (page.problems(), servers(page));
    // Of more than can be told the server leaves out how long the page holds, which it reads
    // last.
    if sdks.len() == MAX_PROBLEMS && servers.len() == MAX_PROBLEMS {
        for problems in [&mut sdks, &mut servers] {
            problems.retain(|p| p.at != "fresh_for");
            problems.truncate(MAX_PROBLEMS - 1);
        }
    }
    // A block whose numbers can't be read weighs nothing for the server, which refuses the
    // page for them. The SDK tells of its weight too.
    if any_unread(&serde_json::to_value(page.clone().into_request()).unwrap())
        && sdks.len() >= servers.len()
    {
        sdks.retain(|p| p.at != "content");
        servers.retain(|p| p.at != "content");
        servers.truncate(sdks.len());
    }
    prop_assert_eq!(sdks, servers);
    Ok(())
}

/// One thing to put on a page.
#[derive(Debug, Clone)]
enum Part {
    Heading(String),
    Text(String),
    Small(String),
    List(Vec<String>),
    Pair(String, String),
    Progress(String, u32, u32),
    Time(String, OffsetDateTime),
    People(String, usize),
    Channel,
    Divider,
    Row(Box<MadeRow>),
    Chart(MadeChart),
    Button(String, String),
    /// Each sheet's id, its title, its lines, and whether they come live.
    Lines(Vec<(String, String, Vec<MadeLine>, bool)>),
}

/// Its words, some more in a colour, its number, and as often as it's there.
type MadeLine = (String, Option<String>, Option<u32>, usize);

#[derive(Debug, Clone)]
struct MadeRow {
    id: String,
    lead: Option<String>,
    title: Option<String>,
    note: Option<String>,
    value: Option<String>,
    value_note: Option<String>,
    at: Option<OffsetDateTime>,
    bar: Option<u64>,
    runs: Option<(OffsetDateTime, OffsetDateTime)>,
    person: bool,
    /// Its name, its label, and for how many it's on.
    button: Option<(String, String, usize)>,
}

#[derive(Debug, Clone)]
struct MadeChart {
    label: String,
    unit: Option<String>,
    from: OffsetDateTime,
    every: u64,
    ends: (Option<f64>, Option<f64>),
    limit: Option<(f64, String)>,
    /// Their names, and how many numbers each has.
    series: Vec<(String, usize)>,
    number: f64,
}

impl MadeChart {
    fn build(self) -> Chart {
        let mut chart = Chart::bars(self.label, self.from, Duration::from_secs(self.every));
        chart = chart.low(self.ends.0).high(self.ends.1);
        if let Some(unit) = self.unit {
            chart = chart.unit(unit);
        }
        if let Some((at, label)) = self.limit {
            chart = chart.limit(at, label);
        }
        self.series.into_iter().fold(chart, |chart, (name, n)| {
            let values = (0..n).map(|i| (i % 5 != 1).then_some(self.number));
            chart.series(name, values)
        })
    }
}

fn people(n: usize) -> Vec<UserId> {
    (0..n).map(|_| UserId::new()).collect()
}

impl MadeRow {
    fn build(self) -> Row {
        let mut row = Row::new(self.id).icon(RowIcon::Star).tone(RowTone::Busy);
        for (text, set) in [
            (self.lead, Row::lead as fn(Row, String) -> Row),
            (self.title, Row::title),
            (self.note, Row::note),
            (self.value, Row::value),
            (self.value_note, Row::value_note),
        ] {
            if let Some(text) = text {
                row = set(row, text);
            }
        }
        if let Some(at) = self.at {
            row = row.at(at);
        }
        if let Some(bar) = self.bar {
            row = row.bar(bar, 100);
        }
        if let Some((from, until)) = self.runs {
            row = row.runs(from, until);
        }
        if self.person {
            row = row.person(UserId::new());
        }
        match self.button {
            Some((id, label, on)) => row.toggle(id, label, people(on)),
            None => row,
        }
    }
}

fn build(parts: Vec<Part>, fresh_for: Option<u32>) -> PanelPage {
    let page = parts
        .into_iter()
        .fold(PanelPage::new(), |page, part| match part {
            Part::Heading(text) => page.heading(text),
            Part::Text(text) => page.text(text),
            Part::Small(text) => page.small(text),
            Part::List(items) => page.list(items),
            Part::Pair(key, value) => page.pair(key, value),
            Part::Progress(label, value, max) => page.progress(label, value, max),
            Part::Time(label, at) => page.time(label, at),
            Part::People(label, n) => page.people(label, people(n)),
            Part::Channel => page.channel(ChannelId::new()),
            Part::Divider => page.divider(),
            Part::Row(row) => page.row(row.build()),
            Part::Chart(chart) => page.chart(chart.build()),
            Part::Button(id, label) => page.button(id, label),
            Part::Lines(sheets) => page.lines(sheets.into_iter().map(sheet)),
        });
    match fresh_for {
        Some(seconds) => page.fresh_for(Duration::from_secs(seconds.into())),
        None => page,
    }
}

fn sheet((id, title, lines, live): (String, String, Vec<MadeLine>, bool)) -> Sheet {
    let line = |(text, more, n, times): MadeLine| {
        let mut line = Line::new(text).mark(LineMark::Bad);
        if let Some(more) = more {
            line = line.ink(more, Ink::Red);
        }
        if let Some(n) = n {
            line = line.number(n);
        }
        std::iter::repeat_n(line, times)
    };
    let sheet = match live {
        true => Sheet::live(id, title),
        false => Sheet::new(id, title),
    };
    sheet.lines(lines.into_iter().flat_map(line))
}

/// Words as bots send them: short, long, empty, on many lines, or with something hidden.
fn words() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => "[a-zé🎲 ]{1,20}",
        1 => Just(String::new()),
        1 => " {1,3}",
        1 => "[a-z\n\r\t\u{200b}\u{202e}\u{2028}\u{85}👨\u{200d}👩]{1,60}",
        1 => "(ab\n){0,14}",
        1 => "[xü🎲👨\u{200d}]{30,1100}",
    ]
}

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => "[a-z]{1,3}",
        1 => "[a-z é]{0,4}",
        1 => "[a-z]{98,103}",
    ]
}

fn moment() -> impl Strategy<Value = OffsetDateTime> {
    prop_oneof![
        8 => 1_700_000_000_i64..1_900_000_000,
        // Around the first and the last year that can be shown.
        1 => 946_000_000_i64..947_500_000,
        1 => 7_258_000_000_i64..7_258_200_000,
    ]
    .prop_map(|at| OffsetDateTime::from_unix_timestamp(at).unwrap())
}

/// From when to when something goes on: often near a year, or not after it began.
fn runs() -> impl Strategy<Value = (OffsetDateTime, OffsetDateTime)> {
    const YEAR: i64 = 31_536_000;
    let long = prop_oneof![4 => 1..YEAR, 1 => -2..3_i64, 1 => YEAR - 2..YEAR + 3];
    (moment(), long).prop_map(|(from, long)| (from, from + time::Duration::seconds(long)))
}

fn row() -> impl Strategy<Value = MadeRow> {
    let texts = (
        option::of(words()),
        option::of(words()),
        option::of(words()),
        option::of(words()),
        option::of(words()),
    );
    let button = option::of((name(), words(), 0..4_usize));
    let rest = (
        option::of(moment()),
        option::of(0..200_u64),
        option::of(runs()),
        any::<bool>(),
        button,
    );
    (name(), texts, rest).prop_map(|(id, texts, (at, bar, runs, person, button))| {
        let (lead, title, note, value, value_note) = texts;
        MadeRow {
            id,
            lead,
            title,
            note,
            value,
            value_note,
            at,
            bar,
            runs,
            person,
            button,
        }
    })
}

fn line() -> impl Strategy<Value = MadeLine> {
    let number = prop_oneof![8 => 0..200_u32, 1 => 9_999_990..10_000_010_u32];
    let times = prop_oneof![8 => 1..4_usize, 1 => 60..90_usize];
    (words(), option::of(words()), option::of(number), times)
}

fn lines() -> impl Strategy<Value = Part> {
    let live = prop_oneof![4 => Just(false), 1 => Just(true)];
    let sheet = move || (name(), words(), vec(line(), 0..5), live.clone());
    prop_oneof![8 => vec(sheet(), 1..4), 1 => vec(sheet(), 7..10)].prop_map(Part::Lines)
}

/// Around what may be shown: numbers near the largest and the smallest, too few and too many of
/// them, and a last one past the years there are.
fn chart() -> impl Strategy<Value = MadeChart> {
    let number = || {
        prop_oneof![
            8 => -100.0..100.0_f64,
            1 => Just(1e12),
            1 => Just(-1.5e12),
            1 => prop_oneof![Just(0.0), Just(5e-324), Just(-1e-301), Just(1e-300)],
        ]
    };
    let every = prop_oneof![8 => 1..90_000_u64, 1 => Just(0), 1 => 31_535_999..31_536_002_u64];
    let count = prop_oneof![1 => 0..3_usize, 1 => 119..122_usize];
    let series = (vec((words(), Just(0)), 0..5), vec(count, 5), any::<bool>());
    let series = series.prop_map(|(names, counts, same)| {
        let counts = counts.iter().map(|n| if same { counts[0] } else { *n });
        let named = names.into_iter().zip(counts.collect::<Vec<_>>());
        named.map(|((name, _), n)| (name, n)).collect()
    });
    let ends = (option::of(number()), option::of(number()));
    let limit = option::of((number(), words()));
    let words = (words(), option::of(words()));
    (words, moment(), every, ends, limit, series, number()).prop_map(
        |((label, unit), from, every, ends, limit, series, number)| MadeChart {
            label,
            unit,
            from,
            every,
            ends,
            limit,
            series,
            number,
        },
    )
}

fn part() -> impl Strategy<Value = Part> {
    let number = || prop_oneof![8 => 0..20_u32, 1 => 999_990..1_000_010_u32, 1 => any::<u32>()];
    prop_oneof![
        1 => words().prop_map(Part::Heading),
        3 => words().prop_map(Part::Text),
        2 => words().prop_map(Part::Small),
        1 => vec(words(), 0..4).prop_map(Part::List),
        2 => (words(), words()).prop_map(|(k, v)| Part::Pair(k, v)),
        1 => (words(), number(), number()).prop_map(|(l, v, m)| Part::Progress(l, v, m)),
        1 => (words(), moment()).prop_map(|(l, at)| Part::Time(l, at)),
        1 => (words(), 0..60_usize).prop_map(|(l, n)| Part::People(l, n)),
        1 => Just(Part::Channel),
        1 => Just(Part::Divider),
        6 => row().prop_map(|row| Part::Row(Box::new(row))),
        3 => chart().prop_map(Part::Chart),
        2 => (name(), words()).prop_map(|(id, l)| Part::Button(id, l)),
        3 => lines(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn the_sdk_says_what_the_server_would(
        parts in vec(part(), 0..12),
        fresh_for in option::of(prop_oneof![60..700_000_u32, any::<u32>()]),
    ) {
        both_say_the_same(&build(parts, fresh_for))?;
    }

    /// Of one thing far too much.
    #[test]
    fn also_of_a_page_with_too_much(part in part(), n in 100..260_usize) {
        both_say_the_same(&build(vec![part; n], None))?;
    }
}

/// Around the most buttons a page may have, on it and in its rows. Made-up pages hardly ever
/// have so many with names of their own.
#[test]
fn both_allow_the_same_number_of_buttons() {
    let mut refused = Vec::new();
    for n in 14..=18_usize {
        for in_rows in [0, n / 2, n] {
            let mut page = PanelPage::new();
            for i in 0..n {
                let name = format!("b{i}");
                page = match i < in_rows {
                    true => page.row(Row::new(&name).title("One").button(&name, "In")),
                    false => page.button(&name, "In"),
                };
            }
            both_say_the_same(&page).unwrap();
            if !page.problems().is_empty() {
                refused.push((n, in_rows));
            }
        }
    }
    assert!(!refused.is_empty() && refused.len() < 15, "{refused:?}");
}

/// Around the most charts a page may have, some of them with steps that can't be read.
#[test]
fn both_allow_the_same_number_of_charts() {
    let chart = |every: u64| {
        let from = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        Chart::line("Soil", from, Duration::from_secs(every)).series("Bed 1", [1, 2])
    };
    let mut refused = Vec::new();
    for n in 7..=10_usize {
        for unread in [None, Some(0), Some(n - 1)] {
            let charts = (0..n).map(|i| chart(if Some(i) == unread { 0 } else { 60 }));
            let page = charts.fold(PanelPage::new(), PanelPage::chart);
            both_say_the_same(&page).unwrap();
            if page.problems().iter().any(|p| p.what.contains("8 charts")) {
                refused.push((n, unread));
            }
        }
    }
    assert_eq!(refused.len(), 4, "{refused:?}");
}

/// Around the heaviest page there may be, with numbers as long as they get. Read again a little
/// off, some are a digit longer or shorter, and one side would refuse what the other takes.
#[test]
fn both_weigh_numbers_as_they_were_sent() {
    let from = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
    let mut n = 0.0_f64;
    let mut numbers = || {
        let next = std::iter::repeat_with(|| {
            n += 0.7310585786300049;
            (n * 1.1).sin() * 100.0
        });
        next.take(120).collect::<Vec<_>>()
    };
    let chart = Chart::line("Soil", from, Duration::from_secs(60));
    let chart = chart.series("Bed 1", numbers()).series("Bed 2", numbers());
    let heavy = (0..4).fold(PanelPage::new(), |page, _| page.chart(chart.clone()));
    let page = |size: &usize| {
        let texts = (0..size / 1_000).map(|_| 1_000).chain([size % 1_000 + 1]);
        texts.fold(heavy.clone(), |page, n| page.text("x".repeat(n)))
    };
    let sizes: Vec<usize> = (0..8_000).collect();
    let first = sizes.partition_point(|size| page(size).problems().is_empty());
    assert!(first > 100 && first < 7_900, "{first}");
    for size in &sizes[first - 100..first + 100] {
        both_say_the_same(&page(size)).unwrap();
    }
}

/// The server weighs a page without the numbers it can't read, and tells of twenty things at
/// most: those numbers needn't be among them.
#[test]
fn a_number_nobody_is_told_of_weighs_nothing_for_the_server() {
    let empty = (0..20).fold(PanelPage::new(), |page, _| page.text(" "));
    let lines = std::iter::repeat_n(Line::new("x".repeat(110)).number(10_000_001), 190);
    let page = empty.lines([Sheet::new("a", "A").lines(lines)]);
    both_say_the_same(&page).unwrap();
}

/// A page with everything on it, and nothing wrong.
#[test]
fn a_good_page_of_the_sdk_is_taken_as_it_is() {
    let ada = UserId::new();
    let page = PanelPage::new()
        .heading("Thursday")
        .text("North gate.\nBring water.")
        .list(["Snacks"])
        .pair("Pitch", "North")
        .progress("Players", 8, 10)
        .time(
            "Kick-off",
            OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap(),
        )
        .people("In", [ada])
        .channel(ChannelId::new())
        .divider()
        .row(
            Row::new("lift-1")
                .lead("1")
                .icon(RowIcon::Car)
                .person(ada)
                .title("One car")
                .note("From the station")
                .value("3 of 4")
                .value_note("leaves")
                .at(OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap())
                .tone(RowTone::Good)
                .bar(3, 4)
                .runs(
                    OffsetDateTime::from_unix_timestamp(1_799_990_000).unwrap(),
                    OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap(),
                )
                .toggle("in", "Ride along", [ada]),
        )
        .lines([
            Sheet::new("code", "server.rs")
                .line(
                    Line::new("let seats = 8;")
                        .number(41)
                        .mark(LineMark::Removed),
                )
                .line(Line::default().ink("let", Ink::Purple).text(" seats = 10;")),
            Sheet::new("log", "Game log").line(Line::from_ansi("\u{1b}[32mready\u{1b}[0m")),
        ])
        .chart(
            Chart::bars(
                "Who came",
                OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap(),
                Duration::from_secs(604_800),
            )
            .unit("people")
            .low(0)
            .high(15)
            .limit(9.5, "Enough")
            .series("Thursdays", [Some(8), None, Some(12)]),
        )
        .primary("in", "I'm in")
        .button("out", "I can't")
        .danger("off", "Call it off")
        .fresh_for(Duration::from_secs(180));
    let sent = page.clone().into_request();
    let read = page::read(&serde_json::to_value(&sent).unwrap()).unwrap();
    assert_eq!(
        (read.content, read.fresh_for),
        (sent.content, sent.fresh_for)
    );
    assert_eq!(read.mended, []);
    assert_eq!(page.problems(), []);
}
