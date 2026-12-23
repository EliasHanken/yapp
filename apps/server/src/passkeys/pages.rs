//! Passkey pages under way, in memory: started by an app, answered once in the browser,
//! and finished once by the app that holds the secret whose hash started it (PKCE and a
//! loopback address, RFC 8252). A restart drops them: the person presses the button again.
//!
//! Pages and codes are found by the SHA-256 of their secret names. Memory is bounded:
//! signing in needs no account, so those pages have a cap for each address (its oldest
//! gives way) and one for all; adding one is one page a person.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use webauthn_rs::prelude::{DiscoverableAuthentication, Passkey, PasskeyRegistration};
use yapp_domain::{SessionId, UserId};
use yapp_protocol::passkeys::HandBack as HandBackRequest;

use super::{Proven, Recognized};
use crate::auth::random_token;
use crate::error::AppError;

/// Sign-in pages open at once, from one address and from all.
const PER_ADDRESS: usize = 20;
const IN_ALL: usize = 5_000;
/// Longest secret an app may finish with.
const MAX_SECRET: usize = 128;

/// Who's adding a passkey, from which of their sessions, and what they proved to start.
pub struct Adding {
    pub user: UserId,
    pub session: SessionId,
    pub username: String,
    pub(super) proven: Proven,
}

/// What a page is for, with the challenge its answer must be to.
pub enum Purpose {
    SignIn {
        state: DiscoverableAuthentication,
        /// Who started it, for the cap.
        address: String,
    },
    Add {
        state: PasskeyRegistration,
        by: Adding,
    },
}

/// What an accepted answer leaves for the app to finish.
pub enum Answer {
    SignIn(Recognized),
    Add { passkey: Box<Passkey>, by: Adding },
}

/// Where a page hands back to, checked.
#[derive(Debug, Clone, Copy)]
pub struct HandBack {
    challenge: [u8; 32],
    pub port: u16,
}

impl HandBack {
    pub fn check(asked: &HandBackRequest) -> Result<HandBack, AppError> {
        let challenge = URL_SAFE_NO_PAD
            .decode(&asked.challenge)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| {
                AppError::InvalidRequest("challenge: a SHA-256 in base64url, unpadded".into())
            })?;
        if asked.port < 1024 {
            return Err(AppError::InvalidRequest("port: 1024 or higher".into()));
        }
        Ok(HandBack {
            challenge,
            port: asked.port,
        })
    }
}

/// A page under way.
pub struct Page {
    pub purpose: Purpose,
    pub hand_back: HandBack,
    /// What the page asks the browser for, as JSON.
    options: String,
    started: Instant,
}

/// What a page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub options: String,
    pub port: u16,
    /// Whose account a passkey is being added to; none when signing in.
    pub adding_for: Option<String>,
}

struct Answered {
    answer: Answer,
    challenge: [u8; 32],
    at: Instant,
}

type Key = [u8; 32];

#[derive(Default)]
struct Inner {
    pages: HashMap<Key, Page>,
    answered: HashMap<Key, Answered>,
}

/// The pages under way, and the answers waiting for their app.
pub struct Pages {
    page_life: Duration,
    code_life: Duration,
    inner: Mutex<Inner>,
}

fn key(secret: &str) -> Key {
    Sha256::digest(secret.as_bytes()).into()
}

impl Pages {
    pub fn new(page_life: Duration, code_life: Duration) -> Pages {
        Pages {
            page_life,
            code_life,
            inner: Mutex::default(),
        }
    }

    pub fn life(&self) -> Duration {
        self.page_life
    }

