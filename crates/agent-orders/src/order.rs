//! The order: what the owner wrote to one agent, in one place, signed by the day's key.

use crate::bytes::{Domain, Malformed, Reader, Time, Writer, check_stretch, signed_bytes};
use crate::keys::{DayKey, DayKeyId};
use crate::place::{AnsweredHash, FileHash, HandedInHash, SaidHash, TextHash, Where};

/// The longest an order is good for: 10 minutes. One that comes later, because the agent's
/// computer slept, isn't run; the owner is asked whether to send it again.
pub const MAX_ORDER_SECONDS: u64 = 10 * 60;

const DOMAIN: Domain = Domain {
    name: b"yapp/agent-order/",
    version: b"1\0",
};

/// Everything an owner can sign for an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    /// New work.
    Order = 1,
    /// A word to work that's going on.
    Steer = 2,
    /// Work that somebody else handed in, made the owner's own.
    TakeOver = 3,
    /// Yes to a question that the day's key is enough for.
    YesSmall = 4,
    /// Yes to something that can't be taken back. Only the device's own key signs it, and
    /// the owner proves anew that it's them. What it holds is still to come, as for the two below.
    YesBig = 0x81,
    /// What the agent may do.
    Policy = 0x82,
    /// Another device to trust.
    DeviceAdd = 0x83,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Order,
        Kind::Steer,
        Kind::TakeOver,
        Kind::YesSmall,
        Kind::YesBig,
        Kind::Policy,
        Kind::DeviceAdd,
    ];

    /// May the day's key sign it? The others need the device's own key,
    /// whatever a certificate says.
    pub const fn is_for_a_day_key(self) -> bool {
        match self {
            Kind::Order | Kind::Steer | Kind::TakeOver | Kind::YesSmall => true,
            Kind::YesBig | Kind::Policy | Kind::DeviceAdd => false,
        }
    }

    pub(crate) const fn code(self) -> u8 {
        self as u8
    }

    /// The kind with this code, if a day key may sign it.
    pub(crate) fn read(from: &mut Reader<'_>) -> Result<Kind, Malformed> {
        let code = from.byte()?;
        let kind = Kind::ALL.into_iter().find(|kind| kind.code() == code);
        match kind {
            None => Err(Malformed::UnknownKind),
            Some(kind) if !kind.is_for_a_day_key() => Err(Malformed::NotForADayKey(kind)),
            Some(kind) => Ok(kind),
        }
    }
}

/// What the owner asks, with what that kind has to name. There is none here for the kinds that
/// a day key can't sign, so an order with one can't be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Order,
    Steer,
    /// `original` is the hash of all that was handed in, as the owner saw it
    /// ([`crate::WholeMessage`]).
    TakeOver {
        original: HandedInHash,
    },
    /// `question` is the hash of the agent's question, as the owner's app drew and checked it.
    YesSmall {
        question: SaidHash,
    },
}

impl What {
    pub const fn kind(&self) -> Kind {
        match self {
            What::Order => Kind::Order,
            What::Steer => Kind::Steer,
            What::TakeOver { .. } => Kind::TakeOver,
            What::YesSmall { .. } => Kind::YesSmall,
        }
    }
}

/// 128 random bits that make an order work once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Number([u8; 16]);

impl Number {
    /// From 16 bytes of the system's secure randomness, new for each order.
    pub const fn from_random(random: [u8; 16]) -> Number {
        Number(random)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// An order before it's signed. Only what the owner typed or picked on this device and saw
/// goes in here, at the press of Send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderDraft {
    pub at: Where,
    pub text: TextHash,
    /// Of each [`crate::File`], in the order they're shown in.
    pub files: Vec<FileHash>,
    /// The last thing the agent said that was on the owner's screen, from a check, or `None`
    /// when there was nothing. "Yes, do that" gets its meaning from it.
    pub seen: Option<SaidHash>,
    /// The message this one answers, all of it as the owner saw it, or `None` when it answers
    /// none. It's covered so that "do this" can't be moved to other words. They stay material.
    pub answers: Option<AnsweredHash>,
    pub issued: Time,
    /// At most [`MAX_ORDER_SECONDS`] after `issued`.
    pub expires: Time,
    pub number: Number,
    /// The number of the last order this device sent to this agent, wherever that was and
    /// whatever came of it, or `None` for the first. It tells the owner when one wasn't done.
    pub previous: Option<Number>,
    pub what: What,
}

impl OrderDraft {
    /// Signs it. Refused if the agent's computer couldn't take it: too many files, or good for
    /// too long.
    pub fn sign(&self, key: &DayKey) -> Result<SignedOrder, Malformed> {
        let signed = self.write(key.public().id())?;
        let signature = key.sign(&signed);
        SignedOrder::put_together(signed, &signature)
    }

