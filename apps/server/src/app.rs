//! Application state, router and server lifecycle.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use sqlx::PgPool;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use yapp_protocol::live_lines::LINES_SENT_BYTES;

use crate::account::keys as account_keys;
use crate::apps::asks;
use crate::apps::http as apps;
use crate::apps::making::http as making;
use crate::apps::official;
use crate::apps::speaking::http as speaking;
use crate::auth::{LoginBackoff, LoginLimiter};
use crate::client_addr::ClientKey;
use crate::error::AppError;
pub use crate::gifs::GifProvider;
use crate::http;
use crate::hub::Hub;
pub use crate::media::MediaBackend;
use crate::places::Places;
use crate::storage::ObjectStore;

/// Maximum request body size.
pub const MAX_REQUEST_BYTES: usize = 32 * 1024;
/// Per-request timeout for API routes.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Uploads get longer, to move a large file on a slow link; a client that stops
/// sending is cut off sooner ([`crate::attachments::UPLOAD_IDLE`]).
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// Bounded queue per gateway connection (ADR-0004).
pub const GATEWAY_QUEUE: usize = 256;

/// Tunable limits. Defaults follow the threat model (T4, T6).
#[derive(Debug, Clone)]
pub struct Config {
    /// Login attempts per (IP, username) pair.
    pub login_attempts: (usize, Duration),
    /// Login attempts per IP, across usernames.
    pub login_attempts_per_ip: (usize, Duration),
    /// Consecutive failed logins per account before each further attempt must wait.
    pub login_backoff_free: u32,
    /// Longest wait the per-account login delay grows to.
    pub login_backoff_max: Duration,
    /// Message posts per user, across all of the user's sessions.
    pub sends_per_user: (usize, Duration),
    /// New direct conversations a user may start (reopening one doesn't count): keeps
    /// one account from messaging everyone it can reach.
    pub new_conversations_per_user: (usize, Duration),
    /// Frames buffered per gateway connection before it is evicted as slow.
    pub gateway_queue: usize,
    /// Small changes one account may make in a window, of every kind together: blocking,
    /// pinning, reminders, invite links, new channels and workspaces, who is in a private
    /// channel. Far more than anyone does by hand.
    pub changes: (usize, Duration),
    /// How often one person may ask for the lines of panels' live sheets, on all their devices:
    /// eight sheets once a minute, and those of them that fell behind again and again.
    pub line_looks_per_user: (usize, Duration),
    /// How often one person may ask what became of their uses of apps, on all their devices: as
    /// many a minute as they can use, by [`Config::sends_per_user`].
    pub outcomes_asked_per_user: (usize, Duration),
    /// Gateway connections one account may have at once, across its devices: a new one
    /// past that is refused, and those open stay. Closing the oldest instead would have
    /// it reconnect and close the next, without end.
    pub gateways_per_account: usize,
    /// Gateway connections one address (or IPv6 /64) may have that haven't signed in yet.
    pub gateways_waiting_per_address: usize,
    pub hello_timeout: Duration,
    pub ping_interval: Duration,
    pub idle_timeout: Duration,
    /// Longest a single gateway write may block before the connection is dropped (a
    /// client that stops reading must not hold a task and socket forever).
    pub send_timeout: Duration,
    /// Resume gap beyond which the server sends `channel.reset` instead of replaying:
    /// messages behind in a channel, or, to a client with threads, summaries changed.
    pub replay_reset_threshold: i64,
    /// Where uploaded files are stored (ADR-0011, local disk). `serve` puts it under
    /// `--data-dir`; the default, for tests, is in the system temp directory.
    pub objects_dir: std::path::PathBuf,
    /// Largest file one upload may be.
    pub max_attachment_bytes: u64,
    /// The address people outside reach this server at (`--public-origin`), sent in
    /// `ready` so clients put it in invite links. A bare origin: `config::public_origin`
    /// checks it.
    pub public_origin: Option<String>,
    /// Where the invite page sends people to download the app (`--downloads-url`,
    /// checked by `config::downloads_url`); none leaves the download links out.
    pub downloads_url: Option<String>,
    /// Owners of workspaces an instance admin allowed may make sign-up links
    /// (`--workspace-sign-up`, beta slice 4).
    pub workspace_sign_up: bool,
    /// Accounts made by all workspaces' sign-up links together in an hour: a ceiling for
    /// a raid from many addresses. Only sign-ups that worked count; the operator's own
    /// invites don't.
    pub workspace_sign_ups_per_hour: usize,
    /// Accounts made by any one workspace's sign-up links in an hour.
    pub sign_ups_per_workspace_per_hour: usize,
    /// The most accounts of people this server takes, whoever invites them; 0 is no limit.
    /// Nobody who has an account is ever shut out by it.
    pub most_accounts: u32,
    /// The most megabits a second each shared screen may use. It's told to the apps in calls,
    /// which keep to it.
    pub most_share_mbit: u32,
    /// How long a voice seat outlives its device's dropped connection.
    pub voice_grace: Duration,
    /// How long a seat at a game outlives its device's dropped connection.
    pub game_seat_grace: Duration,
    /// How long a temporary room stays with nobody in voice in it, and how often the open
    /// ones are looked at (docs/plans/2026-12-22-temporary-rooms.md).
    pub room_empty_for: Duration,
    pub rooms_every: Duration,
    /// How often the server looks for looks and names `yapp-server admin looks` changed.
    pub looks_every: Duration,
    /// How often the server looks for recovery codes that `yapp-server admin recovery-code`
    /// made, to tell whose they are.
    pub recovery_told_every: Duration,
    /// Rooms one person may make or rename: each redraws everyone's channel list.
    pub rooms_per_user: (usize, Duration),
    /// Times one person may add the same other person to a room or take them out of one:
    /// each time out makes that person's apps connect again.
    pub room_moves_per_person: (usize, Duration),
    /// The media server carrying voice audio (M2a slice 2); without one, voice seats
    /// come without a way to connect audio.
    pub media: Option<Arc<dyn MediaBackend>>,
    /// How often the media server's rooms are checked against the seats.
    pub media_reconcile: Duration,
    /// How often those with passes from before they may send less are looked at. When the
    /// media server says that one of them came in, that's looked at at once.
    pub older_passes_look: Duration,
    /// Messages the media server may send us, from each address.
    pub media_events_per_address: (usize, Duration),
    /// How long after its start the server waits for people still in a call to take their
    /// seats back ([`crate::voice::restart`]).
    pub voice_reclaim: Duration,
    /// How long a bot that plays in a voice room stays when nobody is there.
    pub bot_alone_for: Duration,
    /// How often what everyone in a call, or at a game, may do is read again, whatever has or hasn't
    /// told us of a change ([`crate::voice::rights`]).
    pub voice_recheck: Duration,
    /// The GIF search provider (M1.5 slice 6); without one, there's no GIF search.
    pub gifs: Option<Arc<dyn GifProvider>>,
    /// Cards for links to GitHub (docs/plans/2026-12-22-github-cards.md); without it, links
    /// are only links and nothing is asked of GitHub. `serve` has it unless
    /// `--no-link-cards`; the default, for tests, doesn't.
    pub link_cards: Option<Arc<crate::link_cards::LinkCards>>,
    /// GIF searches and trending pages per user: each costs a call to the provider.
    pub gif_searches_per_user: (usize, Duration),
    /// Calls a user may start in conversations (joining one going on doesn't count):
    /// each rings every device of everyone else in the conversation.
    pub calls_per_user: (usize, Duration),
    /// Changes per user that show them louder to others in voice: unmuting, undeafening,
    /// starting or switching a share. Each tells every reader of the channel. Going
    /// quieter is never limited.
    pub voice_changes_per_user: (usize, Duration),
    /// Cameras on at once in one call (`camera.v1`): turning on one more is refused.
    pub voice_max_cameras: usize,
    /// Round trips a user may report in calls (`voice.ping.v1`): each reaches everyone
    /// in the call. Apps report every 5 s; this leaves room for a rejoin or two.
    pub voice_pings_per_user: (usize, Duration),
    /// How long reported round trips are gathered before a room's go out together.
    pub voice_ping_batch: Duration,
    /// How old a reported round trip may be and still go out.
    pub voice_ping_stale: Duration,
    /// Signals a user may send for direct calls (`calls.direct.v1`), and offers their
    /// joins may cause: each reaches the other device in the call. A call needs a join
    /// and an offer or an answer; this leaves room for retries and a few rejoins.
    pub call_signals_per_user: (usize, Duration),
    /// Forum posts a user may start (replies count as messages only): each lands at the
    /// top of a forum's list for everyone.
    pub forum_posts_per_user: (usize, Duration),
    /// Reports a user may make: each lands in moderators' queues.
    pub reports_per_user: (usize, Duration),
    /// Friend requests a user may send, counted before the name is looked up, so
    /// probing names costs as much as asking (docs/plans/2026-12-20-friends.md).
    pub friend_requests_per_user: (usize, Duration),
    /// Requests to move, disconnect or mute people in voice, per host.
    pub voice_hosting_per_user: (usize, Duration),
    /// Moves between voice rooms members put one person through, all members together.
    pub voice_moves_per_person: (usize, Duration),
    /// Sounds one person may play in calls, and everyone in one room together
    /// (`soundboard.v1`): never two at once in a room, whatever this says.
    pub sounds_per_user: (usize, Duration),
    pub sounds_per_room: (usize, Duration),
    /// Reactions one person may throw in a call (`voice.react.v1`).
    pub call_reactions_per_user: (usize, Duration),
    /// Changes one person may make to roles, giving and taking them included.
    pub role_changes_per_user: (usize, Duration),
    /// Times a user may choose people to talk aside to in a call, or begin talking to them
    /// (`voice.aside.v1`) or to a bot (`voice.ask.v1`): everyone who sees the call is told of
    /// each.
    pub asides_per_user: (usize, Duration),
    /// Edits and cursors one person may send, and pages they may open, over a window
    /// (`docs.live.v1`). An app sends one or two each 150 ms.
    pub doc_edits_per_user: (usize, Duration),
    /// Characters one person may send to be kept in docs, as edits and as whole pages.
    pub doc_chars_per_user: (usize, Duration),
    /// Times a person may have what they missed of a doc read from the database, at its largest
    /// (4 MB): smaller ones count for as much as they are.
    pub doc_catch_ups_per_user: (usize, Duration),
    /// How often it's looked for docs that are due a version, and for edits kept for long enough.
    pub doc_upkeep_every: Duration,
    /// How many bytes of docs are held in memory for those who read and write them, about. No
    /// more are opened then.
    pub docs_in_memory: usize,
    /// Times a user may sit down at a game in a channel (`games.together.v1`): everyone who
    /// reads the channel is told of each. Getting up is never limited.
    pub game_seats_per_user: (usize, Duration),
    /// Times a user's game may say how it goes (`games.score.v1`): everyone who reads the
    /// channel is told of each. An app says it every two seconds at most.
    pub game_scores_per_user: (usize, Duration),
    /// Connections to games' tables an account may open, over a window: each one tells
    /// everybody at the table who is there.
    pub game_tables_per_user: (usize, Duration),
    /// Games' tables with more than one person, on the whole server.
    pub most_game_tables: usize,
    /// What those tables send in a second, all together, in bytes.
    pub game_tables_send: usize,
    /// How often somebody at a table with others is asked for a sign of life, and how long it
    /// may take: whoever leads and is gone is waited for no longer than that.
    pub game_table_ping: Duration,
    pub game_table_silent: Duration,
    /// Crash reports an account may send (beta slice 8), and the whole server takes in
    /// a day, whoever sends them: a bound on the disk they fill.
    pub crash_reports_per_user: (usize, Duration),
    /// Crash reports kept from one account in a day: a small share of the server's, so
    /// a few accounts can't spend it all.
    pub crash_reports_per_user_per_day: usize,
    pub crash_reports_per_day: usize,
    /// Answers about calls an account may send (`call_answers`). Our app asks once a week, on
    /// each device; more would let one account outvote the rest on a small server.
    pub call_answers_per_user: (usize, Duration),
    /// How long a call rings someone who doesn't answer or decline.
    pub ring_timeout: Duration,
    /// How long someone in a conversation's call is left in peace before it may ring them
    /// again (`calls.again.v1`).
    pub ring_rests: crate::calls::RingRests,
    /// Reverse proxies whose `X-Forwarded-For` names the client (`--trusted-proxy`).
    pub trusted_proxies: crate::client_addr::TrustedProxies,
    /// IPv6 ranges where each address, not each /64, is one client (`--per-address-ipv6`).
    pub per_address_ipv6: crate::client_addr::PerAddressIpv6,
    /// What each app installation may do through the bot API (ADR-0016 section 6); an
    /// app's manifest may ask for less.
    pub bot_limits: crate::apps::limits::Budget,
    /// How often at most those who look at a panel are told that it has a new page.
    pub panel_told_every: Duration,
    /// How often at most people are told that an agent does something else for a job
    /// (`agents.doing.v1`).
    pub agent_doing_told_every: Duration,
    /// How long what an agent says it does holds, if it doesn't say it again.
    pub agent_doing_holds: Duration,
    /// How events reach bots (ADR-0016 section 6).
    pub delivery: crate::apps::delivery::DeliveryConfig,
    /// How often scheduled messages that are due go out (#165), and reminders come due
    /// (beta slice 9).
    pub scheduled_every: Duration,
    /// How often deleted accounts past their grace period are emptied, and their
    /// messages deleted if they asked (beta slice 7).
    pub account_every: Duration,
    /// How often apps that are open are looked at whose session another process ended.
    pub sessions_every: Duration,
    /// Where exports of people's data are built and kept, and how often (beta slice 7).
    pub exports: crate::account::export::ExportConfig,
    /// Tests only: holds joins of conversations' calls between their checks and the hub.
    pub call_join_pause: Option<Arc<crate::calls::JoinPause>>,
    /// Seals two-step sign-in secrets (`--two-factor-key-file`). `serve` reads it from its
    /// file; the default, for tests, is random for each process.
    pub two_factor_key: crate::two_factor::Key,
    /// Posts through one incoming webhook, and through all of a workspace's together
    /// (docs/plans/2026-12-19-webhooks.md).
    pub webhook_posts: (usize, Duration),
    pub webhook_posts_per_workspace: (usize, Duration),
    /// Off (`--no-incoming-webhooks`): every webhook answers `503`; managing them still
    /// works. The operator's kill switch.
    pub incoming_webhooks: bool,
    /// Who may register apps (`--app-registration`): everyone by default.
    pub app_registration: crate::apps::developers::AppRegistration,
    /// On (`--mcp`): personal AI tokens and the MCP server (ADR-0020), and `mcp.v1` is
    /// listed. Off by default: the operator's switch is opt-in. Off, making a token,
    /// turning a workspace's AI tools on and every use of a token answer `503`.
    pub mcp: bool,
    /// On (`--docs`): workspaces have docs (docs/plans/2026-12-27-docs.md), and `docs.v1` and
    /// what goes with it are listed. Off by default. Off, their routes answer as unknown ones,
    /// and what's stored of them is left as it is.
    pub docs: bool,
    /// Whether a bot may ask people for a yes (ADR-0016's amendment of 2026-12-28). Off until the app
    /// shows the card, which turns it on here, for every server: it's ours and not the operator's,
    /// so there's no flag. Off, a new ask answers `503` and no bot is told of `asks.v1`. All else
    /// of it goes on: what was asked before is answered, taken and taken back.
    pub asks: bool,
    /// Failed AI token lookups per address (ADR-0020 §5): someone trying made-up tokens.
    pub ai_token_failures_per_address: (usize, Duration),
    /// Requests to `/v1/mcp` per AI token, and per person across their tokens (ADR-0020
    /// §5), in memory as the bot API's are.
    pub mcp_calls_per_token: (usize, Duration),
    pub mcp_calls_per_person: (usize, Duration),
    /// The daily caps, counted from the activity table so a restart doesn't reset them.
    pub mcp_daily: crate::mcp::DailyCaps,
    /// Link codes tried from one address, right or wrong ([`crate::apps::making`]).
    pub link_codes_per_ip: (usize, Duration),
    /// Test events (`app.ping`) one person may send one app (Connect slice 2).
    pub test_events_per_caller: (usize, Duration),
    /// YAPP's own bots: whether they're on, and where their process finds its key.
    pub official_bots: crate::apps::official::OfficialBots,
    /// Rows the bot API's refusals of one installation's requests may add to its app's
    /// log: a bot hammering a refusal writes one now and then, not one a request.
    pub app_log_api_errors: (usize, Duration),
    /// The domain passkeys belong to (`--passkey-domain`); none, and there are none:
    /// `passkeys.v1` isn't listed and its routes don't exist.
    pub passkeys: Option<crate::passkeys::Site>,
    /// How long a passkey page works, and the code it hands back.
    pub passkey_page_life: Duration,
    pub passkey_code_life: Duration,
}

