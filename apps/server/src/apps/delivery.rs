//! Sending queued events (ADR-0016 section 6), on its own task, after commit: a slow or
//! dead bot never slows a post.
//!
//! - **Lanes.** Each installation has one lane per channel and one for events without a
//!   channel. A lane sends its next event only once the one before was delivered,
//!   dropped or dead-lettered.
//! - **Re-checked when sent.** Just before each attempt, the installation must still be
//!   enabled, its app not switched off, the event still subscribed and scoped, and its
//!   bot still able to read the channel; otherwise the event is dropped, unsent.
//! - **Webhooks.** Signed ([`super::signing`]), to a checked address ([`super::guard`]):
//!   any `2xx` within the timeout is success; anything else, a redirect included, is a
//!   failure, retried with backoff until a day after the first attempt, then a dead
//!   letter, kept a week without its data. An event waiting for the gateway expires the
//!   same way, a day after it was queued. The response body is never read.
//! - **Bounds.** At most so many lanes in flight per installation, per app and on the
//!   instance, and an app whose webhooks keep timing out is paused, with backoff, so one
//!   slow app can't starve the others.
//!
//! Apps without a webhook address get their events from the bot gateway instead.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::AppState;
use crate::apps::queue::{self, Queued, Via};
use crate::apps::{guard, signing};

/// How events are sent. The defaults are the ADR's.
#[derive(Debug, Clone)]
pub struct DeliveryConfig {
    /// Waits between attempts, in order; the last repeats.
    pub retry_after: Vec<Duration>,
    /// An event still failing this long after its first attempt is a dead letter.
    pub dead_after: Duration,
    /// How long dead letters are kept.
    pub keep_dead: Duration,
    /// A webhook must answer within this, connecting included.
    pub timeout: Duration,
    /// How long the bot gateway waits for a bot's ack before the attempt counts as
    /// failed.
    pub ack_timeout: Duration,
    /// Lanes one installation may have in flight.
    pub lanes_per_installation: usize,
    /// Lanes one app may have in flight, across all its installations: one app installed
    /// in many workspaces can't take every slot.
    pub lanes_per_app: usize,
    /// Webhooks timing out or refusing connections this many times in a row pause the
    /// app's lanes...
    pub breaker_after: u32,
    /// ...for this long, doubling each time it trips again...
    pub breaker_pause: Duration,
    /// ...up to this. Any answer from the webhook closes it again.
    pub breaker_max_pause: Duration,
    /// Webhooks in flight on the instance.
    pub in_flight: usize,
    /// How often the queue is looked at when nothing wakes the sender.
    pub poll: Duration,
    /// Development webhooks: plain `http://` and private addresses allowed. Never on
    /// by default.
    pub development: bool,
    /// How long a bot has to answer an interaction, from when the person acted; also
    /// how long the event waits to be sent. Never retried.
    pub interaction_timeout: Duration,
}

impl Default for DeliveryConfig {
    fn default() -> Self {
        let min = |m: u64| Duration::from_secs(m * 60);
        DeliveryConfig {
            retry_after: vec![
                Duration::from_secs(10),
                Duration::from_secs(30),
                min(2),
                min(10),
                min(30),
                min(60),
            ],
            dead_after: min(24 * 60),
            keep_dead: min(7 * 24 * 60),
            timeout: Duration::from_secs(10),
            ack_timeout: Duration::from_secs(30),
            lanes_per_installation: 4,
            // The smaller of 16 and a quarter of the instance's 64.
            lanes_per_app: 16,
            breaker_after: 5,
            breaker_pause: Duration::from_secs(30),
            breaker_max_pause: min(10),
            in_flight: 64,
            poll: Duration::from_secs(1),
            development: false,
            interaction_timeout: Duration::from_secs(3),
        }
    }
}

/// How long to wait after the `failures`th failed attempt (counting from 1), spread by
/// `jitter` (0 to 1) over ±20% so retries from many bots don't line up.
pub fn retry_delay(schedule: &[Duration], failures: u32, jitter: f64) -> Duration {
    let Some(&last) = schedule.last() else {
        return Duration::ZERO;
    };
    let index = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
    let base = schedule.get(index).copied().unwrap_or(last);
    base.mul_f64(0.8 + 0.4 * jitter.clamp(0.0, 1.0))
}

/// The user agent webhooks are sent with.
const USER_AGENT: &str = "YAPP-Webhooks/1";

/// Start sending events, until the server shuts down.
pub fn spawn(state: AppState) {
    let client = match webhook_client(&state.config.delivery) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "no webhook client: events won't be sent");
            return;
        }
    };
    let sender = Arc::new(Sender {
        state,
        client,
        in_flight: Mutex::default(),
        breakers: Mutex::default(),
    });
    tokio::spawn(sender.run());
}

