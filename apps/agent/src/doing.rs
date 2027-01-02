//! What kind of work the AI does right now, for whoever waits for it in the channel (`agents.doing.v1`,
//! ADR-0022, 17). **This program says it, never the AI,** and nothing leaves but the kind and how many
//! helpers: what goes out is [`SayAgentDoingRequest`], which has no place for a word.
//!
//! [`AtWork`] finds the word, and each job has a task of its own that says it ([`Doings`]), so the job
//! waits for nothing. A server that doesn't know this is never asked. One that refuses it has its way,
//! and the job goes on as without.
//!
//! The server forgets a word that isn't said again for a minute. So what it lost, or didn't get, is put
//! right by the next one.

mod at_work;

use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep};
use yapp_bot::types::{AGENTS_DOING, AgentDoingKind, HOLDS_FOR_S, SayAgentDoingRequest};
use yapp_bot::{Client, Error};
use yapp_domain::{ChannelId, MessageId};

use crate::yapp::passes;
pub use at_work::AtWork;

const TICK: Duration = Duration::from_millis(250);
/// What's over sooner isn't said: steps often take a moment only.
const SETTLES: Duration = Duration::from_millis(500);
/// One change in so long, at most. The server tells people no faster, and takes 120 words a minute.
const EVERY: Duration = Duration::from_secs(1);
/// The same is said again, well before the server forgets it.
const SAYS_AGAIN: Duration = Duration::from_secs(20);
/// After a failure.
const AGAIN: Duration = Duration::from_secs(5);
/// After a refusal that can be another answer later.
const ASKS_AGAIN: Duration = Duration::from_mins(1);
const HOLDS_FOR: Duration = Duration::from_secs(HOLDS_FOR_S as u64);

/// What's said of this agent's jobs.
pub struct Doings {
    client: Client,
    channel: ChannelId,
    /// The job it's on. Its task ends with this.
    now: Option<(watch::Sender<SayAgentDoingRequest>, JoinHandle<()>)>,
    /// Those of jobs that are over, until that's said.
    over: Vec<JoinHandle<()>>,
}

impl Doings {
    pub fn new(client: Client, channel: ChannelId) -> Doings {
        Doings {
            client,
            channel,
            now: None,
            over: Vec::new(),
        }
    }

    /// A job begins with `order`.
    pub fn begins(&mut self, order: MessageId) {
        self.ends();
        self.over.retain(|job| !job.is_finished());
        let (says, heard) = watch::channel(SayAgentDoingRequest {
            kind: AgentDoingKind::Working,
            helpers: None,
        });
        let keeper = Keeper {
            client: self.client.clone(),
            channel: self.channel,
            order,
            pace: Pace::default(),
            is_known: false,
            stands: None,
        };
        let keeps = tokio::spawn(keeper.keeps(heard));
        self.now = Some((says, keeps));
    }

    /// What it does for that job now.
    pub fn says(&self, word: SayAgentDoingRequest) {
        if let Some((says, _)) = &self.now {
            says.send_replace(word);
        }
    }

    /// The job is over, however it ended.
    pub fn ends(&mut self) {
        if let Some((_, keeps)) = self.now.take() {
            self.over.push(keeps);
        }
    }

    /// Until that was said of all of them.
    pub async fn settle(&mut self) {
        for job in self.over.drain(..) {
            let _ = job.await;
        }
    }
}

/// Says it for one job.
struct Keeper {
    client: Client,
    channel: ChannelId,
    order: MessageId,
    pace: Pace,
    /// The server knows such words.
    is_known: bool,
    /// When the server last took a word, or may have.
    stands: Option<Instant>,
}

impl Keeper {
    async fn keeps(mut self, heard: watch::Receiver<SayAgentDoingRequest>) {
        let mut clock = interval(TICK);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            clock.tick().await;
            if heard.has_changed().is_err() {
                return self.says_its_over().await;
            }
            let word = *heard.borrow();
            if !self.pace.is_due(word, Instant::now()) {
                continue;
            }
            if !self.is_known {
                match self.client.me().await {
                    Ok(me) if me.features.iter().any(|f| f == AGENTS_DOING) => self.is_known = true,
                    Err(e) if passes(&e) => {
                        self.pace.rests(Instant::now() + wait(&e));
                        continue;
                    }
                    _ => return,
                }
            }
            let said = self.client.say_agent_doing(self.channel, self.order, &word);
            let said = said.await;
            let now = Instant::now();
            match said {
                Ok(()) => {
                    self.stands = Some(now);
                    self.pace.is_said(word, now);
                }
                Err(e) if passes(&e) => {
                    self.stands = Some(now);
                    self.pace.rests(now + wait(&e));
                }
                // The job's tab is over, it has too many jobs, or the channel's people change just now.
                // The answer is the same for all three.
                Err(Error::Api { status: 409, .. }) => {
                    self.stands = None;
                    self.pace.rests(now + ASKS_AGAIN);
                }
                // It may not, or the order is gone. What was said before ended with that.
                Err(_) => return,
            }
        }
    }

    async fn says_its_over(self) {
        let Some(stands) = self.stands else { return };
        // After that it's over by itself.
        while stands.elapsed() < HOLDS_FOR {
            match self.client.end_agent_doing(self.channel, self.order).await {
                Err(e) if passes(&e) => sleep(wait(&e)).await,
                _ => return,
            }
        }
    }
}

