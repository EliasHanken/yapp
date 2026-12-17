//! Whether "Test my mic" is on, as plain logic: what each press, preset change, call
//! and closing of the page does to it, and what the test's thread must then do. The
//! meter runs the preset either way, so it shows what others would hear.

use yapp_client_core::call::NoiseSuppression;

/// Whether you're hearing yourself, and the noise suppression the meter (and what you
/// hear) goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Only the meter: nothing plays.
    Listening { preset: NoiseSuppression },
    /// You hear yourself.
    Monitoring { preset: NoiseSuppression },
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// "Test my mic", with the preset chosen now.
    Start(NoiseSuppression),
    /// "Stop".
    Stop,
    /// Another preset was chosen.
    Preset(NoiseSuppression),
    /// A call started: what plays would go into it.
    CallStarted,
    /// The page closed, or the microphone or speakers changed: the test is dropped.
    Closed,
}

/// What the test's thread does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Start hearing yourself through the preset.
    Open(NoiseSuppression),
    /// Stop: the speakers close at once, and the meter goes on.
    Close,
    /// Run another preset, without a gap: for the meter, and what you hear.
    Switch(NoiseSuppression),
}

impl Session {
    /// The session after `event`, and what to do about it, if anything.
    pub fn step(self, event: Event) -> (Session, Option<Action>) {
        match (self, event) {
            (Session::Listening { .. }, Event::Start(preset)) => {
                (Session::Monitoring { preset }, Some(Action::Open(preset)))
            }
            (Session::Listening { preset }, Event::Preset(new)) if new != preset => (
                Session::Listening { preset: new },
                Some(Action::Switch(new)),
            ),
            (Session::Monitoring { preset }, Event::Preset(new)) if new != preset => (
                Session::Monitoring { preset: new },
                Some(Action::Switch(new)),
            ),
            (Session::Monitoring { preset }, Event::Stop | Event::CallStarted | Event::Closed) => {
                (Session::Listening { preset }, Some(Action::Close))
            }
            (same, _) => (same, None),
        }
    }

    /// The noise suppression running now.
    pub fn preset(self) -> NoiseSuppression {
        match self {
            Session::Listening { preset } | Session::Monitoring { preset } => preset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoiseSuppression::*;

    #[test]
    fn test_my_mic_starts_and_stop_stops_at_once() {
        let (on, open) = Session::Listening { preset: Off }.step(Event::Start(Strong));
        assert_eq!(on, Session::Monitoring { preset: Strong });
        assert_eq!(open, Some(Action::Open(Strong)));
        let (off, close) = on.step(Event::Stop);
        assert_eq!(
            off,
            Session::Listening { preset: Strong },
            "the meter keeps it"
        );
        assert_eq!(close, Some(Action::Close));
    }

    #[test]
    fn pressing_twice_or_stopping_twice_does_nothing_more() {
        let on = Session::Monitoring { preset: Off };
        assert_eq!(on.step(Event::Start(Strong)), (on, None));
        assert_eq!(
            Session::Listening { preset: Off }.step(Event::Stop),
            (Session::Listening { preset: Off }, None)
        );
    }

    #[test]
    fn another_preset_switches_what_you_hear_while_it_runs() {
        let on = Session::Monitoring { preset: Off };
        assert_eq!(
            on.step(Event::Preset(Strong)),
            (
                Session::Monitoring { preset: Strong },
                Some(Action::Switch(Strong))
            )
        );
        assert_eq!(on.step(Event::Preset(Off)), (on, None), "the same one");
        let meter = Session::Listening { preset: Off };
        assert_eq!(
            meter.step(Event::Preset(Strong)),
            (
                Session::Listening { preset: Strong },
                Some(Action::Switch(Strong))
            ),
            "the meter shows what the new one leaves"
        );
        assert_eq!(meter.step(Event::Preset(Off)), (meter, None));
    }

    #[test]
    fn a_call_or_closing_the_page_stops_it() {
        for event in [Event::CallStarted, Event::Closed] {
            let on = Session::Monitoring { preset: Standard };
            let meter = Session::Listening { preset: Standard };
            assert_eq!(on.step(event), (meter, Some(Action::Close)), "{event:?}");
            assert_eq!(meter.step(event), (meter, None), "{event:?}");
        }
    }
}