/// The HTTP client for webhooks: our TLS roots, no proxy, no redirects, no cookies, the
/// timeout for the whole exchange, and names resolved through [`guard::GuardedResolver`].
fn webhook_client(config: &DeliveryConfig) -> anyhow::Result<reqwest::Client> {
    Ok(crate::tls::service_client_builder(config.timeout)?
        .user_agent(USER_AGENT)
        .dns_resolver(Arc::new(guard::GuardedResolver {
            development: config.development,
        }))
        .build()?)
}

/// A lane: one installation's events in one channel, or without one, or one
/// interaction.
type Lane = (Uuid, Option<Uuid>);

/// The lanes with an attempt under way, and whose app each is.
#[derive(Debug, Default)]
struct InFlight {
    lanes: HashMap<Lane, Uuid>,
}

impl InFlight {
    /// May `lane`, of `app`, start an attempt now? Not if it has one, nor past the
    /// instance's, its app's or its installation's bound.
    fn may_start(&self, lane: Lane, app: Uuid, config: &DeliveryConfig) -> bool {
        let of_app = self.lanes.values().filter(|a| **a == app).count();
        let of_installation = self.lanes.keys().filter(|(i, _)| *i == lane.0).count();
        !self.lanes.contains_key(&lane)
            && self.lanes.len() < config.in_flight
            && of_app < config.lanes_per_app
            && of_installation < config.lanes_per_installation
    }
}

/// Pauses an app whose webhooks keep timing out or refusing connections, so its retries
/// stop holding slots other apps need. Any answer from its webhook, even an error,
/// closes it again: an app that answers quickly costs no one anything.
#[derive(Debug, Default, Clone, Copy)]
struct Breaker {
    /// Timeouts and refused connections in a row.
    strikes: u32,
    /// Times it tripped since the webhook last answered.
    trips: u32,
    open_until: Option<Instant>,
}

impl Breaker {
    fn is_open(&self, now: Instant) -> bool {
        self.open_until.is_some_and(|until| now < until)
    }

    /// After an attempt: `answered` if the webhook answered at all.
    fn record(&mut self, answered: bool, now: Instant, config: &DeliveryConfig) {
        if answered {
            *self = Breaker::default();
            return;
        }
        self.strikes += 1;
        if self.strikes >= config.breaker_after {
            let doubling = 2u32.saturating_pow(self.trips.min(16));
            let pause = config
                .breaker_pause
                .saturating_mul(doubling)
                .min(config.breaker_max_pause);
            self.open_until = Some(now + pause);
            self.trips += 1;
            self.strikes = 0;
        }
    }
}

struct Sender {
    state: AppState,
    client: reqwest::Client,
    in_flight: Mutex<InFlight>,
    breakers: Mutex<HashMap<Uuid, Breaker>>,
}

/// The first event still waiting in a lane.
#[derive(FromRow)]
struct Head {
    id: Uuid,
    installation_id: Uuid,
    app_id: Uuid,
    /// Its lane: its channel, none, or an interaction's own.
    lane: Option<Uuid>,
    due: bool,
    /// An interaction: started before anything else.
    urgent: bool,
}

/// Each lane's first waiting event, for apps with a webhook address.
const HEADS: &str = concat!(
    "SELECT DISTINCT ON (e.installation_id, ",
    queue::lane!(),
    ") e.id, e.installation_id, e.app_id, ",
    queue::lane!(),
    " AS lane, e.next_attempt_at <= now() AS due, e.type = 'interaction' AS urgent \
     FROM app_events e JOIN apps a ON a.id = e.app_id \
     WHERE e.dead_at IS NULL AND a.webhook_url IS NOT NULL \
     ORDER BY e.installation_id, ",
    queue::lane!(),
    ", e.ord"
);

