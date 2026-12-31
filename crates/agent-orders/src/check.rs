//! The checks. Only they make a [`CheckedOrder`] or a [`CheckedSaid`], so nothing unchecked can
//! be taken for either by mistake.

use crate::bytes::Time;
use crate::certificate::{DayCertDraft, SignedDayCert};
use crate::keys::{AgentPublicKey, DevicePublicKey};
use crate::memory::{Follows, Kept, MemoryError, OrderMemory};
use crate::order::{Kind, OrderDraft, SignedOrder, What};
use crate::place::{File, FileHash, SaidHash, TextHash, Where};
use crate::said::{SaidKind, SignedSaid, Yes};
use crate::whole_message::WholeMessage;

/// How far ahead of ours the owner's clock may be: 10 minutes. (Behind, an order is too old
/// after the at most 10 minutes that it's good for.) An order of a clock that is as far ahead is
/// good for up to 20 minutes by ours.
pub const CLOCK_SKEW_SECONDS: u64 = 10 * 60;

/// Why something signed was refused. Safe to show and to log: no text, key or signature is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the day's key was let in by a device that isn't trusted")]
    UnknownDevice,
    #[error("the signature of the day's certificate is wrong")]
    CertificateSignature,
    #[error("the day's certificate begins in the future: one of the clocks is wrong")]
    CertificateNotYet,
    #[error(
        "the day's certificate is over, or was by an earlier time of this computer's clock. The \
         owner needs a new one"
    )]
    CertificateOver,
    #[error("it was signed by another key than the certificate names")]
    AnotherDayKey,
    #[error("the signature is wrong")]
    Signature,
    #[error("it was signed outside the time of the day's certificate")]
    OutsideCertificate,
    #[error("the day's certificate doesn't allow this kind")]
    KindNotAllowed(Kind),
    #[error("it is for another agent")]
    AnotherAgent,
    #[error("it is for another key of this agent")]
    AnotherAgentKey,
    #[error("it is for another server")]
    AnotherServer,
    #[error("it is for another workspace")]
    AnotherWorkspace,
    #[error("it is for another channel")]
    AnotherChannel,
    #[error("it is for another thread")]
    AnotherThread,
    #[error("it is for another message")]
    AnotherMessage,
    #[error("it was signed in the future: one of the clocks is wrong")]
    FromTheFuture,
    #[error("it is too old")]
    TooOld,
    #[error("the text isn't the one that was signed")]
    AnotherText,
    #[error("the files aren't the ones that were signed")]
    OtherFiles,
    #[error("it answers another message, or that one was changed since the owner saw it")]
    AnswersAnotherMessage,
    #[error("it came as an answer to a message, and was signed as an answer to none")]
    AnswersNone,
    #[error("it was signed as an answer to a message, and came without one")]
    AnsweredMessageMissing,
    #[error("the agent has said something else since, or the owner saw something else")]
    SawSomethingElse,
    #[error(
        "the work handed in isn't what the owner took over: its message, author, text or files"
    )]
    AnotherOriginal,
    #[error("the agent's own words can't be handed in to it")]
    OwnWordsHandedIn,
    #[error("no question is open")]
    NoOpenQuestion,
    #[error("it answers another question")]
    AnotherQuestion,
    #[error("for this question the owner has to prove anew, on their device, that it's them")]
    NeedsABigYes,
    #[error("what this agent said last isn't known any more")]
    LastSaidUnknown,
    #[error("it was used before")]
    UsedBefore,
    #[error("it was refused or missing before, so it isn't done any more")]
    NotDoneBefore,
    #[error("it doesn't follow on the order that the same device signed in the same second")]
    OutOfOrder,
    #[error("too many orders by this day's key weren't done. The owner needs a new one")]
    DayKeySpent,
    #[error("the agent's computer can't remember more orders that weren't done. Connect it anew")]
    MemoryFull,
    #[error(
        "a newer order was already taken. If this one is newer, the clock of the device it was \
         signed on is behind the other device's"
    )]
    NewerTaken {
        issued: Time,
        /// When the newest one taken was issued, by the clock of its own device.
        newest: Time,
    },
    #[error(
        "the clock of the agent's computer is behind a time it showed before. Set it right, or \
         say at that computer that it had been ahead"
    )]
    ClockWentBack { now: Time, latest: Time },
    #[error("the agent's computer couldn't read or save which orders it took")]
    MemoryUnavailable,
    #[error(
        "the agent's computer remembers orders in two places, and they differ. The owner has to \
         look at that computer"
    )]
    MemoryPlacesDiffer,
}

