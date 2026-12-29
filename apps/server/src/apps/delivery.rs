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
//! - **Bounds.** At most so many lanes in flight per installation, per app, per
//!   developer (across all their apps) and on the instance, and an app whose webhooks
//!   keep timing out, refusing connections or answering slowly is held back, with
//!   backoff, so one slow app, or one account's apps, can't starve the others.
//!
//! Apps without a webhook address get their events from the bot gateway instead.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_protocol::interactions::LATER_SECONDS;

use crate::app::AppState;
use crate::apps::app_log::Problem;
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
    /// Lanes one developer's apps may have in flight together: anyone may register apps,
    /// so one account's apps can't take every slot either (Connect slice 1).
    pub lanes_per_developer: usize,
    /// A webhook answering slower than this counts against its app's breaker as if it
    /// hadn't answered: answers just under the timeout would otherwise hold lanes for
    /// free.
    pub slow_answer: Duration,
    /// Webhooks timing out, refusing connections or answering slowly this many times in
    /// a row hold back the app's lanes...
    pub breaker_after: u32,
    /// ...for this long, doubling each time it trips again...
    pub breaker_pause: Duration,
    /// ...up to this. Any answer within [`Self::slow_answer`] closes it again.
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
    /// How long it has, from then, once it said `later`.
    pub later_timeout: Duration,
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
            // As for one app: an account's five apps together take a quarter at most.
            lanes_per_developer: 16,
            // Half the timeout.
            slow_answer: Duration::from_secs(5),
            breaker_after: 5,
            breaker_pause: Duration::from_secs(30),
            breaker_max_pause: min(10),
            in_flight: 64,
            poll: Duration::from_secs(1),
            development: false,
            interaction_timeout: Duration::from_secs(3),
            later_timeout: Duration::from_secs(LATER_SECONDS.into()),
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

/// Whose a lane is: its app, and the app's developer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Owner {
    app: Uuid,
    developer: Uuid,
}

/// The lanes with an attempt under way, and whose each is.
#[derive(Debug, Default)]
struct InFlight {
    lanes: HashMap<Lane, Owner>,
}

impl InFlight {
    /// May `lane`, of `owner`, start an attempt now? Not if it has one, nor past the
    /// instance's, its developer's, its app's or its installation's bound.
    fn may_start(&self, lane: Lane, owner: Owner, config: &DeliveryConfig) -> bool {
        let of_app = self.lanes.values().filter(|o| o.app == owner.app).count();
        let of_developer = self.held_by(owner.developer);
        let of_installation = self.lanes.keys().filter(|(i, _)| *i == lane.0).count();
        !self.lanes.contains_key(&lane)
            && self.lanes.len() < config.in_flight
            && of_developer < config.lanes_per_developer
            && of_app < config.lanes_per_app
            && of_installation < config.lanes_per_installation
    }

    /// Lanes `developer`'s apps have in flight.
    fn held_by(&self, developer: Uuid) -> usize {
        self.lanes
            .values()
            .filter(|o| o.developer == developer)
            .count()
    }
}

/// Does an attempt that took `took` count against its app's [`Breaker`]? Yes if the
/// webhook `never_answered` (a timeout or a refused connection), or answered, however,
/// slower than [`DeliveryConfig::slow_answer`].
fn strikes(never_answered: bool, took: Duration, config: &DeliveryConfig) -> bool {
    never_answered || took > config.slow_answer
}

/// Holds back an app whose webhooks keep timing out, refusing connections or answering
/// slowly ([`strikes`]), so its retries stop holding slots other apps need. Any quick
/// answer from its webhook, even an error, closes it again: an app that answers quickly
/// costs no one anything.
#[derive(Debug, Default, Clone, Copy)]
struct Breaker {
    /// Strikes ([`strikes`]) in a row.
    strikes: u32,
    /// Times it tripped since the webhook last answered.
    trips: u32,
    open_until: Option<Instant>,
}

impl Breaker {
    fn is_open(&self, now: Instant) -> bool {
        self.open_until.is_some_and(|until| now < until)
    }

