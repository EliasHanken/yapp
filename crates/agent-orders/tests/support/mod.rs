//! What the tests share: the keys and the place of `examples.txt`, an order that is accepted,
//! and signing bytes that this crate itself would never sign.

// Each test program uses its own part of this.
#![allow(dead_code)]

use std::collections::HashSet;

use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use ring::signature::Ed25519KeyPair;
use uuid::Uuid;
use yapp_agent_orders::*;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId, WorkspaceId};

pub const TEXT: &str = "Fix the login page, please. Ærlig talt: 5 €";
pub const QUESTION: &str = "Shall I run the tests too?";
pub const ISSUED: u64 = 1_800_000_120;
pub const CERTIFICATE_ISSUED: u64 = 1_800_000_000;

pub fn example(name: &str) -> Vec<u8> {
    let hex = include_str!("../examples.txt")
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = "))
        .expect("an example with this name");
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
        .collect()
}

pub fn example_of<const N: usize>(name: &str) -> [u8; N] {
    example(name).try_into().expect("an example of this length")
}

pub fn time(seconds: u64) -> Time {
    Time::from_unix_seconds(seconds)
}

pub fn id(byte: u8) -> Uuid {
    Uuid::from_bytes([byte; 16])
}

pub fn day_key() -> DayKey {
    DayKey::from_random(&example_of("day_secret"))
}

pub fn agent_key() -> AgentKey {
    AgentKey::from_random(&example_of("agent_secret"))
}

pub fn device() -> DevicePublicKey {
    DevicePublicKey::from_x963(&example("device_public")).unwrap()
}

/// As a chip does: signs `bytes` with the device's key.
pub fn chip_signs(bytes: &[u8]) -> DeviceSignature {
    let key = SigningKey::from_slice(&example("device_secret")).unwrap();
    let signature: Signature = key.sign(bytes);
    DeviceSignature::from_raw(signature.to_bytes().as_slice()).unwrap()
}

/// `signed` with a true signature of the example key `secret`, whatever `signed` says.
pub fn signed_anyway(signed: &[u8], secret: &str) -> Vec<u8> {
    let key = Ed25519KeyPair::from_seed_unchecked(&example(secret)).unwrap();
    [signed, key.sign(signed).as_ref()].concat()
}

/// The part of an example that was signed.
pub fn without_signature(whole: &[u8]) -> &[u8] {
    &whole[..whole.len() - 64]
}

pub fn place() -> Where {
    Where {
        agent: UserId::from_uuid(id(0x11)),
        agent_key: agent_key().public().fingerprint(),
        server: ServerFingerprint::of_address("https://chat.example.org"),
        workspace: WorkspaceId::from_uuid(id(0x22)),
        channel: ChannelId::from_uuid(id(0x33)),
        thread: Some(MessageId::from_uuid(id(0x44))),
        message: ClientMessageId::from_uuid(id(0x66)),
    }
}

pub fn question_place() -> Where {
    Where {
        message: ClientMessageId::from_uuid(id(0x55)),
        ..place()
    }
}

pub fn question_draft() -> SaidDraft {
    SaidDraft {
        at: question_place(),
        kind: SaidKind::Question(Yes::Small),
        text: TextHash::of(QUESTION),
        files: vec![],
        issued: time(1_800_000_060),
    }
}

pub fn question_hash() -> SaidHash {
    SaidHash::from_bytes(example_of("question_hash"))
}

pub fn file(name: &str, contents: &str) -> File {
    File::new(name, ContentHash::of(contents.as_bytes())).unwrap()
}

pub fn files() -> Vec<File> {
    vec![
        file("plan.md", "first file"),
        file("login page.png", "second file"),
    ]
}

pub fn hashes(files: &[File]) -> Vec<FileHash> {
    files.iter().map(File::hash).collect()
}

/// What the example `take_over` takes over.
pub fn handed_in() -> WholeMessage {
    WholeMessage {
        message: MessageId::from_uuid(id(0x77)),
        author: UserId::from_uuid(id(0x88)),
        text: "Could it be blue?".to_owned(),
        files: files(),
    }
}

