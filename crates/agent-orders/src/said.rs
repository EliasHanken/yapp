//! What the agent says, signed with its own key, so that a server can't put words in its mouth
//! that the owner then says yes to.

use crate::bytes::{Domain, Malformed, Reader, Time, Writer, signed_bytes};
use crate::keys::AgentKey;
use crate::place::{FileHash, SaidHash, TextHash, Where};

const DOMAIN: Domain = Domain {
    name: b"yapp/agent-said/",
    version: b"1\0",
};

/// Which yes a question needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yes {
    /// One that the day's key may sign.
    Small,
    /// One that the owner proves anew for, on their device.
    Big,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaidKind {
    /// Something for the owner. The owner's next order depends on having seen it.
    Message,
    /// A question that waits for the owner's yes.
    Question(Yes),
    /// Something said beside the talk with the owner: that an order was refused or is missing,
    /// or an answer to somebody else. It doesn't count as the last thing said, so others can't
    /// make the owner's orders wrong by getting the agent to answer them. It has no hash, so
    /// nothing can name it as seen or say yes to it. So it must ask the owner nothing.
    Aside,
}

impl SaidKind {
    /// Does it count as the last thing the agent said?
    pub const fn counts(self) -> bool {
        match self {
            SaidKind::Message | SaidKind::Question(_) => true,
            SaidKind::Aside => false,
        }
    }

    /// What `signed`, of this kind, is named by, if it's something that can be named.
    pub(crate) fn hash_of(self, signed: &[u8]) -> Option<SaidHash> {
        self.counts().then(|| SaidHash::of(signed))
    }

    const fn code(self) -> u8 {
        match self {
            SaidKind::Message => 1,
            SaidKind::Question(Yes::Small) => 2,
            SaidKind::Question(Yes::Big) => 3,
            SaidKind::Aside => 4,
        }
    }

    fn read(from: &mut Reader<'_>) -> Result<SaidKind, Malformed> {
        match from.byte()? {
            1 => Ok(SaidKind::Message),
            2 => Ok(SaidKind::Question(Yes::Small)),
            3 => Ok(SaidKind::Question(Yes::Big)),
            4 => Ok(SaidKind::Aside),
            _ => Err(Malformed::UnknownKind),
        }
    }
}

/// A message or a question of the agent before it's signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaidDraft {
    /// The agent itself, and where it says this.
    pub at: Where,
    pub kind: SaidKind,
    /// Of the whole text as it's sent, formatting signs and all. A question's answers to pick
    /// from belong in it too: what isn't in the text or the files isn't signed, and the app
    /// mustn't draw it as part of what the agent said.
    pub text: TextHash,
    /// Of each [`crate::File`], in the order they're shown in.
    pub files: Vec<FileHash>,
    pub issued: Time,
}

impl SaidDraft {
    /// Signs it, and gives the hash that an order will name it by, or `None` for an aside, which
    /// no order can name. Save it with [`crate::LastSaid::after`]. Refused with too many files, or
    /// if `at` names another key than this one.
    pub fn sign(&self, key: &AgentKey) -> Result<(SignedSaid, Option<SaidHash>), Malformed> {
        if self.at.agent_key != key.public().fingerprint() {
            return Err(Malformed::AnotherKey);
        }
        let mut to = Writer::new(&DOMAIN);
        self.at.write(&mut to);
        to.byte(self.kind.code());
        to.raw(self.text.as_bytes());
        to.list(self.files.iter().map(|file| file.as_bytes().as_slice()))?;
        to.time(self.issued);
        let signed = to.done();
        let (signature, hash) = (key.sign(&signed), self.kind.hash_of(&signed));
        Ok((SignedSaid::put_together(signed, &signature)?, hash))
    }
}

fn read(signed: &[u8]) -> Result<SaidDraft, Malformed> {
    let mut from = Reader::new(signed, &DOMAIN)?;
    let said = SaidDraft {
        at: Where::read(&mut from)?,
        kind: SaidKind::read(&mut from)?,
        text: TextHash::from_bytes(from.raw()?),
        files: from.files(FileHash::from_bytes)?,
        issued: from.time()?,
    };
    from.end()?;
    Ok(said)
}

signed_bytes!(
    /// What the agent said with its signature, as it travels. The app shows it as the agent's
    /// only after a [`crate::SaidCheck`].
    SignedSaid,
    SaidDraft,
    read
);
