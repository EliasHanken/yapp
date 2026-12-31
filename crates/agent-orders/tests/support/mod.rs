//! What the tests share: the keys and the place of `examples.txt`, an order that is accepted,
//! and signing bytes that this crate itself would never sign.

// Each test program uses its own part of this.
#![allow(dead_code)]

use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use ring::signature::Ed25519KeyPair;
use uuid::Uuid;
use yapp_agent_orders::*;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId, WorkspaceId};

pub const TEXT: &str = "Fix the login page, please. Ærlig talt: 5 €";
pub const QUESTION: &str = "Shall I run the tests too?";
pub const ASIDE: &str = "Only the owner can give me orders.";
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
    DayKey::from_random(&example_of("day_secret")).unwrap()
}

pub fn agent_key() -> AgentKey {
    AgentKey::from_random(&example_of("agent_secret")).unwrap()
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
        server: ServerFingerprint::of_address("https://chat.example.org").unwrap(),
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

/// What the agent says to another member after its question.
pub fn aside_draft() -> SaidDraft {
    let mut aside = SaidDraft {
        kind: SaidKind::Aside,
        text: TextHash::of(ASIDE),
        issued: time(1_800_000_090),
        ..question_draft()
    };
    aside.at.message = ClientMessageId::from_uuid(id(0xbb));
    aside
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
        previous: None,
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

/// Another day's key of the example device, made from `byte`, with its certificate.
pub fn another_day(byte: u8, issued: u64, expires: u64) -> (DayKey, SignedDayCert) {
    let key = DayKey::from_random(&[byte; 32]).unwrap();
    let certificate = certify(&DayCertDraft {
        day_key: key.public(),
        issued: time(issued),
        expires: time(expires),
        ..certificate_draft()
    });
    (key, certificate)
}

/// A second trusted device, with its own chip and day key.
pub fn second_device() -> (DevicePublicKey, DayKey, SignedDayCert) {
    let chip = SigningKey::from_slice(&[5; 32]).unwrap();
    let public = chip.verifying_key().to_sec1_point(false);
    let public = DevicePublicKey::from_x963(public.as_bytes()).unwrap();
    let day_key = DayKey::from_random(&[6; 32]).unwrap();
    let to_sign = DayCertDraft {
        day_key: day_key.public(),
        device: public.fingerprint(),
        ..certificate_draft()
    }
    .to_sign()
    .unwrap();
    let signature: Signature = chip.sign(to_sign.bytes());
    let signature = DeviceSignature::from_raw(signature.to_bytes().as_slice()).unwrap();
    let certificate = to_sign.signed(&signature, &public).unwrap();
    (public, day_key, certificate)
}

/// A computer's two places for what it remembers, in memory only. It follows the rules of
/// [`OrderMemory`]: it reads both, saves both, and gives nothing back before.
pub struct Disk {
    pub first: Option<Vec<u8>>,
    pub second: Option<Vec<u8>>,
    pub full: bool,
    /// The computer stops when only the first place is saved.
    pub stops: bool,
}

impl Disk {
    /// Of an agent that was connected at `now`.
    pub fn connected(now: u64) -> Disk {
        let kept = Kept::when_connecting(time(now)).to_bytes();
        Disk {
            first: Some(kept.clone()),
            second: Some(kept),
            full: false,
            stops: false,
        }
    }

    pub fn place(&mut self, index: usize) -> &mut Option<Vec<u8>> {
        [&mut self.first, &mut self.second]
            .into_iter()
            .nth(index)
            .unwrap()
    }

    /// Joins the two places with `how`, and saves that in both.
    pub fn join(
        &mut self,
        how: impl Fn(Option<&[u8]>, Option<&[u8]>) -> Result<Kept, MemoryError>,
    ) -> Result<(), MemoryError> {
        let kept = how(self.first.as_deref(), self.second.as_deref())?.to_bytes();
        self.first = Some(kept.clone());
        self.second = Some(kept);
        Ok(())
    }
}

impl Default for Disk {
    /// Connected well before all of the tests' orders.
    fn default() -> Disk {
        Disk::connected(CERTIFICATE_ISSUED - 86_400)
    }
}

impl OrderMemory for Disk {
    fn change<R>(&mut self, change: impl FnOnce(&mut Kept) -> R) -> Result<R, MemoryError> {
        let mut kept = Kept::from_both_places(self.first.as_deref(), self.second.as_deref())?;
        let said = change(&mut kept);
        if self.full {
            return Err(MemoryError::Unavailable);
        }
        self.first = Some(kept.to_bytes());
        if self.stops {
            return Err(MemoryError::Unavailable);
        }
        self.second = Some(kept.to_bytes());
        Ok(said)
    }
}

/// The agent's computer and what came with an order. As it is, it takes the order of [`draft`];
/// a test changes one thing.
#[derive(Clone)]
pub struct Desk {
    pub devices: Vec<DevicePublicKey>,
    pub at: Where,
    pub last_said: LastSaid,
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
            last_said: LastSaid::Said(question_hash()),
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
        memory: &mut impl OrderMemory,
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
        check.check(order, &self.certificate, &self.text, &self.files, memory)
    }

    /// Why it refuses `draft`, signed by the day's key.
    pub fn refuses(&self, draft: &OrderDraft) -> Refusal {
        let order = draft.sign(&day_key()).unwrap();
        self.take(&order, &mut Disk::default()).unwrap_err()
    }

    pub fn takes(&self, draft: &OrderDraft) -> CheckedOrder {
        let order = draft.sign(&day_key()).unwrap();
        self.take(&order, &mut Disk::default()).unwrap()
    }
}