/// What the example `answer` answers.
pub fn answered() -> WholeMessage {
    WholeMessage {
        message: MessageId::from_uuid(id(0x99)),
        author: UserId::from_uuid(id(0xaa)),
        text: "The button is too small.".to_owned(),
        files: vec![file("button.png", "a picture")],
    }
}

/// The example `order` before it's signed.
pub fn draft() -> OrderDraft {
    OrderDraft {
        at: place(),
        text: TextHash::of(TEXT),
        files: hashes(&files()),
        seen: Some(question_hash()),
        answers: None,
        issued: time(ISSUED),
        expires: time(ISSUED + 600),
        number: Number::from_random(std::array::from_fn(|i| 0xa0 + i as u8)),
        what: What::Order,
    }
}

pub fn certificate_draft() -> DayCertDraft {
    DayCertDraft {
        day_key: day_key().public(),
        device: device().fingerprint(),
        issued: time(CERTIFICATE_ISSUED),
        expires: time(CERTIFICATE_ISSUED + 12 * 60 * 60),
        kinds: DayKinds::new(&[Kind::Order, Kind::Steer, Kind::TakeOver, Kind::YesSmall]).unwrap(),
    }
}

pub fn certify(draft: &DayCertDraft) -> SignedDayCert {
    let to_sign = draft.to_sign().unwrap();
    let signature = chip_signs(to_sign.bytes());
    to_sign.signed(&signature, &device()).unwrap()
}

/// Numbers in memory only, for tests.
#[derive(Default)]
pub struct Numbers(pub HashSet<[u8; 16]>);

impl UsedNumbers for Numbers {
    fn take(&mut self, number: &Number, _: Time, _: Time) -> Taken {
        if self.0.insert(*number.as_bytes()) {
            Taken::New
        } else {
            Taken::UsedBefore
        }
    }
}

/// A store that always says the same.
pub struct Says(pub Taken);

impl UsedNumbers for Says {
    fn take(&mut self, _: &Number, _: Time, _: Time) -> Taken {
        self.0
    }
}

/// The agent's computer and what came with an order. As it is, it takes the order of [`draft`];
/// a test changes one thing.
pub struct Desk {
    pub devices: Vec<DevicePublicKey>,
    pub at: Where,
    pub last_said: Option<SaidHash>,
    pub handed_in: Option<WholeMessage>,
    pub answers: Option<WholeMessage>,
    pub question: Option<OpenQuestion>,
    pub now: u64,
    pub certificate: SignedDayCert,
    pub text: String,
    pub files: Vec<File>,
}

impl Default for Desk {
    fn default() -> Desk {
        Desk {
            devices: vec![device()],
            at: place(),
            last_said: Some(question_hash()),
            handed_in: None,
            answers: None,
            question: None,
            now: ISSUED + 5,
            certificate: certify(&certificate_draft()),
            text: TEXT.to_owned(),
            files: files(),
        }
    }
}

impl Desk {
    pub fn take(
        &self,
        order: &SignedOrder,
        used: &mut impl UsedNumbers,
    ) -> Result<CheckedOrder, Refusal> {
        let check = OrderCheck {
            devices: &self.devices,
            at: &self.at,
            last_said: self.last_said,
            handed_in: self.handed_in.as_ref(),
            answers: self.answers.as_ref(),
            question: self.question,
            now: time(self.now),
        };
        check.check(order, &self.certificate, &self.text, &self.files, used)
    }

    /// Why it refuses `draft`, signed by the day's key.
    pub fn refuses(&self, draft: &OrderDraft) -> Refusal {
        let order = draft.sign(&day_key()).unwrap();
        self.take(&order, &mut Numbers::default()).unwrap_err()
    }

    pub fn takes(&self, draft: &OrderDraft) -> CheckedOrder {
        let order = draft.sign(&day_key()).unwrap();
        self.take(&order, &mut Numbers::default()).unwrap()
    }
}
