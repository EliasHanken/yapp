//! Noise suppression, as the app sees it: how strong you chose, and what runs in your
//! call now.
//!
//! Client-core's side is being built alongside this: `yapp_client_core::NoiseSuppression`
//! with `ClientHandle::noise_suppression()`, `set_noise_suppression(..)` and
//! `noise_suppression_active()`. Until it lands, [`NoiseControl`] keeps the choice in
//! memory for the signed-in session (the shell makes one per sign-in, so it resets on
//! sign-out or a switch of account), and nothing runs in a call (`active` is `None`).
//! To wire it: replace the enum below with `pub use yapp_client_core::NoiseSuppression;`
//! and give each of [`NoiseControl`]'s three methods the one-line body in its comment.

use std::sync::{Arc, Mutex, PoisonError};

use yapp_client_core::{ClientError, ClientHandle};

/// How hard calls work to keep noise out of your voice. The same as client-core's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NoiseSuppression {
    Off,
    Standard,
    #[default]
    Strong,
}

impl NoiseSuppression {
    pub const ALL: [NoiseSuppression; 3] = [
        NoiseSuppression::Off,
        NoiseSuppression::Standard,
        NoiseSuppression::Strong,
    ];
}

/// This device's noise suppression, through client-core. Clones share it.
#[derive(Clone)]
pub struct NoiseControl {
    #[allow(dead_code, reason = "used once client-core's API lands")]
    client: ClientHandle,
    /// Stands in for client-core's stored choice until it lands.
    chosen: Arc<Mutex<Option<NoiseSuppression>>>,
}

impl NoiseControl {
    pub fn new(client: ClientHandle) -> Self {
        NoiseControl {
            client,
            chosen: Arc::default(),
        }
    }

    /// What you chose (Strong until changed).
    pub fn chosen(&self) -> NoiseSuppression {
        // self.client.noise_suppression()
        self.chosen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or_default()
    }

    /// What runs in your call now; `None` outside a call. Can be less than you chose:
    /// Strong falls back to Standard where it can't run (a Bluetooth headset).
    pub fn active(&self) -> Option<NoiseSuppression> {
        // self.client.noise_suppression_active()
        None
    }

    pub async fn set(&self, level: NoiseSuppression) -> Result<(), ClientError> {
        // self.client.set_noise_suppression(level).await
        *self.chosen.lock().unwrap_or_else(PoisonError::into_inner) = Some(level);
        Ok(())
    }
}
