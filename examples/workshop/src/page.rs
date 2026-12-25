//! What the panel shows.

use time::OffsetDateTime;
use yapp_bot::types::{RowIcon, RowTone};
use yapp_bot::{PanelPage, Row};

use crate::shop::{PRINTING, Printing, Shop};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const PRINT: &str = "print";
pub const ON: &str = "on";
pub const OFF: &str = "off";
pub const OPEN: &str = "open";
pub const CLOSE: &str = "close";
pub const WARMER: &str = "warmer";
pub const COOLER: &str = "cooler";

/// The rows with a switch.
pub const LAMPS: &str = "lamps";
pub const WORK_LIGHT: &str = "work-light";
pub const DOOR: &str = "door";

pub fn page(shop: &Shop, now: OffsetDateTime) -> PanelPage {
    let printing = shop.printer.now(now);
    PanelPage::new()
        .heading("Printer")
        .row(printer(shop, printing))
        .row(signal(printing))
        .heading("The room")
        .row(switch(LAMPS, "Ceiling lamps", shop.lamps_on))
        .row(switch(WORK_LIGHT, "Work light", shop.work_light_on))
        .row(door(shop))
        .row(heater(shop, now))
        .button(WARMER, "Warmer")
        .button(COOLER, "Cooler")
}

fn printer(shop: &Shop, printing: Printing) -> Row {
    let row = Row::new("printer").icon(RowIcon::Tool);
    let next = format!("Next: {}", shop.printer.next());
    match printing {
        Printing::Idle => row
            .title("Nothing on the bed")
            .note(next)
            .primary(PRINT, "Start"),
        Printing::Busy { what, gone } => {
            let (gone, all) = (gone.whole_seconds(), PRINTING.whole_seconds());
            let bar = |seconds: i64| u64::try_from(seconds).unwrap_or(0);
            row.title(what)
                .tone(RowTone::Busy)
                .value(format!("{} %", gone * 100 / all))
                .value_note(match all - gone {
                    left if left > 60 => "more than a minute left".to_owned(),
                    left => format!("{left} seconds left"),
                })
                .bar(bar(gone), bar(all))
        }
        Printing::Done { what } => row
            .title(what)
            .note(next)
            .tone(RowTone::Good)
            .value("Done")
            .primary(PRINT, "Start the next one"),
    }
}

/// The lamp over the printer says the same from across the room.
fn signal(printing: Printing) -> Row {
    let row = Row::new("signal").title("Lamp over the printer");
    match printing {
        Printing::Idle => row.value("Off").tone(RowTone::Off),
        Printing::Busy { .. } => row.value("Blue").tone(RowTone::Busy),
        Printing::Done { .. } => row.value("Green").tone(RowTone::Good),
    }
}

fn switch(id: &str, title: &str, on: bool) -> Row {
    let row = Row::new(id).title(title);
    match on {
        true => (row.value("On").tone(RowTone::Good)).button(OFF, "Turn off"),
        false => (row.value("Off").tone(RowTone::Off)).button(ON, "Turn on"),
    }
}

fn door(shop: &Shop) -> Row {
    let row = Row::new(DOOR).title("Door").icon(RowIcon::Home);
    let row = match shop.door.open {
        true => (row.value("Open").tone(RowTone::Warning)).button(CLOSE, "Close"),
        false => (row.value("Closed").tone(RowTone::Good)).button(OPEN, "Open"),
    };
    match shop.door.since {
        Some(since) => row.value_note("since").at(since),
        None => row,
    }
}

fn heater(shop: &Shop, now: OffsetDateTime) -> Row {
    let (is, wanted) = (shop.heater.now(now), shop.heater.wanted);
    let row = Row::new("heater").title("Heater").value(degrees(is));
    match is.cmp(&wanted) {
        std::cmp::Ordering::Equal => row.note("As warm as you want it").tone(RowTone::Good),
        std::cmp::Ordering::Less => {
            let note = format!("Heating up to {}", degrees(wanted));
            row.note(note).tone(RowTone::Busy)
        }
        std::cmp::Ordering::Greater => {
            let note = format!("Cooling down to {}", degrees(wanted));
            row.note(note).tone(RowTone::Busy)
        }
    }
}

fn degrees(tenths: i32) -> String {
    format!("{}.{} °C", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn every_page_is_one_yapp_takes() {
        let noon = datetime!(2026-12-25 12:00 UTC);
        let mut shop = Shop::default();
        assert_eq!(page(&shop, noon).problems(), []);
        shop.printer.start(noon);
        shop.door.set(true, noon);
        shop.heater.want(30, noon);
        for seconds in 0..200 {
            let page = page(&shop, noon + Duration::seconds(seconds));
            assert_eq!(page.problems(), [], "after {seconds} seconds");
        }
        assert_eq!(degrees(195), "19.5 °C");
    }
}
