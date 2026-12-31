//! The checks. Only they make a [`CheckedOrder`] or a [`CheckedSaid`], so nothing unchecked can
//! be taken for either by mistake.

use crate::bytes::Time;
use crate::certificate::{DayCertDraft, SignedDayCert};
use crate::keys::{AgentPublicKey, DevicePublicKey};
use crate::order::{Kind, Number, OrderDraft, SignedOrder, What};
use crate::place::{File, FileHash, SaidHash, TextHash, Where};
use crate::said::{SaidKind, SignedSaid, Yes};
use crate::whole_message::WholeMessage;

/// How far ahead of ours the owner's clock may be: 10 minutes. (Behind, an order is too old
/// after the at most 10 minutes that it's good for.)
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
    #[error("the day's certificate is over")]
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
    #[error("no question is open")]
    NoOpenQuestion,
    #[error("it answers another question")]
    AnotherQuestion,
    #[error("this question needs a new touch on the owner's device")]
    NeedsABigYes,
    #[error("it was used before")]
    UsedBefore,
    #[error("a newer order was already taken")]
    NewerTaken,
    #[error("whether it was used before couldn't be found out")]
    NumbersUnavailable,
}

/// What [`UsedNumbers`] says to an order's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// It's new, and is now kept as used.
    New,
    UsedBefore,
    /// A newer order was taken before, and this store refuses older ones. That holds after the
    /// computer came back from a backup, which forgets numbers.
    NewerTaken,
    /// It couldn't be looked up or kept. The order is refused.
    Unavailable,
}

/// Keeps which numbers were used, over restarts.
pub trait UsedNumbers {
    /// Looks `number` up and keeps it, as one step: of two at the same time only one is
    /// [`Taken::New`], and that only once it's safely kept. It may be forgotten after `expires`,
    /// when the order is too old anyway.
    fn take(&mut self, number: &Number, issued: Time, expires: Time) -> Taken;
}

/// The question the agent waits with. It has the hash from when it signed the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenQuestion {
    pub hash: SaidHash,
    pub needs: Yes,
}

/// What the agent's computer knows by itself, to check an order against.
#[derive(Debug, Clone, Copy)]
pub struct OrderCheck<'a> {
    /// The owner's trusted devices, kept on this computer from when the agent was connected.
    pub devices: &'a [DevicePublicKey],
    /// This agent and its own key, and where the message was delivered.
    pub at: &'a Where,
    /// The last thing this agent said in that place, if anything.
    pub last_said: Option<SaidHash>,
    /// The work handed in that waits for the owner, if the order is to take it over.
    /// All of it as this computer received it, with the contents of files hashed here.
    pub handed_in: Option<&'a WholeMessage>,
    /// The message that the order came as an answer to, if it did, received and hashed in the
    /// same way.
    pub answers: Option<&'a WholeMessage>,
    pub question: Option<OpenQuestion>,
    pub now: Time,
}

impl OrderCheck<'_> {
    /// Checks everything an order says, the signatures first and the number last: an order
    /// refused for another reason doesn't use up its number. `text` and `files` are what came
    /// with the order; what's in the files is hashed on this computer, never by the server.
    pub fn check(
        &self,
        order: &SignedOrder,
        certificate: &SignedDayCert,
        text: &str,
        files: &[File],
        used: &mut impl UsedNumbers,
    ) -> Result<CheckedOrder, Refusal> {
        let certificate = certificate.check_signature(self.devices)?;
        self.check_certificate_time(certificate)?;

        let body = order.unchecked();
        if body.day_key != certificate.day_key.id() {
            return Err(Refusal::AnotherDayKey);
        }
        let (signed, signature) = order.parts();
        if !certificate.day_key.signed(signed, signature) {
            return Err(Refusal::Signature);
        }

        // From here on the owner's day key vouches for what the order says.
        let order = &body.draft;
        if order.issued < certificate.issued || order.issued >= certificate.expires {
            return Err(Refusal::OutsideCertificate);
        }
        let kind = order.what.kind();
        if !certificate.kinds.contains(kind) {
            return Err(Refusal::KindNotAllowed(kind));
        }
        same_place(&order.at, self.at)?;
        if order.issued > self.now.plus(CLOCK_SKEW_SECONDS) {
            return Err(Refusal::FromTheFuture);
        }
        if self.now >= order.expires {
            return Err(Refusal::TooOld);
        }
        same_content(order.text, &order.files, text, files)?;
        self.check_answers(order)?;
        if order.seen != self.last_said {
            return Err(Refusal::SawSomethingElse);
        }
        self.check_what(&order.what)?;
        match used.take(&order.number, order.issued, order.expires) {
            Taken::New => Ok(CheckedOrder {
                order: order.clone(),
                text: text.to_owned(),
                files: files.to_vec(),
            }),
            Taken::UsedBefore => Err(Refusal::UsedBefore),
            Taken::NewerTaken => Err(Refusal::NewerTaken),
            Taken::Unavailable => Err(Refusal::NumbersUnavailable),
        }
    }

    fn check_certificate_time(&self, certificate: &DayCertDraft) -> Result<(), Refusal> {
        if certificate.issued > self.now.plus(CLOCK_SKEW_SECONDS) {
            return Err(Refusal::CertificateNotYet);
        }
        if self.now >= certificate.expires {
            return Err(Refusal::CertificateOver);
        }
        Ok(())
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

    fn check_what(&self, what: &What) -> Result<(), Refusal> {
        match what {
            What::Order | What::Steer => Ok(()),
            What::TakeOver { original } => {
                let ours = self
                    .handed_in
                    .and_then(|handed_in| handed_in.hash_as_handed_in().ok());
                if ours == Some(*original) {
                    Ok(())
                } else {
                    Err(Refusal::AnotherOriginal)
                }
            }
            What::YesSmall { question } => match self.question {
                None => Err(Refusal::NoOpenQuestion),
                Some(open) if open.hash != *question => Err(Refusal::AnotherQuestion),
                Some(OpenQuestion {
                    needs: Yes::Big, ..
                }) => Err(Refusal::NeedsABigYes),
                Some(OpenQuestion {
                    needs: Yes::Small, ..
                }) => Ok(()),
            },
        }
    }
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

    pub fn what(&self) -> &What {
        &self.order.what
    }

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
    /// Checks that the agent said this, here. `text` is the text as it is drawn, not a hash or
    /// a copy that the server gives beside it.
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
            hash: SaidHash::of(signed),
            kind: body.kind,
            issued: body.issued,
        })
    }
}

/// Something the agent really said. Only [`SaidCheck::check`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSaid {
    hash: SaidHash,
    kind: SaidKind,
    issued: Time,
}

impl CheckedSaid {
    /// What an order names it by, as the last thing seen or as the question it answers.
    pub fn hash(&self) -> SaidHash {
        self.hash
    }

    pub fn kind(&self) -> SaidKind {
        self.kind
    }

    /// When the agent said it, by its own clock.
    pub fn issued(&self) -> Time {
        self.issued
    }
}