    /// After an attempt: `struck` if it counts against the app ([`strikes`]).
    fn record(&mut self, struck: bool, now: Instant, config: &DeliveryConfig) {
        if !struck {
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
    developer_id: Uuid,
    /// Its lane: its channel, none, or an interaction's own.
    lane: Option<Uuid>,
    due: bool,
    /// When it's due: among waiting heads, the oldest goes first ([`next_to_start`]).
    due_at: OffsetDateTime,
    /// An interaction: started before other events of developers holding as many lanes.
    urgent: bool,
}

impl Head {
    fn lane(&self) -> Lane {
        (self.installation_id, self.lane)
    }

    fn owner(&self) -> Owner {
        Owner {
            app: self.app_id,
            developer: self.developer_id,
        }
    }
}

/// Which of the `waiting` heads starts next, if any may ([`InFlight::may_start`]): the
/// one whose developer holds the fewest lanes, then an interaction, then the one due
/// longest, then the oldest event. Fair across developers: anyone may register apps,
/// so a few accounts answering just under [`DeliveryConfig::slow_answer`] could
/// otherwise keep every lane as each frees; this way a developer with nothing in flight
/// gets the next lane that frees, waiting one slow answer at most.
fn next_to_start(waiting: &[Head], in_flight: &InFlight, config: &DeliveryConfig) -> Option<usize> {
    waiting
        .iter()
        .enumerate()
        .filter(|(_, h)| in_flight.may_start(h.lane(), h.owner(), config))
        .min_by_key(|(_, h)| {
            let held = in_flight.held_by(h.developer_id);
            (held, !h.urgent, h.due_at, h.id)
        })
        .map(|(i, _)| i)
}

/// Each lane's first waiting event, for apps with a webhook address.
const HEADS: &str = concat!(
    queue::heads!(""),
    "SELECT e.id, e.installation_id, e.app_id, a.developer_id, ",
    queue::lane!(),
    " AS lane, e.next_attempt_at <= now() AS due, e.next_attempt_at AS due_at, \
     e.type = 'interaction' AS urgent \
     FROM heads e JOIN apps a ON a.id = e.app_id WHERE a.webhook_url IS NOT NULL"
);

impl Sender {
    async fn run(self: Arc<Self>) {
        let shutdown = self.state.shutdown.clone();
        loop {
            tokio::select! {
                biased;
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
        queue::expire(&self.state.pool, config.dead_after).await?;
        sqlx::query("DELETE FROM app_events WHERE dead_at < now() - make_interval(secs => $1)")
            .bind(config.keep_dead.as_secs_f64())
            .execute(&self.state.pool)
            .await?;
        queue::expire_interactions(&self.state.pool).await?;
        self.state.kept_answers.sweep(Instant::now());
        let heads: Vec<Head> = sqlx::query_as(HEADS).fetch_all(&self.state.pool).await?;
        // The server stopped meanwhile: what waits is for the next one to send.
        if self.state.shutdown.is_cancelled() {
            return Ok(());
        }
        let now = Instant::now();
        let paused: HashSet<Uuid> = self
            .breakers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(_, b)| b.is_open(now))
            .map(|(app, _)| *app)
            .collect();
        let mut waiting: Vec<Head> = heads
            .into_iter()
            .filter(|h| h.due && !paused.contains(&h.app_id))
            .collect();
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(next) = next_to_start(&waiting, &in_flight, config) {
            let head = waiting.swap_remove(next);
            let (lane, owner) = (head.lane(), head.owner());
            in_flight.lanes.insert(lane, owner);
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
        let config = &self.state.config.delivery;
        let started = Instant::now();
        let outcome = self.send(&event).await;
        let never_answered = matches!(&outcome, Err(f) if f.slow);
        let took = started.elapsed();
        let struck = strikes(never_answered, took, config);
        self.breakers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(event.app_id)
            .or_default()
            .record(struck, Instant::now(), config);
        match outcome {
            Ok(()) => queue::delivered(pool, &event, took).await,
            Err(f) => {
                let how = queue::Failed {
                    why: &f.why,
                    problem: f.problem,
                    took: Some(took),
                };
                queue::failed(pool, &event, &how, config).await
            }
        }
    }

    /// Post `event` to its webhook.
    async fn send(&self, event: &Queued) -> Result<(), Failure> {
        let development = self.state.config.delivery.development;
        let address = event
            .webhook_url
            .as_deref()
            .ok_or_else(|| Failure::quick("no webhook address".to_owned(), Problem::Failed))?;
        let refused = |r: guard::Refused| Failure::quick(format!("refused: {r}"), Problem::Blocked);
        let url = guard::check_address(address, development).map_err(refused)?;
        // As when the address was set: it may have been set while the developer was an
        // admin, or behind the API's back.
        if !event.developer_admin && !development {
            guard::check_port(&url).map_err(refused)?;
        }
        let unreadable = |_| Failure::quick("unreadable event".to_owned(), Problem::Unreadable);
        let body = serde_json::to_vec(&event.envelope().map_err(unreadable)?)
            .map_err(|_| Failure::quick("unreadable event".to_owned(), Problem::Unreadable))?;
        let secrets = event
            .secrets(&self.state.config.two_factor_key)
            .map_err(|e| {
                tracing::warn!(error = %e, app = %event.app_id, "a webhook secret doesn't open");
                Failure::quick("no webhook secret".to_owned(), Problem::NoSecret)
            })?;
        let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let timestamp = OffsetDateTime::now_utc().unix_timestamp();
        let signature = signing::header(&secrets, timestamp, &body);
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
            Ok(r) => {
                let status = r.status().as_u16();
                Err(Failure::quick(
                    format!("HTTP {status}"),
                    Problem::Http(status),
                ))
            }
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

/// Whether `e` was the TLS handshake failing: rustls's error somewhere among its causes.
/// An `io::Error` wrapping another error skips it in `source()`, so it's looked into
/// instead (the TLS connector wraps rustls's error in two of them).
fn tls_failed(e: &reqwest::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cause {
        if c.is::<rustls::Error>() {
            return true;
        }
        cause = match c.downcast_ref::<std::io::Error>() {
            Some(io) => io
                .get_ref()
                .map(|inner| inner as &(dyn std::error::Error + 'static)),
            None => c.source(),
        };
    }
    false
}

/// Why an attempt failed: in a few words for the workspace's admins, as a coarse
/// [`Problem`] for the developer's log, and whether the webhook never answered (a
/// timeout or no connection), which counts against its app's [`Breaker`].
struct Failure {
    why: String,
    problem: Problem,
    slow: bool,
}

impl Failure {
    /// Why sending failed: the guard's refusal, the TLS handshake, no connection (refused,
    /// filtered or no route, told alike, whether it took the timeout or not), connected
    /// but no answer in time, or none of those. Connecting is checked before the time:
    /// a connection that timed out reads as no connection, so a closed port and a
    /// filtered one look the same (T74).
    fn of(e: &reqwest::Error) -> Self {
        if let Some(refused) = refused_by_guard(e) {
            Failure::quick(format!("refused: {refused}"), Problem::Blocked)
        } else if tls_failed(e) {
            Failure::quick("TLS failed".to_owned(), Problem::Tls)
        } else if e.is_connect() {
            Failure::slow("couldn't connect", Problem::Unreachable)
        } else if e.is_timeout() {
            Failure::slow("timed out", Problem::Timeout)
        } else {
            Failure::quick("failed".to_owned(), Problem::Failed)
        }
    }

    fn quick(why: String, problem: Problem) -> Self {
        Failure {
            why,
            problem,
            slow: false,
        }
    }

    fn slow(why: &str, problem: Problem) -> Self {
        Failure {
            why: why.to_owned(),
            problem,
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

    /// A long queue costs no more to look at than a short one: only its lanes count.
    #[sqlx::test(migrations = "./migrations")]
    async fn finding_what_to_send_reads_only_each_lanes_first_event(pool: sqlx::PgPool) {
        let s = crate::testing::seed_basic(&pool).await;
        let app = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO apps (id, manifest_id, developer_id, webhook_url, webhook_secret) \
             VALUES ($1, 'com.example.busy', $2, 'https://example.com/', 'unused')",
        )
        .bind(app)
        .bind(s.alice.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
        // Three installations, each with 10,000 events over four lanes (three channels
        // and none), and an interaction.
        sqlx::query(
            "INSERT INTO app_events (id, installation_id, app_id, workspace_id, channel_id, type, data) \
             SELECT gen_random_uuid(), ('00000000-0000-0000-0000-00000000000' || i)::uuid, $1, $2, \
                    CASE WHEN n % 4 > 0 THEN ('10000000-0000-0000-0000-00000000000' || n % 4)::uuid END, \
                    CASE WHEN n = 5000 THEN 'interaction' ELSE 'message.created' END, \
                    jsonb_build_object('text', repeat('x', 200)) \
             FROM generate_series(1, 10000) n, generate_series(1, 3) i",
        )
        .bind(app)
        .bind(s.ws_a.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("ANALYZE app_events")
            .execute(&pool)
            .await
            .unwrap();

        let heads: Vec<Head> = sqlx::query_as(HEADS).fetch_all(&pool).await.unwrap();
        assert_eq!(heads.len(), 3 * 5);
        assert_eq!(heads.iter().filter(|h| h.urgent).count(), 3);
        assert_eq!(heads.iter().filter(|h| h.lane.is_none()).count(), 3);
        let firsts: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT e.id FROM app_events e WHERE NOT EXISTS (SELECT 1 FROM app_events o \
             WHERE o.installation_id = e.installation_id AND o.ord < e.ord \
             AND o.type = e.type AND o.channel_id IS NOT DISTINCT FROM e.channel_id)",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let found: HashSet<Uuid> = heads.iter().map(|h| h.id).collect();
        assert_eq!(found, firsts.into_iter().map(|(id,)| id).collect());

        let plan: (serde_json::Value,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {HEADS}"
        )))
        .fetch_one(&pool)
        .await
        .unwrap();
        let plan = &plan.0[0]["Plan"];
        let pages = plan["Shared Hit Blocks"].as_u64().unwrap()
            + plan["Shared Read Blocks"].as_u64().unwrap();
        assert!(pages < 200, "read {pages} pages for 15 lanes");
    }

    fn lane(installation: u128, channel: Option<u128>) -> Lane {
        (Uuid::from_u128(installation), channel.map(Uuid::from_u128))
    }

    /// `app`, by a developer of its own.
    fn of(app: u128) -> Owner {
        Owner {
            app: Uuid::from_u128(app),
            developer: Uuid::from_u128(app + 1_000_000),
        }
    }

    #[test]
    fn one_app_cant_take_every_slot() {
        let config = DeliveryConfig {
            in_flight: 4,
            lanes_per_app: 2,
            lanes_per_installation: 4,
            ..DeliveryConfig::default()
        };
        let (slow, other) = (of(100), of(200));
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
        let app = of(100);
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
    fn one_developers_apps_cant_hold_every_lane() {
        let config = DeliveryConfig {
            in_flight: 8,
            lanes_per_developer: 4,
            lanes_per_app: 2,
            lanes_per_installation: 2,
            ..DeliveryConfig::default()
        };
        let developer = Uuid::from_u128(7);
        let app = |n: u128| Owner {
            app: Uuid::from_u128(n),
            developer,
        };
        let mut f = InFlight::default();
        // Two apps, each at its own bound: the developer's four.
        for (installation, n) in [(1, 1), (2, 1), (3, 2), (4, 2)] {
            assert!(f.may_start(lane(installation, None), app(n), &config));
            f.lanes.insert(lane(installation, None), app(n));
        }
        // A third app of theirs, with room of its own, gets none.
        assert!(!f.may_start(lane(5, None), app(3), &config));
        // Someone else's does.
        assert!(
            f.may_start(lane(6, None), of(9), &config),
            "room for others"
        );
    }

    /// A due head of `owner`'s, in the lane of installation `installation`, due `due`
    /// seconds after an arbitrary start.
    fn head(event: u128, installation: u128, owner: Owner, due: i64, urgent: bool) -> Head {
        Head {
            id: Uuid::from_u128(event),
            installation_id: Uuid::from_u128(installation),
            app_id: owner.app,
            developer_id: owner.developer,
            lane: None,
            due: true,
            due_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(due),
            urgent,
        }
    }

    #[test]
    fn a_newcomer_goes_before_a_developer_holding_lanes() {
        let config = DeliveryConfig::default();
        let (busy, newcomer) = (of(1), of(2));
        let mut f = InFlight::default();
        for installation in 10..13 {
            f.lanes.insert(lane(installation, None), busy);
        }
        // The busy developer's head is older and urgent; the newcomer still goes first.
        let waiting = [head(1, 20, busy, 0, true), head(2, 30, newcomer, 60, false)];
        assert_eq!(next_to_start(&waiting, &f, &config), Some(1));
    }

    #[test]
    fn ties_go_to_the_oldest_due_time_not_the_installation() {
        let config = DeliveryConfig::default();
        let f = InFlight::default();
        // The lower installation id is due later: it waits.
        let waiting = [head(1, 1, of(1), 30, false), head(2, 9, of(2), 10, false)];
        assert_eq!(next_to_start(&waiting, &f, &config), Some(1));
        // Within one developer and due time, an interaction goes first.
        let waiting = [head(1, 1, of(1), 10, false), head(2, 9, of(1), 10, true)];
        assert_eq!(next_to_start(&waiting, &f, &config), Some(1));
    }

    /// Four accounts each holding their share of a full instance, answering just under
    /// the slow mark (never a strike): when a lane frees, an honest developer's waiting
    /// event takes it, not an attacker's next.
    #[test]
    fn a_freed_lane_goes_to_whoever_holds_the_fewest() {
        let config = DeliveryConfig {
            in_flight: 8,
            lanes_per_developer: 2,
            ..DeliveryConfig::default()
        };
        let attackers: Vec<Owner> = (1..=4).map(of).collect();
        let honest = of(9);
        let mut f = InFlight::default();
        let mut waiting = Vec::new();
        for (n, attacker) in (0u128..).zip(&attackers) {
            for k in 0..2 {
                f.lanes.insert(lane(100 + n * 10 + k, None), *attacker);
            }
            // Each has more waiting, all due before the honest event.
            waiting.push(head(n, 200 + n, *attacker, 0, false));
        }
        waiting.push(head(99, 300, honest, 50, false));
        assert_eq!(
            next_to_start(&waiting, &f, &config),
            None,
            "the instance is full"
        );
        f.lanes.remove(&lane(100, None));
        let picked = next_to_start(&waiting, &f, &config).unwrap();
        assert_eq!(waiting[picked].developer_id, honest.developer);
    }

    #[test]
    fn slow_answers_trip_the_breaker() {
        let config = DeliveryConfig {
            breaker_after: 2,
            slow_answer: Duration::from_secs(5),
            ..DeliveryConfig::default()
        };
        let quick = Duration::from_millis(200);
        let slow = Duration::from_millis(5_001);
        assert!(
            !strikes(false, quick, &config),
            "a quick answer, even an error"
        );
        assert!(!strikes(false, config.slow_answer, &config), "at the bound");
        assert!(
            strikes(false, slow, &config),
            "a 2xx just under the timeout"
        );
        assert!(strikes(true, quick, &config), "refused at once");

        let t = Instant::now();
        let mut b = Breaker::default();
        b.record(strikes(false, slow, &config), t, &config);
        b.record(strikes(false, slow, &config), t, &config);
        assert!(b.is_open(t), "answering slowly holds the app back");
        b.record(strikes(false, quick, &config), t, &config);
        assert!(!b.is_open(t), "and a quick answer lets it go");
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
        b.record(true, t, &config);
        assert!(!b.is_open(t), "one timeout isn't a pattern");
        b.record(true, t, &config);
        assert!(b.is_open(t));
        assert!(!b.is_open(t + Duration::from_secs(30)));
        // Again: twice as long, then capped.
        b.record(true, t, &config);
        b.record(true, t, &config);
        assert!(b.is_open(t + Duration::from_secs(59)));
        assert!(!b.is_open(t + Duration::from_secs(60)));
        b.record(true, t, &config);
        b.record(true, t, &config);
        assert!(b.is_open(t + Duration::from_secs(99)));
        assert!(!b.is_open(t + Duration::from_secs(100)), "at most the cap");
        // A quick answer closes it.
        b.record(false, t, &config);
        assert!(!b.is_open(t));
        b.record(true, t, &config);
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