impl From<MemoryError> for Refusal {
    fn from(error: MemoryError) -> Refusal {
        match error {
            MemoryError::Unavailable => Refusal::MemoryUnavailable,
            MemoryError::PlacesDiffer => Refusal::MemoryPlacesDiffer,
        }
    }
}

/// The last thing the agent said in a place that counts: a message or a question, never an
/// [aside](SaidKind::Aside).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastSaid {
    /// This computer knows that the agent said nothing there yet.
    Nothing,
    Said(SaidHash),
    /// This computer doesn't know, or not any more. Every order is refused until the agent has
    /// said something there again that counts, such as that it lost track. Never put
    /// [`Nothing`](LastSaid::Nothing) for this: a server that shows the owner an empty thread
    /// would have them agree.
    Unknown,
}

impl LastSaid {
    /// What it is after the agent said one thing more, whose hash is `said`: from signing it on
    /// the agent's computer, from checking it in the app. An aside has none and changes nothing.
    pub fn after(self, said: Option<SaidHash>) -> LastSaid {
        said.map_or(self, LastSaid::Said)
    }
}

/// The question the agent waits with. It has the hash from when it signed the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenQuestion {
    pub hash: SaidHash,
    pub needs: Yes,
}

/// What an order is checked against. The check can only be as true as this, so each part says
/// where it has to come from. "This computer" is the agent's.
#[derive(Debug, Clone, Copy)]
pub struct OrderCheck<'a> {
    /// The owner's trusted devices. From this computer, kept when the agent was connected; never
    /// from the server.
    pub devices: &'a [DevicePublicKey],
    /// In two halves. The agent, its key and the server are from this computer, kept when the
    /// agent was connected. The workspace, channel, thread and message are where the server says
    /// it delivered the order. That's only its word, and safe only because the agent then
    /// works and answers in [`CheckedOrder::at`] and nowhere else.
    pub at: &'a Where,
    /// The last message or question this agent signed, asides left out, in the same place: the
    /// server, workspace, channel and thread of `at`, or the channel itself without a thread.
    /// The message in `at` is the owner's and doesn't count. Read, as `question` is, under the
    /// lock that's held until the question is closed. From this computer's own disk, saved when it
    /// was signed; never from the channel's history, which the server shows.
    pub last_said: LastSaid,
    /// The work handed in that waits for the owner, if the order is to take it over. As this
    /// computer received it from the server, with what's in the files hashed here. The owner's
    /// signature then says whether it's what they saw.
    pub handed_in: Option<&'a WholeMessage>,
    /// The message that the order came as an answer to, if it did, received and hashed in the
    /// same way.
    pub answers: Option<&'a WholeMessage>,
    /// The question that's open in that place. From this computer's own disk, as `last_said`.
    pub question: Option<OpenQuestion>,
    /// What this computer's clock shows. The check compares it with the latest time in its
    /// memory and refuses a clock that went back. See also [`crate::note_the_time`].
    pub now: Time,
}

