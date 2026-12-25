//! A handler that needs longer than the first seconds. The bot says so to the server by
//! itself (`answer.later.v1`), and the handler goes on with two minutes from the use; whoever
//! used the bot sees that it's at work.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::task::{JoinError, JoinSet};
use tokio::time::{sleep, timeout};
use yapp_protocol::interactions::{
    BotAnswerRequest, BotAnswerResponse, InteractionData, LATER_SECONDS,
};

use crate::api::Client;
use crate::bot::BoxFuture;
use crate::error::{Error, Result};
use crate::interaction::Interaction;

/// How long a handler goes on before the bot says that it takes longer: a second of the
/// server's three is left for that to get there.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long the server may take to give more time, at least.
const ONE_TRY: Duration = Duration::from_secs(1);
/// How often it's asked when that gets lost, and how long after each other.
const TRIES: u32 = 4;
const BETWEEN: Duration = Duration::from_millis(250);
/// What someone is told whose use came to nothing after they were told to wait.
pub const WENT_WRONG: &str = "Sorry, that went wrong. Try it again.";

/// How far the answer to one interaction is. The handler's [`Interaction`] has it, and what
/// waits for the handler.
#[derive(Debug)]
pub(crate) struct Answering(Mutex<State>);

#[derive(Debug, Clone, Copy)]
struct State {
    /// The answer must be in by then, as far as we know.
    until: OffsetDateTime,
    more: More,
    answered: bool,
}

/// Whether there's more time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum More {
    No,
    /// Asked for, and the server may have given it: it hasn't said, or that got lost. So
    /// whoever waits may have been told that the bot is at work.
    Asked,
    Yes,
}

impl Answering {
    pub(crate) fn new(until: OffsetDateTime) -> Answering {
        Answering(Mutex::new(State {
            until,
            more: More::No,
            answered: false,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn until(&self) -> OffsetDateTime {
        self.state().until
    }

    /// Whether whoever waits may have been told that it takes longer.
    fn asked(&self) -> bool {
        self.state().more != More::No
    }

    /// Answer `data` with `answer`. It doesn't wait to hear whether there's more time: then
    /// the server decides if it's too late.
    pub(crate) async fn send(
        &self,
        client: &Client,
        data: &InteractionData,
        answer: &BotAnswerRequest,
    ) -> Result<BotAnswerResponse> {
        let State { until, more, .. } = *self.state();
        let until = match more {
            More::Asked => until + Duration::from_secs(LATER_SECONDS.into()),
            More::No | More::Yes => until,
        };
        let sent = client.answer(data.interaction_id, until, answer).await?;
        self.state().answered = true;
        Ok(sent)
    }

    /// Ask for more time, unless it's answered or there is. What gets lost on the way is
    /// asked again: the server gives the same time once more.
    pub(crate) async fn later(&self, client: &Client, data: &InteractionData) -> Result<()> {
        let mut tries = 0;
        loop {
            let left = {
                let mut state = self.state();
                if state.answered || state.more == More::Yes {
                    return Ok(());
                }
                state.more = More::Asked;
                Duration::try_from(state.until - OffsetDateTime::now_utc())
            };
            let time = left.unwrap_or_default().max(ONE_TRY);
            let said = timeout(time, client.later(data.interaction_id)).await;
            let said = said.unwrap_or_else(|_| Err(Error::Network("no answer in time".into())));
            tries += 1;
            match said {
                Ok(until) => {
                    let mut state = self.state();
                    (state.until, state.more) = (until, More::Yes);
                    return Ok(());
                }
                Err(e) if e.is_trouble() && tries < TRIES => sleep(BETWEEN).await,
                Err(e) if e.is_trouble() => return Err(e),
                Err(e) => {
                    let mut state = self.state();
                    state.more = More::No;
                    // Answered in the same moment: nothing more is needed.
                    return if state.answered { Ok(()) } else { Err(e) };
                }
            }
        }
    }
}

/// A handler at work, on a task of its own: a panic is a failure like any other then.
type Work = JoinSet<Result<()>>;
type Done = std::result::Result<Result<()>, JoinError>;

/// Run a handler on `i`: until it's done, or until it was given more time and goes on by
/// itself. Whoever sent the event hears that it's taken then: it would send it again
/// otherwise.
pub(crate) async fn run(
    handler: impl FnOnce(Interaction) -> BoxFuture + Send + 'static,
    i: Interaction,
) -> Result<()> {
    let (answering, client, data) = i.answering();
    let left = Duration::try_from(answering.until() - OffsetDateTime::now_utc());
    let patience = PATIENCE.min(left.unwrap_or_default() * 2 / 3);
    let mut work = Work::new();
    work.spawn(async move { handler(i).await });
    let done = tokio::select! {
        done = the_end(&mut work) => Some(done),
        () = sleep(patience) => None,
    };
    // The handler goes on meanwhile.
    let done = match done {
        Some(done) => Some(done),
        None => tokio::select! {
            done = the_end(&mut work) => Some(done),
            more = answering.later(&client, &data) => {
                if let Err(e) = more {
                    tracing::debug!(error = %e, "can't ask for more time to answer");
                }
                None
            }
        },
    };
    let done = match done {
        Some(done) => done,
        None if answering.asked() => {
            tokio::spawn(async move {
                let done = the_end(&mut work).await;
                if let Some(why) = failure(&done) {
                    let id = data.interaction_id;
                    tracing::warn!(interaction = %id, error = why, "a handler failed");
                }
                settle(&done, answering, &client, &data).await;
            });
            return Ok(());
        }
        // It's answered and does something more, or the server is from before this: then it
        // has the time it had.
        None => the_end(&mut work).await,
    };
    if answering.asked() {
        settle(&done, answering, &client, &data).await;
    }
    match done {
        Ok(done) => done,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(_) => Ok(()),
    }
}

async fn the_end(work: &mut Work) -> Done {
    // There's one, until it's taken here.
    work.join_next().await.unwrap_or(Ok(Ok(())))
}

/// Why the handler failed, if it did.
fn failure(done: &Done) -> Option<String> {
    match done {
        Ok(Ok(()) | Err(Error::OnlyTried | Error::PrivateOnly)) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(e) => Some(e.to_string()),
    }
}

/// The handler is done, and whoever waits was told that it takes longer: they hear something,
/// whatever became of it.
async fn settle(done: &Done, answering: Arc<Answering>, client: &Client, data: &InteractionData) {
    // Answered; or the handler gave its interaction to something that still has it.
    if answering.state().answered || Arc::strong_count(&answering) > 1 {
        return;
    }
    let last = match failure(done) {
        Some(_) => BotAnswerRequest {
            body: Some(WENT_WRONG.into()),
            ephemeral: true,
            ..BotAnswerRequest::default()
        },
        None => BotAnswerRequest::default(),
    };
    if let Err(e) = answering.send(client, data, &last).await {
        tracing::debug!(error = %e, "can't say that a handler is done");
    }
}