    fn write(&self, day_key: DayKeyId) -> Result<Vec<u8>, Malformed> {
        let mut to = Writer::new(&DOMAIN);
        self.at.write(&mut to);
        to.raw(self.text.as_bytes());
        to.list(self.files.iter().map(|file| file.as_bytes().as_slice()))?;
        to.optional(self.seen.as_ref().map(|hash| hash.as_bytes().as_slice()));
        let answers = self.answers.as_ref();
        to.optional(answers.map(|hash| hash.as_bytes().as_slice()));
        to.time(self.issued);
        to.time(self.expires);
        to.raw(self.number.as_bytes());
        let previous = self.previous.as_ref();
        to.optional(previous.map(|number| number.as_bytes().as_slice()));
        to.byte(self.what.kind().code());
        match &self.what {
            What::Order | What::Steer => {}
            What::TakeOver { original } => to.raw(original.as_bytes()),
            What::YesSmall { question } => to.raw(question.as_bytes()),
        }
        to.raw(day_key.as_bytes());
        Ok(to.done())
    }
}

/// What was read from an order's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrderBody {
    pub draft: OrderDraft,
    pub day_key: DayKeyId,
}

fn read(signed: &[u8]) -> Result<OrderBody, Malformed> {
    let mut from = Reader::new(signed, &DOMAIN)?;
    let at = Where::read(&mut from)?;
    let text = TextHash::from_bytes(from.raw()?);
    let files = from.files(FileHash::from_bytes)?;
    let seen = from.optional(|from| from.raw().map(SaidHash::from_bytes))?;
    let answers = from.optional(|from| from.raw().map(AnsweredHash::from_bytes))?;
    let (issued, expires) = (from.time()?, from.time()?);
    let number = Number(from.raw()?);
    let previous = from.optional(|from| from.raw().map(Number))?;
    let what = match Kind::read(&mut from)? {
        Kind::Order => What::Order,
        Kind::Steer => What::Steer,
        Kind::TakeOver => What::TakeOver {
            original: HandedInHash::from_bytes(from.raw()?),
        },
        Kind::YesSmall => What::YesSmall {
            question: SaidHash::from_bytes(from.raw()?),
        },
        // `Kind::read` refused these already.
        kind @ (Kind::YesBig | Kind::Policy | Kind::DeviceAdd) => {
            return Err(Malformed::NotForADayKey(kind));
        }
    };
    let day_key = DayKeyId::from_bytes(from.raw()?);
    from.end()?;
    check_stretch(issued, expires, MAX_ORDER_SECONDS)?;
    if number.0 == [0; 16] || previous == Some(Number([0; 16])) {
        return Err(Malformed::EmptyNumber);
    }
    let draft = OrderDraft {
        at,
        text,
        files,
        seen,
        answers,
        issued,
        expires,
        number,
        previous,
        what,
    };
    Ok(OrderBody { draft, day_key })
}

signed_bytes!(
    /// An order with its signature, as it travels. Nothing in it can be used before an
    /// [`crate::OrderCheck`] made a [`crate::CheckedOrder`] of it.
    SignedOrder,
    OrderBody,
    read
);

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::bytes::SIGNATURE_BYTES;

    /// The signed bytes of an example, without the signature.
    fn example(name: &str) -> Vec<u8> {
        let mut bytes = crate::examples::bytes(name);
        bytes.truncate(bytes.len() - SIGNATURE_BYTES);
        bytes
    }

    #[test]
    fn every_example_is_written_as_it_was_read() {
        for name in [
            "order",
            "order_with_nothing_seen",
            "take_over",
            "yes_small",
            "answer",
        ] {
            let bytes = example(name);
            let body = read(&bytes).unwrap();
            assert_eq!(body.draft.write(body.day_key).unwrap(), bytes, "{name}");
        }
    }

    proptest! {
        /// If changed bytes still read as an order, they're the only spelling of it.
        #[test]
        fn an_order_has_one_spelling(
            name in prop::sample::select(vec!["order", "order_with_nothing_seen", "take_over", "answer", "next_order"]),
            changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
        ) {
            let mut bytes = example(name);
            for (at, byte) in changes {
                let at = at.index(bytes.len());
                bytes[at] = byte;
            }
            if let Ok(body) = read(&bytes) {
                prop_assert_eq!(body.draft.write(body.day_key).unwrap(), bytes);
            }
        }
    }
}