impl Config {
    /// Whether workspaces may have agents ([`crate::apps::agents`]): they read docs, and go by the
    /// workspace's switch for AI tools.
    pub fn agents(&self) -> bool {
        self.docs && self.mcp
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            login_attempts: (10, Duration::from_secs(60)),
            login_attempts_per_ip: (30, Duration::from_secs(60)),
            login_backoff_free: 5,
            login_backoff_max: Duration::from_secs(300),
            sends_per_user: (20, Duration::from_secs(10)),
            new_conversations_per_user: (20, Duration::from_secs(60 * 60)),
            gateway_queue: GATEWAY_QUEUE,
            changes: (60, Duration::from_secs(60)),
            line_looks_per_user: (120, Duration::from_secs(60)),
            outcomes_asked_per_user: (120, Duration::from_secs(60)),
            gateways_per_account: 20,
            // Everyone behind one address may reconnect at once after a restart; each
            // waits only a moment.
            gateways_waiting_per_address: 64,
            hello_timeout: Duration::from_secs(5),
            ping_interval: Duration::from_secs(20),
            idle_timeout: Duration::from_secs(60),
            send_timeout: Duration::from_secs(10),
            replay_reset_threshold: 500,
            objects_dir: std::env::temp_dir().join("yapp-objects"),
            max_attachment_bytes: 25 * 1024 * 1024,
            public_origin: None,
            workspace_sign_up: false,
            downloads_url: None,
            workspace_sign_ups_per_hour: 30,
            sign_ups_per_workspace_per_hour: 10,
            most_accounts: crate::invites::MOST_ACCOUNTS,
            most_share_mbit: crate::media::MOST_SHARE_MBIT,
            voice_grace: crate::voice::DEFAULT_GRACE,
            game_seat_grace: crate::games::seats::DEFAULT_GRACE,
            room_empty_for: crate::rooms::DEFAULT_EMPTY_FOR,
            rooms_every: crate::rooms::LOOK_EVERY,
            looks_every: crate::looks::operator::TOLD_EVERY,
            recovery_told_every: crate::recovery::by_operator::TOLD_EVERY,
            rooms_per_user: (10, Duration::from_secs(10 * 60)),
            room_moves_per_person: (4, Duration::from_secs(10 * 60)),
            media: None,
            media_reconcile: crate::media::RECONCILE_EVERY,
            older_passes_look: crate::media::LOOK_EVERY,
            // A thousand people coming back at once, with every kind of message it has.
            media_events_per_address: (10_000, Duration::from_secs(60)),
            voice_reclaim: crate::voice::restart::MOMENT,
            bot_alone_for: crate::apps::speaking::ALONE_FOR,
            voice_recheck: crate::voice::rights::READ_AGAIN_EVERY,
            gifs: None,
            link_cards: None,
            gif_searches_per_user: (30, Duration::from_secs(60)),
            // Five in five minutes: retrying someone who doesn't pick up a few times
            // stays free, while ringing anyone over and over is held to one a minute.
            calls_per_user: (5, Duration::from_secs(5 * 60)),
            voice_changes_per_user: (20, Duration::from_secs(10)),
            voice_max_cameras: crate::voice::MAX_CAMERAS,
            voice_pings_per_user: (6, Duration::from_secs(20)),
            voice_ping_batch: crate::voice::PING_BATCH,
            voice_ping_stale: crate::voice::PING_STALE,
            call_signals_per_user: (
                yapp_protocol::direct_calls::SIGNALS_PER_MINUTE,
                Duration::from_secs(60),
            ),
            forum_posts_per_user: (10, Duration::from_secs(60 * 60)),
            reports_per_user: (10, Duration::from_secs(60 * 60)),
            friend_requests_per_user: (10, Duration::from_secs(60 * 60)),
            voice_hosting_per_user: (30, Duration::from_secs(60)),
            voice_moves_per_person: (3, Duration::from_secs(60)),
            sounds_per_user: (1, yapp_protocol::soundboard::ONE_EVERY),
            sounds_per_room: (6, Duration::from_secs(60)),
            call_reactions_per_user: (yapp_protocol::thrown::MOST, yapp_protocol::thrown::EVERY),
            role_changes_per_user: (30, Duration::from_secs(60)),
            // Someone tapping the key as fast as they can.
            asides_per_user: (20, Duration::from_secs(10)),
            // Two devices that write without a pause, and half as much again.
            doc_edits_per_user: (400, Duration::from_secs(10)),
            // The longest page ten times over.
            doc_chars_per_user: (10 * yapp_domain::MAX_DOC_CHARS, Duration::from_secs(60)),
            // All a device may have open, and half as many again.
            doc_catch_ups_per_user: (30, Duration::from_secs(60)),
            doc_upkeep_every: Duration::from_secs(60),
            // Over a hundred pages of the longest kind that are written in without a pause.
            docs_in_memory: 128 * 1024 * 1024,
            game_seats_per_user: (20, Duration::from_secs(60)),
            game_scores_per_user: (40, Duration::from_secs(60)),
            game_tables_per_user: (20, Duration::from_secs(60)),
            most_game_tables: crate::games::tables::MOST_TABLES,
            game_tables_send: crate::games::tables::ALL_SEND,
            game_table_ping: Duration::from_secs(5),
            game_table_silent: Duration::from_secs(15),
            crash_reports_per_user: (10, Duration::from_secs(60 * 60)),
            crash_reports_per_user_per_day: 20,
            crash_reports_per_day: 500,
            call_answers_per_user: (2, Duration::from_secs(24 * 60 * 60)),
            ring_timeout: crate::calls::RING_TIMEOUT,
            ring_rests: Default::default(),
            trusted_proxies: Default::default(),
            per_address_ipv6: Default::default(),
            bot_limits: Default::default(),
            panel_told_every: crate::apps::panels::TOLD_EVERY,
            agent_doing_told_every: crate::apps::agents::doing::TOLD_EVERY,
            agent_doing_holds: Duration::from_secs(u64::from(
                yapp_protocol::agent_doing::HOLDS_FOR_S,
            )),
            delivery: Default::default(),
            scheduled_every: crate::scheduled::SEND_EVERY,
            account_every: crate::account::deletion::EVERY,
            sessions_every: Duration::from_secs(10),
            exports: Default::default(),
            call_join_pause: None,
            two_factor_key: random_two_factor_key(),
            webhook_posts: (30, Duration::from_secs(60)),
            webhook_posts_per_workspace: (120, Duration::from_secs(60)),
            incoming_webhooks: true,
            app_registration: Default::default(),
            mcp: false,
            docs: false,
            asks: false,
            ai_token_failures_per_address: (20, Duration::from_secs(60)),
            mcp_calls_per_token: (30, Duration::from_secs(60)),
            mcp_calls_per_person: (60, Duration::from_secs(60)),
            mcp_daily: crate::mcp::DailyCaps::default(),
            link_codes_per_ip: (10, Duration::from_secs(10 * 60)),
            test_events_per_caller: (10, Duration::from_secs(60)),
            official_bots: Default::default(),
            app_log_api_errors: (30, Duration::from_secs(60)),
            passkeys: None,
            passkey_page_life: Duration::from_secs(yapp_protocol::passkeys::PAGE_SECONDS),
            passkey_code_life: Duration::from_secs(yapp_protocol::passkeys::CODE_SECONDS),
        }
    }
}

