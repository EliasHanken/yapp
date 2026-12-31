//! The day's certificate: once the owner proved that it's them, the key in the device's chip lets
//! the day's key sign for some hours.

use crate::bytes::{Domain, Malformed, Reader, Time, Writer, check_stretch, signed_bytes};
use crate::check::Refusal;
use crate::keys::{DayPublicKey, DeviceKeyFingerprint, DevicePublicKey, DeviceSignature};
use crate::order::Kind;
use crate::place::sha256;

/// The longest a day key is good for: 12 hours.
pub const MAX_CERTIFICATE_SECONDS: u64 = 12 * 60 * 60;

const DOMAIN: Domain = Domain {
    name: b"yapp/agent-daykey/",
    version: b"1\0",
};

/// The kinds a day key may sign, at least one, each named once and in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayKinds(Vec<Kind>);

impl DayKinds {
    /// Refused when it's none, or one that only the device's own key may sign.
    pub fn new(kinds: &[Kind]) -> Result<DayKinds, Malformed> {
        if let Some(kind) = kinds.iter().find(|kind| !kind.is_for_a_day_key()) {
            return Err(Malformed::NotForADayKey(*kind));
        }
        if kinds.is_empty() {
            return Err(Malformed::NoKinds);
        }
        let mut kinds = kinds.to_vec();
        kinds.sort_unstable();
        kinds.dedup();
        Ok(DayKinds(kinds))
    }

    pub fn contains(&self, kind: Kind) -> bool {
        self.0.contains(&kind)
    }

    fn read(from: &mut Reader<'_>) -> Result<DayKinds, Malformed> {
        let count = from.byte()?;
        let kinds = (0..count)
            .map(|_| Kind::read(from))
            .collect::<Result<Vec<_>, _>>()?;
        if kinds.is_empty() {
            return Err(Malformed::NoKinds);
        }
        if !kinds.is_sorted_by(|a, b| a < b) {
            return Err(Malformed::KindsOutOfOrder);
        }
        Ok(DayKinds(kinds))
    }
}

/// A certificate before the chip signed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayCertDraft {
    /// Has only this one certificate. For the next one, make a new key.
    pub day_key: DayPublicKey,
    /// The device whose chip signs.
    pub device: DeviceKeyFingerprint,
    pub issued: Time,
    /// At most [`MAX_CERTIFICATE_SECONDS`] after `issued`.
    pub expires: Time,
    pub kinds: DayKinds,
}

impl DayCertDraft {
    /// The bytes for the chip to sign. Refused if it would be good for too long.
    pub fn to_sign(&self) -> Result<DayCertToSign, Malformed> {
        let mut to = Writer::new(&DOMAIN);
        to.raw(self.day_key.as_bytes());
        to.raw(self.device.as_bytes());
        to.time(self.issued);
        to.time(self.expires);
        to.byte(u8::try_from(self.kinds.0.len()).expect("there are only four kinds"));
        self.kinds.0.iter().for_each(|kind| to.byte(kind.code()));
        let signed = to.done();
        read(&signed)?;
        Ok(DayCertToSign(signed))
    }
}

/// What the chip has to sign: ECDSA on P-256 with SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayCertToSign(Vec<u8>);

impl DayCertToSign {
    /// For a signer that takes the message and hashes it itself (CryptoKit's `signature(for:)`,
    /// `ecdsaSignatureMessageX962SHA256`).
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// For a signer that takes the hash (Windows's `NCryptSignHash`).
    pub fn sha256(&self) -> [u8; 32] {
        sha256(&self.0)
    }

    /// Puts the chip's signature to it. Refused if it isn't by `device` over these bytes, so a
    /// mistake shows on the owner's own device and not at the agent's.
    pub fn signed(
        self,
        signature: &DeviceSignature,
        device: &DevicePublicKey,
    ) -> Result<SignedDayCert, Refusal> {
        let certificate = SignedDayCert::put_together(self.0, signature.as_bytes())
            .expect("these bytes were read when they were made");
        certificate.check_signature(std::slice::from_ref(device))?;
        Ok(certificate)
    }
}

fn read(signed: &[u8]) -> Result<DayCertDraft, Malformed> {
    let mut from = Reader::new(signed, &DOMAIN)?;
    let certificate = DayCertDraft {
        day_key: DayPublicKey::from_bytes(from.raw()?),
        device: DeviceKeyFingerprint::from_bytes(from.raw()?),
        issued: from.time()?,
        expires: from.time()?,
        kinds: DayKinds::read(&mut from)?,
    };
    from.end()?;
    check_stretch(
        certificate.issued,
        certificate.expires,
        MAX_CERTIFICATE_SECONDS,
    )?;
    Ok(certificate)
}

signed_bytes!(
    /// A day's certificate with the chip's signature, as it travels with each order.
    SignedDayCert,
    DayCertDraft,
    read
);

impl SignedDayCert {
    /// What it says, if one of `devices` signed it.
    pub(crate) fn check_signature(
        &self,
        devices: &[DevicePublicKey],
    ) -> Result<&DayCertDraft, Refusal> {
        let said = self.unchecked();
        let device = devices
            .iter()
            .find(|device| device.fingerprint() == said.device)
            .ok_or(Refusal::UnknownDevice)?;
        let (signed, signature) = self.parts();
        if !device.signed(signed, signature) {
            return Err(Refusal::CertificateSignature);
        }
        Ok(said)
    }
}
