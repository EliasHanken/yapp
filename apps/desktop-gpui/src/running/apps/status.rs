//! How an installed app is doing, in words for the Apps page: on, off, or
//! switched off by the server, and how the last delivery went.

use yapp_protocol::apps::{DeliveryDto, InstallationDto};

/// Whether its bot may work. If it does, the server can't tell: its program runs elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    On,
    /// A workspace admin disabled it.
    Off,
    /// An instance admin switched the app off everywhere.
    SwitchedOff,
    /// Its version is a newer server's: it runs, but offers less or nothing here.
    NeedsNewerServer,
}

impl State {
    pub fn of(installation: &InstallationDto) -> State {
        if installation.killed {
            State::SwitchedOff
        } else if !installation.enabled {
            State::Off
        } else if installation.needs_newer_server {
            State::NeedsNewerServer
        } else {
            State::On
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            State::On => "On",
            State::Off => "Off",
            State::SwitchedOff => "Switched off by an instance admin",
            State::NeedsNewerServer => "Needs a newer server: it offers less here",
        }
    }
}

/// How the last try at sending its bot an event went, with `when` formatting its time;
/// `true` when it failed.
pub fn delivery_line(last: Option<&DeliveryDto>, when: impl Fn(i64) -> String) -> (String, bool) {
    match last {
        None => ("No events sent yet".into(), false),
        Some(d) => {
            let at = when(d.at.unix_timestamp());
            match &d.error {
                None => (format!("Last delivery {at}"), false),
                Some(why) => (format!("Last delivery failed {at}: {why}"), true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn an_app_for_a_newer_server_says_so_unless_off() {
        let mut app = crate::running::apps::tests::poll();
        app.needs_newer_server = true;
        assert_eq!(State::of(&app), State::NeedsNewerServer);
        assert_eq!(
            State::of(&app).label(),
            "Needs a newer server: it offers less here"
        );
        app.enabled = false;
        assert_eq!(State::of(&app), State::Off, "off says off");
    }

    #[test]
    fn the_last_delivery_says_when_and_why_it_failed() {
        let when = |s: i64| format!("@{s}");
        assert_eq!(
            delivery_line(None, when),
            ("No events sent yet".into(), false)
        );
        let at = datetime!(2026-12-16 10:00:00 UTC);
        let ok = DeliveryDto { at, error: None };
        assert_eq!(
            delivery_line(Some(&ok), when),
            (format!("Last delivery @{}", at.unix_timestamp()), false)
        );
        let failed = DeliveryDto {
            at,
            error: Some("HTTP 500".into()),
        };
        let (line, bad) = delivery_line(Some(&failed), when);
        assert!(bad);
        assert!(line.ends_with(": HTTP 500"), "{line}");
    }
}