impl Sender {
    async fn run(self: Arc<Self>) {
        let shutdown = self.state.shutdown.clone();
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = self.state.events_waiting.notified() => {}
                () = tokio::time::sleep(self.state.config.delivery.poll) => {}
            }
            if let Err(e) = self.round().await {
                tracing::warn!(error = %e, "event delivery round failed");
            }
        }
    }

    /// Expire what waited too long, delete old dead letters, then start an attempt on
    /// each lane that's due and free, within the in-flight bounds.
    async fn round(self: &Arc<Self>) -> anyhow::Result<()> {
        let config = &self.state.config.delivery;
        // However it was to go (a webhook failing, or a gateway nobody connects to), an
        // event not delivered a day after it was first tried, or queued, is a dead letter,
        // and keeps no data.
        sqlx::query(
            "UPDATE app_events SET dead_at = now(), data = '{}'::jsonb, \
             last_error = coalesce(last_error, 'expired') \
             WHERE dead_at IS NULL \
             AND coalesce(first_attempt_at, occurred_at) <= now() - make_interval(secs => $1)",
        )
        .bind(config.dead_after.as_secs_f64())
        .execute(&self.state.pool)
        .await?;
        sqlx::query("DELETE FROM app_events WHERE dead_at < now() - make_interval(secs => $1)")
            .bind(config.keep_dead.as_secs_f64())
            .execute(&self.state.pool)
            .await?;
        queue::expire_interactions(&self.state.pool).await?;
        let mut heads: Vec<Head> = sqlx::query_as(HEADS).fetch_all(&self.state.pool).await?;
        heads.sort_by_key(|h| !h.urgent);
        let now = Instant::now();
        let paused: HashSet<Uuid> = self
            .breakers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(_, b)| b.is_open(now))
            .map(|(app, _)| *app)
            .collect();
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        for head in heads.into_iter().filter(|h| h.due) {
            let lane = (head.installation_id, head.lane);
            if paused.contains(&head.app_id) || !in_flight.may_start(lane, head.app_id, config) {
                continue;
            }
            in_flight.lanes.insert(lane, head.app_id);
            let sender = Arc::clone(self);
            tokio::spawn(async move {
                let _free = Freed {
                    sender: Arc::clone(&sender),
                    lane,
                };
                if let Err(e) = sender.attempt(head.id).await {
                    tracing::warn!(error = %e, "event delivery attempt failed");
                }
            });
        }
        Ok(())
    }

    /// One attempt at event `id`: re-check, send, and record how it went.
    async fn attempt(&self, id: Uuid) -> anyhow::Result<()> {
        let pool = &self.state.pool;
        let queue::Taken::Send(event) = queue::take(pool, id, Via::Webhook).await? else {
            return Ok(());
        };
        let outcome = self.send(&event).await;
        let answered = !matches!(&outcome, Err(f) if f.slow);
        self.breakers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(event.app_id)
            .or_default()
            .record(answered, Instant::now(), &self.state.config.delivery);
        match outcome {
            Ok(()) => queue::delivered(pool, id).await,
            Err(f) => queue::failed(pool, &event, &f.why, &self.state.config.delivery).await,
        }
    }

    /// Post `event` to its webhook.
    async fn send(&self, event: &Queued) -> Result<(), Failure> {
        let development = self.state.config.delivery.development;
        let address = event
            .webhook_url
            .as_deref()
            .ok_or_else(|| Failure::quick("no webhook address".to_owned()))?;
        let url = guard::check_address(address, development)
            .map_err(|r| Failure::quick(format!("refused: {r}")))?;
        let body = serde_json::to_vec(&event.envelope().map_err(Failure::quick)?)
            .map_err(|_| Failure::quick("unreadable event".to_owned()))?;
        let timestamp = OffsetDateTime::now_utc().unix_timestamp();
        let signature = signing::header(&[&event.webhook_secret], timestamp, &body);
        let sent = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("YAPP-Delivery", event.id.to_string())
            .header("YAPP-Event", &event.kind)
            .header("YAPP-Timestamp", timestamp.to_string())
            .header("YAPP-Signature", signature)
            .body(body)
            .send()
            .await;
        // The answer's body is never read.
        match sent {
            Ok(r) if r.status().is_success() => Ok(()),
            Ok(r) => Err(Failure::quick(format!("HTTP {}", r.status().as_u16()))),
            Err(e) => Err(Failure::of(&e)),
        }
    }
}

/// The guard's refusal, if that's why `e` happened: a name that resolved to a private or
/// local address ([`guard::GuardedResolver`]), told to admins as such rather than as a
/// connection that failed.
fn refused_by_guard(e: &reqwest::Error) -> Option<&guard::Refused> {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cause {
        if let Some(r) = c.downcast_ref::<guard::Refused>() {
            return Some(r);
        }
        cause = c.source();
    }
    None
}

/// Why an attempt failed, in a few words, and whether the webhook never answered (a
/// timeout or a refused connection), which counts against its app's [`Breaker`].
struct Failure {
    why: String,
    slow: bool,
}

impl Failure {
    /// Why sending failed, in a few words: the guard's refusal, a timeout, a connection
    /// that failed, or none of those.
    fn of(e: &reqwest::Error) -> Self {
        if let Some(refused) = refused_by_guard(e) {
            Failure::quick(format!("refused: {refused}"))
        } else if e.is_timeout() {
            Failure::slow("timed out")
        } else if e.is_connect() {
            Failure::slow("couldn't connect")
        } else {
            Failure::quick("failed".to_owned())
        }
    }