fn random_two_factor_key() -> crate::two_factor::Key {
    // Only when the OS has no random numbers, where nothing else would work either.
    #[allow(clippy::expect_used)]
    crate::two_factor::Key::random().expect("os rng")
}

/// Shared state for handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub hub: Arc<Hub>,
    /// Per-(IP, username) login limiter.
    pub login_limiter: Arc<LoginLimiter>,
    /// Per-IP login limiter.
    pub login_ip_limiter: Arc<LoginLimiter>,
    /// Passkey pages under way, and their answers waiting for the app.
    pub passkey_pages: Arc<crate::passkeys::pages::Pages>,
    /// The ceilings for workspace sign-up links ([`Config::workspace_sign_ups_per_hour`]).
    pub sign_up_ceilings: Arc<crate::sign_up_ceiling::SignUpCeilings>,
    /// Per-account delay after repeated failed logins.
    pub login_backoff: Arc<LoginBackoff>,
    pub send_limiter: Arc<LoginLimiter>,
    pub conversation_limiter: Arc<LoginLimiter>,
    pub gif_limiter: Arc<LoginLimiter>,
    pub call_limiter: Arc<LoginLimiter>,
    pub voice_limiter: Arc<LoginLimiter>,
    pub voice_ping_limiter: Arc<LoginLimiter>,
    pub call_signal_limiter: Arc<LoginLimiter>,
    pub forum_post_limiter: Arc<LoginLimiter>,
    pub report_limiter: Arc<LoginLimiter>,
    pub friend_request_limiter: Arc<LoginLimiter>,
    /// Waves that rest until they're answered, by who waved at whom.
    pub wave_limiter: Arc<LoginLimiter>,
    /// Small changes per account ([`Config::changes`]).
    pub change_limiter: Arc<LoginLimiter>,
    /// Stopping agents: of its own, so that no other change uses it up.
    pub(crate) agent_stop_limiter: Arc<LoginLimiter>,
    pub line_look_limiter: Arc<LoginLimiter>,
    pub outcome_limiter: Arc<LoginLimiter>,
    pub voice_host_limiter: Arc<LoginLimiter>,
    /// Times each person was moved between voice rooms by members.
    pub voice_moved_limiter: Arc<LoginLimiter>,
    pub sound_limiter: Arc<LoginLimiter>,
    pub call_reaction_limiter: Arc<LoginLimiter>,
    pub role_limiter: Arc<LoginLimiter>,
    pub aside_limiter: Arc<LoginLimiter>,
    pub doc_edit_limiter: Arc<LoginLimiter>,
    /// The docs people write in now.
    pub docs_live: Arc<crate::docs::live::LiveDocs>,
    pub game_seat_limiter: Arc<LoginLimiter>,
    pub game_score_limiter: Arc<LoginLimiter>,
    pub table_limiter: Arc<LoginLimiter>,
    pub room_limiter: Arc<LoginLimiter>,
    pub room_people_limiter: Arc<LoginLimiter>,
    pub crash_report_limiter: Arc<LoginLimiter>,
    /// Crash reports kept from each account, and from every account together, over a
    /// rolling day; and which crashes each account sent today.
    pub crash_report_daily: Arc<LoginLimiter>,
    pub crash_report_ceiling: Arc<LoginLimiter>,
    pub crash_reports_seen: Arc<crate::crash_reports::Seen>,
    pub call_answer_limiter: Arc<LoginLimiter>,
    /// The bot API's per-installation limits.
    pub bot_limiter: Arc<crate::apps::limits::BotLimiter>,
    /// Rung after a change queues events for bots, so webhooks go out at once.
    pub events_waiting: Arc<tokio::sync::Notify>,
    /// Bumped after a change queues events for bots, so the bot gateway's connections
    /// look at once.
    pub bot_events: Arc<tokio::sync::watch::Sender<u64>>,
    /// Rung when bots may play in other voice rooms than before ([`crate::apps::speaking`]).
    pub speaking_changed: Arc<tokio::sync::watch::Sender<()>>,
    /// What bots said only to one person, for an app that was offline when it came.
    pub kept_answers: Arc<crate::apps::kept_answers::KeptAnswers>,
    /// The bot gateway's connections, one per installation.
    pub bot_gateways: Arc<crate::apps::gateway::BotGateways>,
    /// Whose turn it is to say what an agent does.
    pub(crate) agent_doing_turns: Arc<crate::apps::agents::doing::Turns>,
    /// Under what agents hear who reads something ([`crate::apps::agents`]).
    pub(crate) readers_key: Arc<tokio::sync::OnceCell<[u8; 32]>>,
    /// Who looks at which panel.
    pub panel_lookers: Arc<crate::apps::panels::Lookers>,
    /// The channels whose people are being told of its panels.
    pub panel_rounds: Arc<crate::apps::panels::Rounds>,
    /// Who looks at which live sheet, and its newest lines.
    pub watched: Arc<crate::apps::panels::Watched>,
    /// The process that runs YAPP's own bots, if this start let one in.
    pub bots_process: Arc<crate::apps::official::BotsProcess>,
    /// What the pages of games are that come with this server.
    pub shipped_pages: Arc<crate::games::shipped::Digests>,
    /// Who hit a per-user limit lately, for instance admins.
    pub rate_limit_hits: Arc<crate::limits::HitLog>,
    /// Stored files (attachments).
    pub objects: Arc<ObjectStore>,
    /// What stored pictures were found to be.
    pub looked: Arc<crate::picture_check::Looked>,
    /// The media service, when configured.
    pub media: Option<Arc<dyn MediaBackend>>,
    /// Those who may come into a call with a pass that says too much.
    pub(crate) older_passes: Arc<crate::media::OlderPasses>,
    /// Messages from the media server, by address ([`Config::media_events_per_address`]).
    pub media_event_limiter: Arc<LoginLimiter>,
    /// What this run of the server does about calls from before its start.
    pub voice_restart: Arc<crate::voice::restart::Restart>,
    /// In which order people are told what they have scheduled.
    pub scheduled_told: Arc<crate::scheduled::Told>,
    /// GIF search, when a provider is configured.
    pub gifs: Option<Arc<crate::gifs::Gifs>>,
    pub config: Arc<Config>,
    /// Cancelled when the server begins shutting down.
    pub shutdown: CancellationToken,
    /// Gateway socket tasks currently alive (registered or not).
    pub gateway_tasks: Arc<std::sync::atomic::AtomicUsize>,
    /// Gateway connections of each account ([`Config::gateways_per_account`]).
    pub gateway_places: Arc<Places<yapp_domain::UserId>>,
    /// Gateway connections of each address not signed in yet
    /// ([`Config::gateways_waiting_per_address`]).
    pub gateway_waiting: Arc<Places<ClientKey>>,
    /// Games' tables, and each account's connections to them.
    pub tables: Arc<crate::games::tables::Tables>,
    pub table_places: Arc<Places<yapp_domain::UserId>>,
    /// Who was last announced typing where (`typing.v1`).
    pub typing: Arc<crate::typing::Throttle>,
    /// When each workspace was last suggested a lockdown (beta slice 5b).
    pub lockdown_suggested: Arc<crate::peace::Suggested>,
    /// Workspaces whose members are being told that who is there changed.
    pub members_told: Arc<crate::members_told::Rounds>,
    /// Wakes the export builder when someone asks for one (beta slice 7).
    pub exports_wake: Arc<tokio::sync::Notify>,
    /// Posts through each incoming webhook, and each workspace's webhooks together.
    pub webhook_limiter: Arc<LoginLimiter>,
    pub webhook_workspace_limiter: Arc<LoginLimiter>,
    /// Failed AI token lookups, per address.
    pub ai_token_failures: Arc<LoginLimiter>,
    /// Requests to `/v1/mcp`, per token and per person.
    pub mcp_token_limiter: Arc<LoginLimiter>,
    pub mcp_person_limiter: Arc<LoginLimiter>,
    /// Link codes tried ([`Config::link_codes_per_ip`]).
    pub link_code_limiter: Arc<LoginLimiter>,
    /// Test events per app and caller ([`Config::test_events_per_caller`]).
    pub test_event_limiter: Arc<LoginLimiter>,
    /// Bot API refusals logged per installation ([`Config::app_log_api_errors`]).
    pub app_log_limiter: Arc<LoginLimiter>,
}

