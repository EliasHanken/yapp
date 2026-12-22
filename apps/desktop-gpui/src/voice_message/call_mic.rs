//! Your microphone in a call, while you record or listen to a voice message: off, so the
//! call hears neither. It's back on afterwards, unless you changed it yourself meanwhile.

/// What was done about the call's microphone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CallMic {
    /// Nothing: no call, or nothing being recorded or played.
    #[default]
    AsYouHadIt,
    /// It was on, and is off for now.
    TurnedOff,
    /// It was off already, or you changed it meanwhile: it's left alone.
    Yours,
}

/// The call as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Call {
    pub(super) here: bool,
    /// By you: muted or deafened.
    pub(super) muted: bool,
}

impl CallMic {
    /// What to do now that the microphone or speakers are `busy` with a voice message or
    /// not: the next state, and whether to mute or unmute you.
    pub(super) fn step(self, busy: bool, call: Call) -> (CallMic, Option<bool>) {
        match (self, busy) {
            (CallMic::AsYouHadIt, true) if call.here && call.muted => (CallMic::Yours, None),
            (CallMic::AsYouHadIt, true) if call.here => (CallMic::TurnedOff, Some(true)),
            // The call may have ended; the mute would hold in the next one.
            (CallMic::TurnedOff, false) => (CallMic::AsYouHadIt, call.muted.then_some(false)),
            (CallMic::Yours, false) => (CallMic::AsYouHadIt, None),
            (state, _) => (state, None),
        }
    }

    /// You muted or unmuted yourself.
    pub(super) fn changed_by_you(&mut self) {
        if *self == CallMic::TurnedOff {
            *self = CallMic::Yours;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Call = Call {
        here: true,
        muted: false,
    };
    const OFF: Call = Call {
        here: true,
        muted: true,
    };
    const NO_CALL: Call = Call {
        here: false,
        muted: false,
    };

    #[test]
    fn it_goes_off_while_you_record_and_back_on_after() {
        let (mic, mute) = CallMic::default().step(true, ON);
        assert_eq!((mic, mute), (CallMic::TurnedOff, Some(true)));
        assert_eq!(mic.step(true, OFF), (mic, None), "once is enough");
        let back = (CallMic::AsYouHadIt, Some(false));
        assert_eq!(mic.step(false, OFF), back);
        let hung_up = Call {
            here: false,
            muted: true,
        };
        assert_eq!(mic.step(false, hung_up), back, "not muted in the next call");
    }

    #[test]
    fn if_you_were_muted_you_stay_muted() {
        let (mic, mute) = CallMic::default().step(true, OFF);
        assert_eq!(mute, None);
        assert_eq!(mic.step(false, OFF), (CallMic::AsYouHadIt, None));
    }

    #[test]
    fn a_change_you_make_meanwhile_stands() {
        let (mut mic, _) = CallMic::default().step(true, ON);
        mic.changed_by_you();
        assert_eq!(mic.step(true, ON), (CallMic::Yours, None), "you unmuted");
        assert_eq!(mic.step(false, OFF), (CallMic::AsYouHadIt, None));
    }

    #[test]
    fn a_call_joined_while_recording_is_covered() {
        let (mic, mute) = CallMic::default().step(true, NO_CALL);
        assert_eq!((mic, mute), (CallMic::AsYouHadIt, None));
        assert_eq!(mic.step(true, ON).1, Some(true));
    }
}
