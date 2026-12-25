//! Made-up pages where something goes on by itself, each sent once.

use time::{Duration, OffsetDateTime};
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