impl AppState {
    /// Tell both ways of delivery that a change queued events for bots.
    pub(crate) fn events_queued(&self) {
        self.events_waiting.notify_one();
        self.bot_events.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn new(pool: PgPool) -> Self {
        Self::with_config(pool, Config::default())
    }

    pub fn with_config(pool: PgPool, config: Config) -> Self {
        Self {
            pool,
            hub: Arc::new(Hub::new(config.gateway_queue)),
            gateway_places: Places::new(config.gateways_per_account),
            gateway_waiting: Places::new(config.gateways_waiting_per_address),
            tables: crate::games::tables::Tables::new(
                config.most_game_tables,
                config.game_tables_send,
            ),
            table_places: Places::new(crate::games::table_line::MOST_AN_ACCOUNT),
            login_limiter: Arc::new(LoginLimiter::new(
                config.login_attempts.0,
                config.login_attempts.1,
            )),
            passkey_pages: Arc::new(crate::passkeys::pages::Pages::new(
                config.passkey_page_life,
                config.passkey_code_life,
            )),
            login_ip_limiter: Arc::new(LoginLimiter::new(
                config.login_attempts_per_ip.0,
                config.login_attempts_per_ip.1,
            )),
            sign_up_ceilings: Arc::new(crate::sign_up_ceiling::SignUpCeilings::new(
                config.workspace_sign_ups_per_hour,
                config.sign_ups_per_workspace_per_hour,
            )),
            login_backoff: Arc::new(LoginBackoff::new(
                config.login_backoff_free,
                config.login_backoff_max,
            )),
            send_limiter: Arc::new(LoginLimiter::new(
                config.sends_per_user.0,
                config.sends_per_user.1,
            )),
            conversation_limiter: Arc::new(LoginLimiter::new(
                config.new_conversations_per_user.0,
                config.new_conversations_per_user.1,
            )),
            gif_limiter: Arc::new(LoginLimiter::new(
                config.gif_searches_per_user.0,
                config.gif_searches_per_user.1,
            )),
            call_limiter: Arc::new(LoginLimiter::new(
                config.calls_per_user.0,
                config.calls_per_user.1,
            )),
            voice_limiter: Arc::new(LoginLimiter::new(
                config.voice_changes_per_user.0,
                config.voice_changes_per_user.1,
            )),
            voice_ping_limiter: Arc::new(LoginLimiter::new(
                config.voice_pings_per_user.0,
                config.voice_pings_per_user.1,
            )),
            call_signal_limiter: Arc::new(LoginLimiter::new(
                config.call_signals_per_user.0,
                config.call_signals_per_user.1,
            )),
            forum_post_limiter: Arc::new(LoginLimiter::new(
                config.forum_posts_per_user.0,
                config.forum_posts_per_user.1,
            )),
            report_limiter: Arc::new(LoginLimiter::new(
                config.reports_per_user.0,
                config.reports_per_user.1,
            )),
            change_limiter: Arc::new(LoginLimiter::new(config.changes.0, config.changes.1)),
            agent_stop_limiter: Arc::new(LoginLimiter::new(AGENT_STOPS.0, AGENT_STOPS.1)),
            line_look_limiter: Arc::new(LoginLimiter::new(
                config.line_looks_per_user.0,
                config.line_looks_per_user.1,
            )),
            outcome_limiter: Arc::new(LoginLimiter::new(
                config.outcomes_asked_per_user.0,
                config.outcomes_asked_per_user.1,
            )),
            friend_request_limiter: Arc::new(LoginLimiter::new(
                config.friend_requests_per_user.0,
                config.friend_requests_per_user.1,
            )),
            wave_limiter: Arc::new(crate::friends::waves::limiter()),
            voice_host_limiter: Arc::new(LoginLimiter::new(
                config.voice_hosting_per_user.0,
                config.voice_hosting_per_user.1,
            )),
            voice_moved_limiter: Arc::new(LoginLimiter::new(
                config.voice_moves_per_person.0,
                config.voice_moves_per_person.1,
            )),
            sound_limiter: Arc::new(LoginLimiter::new(
                config.sounds_per_user.0,
                config.sounds_per_user.1,
            )),
            call_reaction_limiter: Arc::new(LoginLimiter::new(
                config.call_reactions_per_user.0,
                config.call_reactions_per_user.1,
            )),
            role_limiter: Arc::new(LoginLimiter::new(
                config.role_changes_per_user.0,
                config.role_changes_per_user.1,
            )),
            doc_edit_limiter: Arc::new(LoginLimiter::new(
                config.doc_edits_per_user.0,
                config.doc_edits_per_user.1,
            )),
            docs_live: Arc::default(),
            aside_limiter: Arc::new(LoginLimiter::new(
                config.asides_per_user.0,
                config.asides_per_user.1,
            )),
            game_score_limiter: Arc::new(LoginLimiter::new(
                config.game_scores_per_user.0,
                config.game_scores_per_user.1,
            )),
            table_limiter: Arc::new(LoginLimiter::new(
                config.game_tables_per_user.0,
                config.game_tables_per_user.1,
            )),
            game_seat_limiter: Arc::new(LoginLimiter::new(
                config.game_seats_per_user.0,
                config.game_seats_per_user.1,
            )),
            room_limiter: Arc::new(LoginLimiter::new(
                config.rooms_per_user.0,
                config.rooms_per_user.1,
            )),
            room_people_limiter: Arc::new(LoginLimiter::new(
                config.room_moves_per_person.0,
                config.room_moves_per_person.1,
            )),
            crash_report_limiter: Arc::new(LoginLimiter::new(
                config.crash_reports_per_user.0,
                config.crash_reports_per_user.1,
            )),
            crash_report_daily: Arc::new(LoginLimiter::new(
                config.crash_reports_per_user_per_day,
                Duration::from_secs(24 * 60 * 60),
            )),
            crash_report_ceiling: Arc::new(LoginLimiter::new(
                config.crash_reports_per_day,
                Duration::from_secs(24 * 60 * 60),
            )),
            crash_reports_seen: Arc::default(),
            call_answer_limiter: Arc::new(LoginLimiter::new(
                config.call_answers_per_user.0,
                config.call_answers_per_user.1,
            )),
            bot_limiter: Arc::default(),
            webhook_limiter: Arc::new(LoginLimiter::new(
                config.webhook_posts.0,
                config.webhook_posts.1,
            )),
            webhook_workspace_limiter: Arc::new(LoginLimiter::new(
                config.webhook_posts_per_workspace.0,
                config.webhook_posts_per_workspace.1,
            )),
            ai_token_failures: Arc::new(LoginLimiter::new(
                config.ai_token_failures_per_address.0,
                config.ai_token_failures_per_address.1,
            )),
            mcp_token_limiter: Arc::new(LoginLimiter::new(
                config.mcp_calls_per_token.0,
                config.mcp_calls_per_token.1,
            )),
            mcp_person_limiter: Arc::new(LoginLimiter::new(
                config.mcp_calls_per_person.0,
                config.mcp_calls_per_person.1,
            )),
            link_code_limiter: Arc::new(LoginLimiter::new(
                config.link_codes_per_ip.0,
                config.link_codes_per_ip.1,
            )),
            test_event_limiter: Arc::new(LoginLimiter::new(
                config.test_events_per_caller.0,
                config.test_events_per_caller.1,
            )),
            app_log_limiter: Arc::new(LoginLimiter::new(
                config.app_log_api_errors.0,
                config.app_log_api_errors.1,
            )),
            events_waiting: Arc::default(),
            bot_events: Arc::new(tokio::sync::watch::Sender::new(0)),
            speaking_changed: Arc::default(),
            readers_key: Arc::default(),
            kept_answers: Arc::default(),
            bot_gateways: Arc::default(),
            agent_doing_turns: Arc::default(),
            panel_lookers: Arc::default(),
            panel_rounds: Arc::default(),
            watched: Arc::default(),
            bots_process: Arc::default(),
            rate_limit_hits: Arc::default(),
            objects: Arc::new(ObjectStore::local(config.objects_dir.clone())),
            shipped_pages: Arc::new(crate::games::shipped::Digests::of(
                &config.official_bots.pages,
            )),
            looked: Arc::default(),
            media: config.media.clone(),
            older_passes: Arc::default(),
            media_event_limiter: Arc::new(LoginLimiter::new(
                config.media_events_per_address.0,
                config.media_events_per_address.1,
            )),
            voice_restart: Arc::default(),
            scheduled_told: Arc::default(),
            gifs: config
                .gifs
                .clone()
                .map(|p| Arc::new(crate::gifs::Gifs::new(p))),
            config: Arc::new(config),
            shutdown: CancellationToken::new(),
            gateway_tasks: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            typing: Arc::default(),
            lockdown_suggested: Arc::default(),
            members_told: Arc::default(),
            exports_wake: Arc::default(),
        }
    }

    /// The workspaces or channels `users` can see changed: their devices resync, and
    /// anyone now in a voice channel they can't read leaves it.
    pub async fn access_changed(&self, users: &[yapp_domain::UserId]) {
        self.hub.access_changed(users);
        self.recheck_seats(users).await;
    }

    /// `session` was signed out: its connections close, and it leaves calls, games and panels'
    /// live lines now.
    pub fn revoke_session(&self, session: yapp_domain::SessionId) {
        self.hub.revoke_session(session);
        crate::apps::panels::session_over(self, session);
    }

    /// What `users` can read, or may do, changed: hold them to it where they sit, in a call
    /// ([`crate::voice::recheck`]) and at a game ([`crate::games::seats::recheck`]), a game's
    /// program too ([`crate::games::programs::recheck`]), a bot that plays in a voice room
    /// ([`crate::apps::speaking::recheck`]), and before a panel's live lines
    /// ([`crate::apps::panels::recheck_lines`]). Their agents are looked at too, and what those say
    /// they do ([`crate::apps::agents::doing`]).
    pub async fn recheck_seats(&self, users: &[yapp_domain::UserId]) {
        // The call first: a crowd at games must not keep a raider talking for longer.
        crate::voice::recheck(self, users).await;
        crate::apps::speaking::recheck(self, users).await;
        crate::apps::agents::doing::recheck(self, |bot| {
            users.iter().any(|user| crate::hub::is_agent_of(bot, *user))
        })
        .await;
        crate::games::seats::recheck(self, users).await;
        crate::games::programs::recheck(self, |program| users.contains(&program.bot)).await;
        crate::apps::panels::recheck_lines(self, users).await;
        crate::docs::live::recheck(self, crate::docs::live::Whose::People(users)).await;
        (self.bot_gateways).agents_look_again(|owner, _| users.contains(&owner));
    }

    /// The owners of the agents that `whose` picks, by owner and workspace, may not have them any more:
    /// those look at their token now ([`crate::apps::gateway::BotGateways::agents_look_again`]), and
    /// what they say they do is held to it ([`crate::apps::agents::doing`]).
    pub(crate) async fn agents_look_again(
        &self,
        whose: impl Fn(yapp_domain::UserId, yapp_domain::WorkspaceId) -> bool,
    ) {
        self.bot_gateways.agents_look_again(&whose);
        crate::apps::agents::doing::recheck(self, |bot| {
            (bot.owner.as_ref()).is_some_and(|owner| whose(owner.id, bot.workspace))
        })
        .await;
    }

    /// What `users` can read only grew, by `gained`, or only their role changed, as of
    /// `as_of` (taken before the change): no connection needs closing (see
    /// [`crate::hub::Hub::access_grew`]).
    /// See [`crate::hub::Hub::directory_changed`].
    pub fn directory_changed(&self, users: &[yapp_domain::UserId]) {
        self.hub.directory_changed(users);
    }

    pub fn access_grew(
        &self,
        users: &[yapp_domain::UserId],
        gained: &[yapp_domain::ChannelId],
        as_of: std::time::Instant,
    ) {
        self.hub.access_grew(users, gained, as_of);
    }

    /// Count one `kind` of action by `user` against its limit; when over, record the hit
    /// for instance admins and refuse.
    pub fn limit(
        &self,
        kind: yapp_protocol::http::RateLimitKind,
        user: yapp_domain::UserId,
    ) -> Result<(), crate::error::AppError> {
        self.limit_at(kind, user).map(drop)
    }

    /// [`Self::limit`], returning when the action was counted, for [`Self::forgive`].
    pub fn limit_at(
        &self,
        kind: yapp_protocol::http::RateLimitKind,
        user: yapp_domain::UserId,
    ) -> Result<std::time::Instant, crate::error::AppError> {
        let (limiter, key) = self.limiter_for(kind, user);
        limiter.check_at(&key).map_err(|r| {
            self.rate_limit_hits
                .record(user, kind, time::OffsetDateTime::now_utc());
            crate::error::AppError::RateLimited {
                retry_after_s: r.0,
                limit: Some(kind),
            }
        })
    }

    /// Count one small change by `user` ([`Config::changes`]), or refuse it.
    pub fn limit_change(&self, user: yapp_domain::UserId) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.change_limiter, user)
    }

    /// Count one press of `user`'s that stops agents, or refuse it.
    pub fn limit_agent_stop(
        &self,
        user: yapp_domain::UserId,
    ) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.agent_stop_limiter, user)
    }

    /// Count one edit or cursor of `user`'s in a doc ([`Config::doc_edits_per_user`]), or
    /// refuse it.
    pub fn limit_doc_edits(&self, user: yapp_domain::UserId) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.doc_edit_limiter, user)
    }

    /// Count `chars` that `user` sends for a doc ([`Config::doc_chars_per_user`]), or refuse them.
    pub fn limit_doc_chars(
        &self,
        user: yapp_domain::UserId,
        chars: usize,
    ) -> Result<(), crate::error::AppError> {
        (self.docs_live).limit_sent(user, chars, self.config.doc_chars_per_user)
    }

    /// Count that what `user` missed of a doc is read from the database
    /// ([`Config::doc_catch_ups_per_user`]), or refuse it.
    pub fn limit_doc_catching_up(
        &self,
        user: yapp_domain::UserId,
    ) -> Result<(), crate::error::AppError> {
        (self.docs_live).limit_read(user, self.config.doc_catch_ups_per_user)
    }

    /// Count that `user` asked for live lines ([`Config::line_looks_per_user`]), or refuse it.
    pub fn limit_looks(&self, user: yapp_domain::UserId) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.line_look_limiter, user)
    }

    /// Count that `user`'s game said how it goes ([`Config::game_scores_per_user`]), or refuse it.
    pub fn limit_scores(&self, user: yapp_domain::UserId) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.game_score_limiter, user)
    }

    /// Count that `user` asked what became of a use of an app
    /// ([`Config::outcomes_asked_per_user`]), or refuse it.
    pub fn limit_outcomes(&self, user: yapp_domain::UserId) -> Result<(), crate::error::AppError> {
        limit_unnamed(&self.outcome_limiter, user)
    }

    /// Take back the `kind` of action `user` was counted for `at` ([`Self::limit_at`]),
    /// when it turned out to be no abuse (a call someone it rang picked up).
    pub fn forgive(
        &self,
        kind: yapp_protocol::http::RateLimitKind,
        user: yapp_domain::UserId,
        at: std::time::Instant,
    ) {
        let (limiter, key) = self.limiter_for(kind, user);
        limiter.forgive(&key, at);
    }

    /// How many `kind` of action `user` is counted for in its window now (tests and
    /// diagnostics).
    pub fn counted(
        &self,
        kind: yapp_protocol::http::RateLimitKind,
        user: yapp_domain::UserId,
    ) -> usize {
        let (limiter, key) = self.limiter_for(kind, user);
        limiter.counted(&key)
    }

    fn limiter_for(
        &self,
        kind: yapp_protocol::http::RateLimitKind,
        user: yapp_domain::UserId,
    ) -> (&LoginLimiter, String) {
        use yapp_protocol::http::RateLimitKind;
        let limiter = match kind {
            RateLimitKind::NewConversations => &self.conversation_limiter,
            RateLimitKind::Gifs => &self.gif_limiter,
            RateLimitKind::Calls => &self.call_limiter,
            RateLimitKind::Voice => &self.voice_limiter,
            RateLimitKind::VoicePings => &self.voice_ping_limiter,
            RateLimitKind::CallSignals => &self.call_signal_limiter,
            RateLimitKind::ForumPosts => &self.forum_post_limiter,
            RateLimitKind::Reports => &self.report_limiter,
            RateLimitKind::FriendRequests => &self.friend_request_limiter,
            RateLimitKind::VoiceHost => &self.voice_host_limiter,
            RateLimitKind::Rooms => &self.room_limiter,
            RateLimitKind::Sounds => &self.sound_limiter,
            RateLimitKind::CallReactions => &self.call_reaction_limiter,
            RateLimitKind::Roles => &self.role_limiter,
            RateLimitKind::Asides => &self.aside_limiter,
            RateLimitKind::Games => &self.game_seat_limiter,
            RateLimitKind::CrashReports => &self.crash_report_limiter,
            RateLimitKind::CallAnswers => &self.call_answer_limiter,
            _ => &self.send_limiter,
        };
        (
            limiter,
            format!("{}:{user}", crate::limits::key_prefix(kind)),
        )
    }

    /// Number of live gateway socket tasks (diagnostics, tests, load benchmarks).
    pub fn open_gateway_tasks(&self) -> usize {
        self.gateway_tasks
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Count one thing `user` did, or refuse it.
/// How often one person may stop agents.
const AGENT_STOPS: (usize, Duration) = (30, Duration::from_secs(60));

fn limit_unnamed(
    limiter: &LoginLimiter,
    user: yapp_domain::UserId,
) -> Result<(), crate::error::AppError> {
    (limiter.check(&user.to_string())).map_err(|r| crate::error::AppError::RateLimited {
        retry_after_s: r.0,
        limit: None,
    })
}

/// The HTTP router.
pub fn router(state: AppState) -> Router {
    let (docs, doc_uploads) = match state.config.docs {
        true => (crate::docs::routes(), crate::docs::uploads()),
        false => (Router::new(), Router::new()),
    };
    let agents = match state.config.agents() {
        true => crate::apps::agents::http::routes(),
        false => Router::new(),
    };
    let bot_uploads = match state.config.agents() {
        true => crate::apps::agents::http::bot_uploads().route_layer(
            axum::middleware::from_fn_with_state(state.clone(), apps::log_refusals),
        ),
        false => Router::new(),
    };
    let api = Router::new()
        .route("/v1/sessions", post(http::login).get(http::list_sessions))
        .route("/v1/sessions/current", delete(http::logout))
        .route("/v1/sessions/{id}", delete(http::revoke_session))
        .route("/v1/account", get(http::account))
        .route("/v1/account/recover", post(http::recover))
        .route("/v1/account/delete", post(http::delete_account))
        .route(
            "/v1/account/export",
            get(crate::account::export::http::get_export).post(crate::account::export::http::ask),
        )
        .route(
            "/v1/account/export/download",
            get(crate::account::export::http::download),
        )
        .route("/v1/account/recovery-codes", post(http::new_recovery_codes))
        .route("/v1/sign-in", get(crate::passkeys::http::options))
        .route(
            "/v1/passkeys/pages",
            post(crate::passkeys::http::start_sign_in),
        )
        .route(
            "/v1/passkeys/finish",
            post(crate::passkeys::http::finish_sign_in),
        )
        .route("/v1/account/passkeys", get(crate::passkeys::http::list))
        .route(
            "/v1/account/passkeys/pages",
            post(crate::passkeys::http::start_adding),
        )
        .route(
            "/v1/account/passkeys/finish",
            post(crate::passkeys::http::finish_adding),
        )
        .route(
            "/v1/account/passkeys/{id}",
            patch(crate::passkeys::http::rename),
        )
        .route(
            "/v1/account/passkeys/{id}/remove",
            post(crate::passkeys::http::remove),
        )
        // The page itself, in the browser, and what it sends back.
        .route("/passkeys/{page}", get(crate::passkeys::http::show))
        .route(
            "/passkeys/{page}/answer",
            post(crate::passkeys::http::answer),
        )
        .route(
            "/v1/account/two-factor",
            get(crate::two_factor::http::status),
        )
        .route(
            "/v1/account/two-factor/setup",
            post(crate::two_factor::http::setup),
        )
        .route(
            "/v1/account/two-factor/enable",
            post(crate::two_factor::http::enable),
        )
        .route(
            "/v1/account/two-factor/disable",
            post(crate::two_factor::http::disable),
        )
        .route(
            "/v1/account/recovery-codes/confirm",
            post(http::confirm_recovery_codes),
        )
        .route("/v1/account/threads", get(http::followed_threads))
        .route("/v1/account/password", post(http::change_password))
        .route(
            "/v1/account/keys",
            get(account_keys::list).delete(account_keys::end_all),
        )
        .route(
            "/v1/account/keys/bots/{installation}",
            delete(account_keys::end_bot),
        )
        .route(
            "/v1/account/keys/webhooks/{id}",
            delete(account_keys::end_webhook),
        )
        .route(
            "/v1/account/profile",
            axum::routing::patch(http::update_profile),
        )
        .route(
            "/v1/account/presence",
            axum::routing::put(http::set_presence),
        )
        .route(
            "/v1/account/activity",
            axum::routing::put(http::set_activity),
        )
        .route("/v1/account/doing", axum::routing::put(crate::doing::set))
        .route("/v1/account/avatar", delete(http::remove_avatar))
        .route("/v1/account/banner", delete(http::remove_banner))
        .route("/v1/users/{id}/profile", get(http::user_profile))
        .route("/v1/profile-images/{id}", get(http::download_profile_image))
        .route("/v1/workspaces/{id}/emoji", get(http::list_custom_emoji))
        .route(
            "/v1/workspaces/{id}/emoji/{emoji}",
            delete(http::remove_custom_emoji),
        )
        .route("/v1/custom-emoji/{id}", get(http::custom_emoji_image))
        .route(
            "/v1/workspaces/{id}/stickers",
            get(http::list_workspace_stickers),
        )
        .route(
            "/v1/workspaces/{id}/stickers/{sticker}",
            delete(http::remove_workspace_sticker),
        )
        .route("/v1/account/stickers", get(http::list_my_stickers))
        .route(
            "/v1/account/stickers/{sticker}",
            delete(http::remove_my_sticker),
        )
        .route("/v1/stickers/{id}", get(http::sticker_image))
        .route(
            "/v1/channels/{id}/stickers/{sticker}",
            post(http::attach_sticker),
        )
        .route("/v1/accounts", post(http::register))
        .route(
            "/v1/invites",
            post(http::create_invite).get(http::list_invites),
        )
        .route("/v1/invites/{id}", delete(http::revoke_invite))
        .route(
            "/v1/workspaces",
            get(http::list_workspaces).post(http::create_workspace),
        )
        .route("/v1/workspaces/{id}/channels", post(http::create_channel))
        .route("/v1/workspaces/{id}/rooms", post(crate::rooms::http::start))
        .route(
            "/v1/workspaces/{id}/room-settings",
            get(crate::rooms::http::settings).put(crate::rooms::http::set_settings),
        )
        .route(
            "/v1/workspaces/{id}/event-settings",
            get(crate::channel_events::http::get_settings)
                .put(crate::channel_events::http::set_settings),
        )
        .route("/v1/events", get(crate::channel_events::http::list))
        .route(
            "/v1/channels/{id}/events",
            post(crate::channel_events::http::make),
        )
        .route(
            "/v1/channels/{id}/events/{event}",
            put(crate::channel_events::http::change),
        )
        .route(
            "/v1/channels/{id}/events/{event}/cancel",
            post(crate::channel_events::http::cancel),
        )
        .route(
            "/v1/channels/{id}/events/{event}/interest",
            put(crate::channel_events::http::set_interest),
        )
        .route(
            "/v1/channels/{id}/events/{event}/going/{day}",
            get(crate::channel_events::http::going).put(crate::channel_events::http::set_going),
        )
        .route(
            "/v1/channels/{id}/events/{event}/reminder",
            delete(crate::channel_events::http::put_away_reminder),
        )
        .route("/v1/rooms/{id}", delete(crate::rooms::http::end))
        .route("/v1/rooms/{id}/name", put(crate::rooms::http::rename))
        .route(
            "/v1/workspaces/{id}/sounds",
            get(crate::soundboard::http::list),
        )
        .route(
            "/v1/workspaces/{id}/sounds/{sound}",
            axum::routing::patch(crate::soundboard::http::edit)
                .delete(crate::soundboard::http::remove),
        )
        .route(
            "/v1/workspaces/{id}/soundboard",
            put(crate::soundboard::http::switch),
        )
        .route("/v1/sounds/{id}", get(crate::soundboard::http::file))
        .route("/v1/voice/sound", post(crate::soundboard::http::play))
        .route("/v1/voice/reaction", post(crate::voice::thrown::throw))
        .route("/v1/games", get(crate::games::http::list))
        .route(
            "/v1/games/seat",
            put(crate::games::http::sit).delete(crate::games::http::get_up),
        )
        .route("/v1/games/seat/score", put(crate::games::http::score))
        .route("/v1/games/players", get(crate::games::players::list))
        .route(
            "/v1/workspaces/{id}/apps/{app}/player",
            put(crate::games::players::say_yes).delete(crate::games::players::take_back),
        )
        .route("/v1/games/table", get(crate::games::table_line::upgrade))
        .route("/v1/workspaces/{id}/games", put(crate::games::http::switch))
        .route(
            "/v1/games/{id}/packages/{digest}",
            get(crate::games::http::package),
        )
        .route(
            "/v1/workspaces/{id}/sections",
            post(crate::sections::http::create),
        )
        .route("/v1/sections/{id}", delete(crate::sections::http::delete))
        .route("/v1/sections/{id}/name", put(crate::sections::http::rename))
        .route("/v1/sections/{id}/place", put(crate::sections::http::place))
        .route(
            "/v1/channels/{id}/place",
            put(crate::sections::http::place_channel),
        )
        .route("/v1/dms", post(http::open_direct))
        .route("/v1/dms/requests", get(crate::dm_requests::http::list))
        .route(
            "/v1/dms/{id}/accept",
            post(crate::dm_requests::http::accept),
        )
        .route(
            "/v1/dms/{id}/ignore",
            post(crate::dm_requests::http::ignore),
        )
        .route(
            "/v1/account/dm-settings",
            get(crate::dm_requests::http::settings).put(crate::dm_requests::http::set_settings),
        )
        .route("/v1/friends", get(crate::friends::http::list))
        .route("/v1/friends/requests", post(crate::friends::http::send))
        .route(
            "/v1/friends/requests/{id}",
            delete(crate::friends::http::cancel),
        )
        .route(
            "/v1/friends/requests/{id}/accept",
            post(crate::friends::http::accept),
        )
        .route(
            "/v1/friends/requests/{id}/decline",
            post(crate::friends::http::decline),
        )
        .route("/v1/friends/{id}", delete(crate::friends::http::remove))
        .route("/v1/friends/{id}/wave", post(crate::friends::waves::wave))
        .route(
            "/v1/account/friend-settings",
            get(crate::friends::http::settings).put(crate::friends::http::set_settings),
        )
        .route("/v1/search", get(http::search))
        .route("/v1/gifs/search", get(http::search_gifs))
        .route("/v1/gifs/trending", get(http::trending_gifs))
        .route("/v1/channels/{id}/gifs", post(http::send_gif))
        .route("/v1/channels/{id}/forwards", post(http::forward))
        .route(
            "/v1/workspaces/{id}/bans/{user}",
            axum::routing::put(http::ban_member).delete(http::unban_member),
        )
        .route("/v1/workspaces/{id}/bans", get(http::list_bans))
        .route("/v1/workspaces/{id}/audit", get(http::audit_log))
        .route(
            "/v1/workspaces/{id}/reports",
            get(crate::reports::workspace_reports),
        )
        .route("/v1/reports", post(crate::reports::file_report))
        .route(
            "/v1/channels/{id}/slow-mode",
            axum::routing::put(crate::peace::set_slow_mode),
        )
        .route("/v1/workspaces/{id}/timeouts", get(crate::peace::timeouts))
        .route(
            "/v1/workspaces/{id}/timeouts/{user}",
            axum::routing::put(crate::peace::time_out).delete(crate::peace::lift_timeout),
        )
        .route(
            "/v1/workspaces/{id}/welcome",
            get(crate::welcome::get_welcome).put(crate::welcome::put_welcome),
        )
        .route(
            "/v1/workspaces/{id}/welcome/accept",
            post(crate::welcome::post_accept),
        )
        .route(
            "/v1/workspaces/{id}/welcome/seen",
            post(crate::welcome::post_seen),
        )
        .merge(docs)
        .route(
            "/v1/workspaces/{id}/lockdown",
            axum::routing::put(crate::peace::start_lockdown).delete(crate::peace::lift_lockdown),
        )
        // The word filter and messages held for review (beta slice 5b).
        .route(
            "/v1/workspaces/{id}/word-filter",
            get(crate::word_filter::http::word_filter).post(crate::word_filter::http::add_word),
        )
        .route(
            "/v1/workspaces/{id}/word-filter/note",
            axum::routing::put(crate::word_filter::http::set_note),
        )
        .route(
            "/v1/workspaces/{id}/word-filter/{entry}",
            axum::routing::delete(crate::word_filter::http::remove_word),
        )
        .route(
            "/v1/workspaces/{id}/held",
            get(crate::word_filter::http::held),
        )
        .route(
            "/v1/held/{id}/release",
            axum::routing::post(crate::word_filter::http::release),
        )
        .route(
            "/v1/held/{id}",
            axum::routing::delete(crate::word_filter::http::delete),
        )
        .route(
            "/v1/crash-reports",
            post(crate::crash_reports::file_crash_report),
        )
        .route(
            "/v1/call-answers",
            post(crate::call_answers::take_call_answer),
        )
        .route(
            "/v1/reports/{id}/resolve",
            post(crate::reports::resolve_report),
        )
        .route("/v1/admin/reports", get(crate::reports::instance_reports))
        .route(
            "/v1/account/blocks/{user}",
            axum::routing::put(http::block_user).delete(http::unblock_user),
        )
        .route("/v1/account/blocks", get(http::list_blocks))
        .route("/v1/admin/rate-limits", get(http::rate_limit_hits))
        .route("/v1/people", get(http::list_people))
        .route("/v1/workspaces/{id}/members", get(http::list_members))
        .route("/v1/apps", get(apps::mine).post(apps::register))
        .route(
            "/v1/apps/{id}",
            get(apps::get_app)
                .patch(apps::update_app)
                .delete(apps::delete_app),
        )
        .route("/v1/apps/lookup/{manifest_id}", get(apps::lookup_app))
        .route("/v1/apps/official", get(official::http::list))
        .route("/v1/apps/{id}/versions", post(apps::upload))
        .route(
            "/v1/apps/{id}/webhook",
            axum::routing::put(apps::set_webhook),
        )
        .route("/v1/apps/{id}/killed", axum::routing::put(apps::set_killed))
        .route("/v1/apps/{id}/log", get(apps::app_log))
        .route(
            "/v1/apps/{id}/installations",
            get(apps::developer_installations),
        )
        .route(
            "/v1/apps/{id}/webhook-secret",
            post(apps::rotate_webhook_secret),
        )
        .route(
            "/v1/apps/{id}/webhook-secret/previous",
            delete(apps::end_webhook_secret_overlap),
        )
        .route(
            "/v1/workspaces/{id}/apps",
            get(apps::list_installations).post(apps::install),
        )
        .route(
            "/v1/workspaces/{id}/apps/summary",
            get(apps::workspace_apps),
        )
        .route("/v1/installations/{id}", delete(apps::uninstall))
        .route("/v1/installations/{id}/approve", post(apps::approve))
        .route("/v1/installations/{id}/disable", post(apps::disable))
        .route("/v1/installations/{id}/enable", post(apps::enable))
        .route("/v1/installations/{id}/token", post(apps::rotate_token))
        .route("/v1/installations/{id}/test-event", post(apps::test_event))
        .route("/v1/installations/{id}/voice-rooms", get(speaking::rooms))
        .route(
            "/v1/installations/{id}/voice-rooms/{channel}",
            put(speaking::allow).delete(speaking::stop_allowing),
        )
        .route(
            "/v1/installations/{id}/link",
            get(making::link).post(making::new_code),
        )
        .route("/v1/installations/{id}/writes", post(making::let_write))
        .route(
            "/v1/installations/{id}/games",
            post(making::let_run_its_games),
        )
        .route("/v1/channels/{id}/panels/make", post(making::make))
        .route("/v1/channels/{id}/bots/make", post(making::make_bot))
        .route("/v1/installations/{id}/bot", get(making::bot))
        .route("/v1/installations/{id}/open", post(making::open))
        .route("/v1/app-links", post(making::trade))
        .route("/v1/channels/{id}/widgets", get(apps::channel_widgets))
        .route(
            "/v1/channels/{id}/panels",
            get(apps::channel_panels).post(apps::add_panel),
        )
        .route(
            "/v1/channels/{id}/panels/available",
            get(apps::available_panels),
        )
        .route(
            "/v1/channels/{id}/panels/{installation}/{panel_id}",
            get(apps::panel_page)
                .patch(apps::change_panel)
                .delete(apps::remove_panel),
        )
        .route(
            "/v1/channels/{id}/panels/{installation}/{panel_id}/lines/{sheet}",
            get(apps::panel_lines)
                .put(apps::open_panel_lines)
                .delete(apps::leave_panel_lines),
        )
        .route("/v1/channels/{id}/commands", get(apps::channel_commands))
        .route("/v1/channels/{id}/interactions", post(apps::interact))
        .route("/v1/asks/{id}/answer", post(asks::answers::answer))
        .route(
            "/v1/channels/{id}/interactions/{interaction_id}",
            get(apps::interaction_outcome),
        )
        .route(
            "/v1/workspaces/{id}/members/{user_id}/role",
            axum::routing::put(http::set_role),
        )
        .route(
            "/v1/workspaces/{id}/roles",
            get(crate::roles::http::list).post(crate::roles::http::create),
        )
        .route(
            "/v1/workspaces/{id}/roles/{role}",
            axum::routing::patch(crate::roles::http::edit).delete(crate::roles::http::delete),
        )
        .route(
            "/v1/workspaces/{id}/members/{user_id}/roles/{role}",
            put(crate::roles::http::give).delete(crate::roles::http::take),
        )
        .route(
            "/v1/channels/{id}/messages",
            get(http::history).post(http::post_message),
        )
        .route(
            "/v1/channels/{id}/posts",
            get(http::forum_page).post(http::create_post),
        )
        .route(
            "/v1/channels/{id}/threads/{root}/messages",
            get(http::thread_page),
        )
        .route(
            "/v1/channels/{id}/threads/{root}/follow",
            put(http::follow_thread).delete(http::unfollow_thread),
        )
        .route(
            "/v1/channels/{id}/threads/{root}/read",
            put(http::mark_thread_read),
        )
        .route(
            "/v1/workspaces/{id}/members/{user_id}",
            delete(http::remove_member),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}",
            axum::routing::patch(http::edit_message).delete(http::delete_message),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/reactions/{emoji}",
            axum::routing::put(http::add_reaction).delete(http::remove_reaction),
        )
        .route(
            "/v1/channels/{id}/play-cards",
            post(crate::games::play_cards::send),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/play",
            post(crate::games::play_cards::play),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/poll",
            axum::routing::patch(crate::polls::edit_poll),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/poll/votes/{option_id}",
            axum::routing::put(crate::polls::add_vote).delete(crate::polls::remove_vote),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/poll/close",
            post(crate::polls::close_poll),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/poll/voters",
            get(crate::polls::poll_voters),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/link-cards/hidden",
            put(crate::link_cards::hide),
        )
        .route(
            "/v1/channels/{id}/link-cards/refresh",
            post(crate::link_cards::refresh),
        )
        .route(
            "/v1/channels/{id}/repository",
            put(crate::link_cards::choose_repository),
        )
        .route(
            "/v1/channels/{id}/repository/{number}",
            get(crate::link_cards::number),
        )
        .route(
            "/v1/workspaces/{id}/link-cards",
            put(crate::link_cards::set_enabled),
        )
        .route(
            "/v1/channels/{id}/scheduled",
            post(crate::scheduled::schedule_message),
        )
        .route("/v1/scheduled", get(crate::scheduled::list_scheduled))
        .route(
            "/v1/channels/{id}/messages/{message_id}/reminder",
            axum::routing::put(crate::reminders::set_reminder)
                .delete(crate::reminders::clear_reminder),
        )
        .route("/v1/reminders", get(crate::reminders::list_reminders))
        .route("/v1/inbox", get(crate::inbox::list_inbox))
        .route("/v1/inbox/done", put(crate::inbox::set_inbox_done))
        .route(
            "/v1/scheduled/{id}",
            axum::routing::patch(crate::scheduled::edit_scheduled)
                .delete(crate::scheduled::cancel_scheduled),
        )
        .route(
            "/v1/channels/{id}/read",
            axum::routing::put(http::mark_read),
        )
        .route(
            "/v1/channels/{id}/unread",
            axum::routing::put(http::mark_unread),
        )
        .route("/v1/attachments/{id}", get(http::download_attachment))
        .route("/v1/channels/{id}/members", get(http::list_channel_members))
        .route("/v1/channels/{id}/typing", post(http::typing))
        .route(
            "/v1/channels/{id}/messages/{message_id}/saved",
            axum::routing::put(http::save_message).delete(http::unsave_message),
        )
        .route("/v1/account/saved", get(http::list_saved))
        .route(
            "/v1/channels/{id}/mute",
            axum::routing::put(http::mute_channel).delete(http::unmute_channel),
        )
        .route(
            "/v1/channels/{id}/messages/{message_id}/pin",
            axum::routing::put(http::pin_message).delete(http::unpin_message),
        )
        .route("/v1/channels/{id}/pins", get(http::list_pins))
        .route(
            "/v1/channels/{id}/files-and-links",
            get(http::list_files_and_links),
        )
        .route(
            "/v1/channels/{id}/topic",
            axum::routing::put(http::set_topic),
        )
        .route(
            "/v1/channels/{id}/name",
            axum::routing::put(http::rename_channel),
        )
        .route("/v1/invites/join", post(http::join_workspace))
        .route("/v1/invites/preview", post(http::preview_invite))
        .route("/v1/invites/picture", post(http::invite_picture))
        .route(
            "/v1/workspaces/{id}/invites",
            get(http::list_workspace_invites).post(http::create_workspace_invite),
        )
        .route(
            "/v1/workspaces/{id}/invites/{invite_id}",
            delete(http::revoke_workspace_invite),
        )
        .route(
            "/v1/channels/{id}/voice",
            axum::routing::put(http::join_voice),
        )
        .route(
            "/v1/channels/{id}/voice/reclaim",
            axum::routing::put(crate::voice::http::reclaim),
        )
        .route(
            "/v1/channels/{id}/voice/move",
            post(crate::voice::http::move_people),
        )
        .route(
            "/v1/channels/{id}/voice/{user_id}",
            delete(crate::voice::http::disconnect),
        )
        .route(
            "/v1/workspaces/{id}/voice-mutes/{user_id}",
            axum::routing::put(crate::voice::http::mute).delete(crate::voice::http::unmute),
        )
        .route(
            "/v1/workspaces/{id}/voice-settings",
            axum::routing::put(crate::voice::http::set_settings),
        )
        .route(
            "/v1/workspaces/{id}/tone",
            axum::routing::put(crate::tone::set_tone),
        )
        .route(
            "/v1/workspaces/{id}/look",
            get(crate::looks::http::look).put(crate::looks::http::set_look),
        )
        .route(
            "/v1/workspaces/{id}/look/put-back",
            post(crate::looks::http::put_look_back),
        )
        .route(
            "/v1/workspaces/{id}/name",
            axum::routing::put(crate::looks::http::rename),
        )
        .route("/v1/look-pictures/{id}", get(crate::looks::http::picture))
        .route(
            "/v1/admin/workspaces/{id}/look-lock",
            delete(crate::looks::http::allow_look),
        )
        .route(
            "/v1/voice",
            axum::routing::patch(http::update_voice).delete(http::leave_voice),
        )
        .route("/v1/voice/media-token", post(http::voice_media_token))
        .route(
            "/v1/voice/share",
            axum::routing::put(http::start_share).delete(http::stop_share),
        )
        .route(
            "/v1/voice/second-share",
            axum::routing::put(http::start_second_share).delete(http::stop_second_share),
        )
        .route(
            "/v1/voice/watching",
            axum::routing::put(crate::voice::company::http::watch)
                .delete(crate::voice::company::http::unwatch),
        )
        .route(
            "/v1/voice/only-sound",
            axum::routing::put(crate::voice::company::http::share_sound)
                .delete(crate::voice::company::http::stop_sound),
        )
        .route(
            "/v1/voice/listening",
            axum::routing::put(crate::voice::company::http::listen)
                .delete(crate::voice::company::http::stop_listening),
        )
        .route(
            "/v1/voice/camera",
            axum::routing::put(http::start_camera).delete(http::stop_camera),
        )
        .route(
            "/v1/voice/terminal",
            axum::routing::put(crate::voice::terminals::http::share)
                .delete(crate::voice::terminals::http::stop),
        )
        .route(
            "/v1/voice/terminal/shares/{share_id}",
            axum::routing::put(crate::voice::terminals::http::go_on),
        )
        .route(
            "/v1/voice/terminal/watching",
            axum::routing::put(crate::voice::terminals::http::watch)
                .delete(crate::voice::terminals::http::unwatch),
        )
        .route(
            "/v1/voice/terminal/watchers",
            delete(crate::voice::terminals::http::remove_watcher),
        )
        .route(
            "/v1/voice/terminal/{user_id}/watch",
            axum::routing::put(crate::voice::terminals::http::watch_by_address)
                .delete(crate::voice::terminals::http::unwatch_by_address),
        )
        .route(
            "/v1/voice/terminal/watchers/{user_id}",
            delete(crate::voice::terminals::http::remove_watcher_by_address),
        )
        .route(
            "/v1/voice/aside",
            axum::routing::put(crate::voice::asides::http::choose)
                .delete(crate::voice::asides::http::end),
        )
        .route(
            "/v1/voice/aside/talking",
            axum::routing::put(crate::voice::asides::http::talking),
        )
        .route(
            "/v1/voice/ask",
            axum::routing::put(crate::voice::ask::begin).delete(crate::voice::ask::end),
        )
        .route(
            "/v1/account/aside-settings",
            get(crate::voice::asides::http::settings).put(crate::voice::asides::http::set_settings),
        )
        .route(
            "/v1/voice/ping",
            axum::routing::put(http::report_voice_ping),
        )
        .route("/v1/channels/{id}/call/decline", post(http::decline_call))
        .route(
            "/v1/channels/{id}/call/ring/{user_id}",
            post(http::ring_again),
        )
        .route(
            "/v1/calls/{conversation}/signal",
            post(crate::direct_calls::http::signal),
        )
        .route(
            "/v1/account/direct-settings",
            get(crate::direct_calls::http::settings).put(crate::direct_calls::http::set_settings),
        )
        .route(
            "/v1/channels/{id}/access",
            get(crate::channel_access::http::get).put(crate::channel_access::http::set),
        )
        .route(
            "/v1/channels/{id}/bans",
            get(crate::channel_bans::http::list),
        )
        .route(
            "/v1/channels/{id}/bans/{user_id}",
            axum::routing::put(crate::channel_bans::http::keep_out)
                .delete(crate::channel_bans::http::let_back_in),
        )
        .route(
            "/v1/channels/{id}/members/{user_id}",
            axum::routing::put(http::add_channel_member).delete(http::remove_channel_member),
        )
        .route(
            "/v1/workspaces/{id}/webhooks",
            get(crate::webhooks::http::list).post(crate::webhooks::http::create),
        )
        .route(
            "/v1/webhooks/{id}/regenerate",
            post(crate::webhooks::http::regenerate),
        )
        .route("/v1/webhooks/{id}", delete(crate::webhooks::http::delete))
        .route(
            "/v1/account/ai-tokens",
            get(crate::ai_tokens::http::mine)
                .post(crate::ai_tokens::http::create)
                .delete(crate::ai_tokens::http::revoke_all),
        )
        .route(
            "/v1/account/ai-tokens/{id}",
            delete(crate::ai_tokens::http::revoke),
        )
        .route(
            "/v1/account/ai-tokens/{id}/activity",
            get(crate::mcp::http::activity),
        )
        // The MCP endpoint: an AI token, and nothing else, works here. Any other method
        // is `405` (no event stream, no sessions to end).
        .route(
            "/v1/mcp",
            post(crate::mcp::http::mcp).layer(DefaultBodyLimit::max(crate::mcp::MAX_REQUEST_BYTES)),
        )
        .route(
            "/v1/workspaces/{id}/ai-tools",
            get(crate::ai_tokens::http::tools).put(crate::ai_tokens::http::set_tools),
        )
        .route(
            "/v1/workspaces/{id}/ai-tools/tokens/{token}",
            delete(crate::ai_tokens::http::revoke_member_token),
        )
        .merge(agents)
        .merge(bot_api(&state))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ));
    // Streamed to storage under its own size limit (Config::max_attachment_bytes) and
    // timeouts, so it stays out of the API router's body limit and 10 s timeout.
    let uploads = Router::new()
        .route(
            "/v1/channels/{id}/attachments",
            post(http::upload_attachment),
        )
        .merge(doc_uploads)
        .merge(bot_uploads)
        .route("/v1/account/avatar", axum::routing::put(http::set_avatar))
        .route("/v1/account/banner", axum::routing::put(http::set_banner))
        .route(
            "/v1/workspaces/{id}/emoji/{emoji}",
            axum::routing::put(http::add_custom_emoji),
        )
        .route(
            "/v1/workspaces/{id}/stickers",
            post(http::add_workspace_sticker),
        )
        .route("/v1/account/stickers", post(http::add_my_sticker))
        .route(
            "/v1/workspaces/{id}/sounds",
            post(crate::soundboard::http::add),
        )
        .route(
            "/v1/workspaces/{id}/look/icon-picture",
            post(crate::looks::http::send_icon),
        )
        .route(
            "/v1/workspaces/{id}/look/banner-picture",
            post(crate::looks::http::send_banner),
        )
        .layer(DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn(crate::refused_uploads::read_out))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            UPLOAD_TIMEOUT,
        ));
    // What senders post to incoming webhooks, each route under its own body limit.
    let hooks = Router::new()
        .route("/v1/hooks/{id}/{token}", post(crate::webhooks::http::post))
        .layer(DefaultBodyLimit::max(crate::webhooks::http::MAX_BODY_BYTES))
        .merge(
            Router::new()
                .route(
                    "/v1/hooks/{id}/{token}/github",
                    post(crate::webhooks::http::post_github),
                )
                .layer(DefaultBodyLimit::max(
                    crate::webhooks::http::MAX_GITHUB_BODY_BYTES,
                )),
        )
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ));
    // What the media server says of its own accord. Not for apps, nor for the internet.
    let media_events = Router::new()
        .route("/v1/media/events", post(crate::media::heard::heard))
        .layer(DefaultBodyLimit::max(crate::media::heard::MAX_BODY_BYTES))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::media::heard::limited,
        ))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ));
    Router::new()
        .merge(api)
        .merge(uploads)
        .merge(hooks)
        .merge(media_events)
        .route("/healthz", get(|| async { "ok" }))
        // The page an invite link opens in a browser (beta slice 4).
        .route("/i/{code}", get(crate::invite_page::show))
        .route("/v1/gateway", get(crate::gateway::upgrade))
        .fallback(|| async { AppError::UnknownEndpoint })
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

