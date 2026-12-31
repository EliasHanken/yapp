//! Somebody's message with all its parts, for an order that names it: work that was handed in,
//! or the message that the order answers.

use yapp_domain::{MessageId, UserId};

use crate::bytes::{Domain, MAX_FILES, Malformed, Writer};
use crate::place::{AnsweredHash, File, HandedInHash, TextHash, sha256};

const HANDED_IN: Domain = Domain {
    name: b"yapp/agent-handed-in/",
    version: b"1\0",
};
const ANSWERED: Domain = Domain {
    name: b"yapp/agent-answered/",
    version: b"1\0",
};

/// All of one message. The owner's app fills it with what it shows, the agent's computer with
/// what it received, and each works the hash out itself. That an order names a message doesn't
/// make it the owner's words: it stays material.
#[derive(Clone, PartialEq, Eq)]
pub struct WholeMessage {
    /// The id that the server gave it.
    pub message: MessageId,
    /// Who wrote it. Only the server says so, as they don't sign: this proves that the owner
    /// and the agent were told the same, not that it's true.
    pub author: UserId,
    /// The exact text. Empty if there were only files.
    pub text: String,
    /// In the order they're shown in.
    pub files: Vec<File>,
}

impl WholeMessage {
    /// What an order to take it over names it by. Refused with too many files, or with an id
    /// that's all zeros.
    pub fn hash_as_handed_in(&self) -> Result<HandedInHash, Malformed> {
        self.hash(&HANDED_IN).map(HandedInHash::from_bytes)
    }

    /// What an order that answers it names it by. Refused as above. It never equals the hash of
    /// the same message handed in, so neither passes for the other.
    pub fn hash_as_answered(&self) -> Result<AnsweredHash, Malformed> {
        self.hash(&ANSWERED).map(AnsweredHash::from_bytes)
    }

    fn hash(&self, domain: &Domain) -> Result<[u8; 32], Malformed> {
        let (message, author) = (self.message.as_uuid(), self.author.as_uuid());
        if message.is_nil() || author.is_nil() {
            return Err(Malformed::EmptyId);
        }
        if self.files.len() > MAX_FILES {
            return Err(Malformed::TooManyFiles);
        }
        let files: Vec<_> = self.files.iter().map(File::hash).collect();
        let mut to = Writer::new(domain);
        to.id(message);
        to.id(author);
        to.raw(TextHash::of(&self.text).as_bytes());
        to.list(files.iter().map(|file| file.as_bytes().as_slice()))?;
        Ok(sha256(&to.done()))
    }
}

/// Without the text, so that it stays out of logs.
impl std::fmt::Debug for WholeMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let files = self.files.len();
        write!(f, "WholeMessage({:?}, {files} files)", self.message)
    }
}
