//! Made-up pages of things that go on: what runs by itself, each sent once, and numbers over
//! time.

use serde_json::Number;
use time::{Duration, OffsetDateTime};
use yapp_protocol::chart::{Chart, ChartLimit, ChartShape, Series};
use yapp_protocol::panels::{PanelRow, RowButton, RowIcon, RowTone, Runs};
use yapp_protocol::widgets::WidgetNode;

use super::heading;

/// Five printers: one with hours to go, one with minutes, two with seconds and one that is done,
/// and a print that waits for the first.
pub(super) fn printers(now: OffsetDateTime) -> Vec<WidgetNode> {
    let printer = |id: &str, title: &str, note: &str| PanelRow {
        icon: Some(RowIcon::Tool),
        title: Some(title.into()),
        note: Some(note.into()),
        ..PanelRow::new(id)
    };
    // How many minutes it has been at it, and how many seconds there are left.
    let runs = |minutes, seconds, row| PanelRow {
        tone: Some(RowTone::Busy),
        bar: Some(50),
        runs: Some(Runs {
            from: now - Duration::minutes(minutes),
            until: now + Duration::seconds(seconds),
        }),
        ..row
    };
    let on = vec![
        runs(
            150,
            8_070,
            printer("dragon", "Dragon, left wing", "Printer 1, for Robin"),
        ),
        runs(45, 590, printer("lamp", "Lamp foot", "Printer 2, for Tove")),
        runs(4, 75, printer("key", "Bike key", "Printer 3, for Kim")),
        PanelRow {
            value: Some("Cooling down".into()),
            ..runs(9, 40, printer("pot", "Plant pot", "Printer 4, for Mira"))
        },
        PanelRow {
            tone: Some(RowTone::Good),
            value: Some("Done".into()),
            button: Some(RowButton::new("took", "I took it off")),
            ..printer("chess", "Chess set, white", "Printer 5, for Kim")
        },
    ];
    let next = PanelRow {
        lead: Some("1".into()),
        title: Some("Dragon, right wing".into()),
        note: Some("Robin".into()),
        bar: Some(0),
        runs: Some(Runs {
            from: now + Duration::seconds(8_070),
            until: now + Duration::seconds(24_870),
        }),
        ..PanelRow::new("next")
    };
    vec![
        heading("On the printers"),
        WidgetNode::Rows { rows: on },
        heading("Waiting"),
        WidgetNode::Rows { rows: vec![next] },
    ]
}

/// What charts may have to show: one line that comes near its limit, a curve that climbs into
/// it, a gap, bars, three lines at once, and numbers too long to stand beside it whole. The
/// numbers are made up.
pub(super) fn greenhouse(now: OffsetDateTime) -> Vec<WidgetNode> {
    let whole = |values: &mut dyn Iterator<Item = i64>| -> Vec<Option<Number>> {
        values.map(|v| Some(v.into())).collect()
    };
    let tenths = |values: &mut dyn Iterator<Item = i64>| -> Vec<Option<Number>> {
        values.map(|v| Number::from_f64(v as f64 / 10.0)).collect()
    };
    let wobble = |i: i64| [0, 2, 1, 3, 1, 0, 2][(i % 7) as usize];
    let soil = whole(&mut (0..90).map(|i| 62 - i * 26 / 89 - wobble(i) / 2));
    let memory = tenths(&mut (0..60).map(|i| 14 + i * i * 25 / 3481 + wobble(i) / 2));
    let mut wind = tenths(&mut (0..96).map(|i| 60 + 30 * ((i / 9) % 3) + 4 * wobble(i)));
    wind[40..52].fill(None);
    let bed = |name: &str, from: i64, to: i64| Series {
        name: name.into(),
        values: whole(&mut (0..60).map(|i| from + (to - from) * i / 59 + wobble(i))),
    };
    let one = |name: &str, values| {
        vec![Series {
            name: name.into(),
            values,
        }]
    };
    // The last number was a moment ago.
    let chart = |label: &str, unit: Option<&str>, every_seconds: u32, series: Vec<Series>| {
        let steps = series[0].values.len() as i64 - 1;
        Chart {
            label: label.into(),
            unit: unit.map(str::to_owned),
            shape: ChartShape::Line,
            from: now - Duration::seconds(i64::from(every_seconds) * steps),
            every_seconds,
            low: None,
            high: None,
            limit: None,
            series,
        }
    };
    let limit = |at: i64, label: &str| {
        Some(ChartLimit {
            at: at.into(),
            label: label.into(),
        })
    };
    let lake =
        whole(&mut (0..30).map(|i| 181_250_000_000 + i * 1_900_000_000 + wobble(i) * 400_000_000));
    let came = [8, 11, 9, 12, 7, 0, 10, 13, 12, 9, 11, 12];
    let came = whole(&mut came.into_iter());
    let charts = [
        Chart {
            low: Some(0.into()),
            high: Some(80.into()),
            limit: limit(30, "Too dry below 30 %"),
            ..chart("How wet the soil is", Some("%"), 600, one("Soil", soil))
        },
        Chart {
            low: Some(0.into()),
            high: Some(4.into()),
            limit: limit(4, "Full"),
            ..chart("Memory", Some("GB"), 60, one("Server", memory))
        },
        Chart {
            limit: limit(12, "The flag comes down"),
            ..chart("Wind", Some("m/s"), 900, one("Mast", wind))
        },
        Chart {
            shape: ChartShape::Bars,
            limit: limit(10, "Enough for two teams"),
            ..chart("Who came each week", None, 604_800, one("Came", came))
        },
        Chart {
            low: Some(0.into()),
            high: Some(100.into()),
            ..chart(
                "Batteries",
                Some("%"),
                1_200,
                vec![
                    bed("Boat", 92, 74),
                    bed("Cabin", 40, 62),
                    bed("Shed", 70, 33),
                ],
            )
        },
        Chart {
            limit: limit(250_000_000_000, "The lake is full"),
            ..chart(
                "Water in the lake",
                Some("litres"),
                86_400,
                one("Lake", lake),
            )
        },
    ];
    charts.into_iter().map(WidgetNode::Chart).collect()
}