/// The bot API, by bot token: each request it refuses goes in its app's log, for the
/// developer ([`apps::log_refusals`]).
fn bot_api(state: &AppState) -> Router<AppState> {
    let agents = match state.config.agents() {
        true => crate::apps::agents::http::bot_routes(),
        false => Router::new(),
    };
    Router::new()
        .merge(agents)
        .route("/v1/bot/me", get(apps::bot_me))
        .route("/v1/bot/token", delete(apps::bot_gives_up_token))
        .route("/v1/bot/gateway", get(crate::apps::gateway::upgrade))
        .route("/v1/bot/games", get(crate::games::program_line::upgrade))
        .route("/v1/bot/members", get(apps::bot_members))
        .route("/v1/bot/channels/{id}/readers", post(apps::bot_readers))
        .route("/v1/bot/channels/{id}/typing", post(apps::bot_typing))
        .route(
            "/v1/bot/channels/{id}/messages",
            get(apps::bot_history).post(apps::bot_post),
        )
        .route(
            "/v1/bot/channels/{id}/messages/{message_id}",
            axum::routing::patch(apps::bot_edit).delete(apps::bot_delete),
        )
        .route(
            "/v1/bot/channels/{id}/messages/{message_id}/reactions/{emoji}",
            axum::routing::put(apps::bot_react).delete(apps::bot_unreact),
        )
        .route("/v1/bot/interactions/{id}/answer", post(apps::bot_answer))
        .route("/v1/bot/channels/{id}/asks", post(asks::ask))
        .route(
            "/v1/bot/asks/{id}",
            axum::routing::delete(asks::own::take_back),
        )
        .route("/v1/bot/asks/{id}/take", post(asks::once::take))
        .route("/v1/bot/asks/{id}/result", post(asks::once::result))
        .route(
            "/v1/bot/channels/{id}/widgets/{widget_id}",
            put(apps::bot_set_widget).delete(apps::bot_clear_widget),
        )
        .route("/v1/bot/voice", get(speaking::of_bot))
        .route(
            "/v1/bot/voice/{channel}",
            put(speaking::come_in).delete(speaking::leave),
        )
        .route("/v1/bot/voice/{channel}/here", post(speaking::here))
        .route("/v1/bot/panels", get(apps::bot_panels))
        .route(
            "/v1/bot/channels/{id}/panels/{panel_id}",
            put(apps::bot_set_panel).delete(apps::bot_clear_panel),
        )
        .route(
            "/v1/bot/channels/{id}/panels/{panel_id}/lines/{sheet}",
            post(apps::bot_send_lines).layer(DefaultBodyLimit::max(LINES_SENT_BYTES)),
        )
        .route(
            "/v1/bot/storage/{key}",
            get(apps::bot_stored)
                .put(apps::bot_store)
                .delete(apps::bot_forget),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            apps::log_refusals,
        ))
}