impl OrderCheck<'_> {
    /// Checks everything an order says, the signatures first and the number last. `text` and
    /// `files` are what came with the order; what's in the files is hashed on this computer, never
    /// by the server.
    ///
    /// **A no stays a no:** an order that's refused after its signatures were found good is never
    /// taken later. Only [`Refusal::MemoryUnavailable`] and [`Refusal::MemoryPlacesDiffer`] can't
    /// be remembered, so they say nothing about this one order.
    ///
    /// When this gives an order back, `memory` has saved that it was taken.
    pub fn check(
        &self,
        order: &SignedOrder,
        certificate: &SignedDayCert,
        text: &str,
        files: &[File],
        memory: &mut impl OrderMemory,
    ) -> Result<CheckedOrder, Refusal> {
        let certificate = certificate.check_signature(self.devices)?;
        let body = order.unchecked();
        if body.day_key != certificate.day_key.id() {
            return Err(Refusal::AnotherDayKey);
        }
        let (signed, signature) = order.parts();
        if !certificate.day_key.signed(signed, signature) {
            return Err(Refusal::Signature);
        }
        // From here on the owner's day key vouches for what the order says. All that's left is
        // one step with the memory, so that the time and the number are those that are saved.
        memory.change(|kept| {
            let order = &body.draft;
            let said = self.check_signed(order, certificate, text, files, kept);
            // Only what could pass later needs a line of its own. Otherwise a server, or whoever
            // has a day key that's over, could fill the memory until nothing is taken any more.
            // One for another agent's key, issued outside its certificate or of a kind that it
            // leaves out never passes, whatever a clock shows. One whose certificate is over
            // could if the clock is set right, so that end is remembered, once for all of them.
            if said.is_err()
                && order.at.agent_key == self.at.agent_key
                && check_allowed(order, certificate).is_ok()
                && !kept.is_over(certificate.expires)
            {
                kept.wont_do(order, certificate);
            }
            said
        })?
    }

    fn check_signed(
        &self,
        order: &OrderDraft,
        certificate: &DayCertDraft,
        text: &str,
        files: &[File],
        kept: &mut Kept,
    ) -> Result<CheckedOrder, Refusal> {
        let now = kept.see_time(self.now)?;
        if certificate.issued > now.plus(CLOCK_SKEW_SECONDS) {
            return Err(Refusal::CertificateNotYet);
        }
        if kept.is_over(certificate.expires) {
            return Err(Refusal::CertificateOver);
        }
        check_allowed(order, certificate)?;
        same_place(&order.at, self.at)?;
        if order.issued > now.plus(CLOCK_SKEW_SECONDS) {
            return Err(Refusal::FromTheFuture);
        }
        if now >= order.expires {
            return Err(Refusal::TooOld);
        }
        same_content(order.text, &order.files, text, files)?;
        self.check_answers(order)?;
        self.check_seen(order.seen)?;
        let handed_in = self.check_what(&order.what)?;
        let follows = kept.take(order, certificate, self.devices)?;
        Ok(CheckedOrder {
            order: order.clone(),
            text: text.to_owned(),
            files: files.to_vec(),
            handed_in: handed_in.cloned(),
            answers: self.answers.cloned(),
            follows,
        })
    }

    fn check_seen(&self, seen: Option<SaidHash>) -> Result<(), Refusal> {
        match (self.last_said, seen) {
            (LastSaid::Unknown, _) => Err(Refusal::LastSaidUnknown),
            (LastSaid::Nothing, None) => Ok(()),
            (LastSaid::Said(last), Some(seen)) if last == seen => Ok(()),
            (LastSaid::Nothing | LastSaid::Said(_), _) => Err(Refusal::SawSomethingElse),
        }
    }

    fn check_answers(&self, order: &OrderDraft) -> Result<(), Refusal> {
        match (order.answers, self.answers) {
            (None, None) => Ok(()),
            (None, Some(_)) => Err(Refusal::AnswersNone),
            (Some(_), None) => Err(Refusal::AnsweredMessageMissing),
            (Some(signed), Some(ours)) if ours.hash_as_answered() == Ok(signed) => Ok(()),
            (Some(_), Some(_)) => Err(Refusal::AnswersAnotherMessage),
        }
    }

    /// Gives back the work handed in, if this takes it over.
    fn check_what(&self, what: &What) -> Result<Option<&WholeMessage>, Refusal> {
        match what {
            What::Order | What::Steer => Ok(None),
            // Its own words, an aside above all, aren't work that somebody gave it.
            What::TakeOver { .. }
                if self
                    .handed_in
                    .is_some_and(|ours| ours.author == self.at.agent) =>
            {
                Err(Refusal::OwnWordsHandedIn)
            }
            What::TakeOver { original } => self
                .handed_in
                .filter(|ours| ours.hash_as_handed_in() == Ok(*original))
                .map(Some)
                .ok_or(Refusal::AnotherOriginal),
            What::YesSmall { question } => match self.question {
                None => Err(Refusal::NoOpenQuestion),
                Some(open) if open.hash != *question => Err(Refusal::AnotherQuestion),
                Some(OpenQuestion {
                    needs: Yes::Big, ..
                }) => Err(Refusal::NeedsABigYes),
                Some(OpenQuestion {
                    needs: Yes::Small, ..
                }) => Ok(None),
            },
        }
    }
}

/// Whether `certificate` lets its key sign `order`, whatever the time is now. It says the same each
/// time, as a day key has only one certificate.
fn check_allowed(order: &OrderDraft, certificate: &DayCertDraft) -> Result<(), Refusal> {
    if order.issued < certificate.issued || order.issued >= certificate.expires {
        return Err(Refusal::OutsideCertificate);
    }
    let kind = order.what.kind();
    if !certificate.kinds.contains(kind) {
        return Err(Refusal::KindNotAllowed(kind));
    }
    Ok(())
}