fn wait(e: &Error) -> Duration {
    match e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => (*wait).clamp(AGAIN, ASKS_AGAIN),
        _ => AGAIN,
    }
}

/// When a word goes out.
#[derive(Debug, Default)]
struct Pace {
    /// The last one that the server took, and when.
    said: Option<(SayAgentDoingRequest, Instant)>,
    /// Since when it's another one than that.
    differs: Option<Instant>,
    not_before: Option<Instant>,
}

impl Pace {
    fn is_due(&mut self, word: SayAgentDoingRequest, now: Instant) -> bool {
        if self.not_before.is_some_and(|at| now < at) {
            return false;
        }
        let same = self.said.filter(|(said, _)| *said == word);
        // By the first change, or work that changes all the time would never be said.
        if same.is_none() {
            self.differs.get_or_insert(now);
        }
        let is_settled = (self.differs).is_some_and(|at| now.duration_since(at) >= SETTLES);
        let Some((_, at)) = same else {
            return is_settled;
        };
        if is_settled {
            self.differs = None;
        }
        now.duration_since(at) >= SAYS_AGAIN
    }

    fn is_said(&mut self, word: SayAgentDoingRequest, now: Instant) {
        self.said = Some((word, now));
        self.differs = None;
        self.not_before = Some(now + EVERY);
    }

    /// It wasn't taken. What the server has by now isn't known.
    fn rests(&mut self, until: Instant) {
        self.said = None;
        self.not_before = Some(until);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use yapp_bot::types::AgentDoingKind::{Editing, Reading, Running, Searching, Working};

    use super::*;

    fn word(kind: AgentDoingKind) -> SayAgentDoingRequest {
        SayAgentDoingRequest {
            kind,
            helpers: None,
        }
    }

    /// What goes out in `seconds`, and after how many milliseconds, if `is` says what it does at each
    /// of them. The server takes all.
    fn goes_out(seconds: u64, is: impl Fn(u64) -> AgentDoingKind) -> Vec<(u64, AgentDoingKind)> {
        let (began, mut pace, mut out) = (Instant::now(), Pace::default(), Vec::new());
        for at in (0..seconds * 1000).step_by(50) {
            let (now, kind) = (began + Duration::from_millis(at), is(at));
            if pace.is_due(word(kind), now) {
                pace.is_said(word(kind), now);
                out.push((at, kind));
            }
        }
        out
    }

    #[test]
    fn quick_steps_are_few_words_and_the_last_one_arrives() {
        // Another one nine times a second, for ten seconds.
        let out = goes_out(15, |at| match at {
            10_000.. => Running,
            at => [Reading, Editing, Searching][at as usize / 110 % 3],
        });
        assert!((5..=12).contains(&out.len()), "{out:?}");
        let gaps = out.windows(2).map(|two| two[1].0 - two[0].0);
        assert!(gaps.min().unwrap() >= 1000, "{out:?}");
        let last = *out.last().unwrap();
        assert!(last.1 == Running && last.0 <= 11_500, "{out:?}");
    }

    #[test]
    fn a_moment_of_something_else_isnt_said() {
        let out = goes_out(10, |at| match at {
            5000..5400 => Reading,
            _ => Working,
        });
        assert_eq!(out, [(500, Working)]);
    }

    /// Also what puts it right after the server began anew.
    #[test]
    fn whats_still_so_is_said_again() {
        let out = goes_out(65, |_| Reading);
        let at: Vec<_> = out.iter().map(|(at, _)| *at).collect();
        assert_eq!(at, [500, 20_500, 40_500, 60_500]);
    }

    /// It rests for as long as it was told, and then says what's so by then, at once.
    #[test]
    fn a_word_that_wasnt_taken_isnt_said_over_and_over() {
        for rest in [AGAIN, ASKS_AGAIN] {
            let (now, mut pace) = (Instant::now(), Pace::default());
            assert!(!pace.is_due(word(Reading), now));
            assert!(pace.is_due(word(Reading), now + SETTLES));
            pace.rests(now + rest);
            for second in 1..rest.as_secs() {
                let now = now + Duration::from_secs(second);
                assert!(!pace.is_due(word(Editing), now), "{second}");
            }
            assert!(pace.is_due(word(Editing), now + rest));
        }
    }

    #[test]
    fn what_goes_out_is_the_kind_and_the_number() {
        let helpers = SayAgentDoingRequest {
            kind: AgentDoingKind::Helpers,
            helpers: Some(2),
        };
        let out = |word| serde_json::to_value(word).unwrap();
        assert_eq!(out(helpers), json!({ "kind": "helpers", "helpers": 2 }));
        assert_eq!(out(word(Reading)), json!({ "kind": "reading" }));
    }
}
