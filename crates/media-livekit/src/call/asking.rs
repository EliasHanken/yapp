//! Your voice for something on this computer, while the call gets none of it
//! ([`yapp_client_core::call::OwnVoice`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;
use yapp_client_core::call::{OwnVoice, TakenVoice, Withheld};

use super::microphone::{Microphone, VoiceFor};
use crate::direct::Direct;
use crate::ear::Ear;

/// The call hears you again this long after it was given back, so the end of a word doesn't slip
/// out: as after talking aside.
const AGAIN: Duration = Duration::from_millis(300);

/// Cheap to clone.
#[derive(Clone)]
pub(super) struct Asking {
    microphone: Microphone,
    direct: Direct,
    ear: Ear,
    /// Where the call runs.
    runtime: Handle,
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    /// How many things keep your voice from the call.
    kept: usize,
    /// How often that began: an end before it changes nothing any more.
    begun: u64,
    /// Which of those that listened does now.
    listens: Option<u64>,
    listened: u64,
}

impl Asking {
    /// To be called where tokio runs.
    pub(super) fn new(microphone: Microphone, direct: Direct, ear: Ear) -> Self {
        Asking {
            microphone,
            direct,
            ear,
            runtime: Handle::current(),
            state: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn voice_is_for(&self, whom: VoiceFor) {
        // Muting tells the server, which takes a runtime.
        let _runs = self.runtime.enter();
        self.microphone.is_for(whom);
        self.direct.withheld(whom != VoiceFor::Call);
    }
}

impl OwnVoice for Asking {
    fn withhold(&self) -> Arc<dyn Withheld> {
        Arc::new(Kept::from(&mut self.state(), self))
    }
}

/// The call hears nothing for as long as there is one.
struct Kept(Asking);

impl Kept {
    fn from(state: &mut State, of: &Asking) -> Self {
        state.kept += 1;
        state.begun += 1;
        if state.listens.is_none() {
            of.voice_is_for(VoiceFor::Nobody);
        }
        Kept(of.clone())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let of = self.0.clone();
        let begun = {
            let mut state = of.state();
            state.kept -= 1;
            if state.kept > 0 {
                return;
            }
            state.begun
        };
        let runtime = of.runtime.clone();
        let _runs = runtime.enter();
        yapp_client_core::spawning::spawn(async move {
            tokio::time::sleep(AGAIN).await;
            // Held through it, so nothing keeps it just now.
            let state = of.state();
            if state.begun == begun {
                of.voice_is_for(VoiceFor::Call);
            }
        });
    }
}

impl Withheld for Kept {
    fn listen(&self) -> Option<Box<dyn TakenVoice>> {
        let of = &self.0;
        if !of.microphone.may_speak() {
            return None;
        }
        let mut state = of.state();
        state.listened += 1;
        let number = state.listened;
        state.listens = Some(number);
        let kept = Kept::from(&mut state, of);
        // Whoever listened before gets no more, and this one nothing from before.
        of.ear.open();
        of.voice_is_for(VoiceFor::Ear);
        Some(Box::new(Taken { number, kept }))
    }
}

struct Taken {
    number: u64,
    kept: Kept,
}

impl TakenVoice for Taken {
    fn said(&mut self, into: &mut Vec<f32>) -> Option<u32> {
        let of = &self.kept.0;
        let listens = of.state().listens == Some(self.number);
        listens.then(|| of.ear.take(into)).flatten()
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let of = &self.kept.0;
        let mut state = of.state();
        if state.listens == Some(self.number) {
            state.listens = None;
            of.ear.shut();
            of.voice_is_for(VoiceFor::Nobody);
        }
    }
}