/// Is what was signed for the place we know ourselves?
fn same_place(signed: &Where, ours: &Where) -> Result<(), Refusal> {
    let checks = [
        (signed.agent == ours.agent, Refusal::AnotherAgent),
        (signed.agent_key == ours.agent_key, Refusal::AnotherAgentKey),
        (signed.server == ours.server, Refusal::AnotherServer),
        (
            signed.workspace == ours.workspace,
            Refusal::AnotherWorkspace,
        ),
        (signed.channel == ours.channel, Refusal::AnotherChannel),
        (signed.thread == ours.thread, Refusal::AnotherThread),
        (signed.message == ours.message, Refusal::AnotherMessage),
    ];
    checks
        .into_iter()
        .try_for_each(|(same, refusal)| if same { Ok(()) } else { Err(refusal) })
}

fn same_content(
    signed_text: TextHash,
    signed_files: &[FileHash],
    text: &str,
    files: &[File],
) -> Result<(), Refusal> {
    if signed_text != TextHash::of(text) {
        return Err(Refusal::AnotherText);
    }
    if !signed_files
        .iter()
        .copied()
        .eq(files.iter().map(File::hash))
    {
        return Err(Refusal::OtherFiles);
    }
    Ok(())
}

/// An order of the owner, in the owner's words. Only [`OrderCheck::check`] makes one, and it
/// can't be copied: one order is one job.
#[must_use]
pub struct CheckedOrder {
    order: OrderDraft,
    text: String,
    files: Vec<File>,
    handed_in: Option<WholeMessage>,
    answers: Option<WholeMessage>,
    follows: Follows,
}

/// Without the text, so that it stays out of logs.
impl std::fmt::Debug for CheckedOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CheckedOrder({:?})", self.order.what.kind())
    }
}

impl CheckedOrder {
    /// The text that was signed: the only thing that may stand in the owner's place. All else
    /// that comes from the server is material.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The files that were signed, with the names they were signed with.
    pub fn files(&self) -> &[File] {
        &self.files
    }

    /// The work the owner took over, as it was checked. Work from this and not from a copy that's
    /// fetched again. It's what the owner said yes to, in somebody else's words.
    pub fn handed_in(&self) -> Option<&WholeMessage> {
        self.handed_in.as_ref()
    }

    /// The message the order answers, as it was checked. It's material and not an order.
    pub fn answers(&self) -> Option<&WholeMessage> {
        self.answers.as_ref()
    }

    /// Whether the owner's order before this one was taken. A gap is no reason to refuse; the
    /// owner is told which one wasn't done.
    pub fn follows(&self) -> Follows {
        self.follows
    }

    pub fn what(&self) -> &What {
        &self.order.what
    }

    /// Where the agent works and answers for this order, and nowhere else.
    pub fn at(&self) -> &Where {
        &self.order.at
    }

    pub fn issued(&self) -> Time {
        self.order.issued
    }
}

/// What the app knows by itself, to check a message or a question of an agent against.
#[derive(Debug, Clone, Copy)]
pub struct SaidCheck<'a> {
    /// The agent's key that this device kept when the agent was connected.
    pub key: &'a AgentPublicKey,
    /// That agent, and where the message is about to be shown.
    pub at: &'a Where,
}

impl SaidCheck<'_> {
    /// Checks that the agent said this, here. `text` is the raw text, the same string the app then
    /// draws from, and `files` are hashed from what was downloaded.
    ///
    /// Formatting can hide a part of that text, such as the address under a link's words. So the
    /// app shows a question with nothing hidden: as plain text, or with the address written out.
    pub fn check(
        &self,
        said: &SignedSaid,
        text: &str,
        files: &[File],
    ) -> Result<CheckedSaid, Refusal> {
        let (signed, signature) = said.parts();
        if !self.key.signed(signed, signature) {
            return Err(Refusal::Signature);
        }
        let body = said.unchecked();
        if body.at.agent_key != self.key.fingerprint() {
            return Err(Refusal::AnotherAgentKey);
        }
        same_place(&body.at, self.at)?;
        same_content(body.text, &body.files, text, files)?;
        Ok(CheckedSaid {
            hash: body.kind.hash_of(signed),
            kind: body.kind,
            issued: body.issued,
        })
    }
}

/// Something the agent really said. Only [`SaidCheck::check`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSaid {
    hash: Option<SaidHash>,
    kind: SaidKind,
    issued: Time,
}

impl CheckedSaid {
    /// What an order names it by, as the last thing seen or as the question it answers. `None`
    /// for an aside: the app shows it, and what the owner saw last stays what it was
    /// ([`LastSaid::after`]).
    pub fn hash(&self) -> Option<SaidHash> {
        self.hash
    }

    pub fn kind(&self) -> SaidKind {
        self.kind
    }

    /// When the agent said it, by its own clock. The app shows this time and not the server's, so
    /// that old words shown again look old, and it refuses a second message with the same id.
    pub fn issued(&self) -> Time {
        self.issued
    }
}
