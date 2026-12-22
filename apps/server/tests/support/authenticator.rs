//! A passkey in software, for tests: makes and uses one the way a browser and its
//! authenticator do together, without either. Its knobs are what an attacker could turn.
#![allow(dead_code)]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::rand::{SecureRandom as _, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const PRESENT: u8 = 0x01;
const VERIFIED: u8 = 0x04;
const HAS_KEY: u8 = 0x40;

pub struct SoftPasskey {
    pair: EcdsaKeyPair,
    id: Vec<u8>,
    pub handle: Vec<u8>,
    /// The page the browser says it was on.
    pub origin: String,
    /// The domain it signs for.
    pub domain: String,
    /// Whether the person was checked (finger, face or PIN), not only there.
    pub verified: bool,
    /// Counts up at each use; 0 for one that doesn't count.
    pub counter: u32,
    /// The browser says the page was in a frame of another site's.
    pub framed: bool,
}

fn bytes(v: &Value) -> Vec<u8> {
    B64.decode(v.as_str().unwrap()).unwrap()
}

fn cbor_bytes(b: &[u8]) -> Vec<u8> {
    let len = u16::try_from(b.len()).unwrap().to_be_bytes();
    [&[0x59], &len[..], b].concat()
}

impl SoftPasskey {
    /// A new one for the page at `origin` that asked with `options`, and what it answers.
    pub fn create(options: &Value, origin: &str) -> (SoftPasskey, Value) {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng).unwrap();
        let mut id = vec![0u8; 32];
        rng.fill(&mut id).unwrap();
        let mut key = SoftPasskey {
            pair,
            id,
            handle: bytes(&options["user"]["id"]),
            origin: origin.to_owned(),
            domain: options["rp"]["id"].as_str().unwrap().to_owned(),
            verified: true,
            counter: 0,
            framed: false,
        };
        let answer = key.register(options);
        (key, answer)
    }

    /// The answer to a page that asks for a new passkey, with this one.
    pub fn register(&mut self, options: &Value) -> Value {
        let public = self.pair.public_key().as_ref();
        let (x, y) = public[1..].split_at(32);
        // COSE: an ES256 key on P-256.
        let cose = [
            &[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32],
            x,
            &[0x22, 0x58, 32],
            y,
        ];
        let id_len = u16::try_from(self.id.len()).unwrap().to_be_bytes();
        let data = [
            self.data(HAS_KEY),
            vec![0; 16],
            id_len.to_vec(),
            self.id.clone(),
            cose.concat(),
        ]
        .concat();
        // {"fmt": "none", "attStmt": {}, "authData": data}
        let object = [
            b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData".to_vec(),
            cbor_bytes(&data),
        ]
        .concat();
        let client = self.client_data("webauthn.create", options);
        self.answer(json!({
            "clientDataJSON": B64.encode(client),
            "attestationObject": B64.encode(object),
        }))
    }

    /// The answer to a page that asks someone to sign in.
    pub fn sign_in(&mut self, options: &Value) -> Value {
        if self.counter > 0 {
            self.counter += 1;
        }
        let data = self.data(0);
        let client = self.client_data("webauthn.get", options);
        let signed = [data.clone(), Sha256::digest(&client).to_vec()].concat();
        let signature = self.pair.sign(&SystemRandom::new(), &signed).unwrap();
        self.answer(json!({
            "clientDataJSON": B64.encode(client),
            "authenticatorData": B64.encode(data),
            "signature": B64.encode(signature.as_ref()),
            "userHandle": B64.encode(&self.handle),
        }))
    }

    fn answer(&self, response: Value) -> Value {
        json!({
            "id": B64.encode(&self.id),
            "rawId": B64.encode(&self.id),
            "type": "public-key",
            "response": response,
            "extensions": {},
        })
    }

    fn data(&self, more: u8) -> Vec<u8> {
        let verified = if self.verified { VERIFIED } else { 0 };
        [
            Sha256::digest(self.domain.as_bytes()).to_vec(),
            vec![PRESENT | verified | more],
            self.counter.to_be_bytes().to_vec(),
        ]
        .concat()
    }

    fn client_data(&self, kind: &str, options: &Value) -> Vec<u8> {
        json!({
            "type": kind,
            "challenge": options["challenge"],
            "origin": self.origin,
            "crossOrigin": self.framed,
        })
        .to_string()
        .into_bytes()
    }
}