/// What the official bots' process reaches, on a loopback listener of its own
/// ([`official::start`]): its own two routes, by the start key, and the bot API for the
/// tokens it gets there. The first two are on no other router.
pub fn bots_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/v1/app/installations/{id}/token",
            post(official::http::token),
        )
        .merge(bot_api(&state))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        // It waits for changes, longer than any other request may take.
        .route("/v1/app/installations", get(official::http::installations))
        .fallback(|| async { AppError::UnknownEndpoint })
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

/// A server running on a background task.
pub struct RunningServer {
    pub addr: SocketAddr,
    state: AppState,
    join: JoinHandle<std::io::Result<()>>,
    /// Writes call records; once `drained` is cancelled, it deals with the calls still
    /// going, and finishes.
    recorder: JoinHandle<()>,
    /// Has the media server follow the seats; once `drained` is cancelled, it carries out
    /// what is left, and finishes. `None` without a media server.
    follower: Option<JoinHandle<()>>,
    /// Cancelled at shutdown once no request is left.
    drained: CancellationToken,
}

impl RunningServer {
    /// What the server holds of who's connected, for tests.
    #[cfg(feature = "testing")]
    pub fn hub(&self) -> &Hub {
        &self.state.hub
    }

    /// Stop accepting, signal open connections, and wait up to 10 s for in-flight work.
    /// Then, with no request left to start or answer a call, or to end someone's seat,
    /// the calls still going are kept for after the restart or recorded ([`crate::calls`]),
    /// and the media server takes out whoever's seat ended ([`crate::media`]): someone
    /// disconnected just before isn't let back by the restart. Each within 5 s.
    pub async fn shutdown(self) -> anyhow::Result<()> {
        self.state.shutdown.cancel();
        let served = tokio::time::timeout(Duration::from_secs(10), self.join).await;
        self.drained.cancel();
        let recorded = finish(self.recorder, "writing call records");
        match self.follower {
            Some(follower) => {
                tokio::join!(recorded, finish(follower, "following seats"));
            }
            None => recorded.await,
        }
        match served {
            Ok(joined) => joined
                .context("server task panicked")?
                .context("server error"),
            Err(_) => {
                tracing::warn!("shutdown drain timed out after 10 s");
                Ok(())
            }
        }
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }
}

