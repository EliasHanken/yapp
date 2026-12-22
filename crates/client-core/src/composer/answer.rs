//! A reply being written: the message it answers, and where it goes. Someone replying
//! says what they answer first; whether it's said here or in the thread under it can be
//! changed until it's sent, with the text left alone.

use yapp_domain::MessageId;

use super::context::ChipMessage;

/// The message a draft answers, and where the answer goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub message: ChipMessage,
    /// The thread it may go in, by the message it's under: the answered one, or the
    /// root of the thread that one is in. `None` where there's no choice.
    thread: Option<MessageId>,
    in_thread: bool,
}

impl Answer {
    /// Said here, with no thread to choose.
    pub fn here(message: ChipMessage) -> Answer {
        Answer {
            message,
            thread: None,
            in_thread: false,
        }
    }

    /// Said here or in the thread under `root`, which `in_thread` picks for now.
    pub fn with_thread(message: ChipMessage, root: MessageId, in_thread: bool) -> Answer {
        Answer {
            message,
            thread: Some(root),
            in_thread,
        }
    }

    /// Whether there's a thread to choose.
    pub fn may_go_in_thread(&self) -> bool {
        self.thread.is_some()
    }

    /// The thread it goes in, by its root; `None` when it's said here.
    pub fn thread_root(&self) -> Option<MessageId> {
        self.thread.filter(|_| self.in_thread)
    }

    /// Say it in the thread, or here. Nothing changes where there's no choice.
    pub fn go_in_thread(&mut self, in_thread: bool) {
        self.in_thread = in_thread && self.may_go_in_thread();
    }

    /// The message it quotes: none in the thread right under that message, where every
    /// reply answers it.
    pub fn quotes(&self) -> Option<MessageId> {
        Some(self.message.id).filter(|id| self.thread_root() != Some(*id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> ChipMessage {
        ChipMessage {
            id: MessageId::new(),
            author: "Ann".into(),
            snippet: "lunch?".into(),
        }
    }

    #[test]
    fn an_answer_quotes_its_message_except_in_the_thread_right_under_it() {
        let asked = message();
        let mut answer = Answer::with_thread(asked.clone(), asked.id, false);
        assert_eq!(
            (answer.quotes(), answer.thread_root()),
            (Some(asked.id), None)
        );
        answer.go_in_thread(true);
        assert_eq!(
            (answer.quotes(), answer.thread_root()),
            (None, Some(asked.id))
        );
        // A thread's reply that shows in the channel too: its thread is another's.
        let root = MessageId::new();
        let answer = Answer::with_thread(asked.clone(), root, true);
        assert_eq!(
            (answer.quotes(), answer.thread_root()),
            (Some(asked.id), Some(root))
        );
    }

    #[test]
    fn without_a_thread_to_choose_it_stays_here() {
        let mut answer = Answer::here(message());
        answer.go_in_thread(true);
        assert!(!answer.may_go_in_thread());
        assert_eq!(answer.thread_root(), None);
        assert_eq!(answer.quotes(), Some(answer.message.id));
    }
}
