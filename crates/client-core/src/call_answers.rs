//! "How was the call?" (`call_answers.v1`, docs/plans/2026-12-27-how-was-the-call.md): what
//! someone pressed goes to the server they're signed in to, once. An answer that can't be
//! sent isn't kept to try again: it's worth less than a promise that nothing is stored.

use std::sync::atomic::Ordering;

use yapp_protocol::call_answers::CallAnswerRequest;

use crate::client::ClientHandle;
use crate::error::ClientError;

impl ClientHandle {
    /// Whether the server takes answers, as of the last connection: ask only then.
    pub fn server_takes_call_answers(&self) -> bool {
        self.shared.server_call_answers.load(Ordering::Relaxed)
    }

    /// Send `answer`, which the person pressed.
    pub async fn send_call_answer(&self, answer: &CallAnswerRequest) -> Result<(), ClientError> {
        let body = serde_json::to_vec(answer).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        let path = "/v1/call-answers";
        Ok(self.shared.api.post_json_bytes(path, body).await?)
    }

    /// Pretend the server takes answers, or not.
    #[cfg(feature = "testing")]
    pub fn pretend_server_takes_call_answers(&self, takes: bool) {
        (self.shared.server_call_answers).store(takes, Ordering::Relaxed);
    }
}
