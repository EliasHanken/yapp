//! How a job ended, decided in one place: the channel, the page in Docs, the tab and the list of a
//! console all go by it, so none of them says more than another. The words are in
//! [`shown`](super::shown).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Done,
    /// There's a result, and the AI can't go on without its person.
    NeedsYou,
    /// Something is open, or nothing came of it.
    NotFinished,
    /// Its owner stopped it.
    Stopped,
    /// The AI or this program ended in the middle.
    CutOff,
}

/// Why the program ends a job, or what it says where the AI gave no result. **Whoever adds a reason has
/// to choose** whether a result silences it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Only in place of a result, whole as people read it: a result that was given says more.
    Instead(String),
    /// The same, and what the AI itself said at its end: what it put under its answer stands under this.
    Itself(String),
    /// Something about safety. It's told with a result too, and then the job isn't [`Ended::Done`]. A
    /// sentence of ours.
    Unsafe(&'static str),
}

impl Ended {
    /// How one with a result ended. The AI says whether it `needs_you` or something is `not_done`.
    /// `no` is that something wasn't allowed: that holds whatever the AI says.
    pub fn with_a_result(needs_you: bool, not_done: bool, no: bool) -> Ended {
        match (needs_you, not_done || no) {
            (true, _) => Ended::NeedsYou,
            (false, true) => Ended::NotFinished,
            (false, false) => Ended::Done,
        }
    }
}
