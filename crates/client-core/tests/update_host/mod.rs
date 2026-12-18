//! A one-host HTTPS server for the updater's tests: `localhost`, a fresh test CA, each
//! request's head and each connection's kind of TLS handshake recorded. No network.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

/// What the test server answers per path.
pub type Routes = BTreeMap<String, Reply>;

/// What it answers per path, request after request; the last answer repeats.
pub type Script = BTreeMap<String, Vec<Reply>>;

/// One answer: a status, a body, and the length it claims (more than the body: the
/// connection drops partway; `None`: no `content-length`, the body ends when the
/// connection closes).
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub claims: Option<usize>,
    /// After the body, stay connected and say nothing (a stalled transfer).
    pub stall: bool,
}

impl Reply {
    pub fn ok(body: impl Into<Vec<u8>>) -> Reply {
        let body = body.into();
        Reply {
            status: 200,
            claims: Some(body.len()),
            body,
            stall: false,
        }
    }

    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            body: Vec::new(),
            claims: Some(0),
            stall: false,
        }
    }

    /// `body`, said to be `claims` bytes long, then the connection closes.
    pub fn cut(body: impl Into<Vec<u8>>, claims: usize) -> Reply {
        Reply {
            status: 200,
            body: body.into(),
            claims: Some(claims),
            stall: false,
        }
    }

    /// `body`, said to be `claims` bytes long, then silence with the connection open.
    pub fn stalled(body: impl Into<Vec<u8>>, claims: usize) -> Reply {
        Reply {
            stall: true,
            ..Reply::cut(body, claims)
        }
    }

    /// `body` with no length said up front: it ends when the connection closes.
    pub fn until_close(body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status: 200,
            body: body.into(),
            claims: None,
            stall: false,
        }
    }
}

/// A one-host HTTPS server for `localhost` with a fresh test CA, recording each
/// request's head as it came. With `silent`, it accepts and never answers.
pub struct Host {
    pub addr: SocketAddr,
    pub ca: Vec<u8>,
    pub requests: Arc<Mutex<Vec<String>>>,
    /// Full or resumed, per connection, in the order requests came.
    pub handshakes: Arc<Mutex<Vec<rustls::HandshakeKind>>>,
    /// What it answers; may change while it runs (a reply naming the host's own port).
    pub script: Arc<Mutex<Script>>,
}

pub fn host(routes: Routes, silent: bool) -> Host {
    let script = routes
        .into_iter()
        .map(|(path, r)| (path, vec![r]))
        .collect();
    host_script(script, silent)
}

/// A host answering per [`Script`].
pub fn host_script(script: Script, silent: bool) -> Host {
    let script = Arc::new(Mutex::new(script));
    let served = Arc::clone(&script);
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "YAPP update test CA");
    let ca = ca_params.self_signed(&ca_key).unwrap().der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "localhost");
    let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap(),
            )
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let handshakes = Arc::new(Mutex::new(Vec::new()));
    let kinds = Arc::clone(&handshakes);
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(tcp) = tcp else { return };
            let (config, seen, kinds, script) = (
                Arc::clone(&config),
                Arc::clone(&seen),
                Arc::clone(&kinds),
                Arc::clone(&served),
            );
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, tcp);
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if tls.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                seen.lock().unwrap().push(head.clone());
                if let Some(kind) = tls.conn.handshake_kind() {
                    kinds.lock().unwrap().push(kind);
                }
                if silent {
                    std::thread::sleep(Duration::from_secs(30));
                    return;
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                let Reply {
                    status,
                    body,
                    claims,
                    stall,
                } = {
                    let mut script = script.lock().unwrap();
                    match script.get_mut(&path) {
                        Some(replies) if replies.len() > 1 => replies.remove(0),
                        Some(replies) => replies[0].clone(),
                        None => Reply::status(404),
                    }
                };
                let length = claims
                    .map(|n| format!("content-length: {n}\r\n"))
                    .unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status} X\r\n{length}location: https://elsewhere.example/\r\nconnection: close\r\n\r\n"
                );
                let _ = tls.write_all(head.as_bytes());
                let _ = tls.write_all(&body);
                let _ = tls.flush();
                if stall {
                    std::thread::sleep(Duration::from_secs(30));
                    return;
                }
                tls.conn.send_close_notify();
                let _ = tls.flush();
            });
        }
    });
    Host {
        addr,
        ca,
        requests,
        handshakes,
        script,
    }
}
