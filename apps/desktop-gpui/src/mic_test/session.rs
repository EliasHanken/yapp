//! Whether "Test my mic" is on, as plain logic: what each press, preset change, call
//! and closing of the page does to it, and what the test's thread must then do.

use yapp_client_core::call::NoiseSuppression;

/// Whether you're hearing yourself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Session {
    /// Only the meter: nothing plays.
    #[default]
    Listening,
    /// You hear yourself through `preset`.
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
    /// Stop: the speakers close at once.
    Close,
    /// Hear yourself through another preset, without a gap.
    Switch(NoiseSuppression),
}

impl Session {
    /// The session after `event`, and what to do about it, if anything.
    pub fn step(self, event: Event) -> (Session, Option<Action>) {
        match (self, event) {
            (Session::Listening, Event::Start(preset)) => {
                (Session::Monitoring { preset }, Some(Action::Open(preset)))
            }
            (Session::Monitoring { preset }, Event::Preset(new)) if new != preset => (
                Session::Monitoring { preset: new },
                Some(Action::Switch(new)),
            ),
            (Session::Monitoring { .. }, Event::Stop | Event::CallStarted | Event::Closed) => {
                (Session::Listening, Some(Action::Close))
            }
            (same, _) => (same, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NoiseSuppression::*;

    #[test]
    fn test_my_mic_starts_and_stop_stops_at_once() {
        let (on, open) = Session::Listening.step(Event::Start(Strong));
        assert_eq!(on, Session::Monitoring { preset: Strong });
        assert_eq!(open, Some(Action::Open(Strong)));
        let (off, close) = on.step(Event::Stop);
        assert_eq!(off, Session::Listening);
        assert_eq!(close, Some(Action::Close));
    }

    #[test]
    fn pressing_twice_or_stopping_twice_does_nothing_more() {
        let on = Session::Monitoring { preset: Off };
        assert_eq!(on.step(Event::Start(Strong)), (on, None));
        assert_eq!(
            Session::Listening.step(Event::Stop),
            (Session::Listening, None)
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
        assert_eq!(
            Session::Listening.step(Event::Preset(Strong)),
            (Session::Listening, None),
            "nothing plays: nothing to switch"
        );
    }

    #[test]
    fn a_call_or_closing_the_page_stops_it() {
        for event in [Event::CallStarted, Event::Closed] {
            let on = Session::Monitoring { preset: Standard };
            assert_eq!(
                on.step(event),
                (Session::Listening, Some(Action::Close)),
                "{event:?}"
            );
            assert_eq!(
                Session::Listening.step(event),
                (Session::Listening, None),
                "{event:?}"
            );
        }
    }
}
