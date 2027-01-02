//! Tells YAPP what this agent's owner may choose from with an order (ADR-0022, 18): the ways, the
//! models they allowed here, and what they call this computer. It decides nothing, and nothing waits for
//! it: an order that nobody could choose for is done as it always was.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::sleep;
use yapp_bot::Client;
use yapp_bot::types::SayAgentOfferRequest;

use crate::allows::Picks;
use crate::bridge::May;
use crate::config::Config;
use crate::yapp::passes;

/// Said again after so long: an older program of this agent's that was left open somewhere could have
/// ended it.
const AGAIN: Duration = Duration::from_mins(10);
const AFTER_A_FAILURE: Duration = Duration::from_secs(10);

pub struct Offers {
    says: watch::Sender<SayAgentOfferRequest>,
}

impl Offers {
    pub fn new(client: Client, config: &Config, may: May) -> Offers {
        let ai = config.ai.as_ref();
        let models = ai.map(|ai| ai.models.clone()).unwrap_or_default();
        let picks = ai.map(Picks::of).unwrap_or_default();
        let (says, heard) = watch::channel(SayAgentOfferRequest {
            channel: config.channel,
            ways: may.ways(),
            usual_model: models.first().map(|usual| usual.id.clone()),
            models,
            quick_model: picks.fast,
            deep_model: picks.deep,
            computer: ai.and_then(|ai| ai.computer.clone()),
        });
        // Detached on purpose: it ends with the program.
        tokio::spawn(keeps(client, heard));
        Offers { says }
    }

    /// What it may do at all is another by now.
    pub fn may(&self, may: May) {
        self.says.send_if_modified(|offer| {
            let was = std::mem::replace(&mut offer.ways, may.ways());
            was != offer.ways
        });
    }
}

async fn keeps(client: Client, mut heard: watch::Receiver<SayAgentOfferRequest>) {
    loop {
        let offer = heard.borrow_and_update().clone();
        let wait = match client.offers(&offer).await {
            Err(e) if passes(&e) => AFTER_A_FAILURE,
            // Or an older server, which has nothing to choose from.
            _ => AGAIN,
        };
        tokio::select! {
            changed = heard.changed() => if changed.is_err() {
                return;
            },
            () = sleep(wait) => {}
        }
    }
}
