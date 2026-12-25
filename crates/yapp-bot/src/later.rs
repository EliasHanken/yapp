//! A handler that needs longer than the first seconds. The bot says so to the server by
//! itself (`answer.later.v1`), and the handler goes on with two minutes from the use; whoever
//! used the bot sees that it's at work.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use yapp_protocol::interactions::{BotAnswerRequest, BotAnswerResponse, InteractionData};

use crate::api::Client;
use crate::bot::BoxFuture;
use crate::error::{Error, Result};
use crate::interaction::Interaction;

/// How long a handler goes on before the bot says that it takes longer: a second of the
/// server's three is left for that to get there.
const PATIENCE: Duration = Duration::from_secs(2);
/// What someone is told whose use came to nothing after they were told to wait.
pub const WENT_WRONG: &str = "Sorry, that went wrong. Try it again.";

/// How far the answer to one interaction is. The handler's [`Interaction`] has it, and what
/// waits for the handler.
#[derive(Debug)]
pub(crate) struct Answering {
    /// The answer must be in by then.
    until: Mutex<OffsetDateTime>,
    /// Whether it's answered. Held while something is said, so that an answer that comes in
    /// the same moment as `later` knows the new time.
    answered: tokio::sync::Mutex<bool>,
}

impl Answering {
    pub(crate) fn new(until: OffsetDateTime) -> Answering {
        Answering {
            until: Mutex::new(until),
            answered: tokio::sync::Mutex::new(false),
        }
    }

    pub(crate) fn until(&self) -> OffsetDateTime {
        *self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer `data` with `answer`.
    pub(crate) async fn send(
        &self,
        client: &Client,
        data: &InteractionData,
        answer: &BotAnswerRequest,
    ) -> Result<BotAnswerResponse> {
        let mut answered = self.answered.lock().await;
        let sent = client
            .answer(data.interaction_id, self.until(), answer)
            .await?;
        *answered = true;
        Ok(sent)
    }

    /// Ask for more time, unless it's answered: whether there's more now.
    pub(crate) async fn later(&self, client: &Client, data: &InteractionData) -> Result<bool> {
        let answered = self.answered.lock().await;
        if *answered {
            return Ok(false);
        }
        let until = client.later(data.interaction_id).await?;
        *self.until.lock().unwrap_or_else(PoisonError::into_inner) = until;
        Ok(true)
    }
}

/// Run a handler on `i`: until it's done, or until it was given more time and goes on by
/// itself. Whoever sent the event hears that it's taken then: it would send it again
/// otherwise.
pub(crate) async fn run(
    handler: impl FnOnce(Interaction) -> BoxFuture,
    i: Interaction,
) -> Result<()> {
    let (answering, client, data) = i.answering();
    let left = Duration::try_from(answering.until() - OffsetDateTime::now_utc());
    let patience = PATIENCE.min(left.unwrap_or_default() * 2 / 3);
    let mut work = handler(i);
    tokio::select! {
        done = &mut work => return done,
        () = tokio::time::sleep(patience) => {}
    }
    // The handler goes on meanwhile: it may be answering right now, which this waits for.
    let more = tokio::select! {
        done = &mut work => return done,
        more = answering.later(&client, &data) => more,
    };
    match more {
        Ok(true) => {
            tokio::spawn(finish(work, answering, client, data));
            Ok(())
        }
        // Answered, and it does something more.
        Ok(false) => work.await,
        // A server from before this, say: then it has the time it had.
        Err(e) => {
            tracing::debug!(error = %e, "can't ask for more time to answer");
            work.await
        }
    }
}

/// See a handler through that said it takes longer. Whoever waits for it hears something
/// whatever becomes of it.
async fn finish(work: BoxFuture, answering: Arc<Answering>, client: Client, data: InteractionData) {
    // On a task of its own, so that a panic is a failure like any other.
    let done = tokio::spawn(work).await;
    let failed = match done {
        Ok(Ok(()) | Err(Error::OnlyTried | Error::PrivateOnly)) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(e) => Some(e.to_string()),
    };
    if let Some(why) = &failed {
        tracing::warn!(interaction = %data.interaction_id, error = why, "a handler failed");
    }
    // Answered; or the handler gave its interaction to something that still has it.
    if *answering.answered.lock().await || Arc::strong_count(&answering) > 1 {
        return;
    }
    let last = match failed {
        Some(_) => BotAnswerRequest {
            body: Some(WENT_WRONG.into()),
            ephemeral: true,
            ..BotAnswerRequest::default()
        },
        None => BotAnswerRequest::default(),
    };
    if let Err(e) = answering.send(&client, &data, &last).await {
        tracing::debug!(error = %e, "can't say that a handler is done");
    }
}