/// Wait up to 5 s for `task` to finish `what`; then give it up.
async fn finish(mut task: JoinHandle<()>, what: &str) {
    match tokio::time::timeout(Duration::from_secs(5), &mut task).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "{what} failed"),
        Err(_) => {
            task.abort();
            tracing::warn!("{what} wasn't done after 5 s");
        }
    }
}

/// Bind and serve on a background task.
pub async fn spawn(state: AppState, addr: SocketAddr) -> anyhow::Result<RunningServer> {
    spawn_inner(state, addr, None).await
}

/// Like [`spawn`], serving HTTPS (and WSS) with `tls`.
pub async fn spawn_with_tls(
    state: AppState,
    addr: SocketAddr,
    tls: crate::tls::ServerTls,
) -> anyhow::Result<RunningServer> {
    spawn_inner(state, addr, Some(tls)).await
}

async fn spawn_inner(
    state: AppState,
    addr: SocketAddr,
    tls: Option<crate::tls::ServerTls>,
) -> anyhow::Result<RunningServer> {
    use axum::serve::ListenerExt as _;
    // Before anything can send an event: apps' webhook secrets from before sealing are
    // sealed now (Connect slice 2).
    crate::apps::secrets::seal_plaintext(&state.pool, &state.config.two_factor_key)
        .await
        .context("sealing apps' webhook secrets")?;
    // A server restored without its key file made a new one: those apps sign nothing.
    let shut = crate::apps::secrets::unopenable(&state.pool, &state.config.two_factor_key)
        .await
        .context("opening apps' webhook secrets")?;
    // Passkeys belong to one domain for good: those made for another can't be used here.
    let domain = state
        .config
        .passkeys
        .as_ref()
        .map(crate::passkeys::Site::domain);
    let elsewhere = crate::passkeys::made_for_another_domain(&state.pool, domain).await?;
    if elsewhere > 0 {
        tracing::warn!(
            passkeys = elsewhere,
            "stored passkeys were made for another domain than --passkey-domain: they don't \
             work, and their owners sign in with their password"
        );
    }
    if shut > 0 {
        tracing::warn!(
            apps = shut,
            "apps' webhook secrets don't open with this key file: their events fail as \
             no_secret. Restore the key file the backup was made with, or have each app's \
             developer rotate its secret"
        );
    }
    tokio::task::spawn_blocking(crate::auth::dummy_hash)
        .await
        .context("the hash unknown names are checked against")?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    let addr = listener.local_addr()?;
    official::start(&state).await;
    let app = router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let token = state.shutdown.clone();
    crate::attachments::spawn_sweeper(state.clone());
    crate::reports::spawn_sweeper(state.clone());
    crate::looks::spawn_sweeper(state.clone());
    crate::looks::operator::spawn_teller(state.clone());
    crate::recovery::by_operator::spawn_teller(state.clone());
    crate::peace::spawn_sweeper(state.clone());
    crate::crash_reports::spawn_sweeper(state.clone());
    crate::call_answers::spawn_sweeper(state.clone());
    crate::profile_extras::spawn_sweeper(state.clone());
    crate::friends::spawn_sweeper(state.clone());
    crate::games::players::spawn_sweeper(state.clone());
    crate::inbox::spawn_sweeper(state.clone());
    crate::channel_events::spawn_upkeep(state.clone());
    let drained = CancellationToken::new();
    // Before calls from before a restart are taken up, as those may end at once.
    let recorder = crate::calls::spawn_recorder(state.clone(), drained.clone());
    crate::calls::take_up(&state)
        .await
        .context("taking up the calls from before")?;
    let follower = crate::media::spawn_follower(state.clone(), drained.clone());
    crate::voice::rights::spawn_clock(state.clone());
    crate::rooms::spawn_keeper(state.clone());
    crate::channel_bans::spawn_sweeper(state.clone());
    crate::apps::delivery::spawn(state.clone());
    asks::ends::spawn(state.clone());
    crate::apps::app_log::spawn_sweeper(state.clone());
    crate::apps::panels::spawn_listener(state.clone());
    crate::apps::speaking::spawn_clock(state.clone());
    crate::apps::agents::doing::spawn_clock(state.clone());
    crate::apps::panels::spawn_lines_sweeper(state.clone());
    crate::apps::panels::jobs::spawn_sweeper(state.clone());
    crate::scheduled::spawn_sender(state.clone());
    crate::account::deletion::spawn_job(state.clone());
    crate::auth::spawn_looker(state.clone());
    crate::account::export::spawn_job(state.clone());
    crate::ai_tokens::spawn_sweeper(state.clone());
    crate::old_sign_ins::spawn_sweeper(state.clone());
    crate::link_cards::spawn(state.clone());
    // Also with docs off: what people wrote isn't kept for longer than was said because of it.
    crate::docs::live::spawn(state.clone());
    crate::docs::search::spawn_filling(state.clone());
    let stop = async move { token.cancelled().await };
    let join = match &tls {
        // What a game or the chat says is small and can't wait for the last one's answer.
        None => tokio::spawn(async move {
            let listener = listener.tap_io(|io| drop(io.set_nodelay(true)));
            axum::serve(listener, app)
                .with_graceful_shutdown(stop)
                .await
        }),
        Some(tls) => {
            tls.watch(state.shutdown.clone());
            // `tap_io` gives the listener `ConnectInfo<SocketAddr>` (client IPs).
            let listener = tls.listen(listener)?.tap_io(|_| {});
            tokio::spawn(async move {
                axum::serve(listener, app)
                    .with_graceful_shutdown(stop)
                    .await
            })
        }
    };
    tracing::info!(%addr, tls = tls.is_some(), "listening");
    Ok(RunningServer {
        addr,
        state,
        join,
        recorder,
        follower,
        drained,
    })
}

/// Wait until the server is asked to stop: Ctrl-C, or what a service manager sends (on
/// every deploy).
async fn asked_to_stop() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            interrupted = tokio::signal::ctrl_c() => interrupted,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// Serve until [`asked_to_stop`], then shut down gracefully; over TLS when `tls` is given.
pub async fn serve(
    pool: PgPool,
    bind: SocketAddr,
    config: Config,
    tls: Option<crate::tls::ServerTls>,
) -> anyhow::Result<()> {
    let filled_in = crate::roles::fill_in_built_in(&pool).await?;
    if filled_in > 0 {
        tracing::info!(
            workspaces = filled_in,
            "gave them the roles every workspace has"
        );
    }
    let state = AppState::with_config(pool, config);
    let server = spawn_inner(state, bind, tls).await?;
    asked_to_stop().await?;
    tracing::info!("shutting down");
    server.shutdown().await
}
