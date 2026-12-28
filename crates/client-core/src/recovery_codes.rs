//! Recovery codes as the app holds them (beta slice 4): handed over once, in a value that
//! can't be copied (no `Clone`) or printed (`Debug` redacts), so they live only as long
//! as the screen that shows them. Dropping it overwrites the text before the memory is
//! freed, as far as safe Rust can.
//!
//! And hearing that whoever runs the server made a code for this account (#847). Somebody
//! else may have asked them for it, so each device tells once, like a passkey added
//! elsewhere ([`crate::passkeys`]).

use std::sync::{Mutex, PoisonError};

use time::OffsetDateTime;
use yapp_domain::RecoveryBatchId;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// An account's new recovery codes, as people read them (`yapp_r_7KQ2-M9XD-…`). They work
/// once [`crate::ClientHandle::confirm_recovery_codes`] names their batch.
pub struct RecoveryCodes {
    batch: RecoveryBatchId,
    codes: Vec<String>,
}

impl RecoveryCodes {
    /// The codes as the server sent them.
    pub fn new(batch: RecoveryBatchId, codes: Vec<String>) -> RecoveryCodes {
        RecoveryCodes { batch, codes }
    }

    /// What confirms these codes once they're saved; not a secret.
    pub fn batch(&self) -> RecoveryBatchId {
        self.batch
    }

    /// The codes, to show.
    pub fn shown(&self) -> &[String] {
        &self.codes
    }

    /// The codes one per line, to copy or save.
    pub fn as_text(&self) -> String {
        let mut text = self.codes.join("\n");
        text.push('\n');
        text
    }

    pub fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }
}

impl std::fmt::Debug for RecoveryCodes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecoveryCodes(<{} redacted>)", self.codes.len())
    }
}

impl Drop for RecoveryCodes {
    fn drop(&mut self) {
        for code in &mut self.codes {
            // Same length, so it's written over in place.
            let blank = "0".repeat(code.len());
            code.replace_range(.., &blank);
        }
    }
}

/// The preference holding when the code was made that this device last told of, in
/// microseconds since 1970: as fine as the server's own clock, so two are never one.
const TOLD: &str = "recovery_code_made.told";

/// When whoever runs the server made a code that this device hasn't told of yet.
#[derive(Default)]
pub(crate) struct CodeMade(Mutex<Option<OffsetDateTime>>);

fn micros(at: OffsetDateTime) -> String {
    (at.unix_timestamp_nanos() / 1_000).to_string()
}

/// The server says a code was made `at`; it says so again whenever this device connects.
pub(crate) fn code_made(sh: &Shared, at: OffsetDateTime) {
    let told = sh.cache.pref(TOLD).unwrap_or_else(|e| {
        tracing::debug!(error = %e, "reading which recovery code was told of failed");
        None
    });
    if told == Some(micros(at)) {
        return;
    }
    *(sh.recovery_code_made.0.lock()).unwrap_or_else(PoisonError::into_inner) = Some(at);
    let _ = sh.events.send(ClientEvent::RecoveryCodeMade);
}

impl ClientHandle {
    /// When whoever runs the server made a recovery code for this account, if this device
    /// hasn't told of it: ask whether they wanted it, once. Then `None`. Ask when it can be
    /// seen: it counts as told from here on.
    pub fn take_recovery_code_made(&self) -> Option<OffsetDateTime> {
        let sh = &self.shared;
        let at = (sh.recovery_code_made.0.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        // One that can't be written is told again: better twice than never.
        if let Err(e) = sh.cache.queue_pref(TOLD, &micros(at)) {
            tracing::debug!(error = %e, "keeping which recovery code was told of failed");
        }
        Some(at)
    }

    /// Pretend the server said a code was made `at`, for an app's tests with an offline
    /// client.
    #[cfg(feature = "testing")]
    pub fn pretend_recovery_code_made(&self, at: OffsetDateTime) {
        code_made(&self.shared, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_never_printed() {
        let codes = RecoveryCodes::new(
            RecoveryBatchId::new(),
            vec!["yapp_r_AAAA-BBBB-CCCC-DDDD".into()],
        );
        assert_eq!(format!("{codes:?}"), "RecoveryCodes(<1 redacted>)");
        assert_eq!(codes.as_text(), "yapp_r_AAAA-BBBB-CCCC-DDDD\n");
    }
}