    /// Everything still in time.
    fn live(&self) -> std::sync::MutexGuard<'_, Inner> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .pages
            .retain(|_, p| p.started.elapsed() < self.page_life);
        inner
            .answered
            .retain(|_, a| a.at.elapsed() < self.code_life);
        inner
    }

    /// Start a page that asks for `options`. Returns its secret name.
    pub fn start(
        &self,
        purpose: Purpose,
        hand_back: HandBack,
        options: String,
    ) -> Result<String, AppError> {
        let name = random_token("")?;
        let mut inner = self.live();
        match &purpose {
            Purpose::Add { by, .. } => inner.pages.retain(
                |_, p| !matches!(&p.purpose, Purpose::Add { by: other, .. } if other.user == by.user),
            ),
            Purpose::SignIn { address, .. } => {
                let mut theirs: Vec<(Instant, Key)> = Vec::new();
                let mut all = 0;
                for (key, page) in &inner.pages {
                    if let Purpose::SignIn { address: other, .. } = &page.purpose {
                        all += 1;
                        if other == address {
                            theirs.push((page.started, *key));
                        }
                    }
                }
                if theirs.len() >= PER_ADDRESS {
                    if let Some((_, oldest)) = theirs.iter().min() {
                        inner.pages.remove(oldest);
                    }
                } else if all >= IN_ALL {
                    return Err(AppError::Unavailable(
                        "too many people are signing in with a passkey just now: use your password",
                    ));
                }
            }
        }
        inner.pages.insert(
            key(&name),
            Page {
                purpose,
                hand_back,
                options,
                started: Instant::now(),
            },
        );
        Ok(name)
    }

    /// What the page `name` shows, while it lasts.
    pub fn view(&self, name: &str) -> Option<View> {
        let inner = self.live();
        let page = inner.pages.get(&key(name))?;
        Some(View {
            options: page.options.clone(),
            port: page.hand_back.port,
            adding_for: match &page.purpose {
                Purpose::Add { by, .. } => Some(by.username.clone()),
                Purpose::SignIn { .. } => None,
            },
        })
    }

    /// Take the page `name` for its one answer, right or wrong: its challenge is used up.
    pub fn take(&self, name: &str) -> Option<Page> {
        self.live().pages.remove(&key(name))
    }

    /// Keep an accepted `answer` for the app that started the page. Returns the code the
    /// page hands it.
    pub fn answered(&self, answer: Answer, hand_back: HandBack) -> Result<String, AppError> {
        let code = random_token("")?;
        self.live().answered.insert(
            key(&code),
            Answered {
                answer,
                challenge: hand_back.challenge,
                at: Instant::now(),
            },
        );
        Ok(code)
    }

    /// The answer behind `code`, if `secret` is the one its page was started with. The
    /// code is used up either way.
    pub fn finish(&self, code: &str, secret: &str) -> Option<Answer> {
        let answered = self.live().answered.remove(&key(code))?;
        let right = secret.len() <= MAX_SECRET && key(secret).ct_eq(&answered.challenge).into();
        right.then_some(answered.answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passkeys::{Site, start_signing_in};

    fn site() -> Site {
        Site::new("example.org", Some("https://chat.example.org")).unwrap()
    }

    fn start(pages: &Pages, address: &str) -> Result<String, AppError> {
        let state = start_signing_in(&site()).unwrap().1;
        let hand_back = HandBack {
            challenge: key("secret"),
            port: 49_152,
        };
        let address = address.to_owned();
        pages.start(Purpose::SignIn { state, address }, hand_back, "{}".into())
    }

    #[test]
    fn an_addresss_oldest_page_gives_way_to_its_newest() {
        let pages = Pages::new(Duration::from_secs(60), Duration::from_secs(60));
        let elsewhere = start(&pages, "b").unwrap();
        let first = start(&pages, "a").unwrap();
        let rest: Vec<String> = (0..PER_ADDRESS)
            .map(|_| start(&pages, "a").unwrap())
            .collect();
        assert!(pages.view(&first).is_none());
        assert!(rest.iter().all(|name| pages.view(name).is_some()));
        assert!(pages.view(&elsewhere).is_some(), "someone else's stays");
    }

    #[test]
    fn so_many_pages_are_open_at_once_and_no_more() {
        let pages = Pages::new(Duration::from_secs(600), Duration::from_secs(600));
        let mut first = None;
        for n in 0..IN_ALL {
            let name = start(&pages, &(n / PER_ADDRESS).to_string()).unwrap();
            first.get_or_insert(name);
        }
        let full = start(&pages, "one more");
        assert!(matches!(full, Err(AppError::Unavailable(_))));
        // It's nobody else's page that gives way.
        let first = first.unwrap();
        assert!(pages.view(&first).is_some());
        // One that's done makes room.
        assert!(pages.take(&first).is_some());
        assert!(start(&pages, "one more").is_ok());
    }

    #[test]
    fn a_hand_back_needs_a_hash_and_an_ordinary_port() {
        let asked = |challenge: &str, port| HandBackRequest {
            challenge: challenge.into(),
            port,
        };
        let hash = URL_SAFE_NO_PAD.encode(key("secret"));
        assert!(HandBack::check(&asked(&hash, 49_152)).is_ok());
        assert!(HandBack::check(&asked(&hash, 80)).is_err());
        for bad in ["", "secret", &hash[..20], &format!("{hash}=")] {
            assert!(HandBack::check(&asked(bad, 49_152)).is_err(), "{bad}");
        }
    }
}