    fn quick(why: String) -> Self {
        Failure { why, slow: false }
    }

    fn slow(why: &str) -> Self {
        Failure {
            why: why.to_owned(),
            slow: true,
        }
    }
}

/// Frees its lane when the attempt ends, however it ends, and wakes the sender: the
/// lane may have more waiting.
struct Freed {
    sender: Arc<Sender>,
    lane: Lane,
}

impl Drop for Freed {
    fn drop(&mut self) {
        self.sender
            .in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .lanes
            .remove(&self.lane);
        self.sender.state.events_waiting.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_back_off_then_repeat_the_last_wait() {
        let s = DeliveryConfig::default().retry_after;
        let mid = |n| retry_delay(&s, n, 0.5);
        assert_eq!(mid(1), Duration::from_secs(10));
        assert_eq!(mid(2), Duration::from_secs(30));
        assert_eq!(mid(3), Duration::from_secs(120));
        assert_eq!(mid(6), Duration::from_secs(3600));
        assert_eq!(mid(7), Duration::from_secs(3600), "then hourly");
        assert_eq!(mid(1_000), Duration::from_secs(3600));
    }

    fn lane(installation: u128, channel: Option<u128>) -> Lane {
        (Uuid::from_u128(installation), channel.map(Uuid::from_u128))
    }

    #[test]
    fn one_app_cant_take_every_slot() {
        let config = DeliveryConfig {
            in_flight: 4,
            lanes_per_app: 2,
            lanes_per_installation: 4,
            ..DeliveryConfig::default()
        };
        let (slow, other) = (Uuid::from_u128(100), Uuid::from_u128(200));
        let mut f = InFlight::default();
        // The slow app, installed in many workspaces: two lanes, then no more.
        for ws in 1..=2 {
            assert!(f.may_start(lane(ws, None), slow, &config));
            f.lanes.insert(lane(ws, None), slow);
        }
        assert!(!f.may_start(lane(3, None), slow, &config));
        assert!(
            f.may_start(lane(9, None), other, &config),
            "room for others"
        );
        // A lane is never in flight twice.
        assert!(!f.may_start(lane(1, None), slow, &config));
    }

    #[test]
    fn installations_and_the_instance_have_their_own_bounds() {
        let config = DeliveryConfig {
            in_flight: 3,
            lanes_per_app: 16,
            lanes_per_installation: 2,
            ..DeliveryConfig::default()
        };
        let app = Uuid::from_u128(100);
        let mut f = InFlight::default();
        f.lanes.insert(lane(1, Some(1)), app);
        f.lanes.insert(lane(1, Some(2)), app);
        assert!(
            !f.may_start(lane(1, Some(3)), app, &config),
            "per installation"
        );
        f.lanes.insert(lane(2, Some(1)), app);
        assert!(
            !f.may_start(lane(3, Some(1)), app, &config),
            "the instance is full"
        );
    }

    #[test]
    fn a_webhook_that_never_answers_pauses_its_app_with_backoff() {
        let config = DeliveryConfig {
            breaker_after: 2,
            breaker_pause: Duration::from_secs(30),
            breaker_max_pause: Duration::from_secs(100),
            ..DeliveryConfig::default()
        };
        let t = Instant::now();
        let mut b = Breaker::default();
        b.record(false, t, &config);
        assert!(!b.is_open(t), "one timeout isn't a pattern");
        b.record(false, t, &config);
        assert!(b.is_open(t));
        assert!(!b.is_open(t + Duration::from_secs(30)));
        // Again: twice as long, then capped.
        b.record(false, t, &config);
        b.record(false, t, &config);
        assert!(b.is_open(t + Duration::from_secs(59)));
        assert!(!b.is_open(t + Duration::from_secs(60)));
        b.record(false, t, &config);
        b.record(false, t, &config);
        assert!(b.is_open(t + Duration::from_secs(99)));
        assert!(!b.is_open(t + Duration::from_secs(100)), "at most the cap");
        // Any answer closes it.
        b.record(true, t, &config);
        assert!(!b.is_open(t));
        b.record(false, t, &config);
        assert!(!b.is_open(t), "and the count starts again");
    }

    #[test]
    fn jitter_spreads_a_wait_by_a_fifth_either_way() {
        let s = [Duration::from_secs(100)];
        assert_eq!(retry_delay(&s, 1, 0.0), Duration::from_secs(80));
        assert_eq!(retry_delay(&s, 1, 1.0), Duration::from_secs(120));
        assert_eq!(retry_delay(&s, 1, 7.0), Duration::from_secs(120));
        assert_eq!(retry_delay(&[], 1, 0.5), Duration::ZERO);
    }
}
