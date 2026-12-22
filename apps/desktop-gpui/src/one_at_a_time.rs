//! One fetch of a thing at a time, so an older answer never replaces a newer one,
//! whoever asks for it and however often.

#[derive(Default)]
pub(crate) struct OneAtATime {
    running: bool,
    /// Asked for while one was running, whose answer may be from before that.
    again: bool,
}

impl OneAtATime {
    /// It's wanted: whether to fetch it now. If a fetch is running, another follows it.
    pub(crate) fn wanted(&mut self) -> bool {
        self.again = self.running;
        !std::mem::replace(&mut self.running, true)
    }

    pub(crate) fn running(&self) -> bool {
        self.running
    }

    /// The fetch is over: whether to start another.
    pub(crate) fn done(&mut self) -> bool {
        self.running = false;
        std::mem::take(&mut self.again)
    }
}
