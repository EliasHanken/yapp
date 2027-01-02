//! Background sync: gateway connection, outbox delivery and hole backfill (ADR-0004).

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::{Notify, broadcast, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, MessageId, PollOptionId, Seq};
use yapp_protocol::gateway::{ClientFrame, Hello, MAX_FRAME_BYTES, ServerFrame, close};
use yapp_protocol::http::{
    ListWorkspacesResponse, PostMessageRequest, SetActivityRequest, UserDto,
};
use yapp_protocol::share::ShareSlot;
use yapp_protocol::version::{
    ACCOUNT_COMMENTS, AGENTS, AGENTS_DOING, AGENTS_TAB, AGENTS_WAYS, AGENTS_WRITE, ANSWER_KEPT,
    APPS_ANSWER, APPS_DEV, APPS_MAKE, BOTS_VOICE, CALL_ANSWERS, CALLS_AGAIN, CALLS_DIRECT,
    CHANNEL_BANS, CHANNEL_REPOSITORY, CRASH_REPORTS, DM_REQUESTS, DOCS, DOCS_ACCESS, DOCS_COMMENTS,
    DOCS_LIVE, DOCS_SEARCH, DOCS_TREE, DOING, EVENTS, FILES_AND_LINKS, FORUM, FORWARD, FRIENDS,
    GAMES, GAMES_CARD, GAMES_PROGRAM, GAMES_SCORE, GAMES_TOGETHER, INBOX, KEYS, LINK_CARDS, LOOK,
    MCP, MODERATION, MUTE_TIMED, OFFICIAL_APPS, PANELS, PASSKEYS, PROFILE_EXTRAS, PROTOCOL_VERSION,
    READ_UNREAD, REMINDERS, ROLES, ROOMS, SOUNDBOARD, TERMINAL, TERMINAL_WATCHING, THREADS,
    THREADS_ALSO, THREADS_FOLLOW, TONE, TWO_FACTOR, VOICE_ASIDE, VOICE_ASK, VOICE_HOST,
    VOICE_MESSAGES, VOICE_PING, VOICE_REACT, WAVES, WEBHOOKS, WELCOME, WELCOME_TO_DO,
};

use crate::api::{Api, ApiError, Page};
use crate::cache::{AppliedDelta, Cache, OutboxItem, Timeline};
use crate::call::{DirectWord, Signal};
use crate::client::{ClientEvent, ConnectionState};
use crate::directory::DirectoryError;
use crate::error::ClientError;
use crate::fetching::fetch_until_held;
use crate::games::seats::{Heard, Seats};
use crate::interactions::InteractionTarget;
use crate::known_servers::KnownServers;
use crate::live_docs::{self, LiveDocs};
use crate::live_lines::{self, LinesPlace, LiveLines};
use crate::presence::Presences;
use crate::reads::PendingReads;
use crate::renewal::Next;
use crate::session::SessionStorage;

const RECONNECT_BASE_MS: u64 = 250;
const RECONNECT_CAP_MS: u64 = 30_000;
/// In a call: after a restart the server gives seats back only for a moment (its
/// `voice::restart::MOMENT` counts on this), and until then nobody can see who's there.
const RECONNECT_CAP_IN_CALL_MS: u64 = 3_000;
const SEND_RETRY_BASE_MS: i64 = 500;
const SEND_RETRY_CAP_MS: i64 = 30_000;
const HOLE_TICK: Duration = Duration::from_secs(2);
const HOLE_MIN_AGE: Duration = Duration::from_secs(2);

pub(crate) struct Shared {
    pub(crate) account: crate::account_key::AccountKey,
    /// Held until this client is closed ([`crate::open_here`]); none for a cache opened
    /// without its server.
    pub(crate) open_here: std::sync::Mutex<Option<crate::open_here::OpenHere>>,
    /// The cache is older than this client: from an earlier session of the same account.
    pub(crate) cache_was_here: std::sync::atomic::AtomicBool,
    /// Writes the files kept beside the cache.
    pub kept_files: crate::kept_files::KeptFiles,
    /// Which of them are pictures that can be shown.
    pub(crate) looked: crate::shown::Looked,
    pub(crate) api: Api,
    pub(crate) cache: Cache,
    pub(crate) user: UserDto,
    pub(crate) events: broadcast::Sender<ClientEvent>,
    pub(crate) state: watch::Sender<ConnectionState>,
    pub(crate) outbox_wake: Notify,
    /// Your small changes that wait for the server.
    pub(crate) waits: crate::waiting::Waits,
    /// Your saved messages and the channels' pinned ones.
    pub(crate) marks: crate::marks::Marks,
    /// Read marks to send, and the signal that there are some.
    pub(crate) pending_reads: PendingReads,
    pub(crate) reads_wake: Notify,
    /// Held while read marks go to the server, so a Mark unread and the batch of reads
    /// before it reach it in the order made.
    pub(crate) reads_turn: tokio::sync::Mutex<()>,
    /// The connection is being renewed (see `renewal.rs`).
    pub(crate) renewing: std::sync::atomic::AtomicBool,
    pub(crate) cancel: CancellationToken,
    /// Ends your call, your camera's preview and all they have open: with `cancel`, and
    /// before it when you sign out, which has more to do first.
    pub(crate) calls_end: CancellationToken,
    pub(crate) request_timeout: Duration,
    /// How often the gateway link is checked ([`crate::ClientConfig::link_check`]).
    pub(crate) link_check: Duration,
    pub(crate) cache_path: PathBuf,
    /// The saved-session slot; `None` for an offline handle, which has no session.
    pub(crate) storage: Option<SessionStorage>,
    /// Where it's kept that a passkey was used here; `None` for an offline handle.
    pub(crate) known_servers: Option<KnownServers>,
    /// Opened with `open_offline`: no server session, no background tasks.
    pub(crate) offline: bool,
    /// Statuses the server shows us, and our own choice.
    pub(crate) presence: Presences,
    /// The live sheets that are followed here.
    pub(crate) live_lines: crate::live_lines::LiveLines,
    /// The docs that are open here, and those with something still to be sent.
    pub(crate) live_docs: LiveDocs,
    pub(crate) live_docs_jobs: crate::live_docs::Jobs,
    /// The people you've blocked.
    pub(crate) blocks: crate::moderation::Blocks,
    /// Slow mode, lockdowns and your time-outs, as the server last said (beta slice 5b).
    pub(crate) peace: crate::peace::Peace,
    /// Which workspaces' rules wait for you (beta slice 6).
    pub(crate) welcome: crate::welcome::Welcome,
    /// Temporary voice rooms, and where you may make one.
    pub(crate) rooms: crate::rooms::Rooms,
    /// How lively each workspace is.
    pub(crate) tones: crate::tone::Tones,
    /// Each workspace's icon and banner.
    pub(crate) looks: crate::look::Looks,
    /// Who waves at whom.
    pub(crate) waves: crate::waves::Waves,
    /// What you and your friends are doing.
    pub(crate) doings: crate::doing::Doings,
    /// What agents do for their jobs.
    pub(crate) agent_doings: crate::agent_doing::AgentDoings,
    pub(crate) link_cards: crate::link_cards::LinkCards,
    /// Which channel has which repository on GitHub.
    pub(crate) repositories: crate::channel_repository::Repositories,
    /// The channels someone keeps you out of.
    pub(crate) kept_out: crate::channel_bans::KeptOut,
    pub(crate) access: crate::channel_access::Access,
    pub(crate) sections: crate::sections::ServerSections,
    /// Your scheduled messages, as the server last said.
    pub(crate) scheduled: crate::scheduled::Scheduled,
    /// Your reminders, as the server last said.
    pub(crate) reminders: crate::reminders::Reminders,
    /// Who is in which voice channel, and your mute/deafen choice.
    pub(crate) voice: crate::voice::Voices,
    /// The calls ringing you.
    pub(crate) rings: crate::rings::Rings,
    /// Who declined the calls you're in.
    pub(crate) declines: crate::declines::Declines,
    pub(crate) rings_again: crate::ring_again::RingsAgain,
    /// The audio call for the seat this device holds, and who is speaking in it.
    pub(crate) calls: crate::call::Calls,
    /// Your time alone in it, after which you leave.
    pub(crate) alone: crate::alone::Alone,
    /// Workspaces' custom emoji, as fetched.
    pub(crate) custom_emoji: crate::custom_emoji::CustomEmojis,
    /// Sounds in your call.
    pub(crate) soundboard: crate::soundboard::Soundboard,
    pub(crate) thrown: crate::thrown::Thrown,
    pub(crate) room_bells: crate::room_bells::RoomBells,
    /// The server's games, and those open here.
    pub(crate) games: crate::games::Games,
    /// Who plays what in the channels you read, and where you're seen playing.
    pub(crate) game_seats: crate::games::seats::Seats,
    /// What your games say of how it goes.
    pub(crate) game_scores: crate::games::scores::Scores,
    /// Games people are asked to.
    pub(crate) play_cards: crate::play_cards::PlayCards,
    /// The server's largest upload in bytes, from `ready`; 0 until known.
    pub(crate) upload_limit: std::sync::atomic::AtomicU64,
    /// The server has threads (`threads.v1` in `ready`); false until known.
    pub(crate) server_threads: std::sync::atomic::AtomicBool,
    /// Whether it takes a thread reply also sent to the channel (`threads.also.v1`).
    pub(crate) server_threads_also: std::sync::atomic::AtomicBool,
    /// Whether it keeps thread follows and read marks (`threads.follow.v1`).
    pub(crate) server_thread_follows: std::sync::atomic::AtomicBool,
    /// Whether it forwards messages (`forward.v1`).
    pub(crate) server_forward: std::sync::atomic::AtomicBool,
    /// Whether it takes reports and has moderators (`moderation.v1`).
    pub(crate) server_moderation: std::sync::atomic::AtomicBool,
    /// How many report groups wait for you, per workspace (`reports.changed`).
    pub(crate) open_reports: crate::reports::OpenReports,
    /// Whether it keeps reminders (`reminders.v1`).
    pub(crate) server_reminders: std::sync::atomic::AtomicBool,
    /// Whether it mutes for a while (`mute.timed.v1`).
    pub(crate) server_timed_mute: std::sync::atomic::AtomicBool,
    /// Whether it lists a channel's latest files and links (`files_and_links.v1`).
    pub(crate) server_files_and_links: std::sync::atomic::AtomicBool,
    /// The server marks unread (`read.unread.v1`), as of the last `ready`.
    pub(crate) server_mark_unread: std::sync::atomic::AtomicBool,
    /// The server has forum channels (`forum.v1`).
    pub(crate) server_forums: std::sync::atomic::AtomicBool,
    /// Whether it takes crash reports (`crash_reports.v1`).
    pub(crate) server_crash_reports: std::sync::atomic::AtomicBool,
    /// Whether it takes answers to "How was the call?" (`call_answers.v1`).
    pub(crate) server_call_answers: std::sync::atomic::AtomicBool,
    /// Whether it has status sentences, local time and colours (`profile_extras.v1`).
    pub(crate) server_profile_extras: std::sync::atomic::AtomicBool,
    /// Your own extras, as the server last said.
    pub(crate) extras: crate::profile_extras::Mine,

    /// Whether it has templates and welcome pages (`welcome.v1`).
    pub(crate) server_welcome: std::sync::atomic::AtomicBool,
    /// Whether it has docs (`docs.v1`).
    pub(crate) server_docs: std::sync::atomic::AtomicBool,
    /// Whether they stand in a tree (`docs.tree.v1`).
    pub(crate) server_doc_trees: std::sync::atomic::AtomicBool,
    /// Whether each says who sees and changes it (`docs.access.v1`).
    pub(crate) server_doc_access: std::sync::atomic::AtomicBool,
    /// Whether it has agents (`agents.v1`).
    pub(crate) server_agents: std::sync::atomic::AtomicBool,
    /// Who is known to be an agent, in any workspace.
    pub(crate) agents: std::sync::Mutex<std::collections::HashSet<yapp_domain::UserId>>,
    /// Whether they may change pages (`agents.write.v1`).
    pub(crate) server_agents_write: std::sync::atomic::AtomicBool,
    /// It asks for your password before it makes what works without signing in.
    pub(crate) server_keys: std::sync::atomic::AtomicBool,
    /// Whether you may choose what yours does with an order (`agents.ways.v1`).
    pub(crate) server_agents_ways: std::sync::atomic::AtomicBool,
    /// Whether it has docs live (`docs.live.v1`).
    pub(crate) server_live_docs: std::sync::atomic::AtomicBool,
    /// And comments on them (`docs.comments.v1`).
    pub(crate) server_doc_comments: std::sync::atomic::AtomicBool,
    /// Deleting an account there can take its comments in docs along (`account.comments.v1`).
    pub(crate) server_deletes_comments: std::sync::atomic::AtomicBool,
    /// Whether it finds words in their text (`docs.search.v1`).
    pub(crate) server_doc_search: std::sync::atomic::AtomicBool,
    /// Whether it has two-step sign-in (`two_factor.v1`).
    pub(crate) server_two_factor: std::sync::atomic::AtomicBool,
    /// Whether docs may have pictures (`docs.pictures.v1`).
    pub(crate) server_doc_pictures: std::sync::atomic::AtomicBool,
    /// Whether it has incoming webhooks (`webhooks.v1`).
    pub(crate) server_webhooks: std::sync::atomic::AtomicBool,
    /// Whether it has temporary voice rooms (`rooms.v1`).
    pub(crate) server_rooms: std::sync::atomic::AtomicBool,
    /// The server has custom roles (`roles.v1`), as of the last connection.
    pub(crate) server_roles: std::sync::atomic::AtomicBool,
    /// Whether it has message requests (`dm_requests.v1`).
    pub(crate) server_dm_requests: std::sync::atomic::AtomicBool,
    /// Whether it passes round trips between people in a call (`voice.ping.v1`).
    pub(crate) server_voice_ping: std::sync::atomic::AtomicBool,
    /// Whether it carries cameras in calls (`camera.v1`).
    pub(crate) server_camera: std::sync::atomic::AtomicBool,
    /// Whether it knows terminals shared in calls (`terminal.v1`).
    pub(crate) server_terminal: std::sync::atomic::AtomicBool,
    /// Whether it takes whose terminal you watch in the request's body (`terminal.watching.v1`).
    pub(crate) server_terminal_watching: std::sync::atomic::AtomicBool,
    /// Whether it has personal AI tokens and AI tools (`mcp.v1`).
    pub(crate) server_mcp: std::sync::atomic::AtomicBool,
    /// Whether it has the Developer page's routes (`apps.dev.v1`).
    pub(crate) server_apps_dev: std::sync::atomic::AtomicBool,
    /// It has YAPP's official bots (`official_apps.v1`).
    pub(crate) server_official_apps: std::sync::atomic::AtomicBool,
    /// Bots can play in its voice rooms (`bots.voice.v1`).
    pub(crate) server_bot_voice: std::sync::atomic::AtomicBool,
    /// Whether it takes voice messages (`voice_messages.v1`).
    pub(crate) server_voice_messages: std::sync::atomic::AtomicBool,
    /// Whether it has a soundboard (`soundboard.v1`).
    pub(crate) server_soundboard: std::sync::atomic::AtomicBool,
    /// Whether it has games (`games.v1`).
    pub(crate) server_games: std::sync::atomic::AtomicBool,
    /// Whether a game there can have a program of its own.
    pub(crate) server_game_programs: std::sync::atomic::AtomicBool,
    /// Whether they make tabs for their jobs (`agents.tab.v1`).
    pub(crate) server_agents_tab: std::sync::atomic::AtomicBool,
    /// Whether it has panels (`panels.v1`).
    pub(crate) server_panels: std::sync::atomic::AtomicBool,
    /// Whether it makes apps for people (`apps.make.v1`).
    pub(crate) server_makes_apps: std::sync::atomic::AtomicBool,
    /// Whether it makes bots that answer for people (`apps.answer.v1`).
    pub(crate) server_makes_bots: std::sync::atomic::AtomicBool,
    /// Your message requests, as the server last said.
    pub(crate) dm_requests: crate::dm_requests::DmRequests,
    /// Whether it has friends (`friends.v1`).
    pub(crate) server_friends: std::sync::atomic::AtomicBool,
    /// Whether calls may go direct, as this app and the server have it (`calls.direct.v1`).
    pub(crate) server_direct_calls: std::sync::atomic::AtomicBool,
    /// Who may move whom in voice.
    pub(crate) hosting: crate::voice_host::Hosting,
    /// Your friends and friend requests, as the server last said (or the cache kept).
    pub(crate) friends: crate::friends::Friends,
    /// Your passkeys, and the ones you know of.
    pub(crate) passkeys: crate::passkeys::Passkeys,
    /// Activity: everything that needs you.
    pub(crate) inbox: crate::inbox::InboxState,
    /// Thread states that came while the followed list was being fetched.
    pub(crate) follow_fetch: crate::follows::Meanwhile,
    /// The threads you're following or unfollowing, by their root.
    pub(crate) following: crate::at_once::AtOnce<MessageId, (ChannelId, bool)>,
    /// Where people outside reach the server, from `ready`, for invite links; `None`
    /// until known, or when the server wasn't told.
    pub(crate) public_origin: std::sync::Mutex<Option<String>>,
    /// The server's version, from `ready`, as the app may show it; `None` until known,
    /// from older servers, or when what it sent isn't fit to show.
    pub(crate) server_version: std::sync::Mutex<Option<String>>,
    /// Where to open first after signing up with an invite that names a channel
    /// ([`crate::landing`]); taken once.
    pub(crate) landing: std::sync::Mutex<Option<crate::landing::Landing>>,
    /// Signing in cancelled the account's deletion (beta slice 7); taken once.
    pub(crate) deletion_cancelled: std::sync::atomic::AtomicBool,
    /// Signing in with a recovery code turned two-step sign-in off; taken once.
    pub(crate) two_factor_turned_off: std::sync::atomic::AtomicBool,
    /// Signing in with a recovery code ended so many bots' tokens and webhooks' addresses of yours;
    /// taken once.
    pub(crate) bots_and_webhooks_ended: std::sync::atomic::AtomicU64,
    /// A recovery code whoever runs the server made, not told of yet.
    pub(crate) recovery_code_made: crate::recovery_codes::CodeMade,
    /// The workspace list has been stored here since this session started.
    pub(crate) directory_stored: std::sync::atomic::AtomicBool,
    /// The account's sign-up recovery codes weren't confirmed as saved
    /// ([`crate::session::SavedSession::recovery_codes_unsaved`]).
    pub(crate) recovery_codes_unsaved: std::sync::atomic::AtomicBool,
    /// Threads to catch up unopened: the one shown and those you're in.
    pub(crate) thread_catch_up: std::sync::Mutex<crate::threads::CatchUp>,
    /// Who is typing where, and when you last said you were.
    pub(crate) typists: crate::typing::Typists,
    /// Interactions waiting for bots' answers, and answers only you see.
    pub(crate) interactions: crate::interactions::Interactions,
    /// Your votes on their way (#161), shown before the server answers.
    pub(crate) polls: crate::at_once::AtOnce<MessageId, Vec<PollOptionId>>,
    /// What's coming in the channels you read.
    pub(crate) channel_events: crate::channel_events::ChannelEvents,
    /// Keeps an older workspace list from replacing a newer one.
    pub(crate) directory_order: crate::directory::FetchOrder,
    pub(crate) backlog: crate::backlog::Backlog,
}

impl Shared {
    pub(crate) fn lock_catch_up(&self) -> std::sync::MutexGuard<'_, crate::threads::CatchUp> {
        self.thread_catch_up
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn set_state(&self, s: ConnectionState) {
        let old = self.state.send_replace(s.clone());
        if old != s {
            // Off the gateway, others' statuses are unknown; a reconnect sends a snapshot.
            if s != ConnectionState::Online && self.presence.forget() {
                let _ = self.events.send(ClientEvent::PresenceChanged);
            }
            if s != ConnectionState::Online {
                crate::doing::disconnected(self);
                crate::agent_doing::disconnected(self);
                LiveLines::disconnected(self);
                LiveDocs::disconnected(self);
                // Your shares go on as the same ones if the server restarted.
                for slot in ShareSlot::BOTH {
                    if let Some(share) = self.voice.my_share_here(self.user.id, slot) {
                        self.calls.share_seen_since(slot, share.since);
                    }
                }
                if self.voice.forget() {
                    let _ = self.events.send(ClientEvent::VoiceChanged);
                }
                crate::voice::cut_short(self);
                if self.game_seats.forget() {
                    let _ = self.events.send(ClientEvent::GameSeatsChanged);
                }
            }
            if s != ConnectionState::Online {
                crate::declines::forget(self);
            }
            if s != ConnectionState::Online {
                for channel in self.typists.forget() {
                    crate::typing::changed(&self.events, channel);
                }
            }
            // Custom emoji may have changed while we weren't listening: fetch them again.
            if s == ConnectionState::Online {
                self.custom_emoji_may_have_changed();
            }
            let _ = self.events.send(ClientEvent::Connection(s));
        }
    }

    pub(crate) fn custom_emoji_may_have_changed(&self) {
        for workspace_id in self.custom_emoji.forget_all() {
            let _ = self
                .events
                .send(ClientEvent::CustomEmojiChanged { workspace_id });
        }
    }

    fn presence_changed(&self) {
        let _ = self.events.send(ClientEvent::PresenceChanged);
    }

    pub(crate) fn auth_expired(&self) -> bool {
        *self.state.borrow() == ConnectionState::AuthExpired
    }

    pub(crate) fn messages_changed(&self, channel_id: ChannelId) {
        let _ = self
            .events
            .send(ClientEvent::MessagesChanged { channel_id });
    }

    /// Say that a local row (queued, failed, retried) changed where it shows: its
    /// thread, if it's a reply in one, and its channel unless it's only in the thread.
    pub(crate) fn local_changed(
        &self,
        channel: ChannelId,
        thread_root: Option<yapp_domain::MessageId>,
        also_in_channel: bool,
    ) {
        if let Some(root) = thread_root {
            let _ = self.events.send(ClientEvent::ThreadChanged {
                channel_id: channel,
                root,
            });
        }
        if thread_root.is_none() || also_in_channel {
            self.messages_changed(channel);
        }
    }

    /// Say which channels and threads an apply changed.
    pub(crate) fn applied(&self, delta: &AppliedDelta) {
        for channel in &delta.channels {
            self.messages_changed(*channel);
        }
        for (channel_id, root) in &delta.threads {
            let _ = self.events.send(ClientEvent::ThreadChanged {
                channel_id: *channel_id,
                root: *root,
            });
        }
    }

    /// Send a read mark to the server soon (batched).
    pub(crate) fn queue_read(&self, channel: ChannelId, seq: Seq) {
        self.pending_reads.add(channel, seq);
        self.reads_wake.notify_one();
    }

    /// Store a fresh workspace and conversation list; resend any reads the server
    /// missed (made offline).
    pub(crate) async fn store_directory(
        &self,
        dir: ListWorkspacesResponse,
    ) -> Result<(), ClientError> {
        let dir = crate::directory::as_this_build_sees_it(dir);
        for workspace in self.peace.take_directory(&dir) {
            crate::peace::changed(&self.events, workspace);
        }
        self.hosting.take_directory(&dir);
        for workspace in self.welcome.take_directory(&dir) {
            crate::welcome::changed(&self.events, workspace);
        }
        // Shown with the channels: `ChannelsChanged` below tells of it.
        self.rooms.take_directory(&dir);
        self.tones.take_directory(&dir);
        self.looks.take_directory(&self.cache, &dir);
        self.link_cards.take_directory(&dir);
        self.repositories.take_directory(&self.cache, &dir);
        self.kept_out.take_directory(&dir);
        self.soundboard.take_directory(&dir);
        self.game_seats.take_directory(&dir);
        self.access.take_directory(&dir);
        self.take_events_directory(&dir);
        let ahead = self
            .cache
            .upsert_directory(dir.workspaces, dir.direct)
            .await?;
        for (channel, seq) in ahead {
            self.queue_read(channel, seq);
        }
        // Before saying so: whoever asks for the landing on this event finds it held.
        self.directory_stored
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = self.events.send(ClientEvent::ChannelsChanged);
        Ok(())
    }
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

enum Outcome {
    Retry,
    /// The server wants a fresh connection (see `renewal.rs`).
    Renew,
    AuthExpired,
}

// ---- gateway --------------------------------------------------------------------------

pub(crate) async fn gateway_loop(sh: Arc<Shared>) {
    let mut attempt: u32 = 0;
    let mut row = crate::renewal::Row::default();
    loop {
        let renewing = sh.renewing.load(std::sync::atomic::Ordering::Relaxed);
        if !renewing && !matches!(*sh.state.borrow(), ConnectionState::Offline { .. }) {
            sh.set_state(ConnectionState::Connecting);
        }
        let began = Instant::now();
        let outcome = tokio::select! {
            o = run_connection(&sh, &mut attempt) => o,
            never = crate::renewal::mind_the_time(&sh), if renewing => match never {},
            () = sh.cancel.cancelled() => return,
        };
        let failures = match outcome {
            Outcome::AuthExpired => {
                sh.set_state(ConnectionState::AuthExpired);
                return;
            }
            Outcome::Retry => {
                sh.api.way_was_lost();
                attempt = attempt.saturating_add(1);
                attempt - 1
            }
            Outcome::Renew => match row.asked(began.elapsed()) {
                Next::AtOnce => {
                    sh.renewing
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    continue;
                }
                Next::AfterFailures(n) => n,
            },
        };
        sh.renewing
            .store(false, std::sync::atomic::Ordering::Relaxed);
        // Full jitter: uniform in [0, min(cap, base * 2^failures)].
        let cap = match sh.voice.here() {
            Some(_) => RECONNECT_CAP_IN_CALL_MS,
            None => RECONNECT_CAP_MS,
        };
        let ceiling = RECONNECT_BASE_MS
            .saturating_mul(1 << failures.min(8))
            .min(cap);
        let delay = fastrand::u64(0..=ceiling);
        sh.set_state(ConnectionState::Offline { retry_in_ms: delay });
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(delay)) => {}
            () = sh.cancel.cancelled() => return,
        }
    }
}

async fn run_connection(sh: &Arc<Shared>, attempt: &mut u32) -> Outcome {
    // Refresh the channel list first, so the resume map covers every visible channel.
    match sh.refresh_directory().await {
        Ok(()) => {}
        Err(DirectoryError::Fetch(ApiError::Status { status: 401, .. })) => {
            return Outcome::AuthExpired;
        }
        Err(DirectoryError::Fetch(e)) => {
            tracing::debug!(error = %e, "workspace refresh failed");
            return Outcome::Retry;
        }
        Err(DirectoryError::Store(e)) => {
            tracing::warn!(error = %e, "storing workspaces failed");
            return Outcome::Retry;
        }
    }
    let (resume, revisions) = match sh
        .cache
        .resume_map()
        .and_then(|r| Ok((r, sh.cache.revisions()?)))
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "reading resume cursors failed");
            return Outcome::Retry;
        }
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    let url = sh.api.gateway_url();
    let tls = tokio_tungstenite::Connector::Rustls(sh.api.tls());
    let connect = tokio_tungstenite::connect_async_tls_with_config(
        url.as_str(),
        Some(config),
        false,
        Some(tls),
    );
    let mut ws = match tokio::time::timeout(sh.request_timeout, connect).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "gateway connect failed");
            return Outcome::Retry;
        }
        Err(_) => return Outcome::Retry,
    };
    let hello = ClientFrame::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        token: sh.api.token().expose().to_owned(),
        features: (sh.api.features().iter())
            .map(|f| (*f).to_owned())
            .collect(),
        resume,
        revisions,
    });
    let Ok(text) = serde_json::to_string(&hello) else {
        return Outcome::Retry;
    };
    if ws.send(Message::Text(text.into())).await.is_err() {
        return Outcome::Retry;
    }
    // A link can die without closing (a server or network that stops answering), so
    // check it: ping at each tick, and drop it if nothing came since the last one.
    let mut check = tokio::time::interval(sh.link_check);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    check.tick().await;
    let mut heard = true;
    let mut skipped = SkippedFrames::default();
    loop {
        let next = tokio::select! {
            n = ws.next() => n,
            _ = check.tick() => {
                if !heard {
                    tracing::debug!("gateway link check unanswered");
                    return Outcome::Retry;
                }
                heard = false;
                // Every server answers pings (RFC 6455), so any link that's alive says
                // something before the next tick.
                let ping = ws.send(Message::Ping(Default::default()));
                if !matches!(tokio::time::timeout(sh.link_check, ping).await, Ok(Ok(()))) {
                    return Outcome::Retry;
                }
                continue;
            }
            () = sh.cancel.cancelled() => {
                let _ = ws.close(None).await;
                return Outcome::Retry;
            }
        };
        heard = true;
        let msg = match next {
            Some(Ok(m)) => m,
            Some(Err(e)) => {
                tracing::debug!(error = %e, "gateway read failed");
                return Outcome::Retry;
            }
            None => return Outcome::Retry,
        };
        match msg {
            Message::Text(t) => match ServerFrame::decode(&t) {
                Ok(Some(frame)) => {
                    if let Some(o) = handle_frame(sh, frame, attempt).await {
                        return o;
                    }
                }
                // A frame type a newer server sends: skipped, and the connection
                // carries on (the compatibility rule, ADR-0007).
                Ok(None) => {
                    if let Some(kind) = skipped.first_time(&t) {
                        tracing::info!(frame = %kind, "skipping gateway frames of a type this build doesn't know");
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "malformed gateway frame");
                    return Outcome::Retry;
                }
            },
            Message::Close(frame) => {
                let code = frame.map(|f| u16::from(f.code));
                return match code {
                    Some(close::AUTH_FAILED | close::SESSION_REVOKED) => Outcome::AuthExpired,
                    Some(close::RESYNC_REQUIRED) => Outcome::Renew,
                    _ => Outcome::Retry,
                };
            }
            // Pings are answered by tungstenite while reading; pongs answer our checks.
            _ => {}
        }
    }
}

/// The frame types a connection skipped, so each is logged once.
#[derive(Default)]
struct SkippedFrames(HashSet<String>);

impl SkippedFrames {
    /// Most types remembered: past this, more go unlogged.
    const MAX: usize = 64;

    /// The type of skipped frame `text`, the first time a frame of that type is skipped.
    fn first_time(&mut self, text: &str) -> Option<String> {
        let kind = yapp_protocol::gateway::frame_type(text)?;
        (self.0.len() < Self::MAX && self.0.insert(kind.clone())).then_some(kind)
    }
}

/// `frame`, as if the server had just said it.
#[cfg(feature = "testing")]
pub(crate) async fn pretend_said(sh: &Arc<Shared>, frame: ServerFrame) {
    handle_frame(sh, frame, &mut 0).await;
}

async fn handle_frame(sh: &Arc<Shared>, frame: ServerFrame, attempt: &mut u32) -> Option<Outcome> {
    // Someone's new message ends their typing there.
    if let ServerFrame::MessageCreated { message } = &frame
        && sh.typists.stopped(message.channel_id, message.author.id)
    {
        crate::typing::changed(&sh.events, message.channel_id);
    }
    match frame {
        ServerFrame::Ready(ready) => {
            if ready.user.id != sh.user.id {
                tracing::warn!("gateway session belongs to another user");
                return Some(Outcome::AuthExpired);
            }
            *attempt = 0;
            // First, so that a join begun from now on knows which seat snapshot is older.
            sh.voice.connected();
            crate::voice::ready(sh, ready.run.as_deref());
            LiveLines::connected(sh);
            let doc_comments = ready.features.iter().any(|f| f == DOCS_COMMENTS);
            sh.server_doc_comments
                .store(doc_comments, std::sync::atomic::Ordering::Relaxed);
            if doc_comments {
                live_docs::comments::mentions_changed(sh);
            }
            LiveDocs::connected(sh, ready.features.iter().any(|f| f == DOCS_LIVE));
            let kept = ready.features.iter().any(|f| f == ANSWER_KEPT);
            for channel in sh.interactions.connected(kept) {
                crate::interactions::changed(&sh.events, channel);
            }
            sh.server_threads.store(
                ready.features.iter().any(|f| f == THREADS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_threads_also.store(
                ready.features.iter().any(|f| f == THREADS_ALSO),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_timed_mute.store(
                ready.features.iter().any(|f| f == MUTE_TIMED),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_files_and_links.store(
                ready.features.iter().any(|f| f == FILES_AND_LINKS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_mark_unread.store(
                ready.features.iter().any(|f| f == READ_UNREAD),
                std::sync::atomic::Ordering::Relaxed,
            );
            let follows = ready.features.iter().any(|f| f == THREADS_FOLLOW);
            sh.server_thread_follows
                .store(follows, std::sync::atomic::Ordering::Relaxed);
            sh.server_forward.store(
                ready.features.iter().any(|f| f == FORWARD),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_moderation.store(
                ready.features.iter().any(|f| f == MODERATION),
                std::sync::atomic::Ordering::Relaxed,
            );
            crate::reports::reconnected(sh);
            let link_cards = ready.features.iter().any(|f| f == LINK_CARDS);
            sh.link_cards.connected(link_cards);
            let repositories = ready.features.iter().any(|f| f == CHANNEL_REPOSITORY);
            sh.repositories.connected(repositories);
            let channel_bans = ready.features.iter().any(|f| f == CHANNEL_BANS);
            sh.kept_out.connected(channel_bans);
            sh.tones.connected(ready.features.iter().any(|f| f == TONE));
            sh.welcome
                .connected(ready.features.iter().any(|f| f == WELCOME_TO_DO));
            sh.looks.connected(ready.features.iter().any(|f| f == LOOK));
            sh.waves
                .connected(ready.features.iter().any(|f| f == WAVES));
            sh.rings_again
                .connected(ready.features.iter().any(|f| f == CALLS_AGAIN));
            sh.sections.connected(&ready.features);
            sh.access.connected(&ready.features);
            sh.server_welcome.store(
                ready.features.iter().any(|f| f == WELCOME),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_docs.store(
                ready.features.iter().any(|f| f == DOCS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_doc_search.store(
                ready.features.iter().any(|f| f == DOCS_SEARCH),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_deletes_comments.store(
                ready.features.iter().any(|f| f == ACCOUNT_COMMENTS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_doc_access.store(
                ready.features.iter().any(|f| f == DOCS_ACCESS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_agents.store(
                ready.features.iter().any(|f| f == AGENTS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_agents_write.store(
                ready.features.iter().any(|f| f == AGENTS_WRITE),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_agents_ways.store(
                ready.features.iter().any(|f| f == AGENTS_WAYS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_agents_tab.store(
                ready.features.iter().any(|f| f == AGENTS_TAB),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_keys.store(
                ready.features.iter().any(|f| f == KEYS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_doc_trees.store(
                ready.features.iter().any(|f| f == DOCS_TREE),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_two_factor.store(
                ready.features.iter().any(|f| f == TWO_FACTOR),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_doc_pictures.store(
                (ready.features.iter()).any(|f| f == yapp_protocol::version::DOCS_PICTURES),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_webhooks.store(
                ready.features.iter().any(|f| f == WEBHOOKS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_rooms.store(
                ready.features.iter().any(|f| f == ROOMS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_roles.store(
                ready.features.iter().any(|f| f == ROLES),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_voice_ping.store(
                ready.features.iter().any(|f| f == VOICE_PING),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_camera.store(
                ready
                    .features
                    .iter()
                    .any(|f| f == yapp_protocol::version::CAMERA),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_terminal.store(
                ready.features.iter().any(|f| f == TERMINAL),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_terminal_watching.store(
                ready.features.iter().any(|f| f == TERMINAL_WATCHING),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_mcp.store(
                ready.features.iter().any(|f| f == MCP),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_apps_dev.store(
                ready.features.iter().any(|f| f == APPS_DEV),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_official_apps.store(
                ready.features.iter().any(|f| f == OFFICIAL_APPS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_bot_voice.store(
                ready.features.iter().any(|f| f == BOTS_VOICE),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_voice_messages.store(
                ready.features.iter().any(|f| f == VOICE_MESSAGES),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_soundboard.store(
                ready.features.iter().any(|f| f == SOUNDBOARD),
                std::sync::atomic::Ordering::Relaxed,
            );
            let thrown = ready.features.iter().any(|f| f == VOICE_REACT);
            sh.thrown.connected(thrown);
            // They may have changed while we weren't listening.
            crate::soundboard::look_again(sh, None);
            let games = ready.features.iter().any(|f| f == GAMES);
            sh.server_games
                .store(games, std::sync::atomic::Ordering::Relaxed);
            let programs = ready.features.iter().any(|f| f == GAMES_PROGRAM);
            sh.server_game_programs
                .store(programs, std::sync::atomic::Ordering::Relaxed);
            if games {
                crate::games::look_again(sh);
            }
            let together = ready.features.iter().any(|f| f == GAMES_TOGETHER);
            sh.game_seats.server_has(together);
            let scores = ready.features.iter().any(|f| f == GAMES_SCORE);
            sh.game_scores.server_has(scores);
            let cards = ready.features.iter().any(|f| f == GAMES_CARD);
            sh.play_cards.connected(cards);
            sh.server_panels.store(
                ready.features.iter().any(|f| f == PANELS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_makes_apps.store(
                ready.features.iter().any(|f| f == APPS_MAKE),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_makes_bots.store(
                ready.features.iter().any(|f| f == APPS_ANSWER),
                std::sync::atomic::Ordering::Relaxed,
            );
            let reminders = ready.features.iter().any(|f| f == REMINDERS);
            sh.server_reminders
                .store(reminders, std::sync::atomic::Ordering::Relaxed);
            sh.server_forums.store(
                ready.features.iter().any(|f| f == FORUM),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_crash_reports.store(
                ready.features.iter().any(|f| f == CRASH_REPORTS),
                std::sync::atomic::Ordering::Relaxed,
            );
            sh.server_call_answers.store(
                ready.features.iter().any(|f| f == CALL_ANSWERS),
                std::sync::atomic::Ordering::Relaxed,
            );
            if let Some(limit) = ready.max_attachment_bytes {
                sh.upload_limit
                    .store(limit, std::sync::atomic::Ordering::Relaxed);
            }
            *sh.public_origin
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                ready.public_origin.as_deref().and_then(web_origin);
            *sh.server_version
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = ready
                .server_version
                .as_deref()
                .and_then(crate::server_version::shown);
            sh.presence.set_mine(ready.presence);
            sh.presence_changed();
            crate::profile_extras::connected(
                sh,
                ready.features.iter().any(|f| f == PROFILE_EXTRAS),
            );
            // Requests that came or were answered meanwhile weren't heard: fetch them.
            crate::dm_requests::connected(sh, ready.features.iter().any(|f| f == DM_REQUESTS));
            // And friends: lists and requests may have changed while away.
            crate::friends::connected(sh, ready.features.iter().any(|f| f == FRIENDS));
            crate::doing::connected(sh, ready.features.iter().any(|f| f == DOING));
            crate::agent_doing::connected(sh, ready.features.iter().any(|f| f == AGENTS_DOING));
            crate::call::direct_calls_known(sh, ready.features.iter().any(|f| f == CALLS_DIRECT));
            crate::call::aside::known(sh, ready.features.iter().any(|f| f == VOICE_ASIDE));
            crate::ask::telling::known(sh, ready.features.iter().any(|f| f == VOICE_ASK));
            crate::call::company::connected(sh, |feature| {
                ready.features.iter().any(|f| f == feature)
            });
            // And passkeys: one added meanwhile is told.
            crate::passkeys::connected(sh, ready.features.iter().any(|f| f == PASSKEYS));
            let hosting = ready.features.iter().any(|f| f == VOICE_HOST);
            sh.hosting.server_has(hosting);
            // What needs you may have changed on another device, or come, meanwhile.
            crate::inbox::connected(sh, ready.features.iter().any(|f| f == INBOX));
            // The server registered this connection before Ready, so changes from now on
            // arrive as a resync; this fetch catches any made since the one before connecting.
            match sh.refresh_directory().await {
                Ok(()) => {}
                Err(DirectoryError::Fetch(e)) => {
                    tracing::debug!(error = %e, "workspace refresh after ready failed");
                    return Some(Outcome::Retry);
                }
                Err(DirectoryError::Store(e)) => {
                    tracing::warn!(error = %e, "storing workspaces failed");
                    return Some(Outcome::Retry);
                }
            }
            // The directory just fetched knows the server's newest messages: what the
            // server replays next is up to there (see `backlog.rs`).
            match sh.cache.latest_seqs() {
                Ok(mark) => sh.backlog.set(mark),
                Err(e) => tracing::warn!(error = %e, "reading the backlog mark failed"),
            }
            crate::renewal::connected(sh);
            // Every device starts out active on the server: say so if this one isn't.
            if sh.presence.idle() {
                let sh = sh.clone();
                crate::spawning::spawn(async move {
                    let req = SetActivityRequest { idle: true };
                    if let Err(e) = sh.api.set_activity(&req).await {
                        tracing::debug!(error = %e, "re-sending idle after connecting failed");
                    }
                });
            }
            // Nor were follows and read marks changed on other devices.
            if follows {
                fetch_until_held(sh, "followed threads", |sh| async move {
                    sh.refresh_followed().await
                });
            }
            // Nor were reminders set, cleared or come due meanwhile.
            if reminders {
                fetch_until_held(
                    sh,
                    "reminders",
                    |sh| async move { sh.refresh_reminders().await },
                );
            } else {
                sh.forget_reminders();
            }
            // Nor did what's coming, or your answers to it.
            crate::channel_events::connected(sh, ready.features.iter().any(|f| f == EVENTS));
            // Scheduled messages changed meanwhile weren't heard: fetch them.
            let scheduled_sh = sh.clone();
            crate::spawning::spawn(async move {
                if let Err(e) = scheduled_sh.refresh_scheduled().await {
                    tracing::debug!(error = %e, "fetching scheduled messages after connecting failed");
                }
            });
            // Blocks aren't pushed (another device may have changed them): fetch them.
            fetch_until_held(sh, "blocks", |sh| async move { sh.refresh_blocks().await });
            if let Err(e) = sh.cache.make_outbox_due(now_ms()).await {
                tracing::warn!(error = %e, "rescheduling outbox failed");
            }
            sh.outbox_wake.notify_one();
            if let Err(e) = sh.cache.make_changes_due(now_ms()).await {
                tracing::warn!(error = %e, "rescheduling the changes that wait failed");
            }
            sh.waits.wake.notify_one();
        }
        // A new message, or a message's state after an edit or delete: the cache keeps
        // whichever is newer. A bot's answer only for you under it may no longer be so.
        // So are replies in threads, and their changes (ADR-0015).
        ServerFrame::MessageCreated { message }
        | ServerFrame::MessageUpdated { message }
        | ServerFrame::ThreadReply { message }
        | ServerFrame::ThreadReplyUpdated { message } => {
            sh.reminded_message_changed(&message);
            crate::channel_events::message_came(sh, &message);
            if let Some(channel) = sh
                .interactions
                .outdated(message.id, std::time::Instant::now())
            {
                crate::interactions::changed(&sh.events, channel);
            }
            match sh.cache.apply_messages(vec![message]).await {
                Ok(d) => sh.applied(&d),
                Err(e) => {
                    tracing::warn!(error = %e, "storing message failed");
                    return Some(Outcome::Retry);
                }
            }
        }
        ServerFrame::ThreadState(state) => {
            if let Err(e) = sh.thread_state(state).await {
                tracing::warn!(error = %e, "storing a thread's state failed");
            }
        }
        ServerFrame::ThreadUpdated { thread } => {
            let (channel, root) = (thread.channel_id, thread.root_id);
            match sh.cache.apply_thread(thread).await {
                Ok(true) => {
                    sh.messages_changed(channel);
                    crate::threads::summary_arrived(sh, channel, root);
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "storing a thread summary failed");
                    return Some(Outcome::Retry);
                }
            }
        }
        ServerFrame::ChannelReset {
            channel_id,
            latest_seq,
        } => {
            if let Err(e) = reset_channel(sh, channel_id, latest_seq).await {
                tracing::warn!(error = %e, "channel reset failed");
                return Some(Outcome::Retry);
            }
        }
        ServerFrame::ReadUpdated {
            channel_id,
            seq,
            exact,
        } => {
            // Exact: marked unread on another device, so the mark moved back, and a read
            // of ours still waiting goes no further, or it would read it all again.
            let stored = match exact {
                true => {
                    let _turn = sh.reads_turn.lock().await;
                    sh.pending_reads.no_further_than(channel_id, seq);
                    sh.cache.set_read_exact(channel_id, seq).await
                }
                false => sh.cache.set_read(channel_id, seq).await,
            };
            match stored {
                Ok(true) => {
                    let _ = sh.events.send(ClientEvent::ReadChanged {
                        channel_id,
                        marked_unread: exact,
                    });
                }
                Ok(false) => {}
                Err(e) => tracing::warn!(error = %e, "storing a read mark failed"),
            }
        }
        ServerFrame::UserUpdated { user } => {
            let user_id = user.id;
            if user_id == sh.user.id {
                sh.extras.changed();
            }
            match sh.cache.store_user(user).await {
                Ok(()) => {
                    let _ = sh.events.send(ClientEvent::UserChanged { user_id });
                }
                Err(e) => tracing::warn!(error = %e, "storing a user failed"),
            }
        }
        ServerFrame::ChannelRevised { channel_id, rev } => {
            if let Err(e) = sh.cache.set_revision(channel_id, rev).await {
                tracing::warn!(error = %e, "storing the revision cursor failed");
            }
        }
        ServerFrame::ChannelUnavailable { channel_id } => {
            LiveLines::lost(sh, channel_id);
            if let Err(e) = sh.cache.remove_channel(channel_id).await {
                tracing::warn!(error = %e, "removing channel failed");
            }
            let _ = sh.events.send(ClientEvent::ChannelsChanged);
        }
        ServerFrame::PresenceSnapshot { statuses } => {
            sh.presence.replace(statuses);
            sh.presence_changed();
        }
        ServerFrame::PresenceUpdated(entry) => {
            sh.presence.update(entry);
            sh.presence_changed();
        }
        ServerFrame::PresenceSet {
            presence,
            status_text,
        } => {
            sh.presence.set_mine(presence);
            // Only a server with the feature sends sentences; others mean none.
            if sh
                .server_profile_extras
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                sh.presence.set_my_sentence(status_text);
            }
            sh.presence_changed();
            crate::doing::presence_chosen(sh);
        }
        // The server closes with RESYNC_REQUIRED next, having forgotten this connection;
        // the new one resumes from cursors.
        ServerFrame::ResyncRequired {} => return Some(Outcome::Renew),
        ServerFrame::ReportsChanged { workspace_id, open } => {
            crate::reports::changed(sh, workspace_id, open);
        }
        ServerFrame::WorkspaceLockdown {
            workspace_id,
            lockdown,
        } => {
            sh.peace.set_lockdown(workspace_id, lockdown);
            crate::peace::changed(&sh.events, workspace_id);
        }
        ServerFrame::ModerationYou {
            workspace_id,
            timed_out_until,
        } => {
            sh.peace.set_timed_out(workspace_id, timed_out_until);
            crate::peace::changed(&sh.events, workspace_id);
        }
        ServerFrame::HeldChanged { workspace_id } => {
            let _ = sh.events.send(ClientEvent::HeldChanged { workspace_id });
        }
        ServerFrame::SuggestLockdown {
            workspace_id,
            joins,
        } => {
            let _ = sh.events.send(ClientEvent::LockdownSuggested {
                workspace_id,
                joins,
            });
        }
        ServerFrame::EmojiChanged { workspace_id } => {
            crate::custom_emoji::changed(sh, workspace_id);
        }
        // What we can read grew: fetch the channel list again. This connection already
        // gets the new channels' messages, and they come after this frame; a
        // conversation that became yours brings what was written before, too.
        ServerFrame::DirectoryChanged => match sh.refresh_directory().await {
            Ok(()) => {
                // It hides what's in a channel you lost, and shows it again.
                sh.inbox.want_read();
                sh.inbox.want_doc_mentions();
                crate::games::communities_changed(sh);
                if let Err(e) = sh.catch_up_new_directs().await {
                    // The next connection's resume brings them instead.
                    tracing::debug!(error = %e, "fetching a new conversation's messages failed");
                }
            }
            Err(DirectoryError::Fetch(e)) => {
                tracing::debug!(error = %e, "workspace refresh after a change failed");
                return Some(Outcome::Retry);
            }
            Err(DirectoryError::Store(e)) => {
                tracing::warn!(error = %e, "storing workspaces failed");
                return Some(Outcome::Retry);
            }
        },
        ServerFrame::InteractionAnswered {
            interaction_id,
            take_there,
        } => {
            // On your other devices nothing was pressed, so they stay where they are.
            if let Some((channel_id, target)) = sh.interactions.answered(interaction_id) {
                crate::interactions::changed(&sh.events, channel_id);
                if let (Some(message), InteractionTarget::WidgetButton(button)) =
                    (take_there, target)
                {
                    let _ = sh.events.send(ClientEvent::TakeThere {
                        channel_id,
                        panel: button.place(),
                        message,
                    });
                }
            }
        }
        ServerFrame::InteractionWaiting {
            interaction_id,
            seconds,
        } => {
            let now = std::time::Instant::now();
            if let Some(channel) = sh.interactions.at_work(interaction_id, seconds, now) {
                crate::interactions::changed(&sh.events, channel);
            }
        }
        ServerFrame::WidgetsChanged { channel_id } => {
            let _ = sh.events.send(ClientEvent::WidgetsChanged { channel_id });
        }
        ServerFrame::PanelsChanged { channel_id, went } => {
            sh.live_lines.may_be_there(channel_id, None);
            let _ = (sh.events).send(ClientEvent::PanelsChanged { channel_id, went });
        }
        ServerFrame::PanelChanged {
            channel_id,
            installation_id,
            panel_id,
            rev,
        } => {
            let panel = crate::panels::PanelKey {
                installation: installation_id,
                panel: panel_id,
            };
            sh.live_lines.may_be_there(channel_id, Some(&panel));
            let _ = sh.events.send(ClientEvent::PanelChanged {
                channel_id,
                panel,
                rev,
            });
        }
        ServerFrame::EphemeralMessage(answer) => {
            let now = std::time::Instant::now();
            if let Some(channel) = sh.interactions.ephemeral(answer, now) {
                crate::interactions::changed(&sh.events, channel);
            }
        }
        ServerFrame::TypingStarted {
            channel_id,
            user_id,
        } => {
            sh.typists
                .started(channel_id, user_id, std::time::Instant::now());
            crate::typing::changed(&sh.events, channel_id);
        }
        ServerFrame::StickersChanged { workspace_id } => {
            let which = workspace_id.map_or(crate::stickers::Stickers::Mine, |ws| {
                crate::stickers::Stickers::Workspace(ws)
            });
            let _ = sh.events.send(ClientEvent::StickersChanged(which));
        }
        ServerFrame::VoiceSound {
            channel_id,
            by,
            sound_id,
        } => crate::soundboard::played(sh, channel_id, by, sound_id),
        ServerFrame::VoiceReaction(thrown) => crate::thrown::came(sh, thrown),
        ServerFrame::GameSnapshot { seats } => Seats::hear(sh, Heard::Snapshot(seats)),
        ServerFrame::GameJoined(seat) => Seats::hear(sh, Heard::Joined(seat)),
        ServerFrame::GameLeft {
            user_id,
            channel_id,
            paused: false,
        } => Seats::hear(sh, Heard::Left(user_id, channel_id)),
        ServerFrame::GameLeft {
            user_id,
            channel_id,
            paused: true,
        } => Seats::hear(sh, Heard::Paused(user_id, channel_id)),
        ServerFrame::PanelLines {
            channel_id,
            installation_id,
            panel_id,
            sheet,
            run,
            part,
            watching_rev,
        } => {
            let at = LinesPlace::of(channel_id, installation_id, panel_id, sheet);
            let heard = live_lines::Heard::Lines {
                run,
                part,
                watching_rev,
            };
            LiveLines::hear(sh, &at, heard);
        }
        ServerFrame::PanelWatching {
            channel_id,
            installation_id,
            panel_id,
            sheet,
            watching,
            watching_rev,
        } => {
            let at = LinesPlace::of(channel_id, installation_id, panel_id, sheet);
            let heard = live_lines::Heard::Watching {
                people: watching,
                rev: watching_rev,
            };
            LiveLines::hear(sh, &at, heard);
        }
        ServerFrame::DocEdited(edited) => LiveDocs::edited(sh, edited),
        ServerFrame::DocCursors(cursors) => LiveDocs::cursors(sh, cursors),
        ServerFrame::DocPeople(people) => LiveDocs::people(sh, people),
        ServerFrame::DocOver { doc_id } => LiveDocs::over(sh, doc_id),
        ServerFrame::DocComments { doc_id } => LiveDocs::commented(sh, doc_id),
        ServerFrame::DocMentions => live_docs::comments::mentions_changed(sh),
        ServerFrame::DocsOpen(open) => LiveDocs::docs_open(sh, open),
        ServerFrame::DocsChanged { workspace_id } => LiveDocs::list_changed(sh, workspace_id),
        ServerFrame::DocChanged {
            workspace_id,
            doc_id,
            title,
        } => {
            if let Some(title) = title {
                LiveDocs::has_title(sh, doc_id, title);
            }
            let _ = sh.events.send(ClientEvent::DocsChanged(workspace_id));
        }
        ServerFrame::SoundsChanged { workspace_id } => crate::soundboard::changed(sh, workspace_id),
        ServerFrame::ReactionChanged(change) => {
            let channel = change.channel_id;
            match sh.cache.apply_reaction_change(change, sh.user.id).await {
                Ok(true) => sh.messages_changed(channel),
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "storing a reaction failed");
                    return Some(Outcome::Retry);
                }
            }
        }
        ServerFrame::PollChanged(change) => {
            let channel = change.channel_id;
            match sh.cache.apply_poll_change(change, sh.user.id).await {
                Ok(Some(changed)) => crate::polls::announce(&sh.events, channel, changed),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "storing a poll change failed");
                    return Some(Outcome::Retry);
                }
            }
        }
        ServerFrame::ScheduledChanged(list) => sh.scheduled_now(list.messages),
        ServerFrame::AccountExport(export) => {
            let _ = sh.events.send(ClientEvent::ExportChanged(export));
        }
        ServerFrame::DmRequestsChanged => crate::dm_requests::changed(sh),
        ServerFrame::FriendsChanged => crate::friends::changed(sh),
        ServerFrame::FriendWaved { from } => crate::waves::came(sh, from),
        ServerFrame::FriendDoing(now) => crate::doing::received(sh, now),
        ServerFrame::AgentDoing(now) => crate::agent_doing::received(sh, now),
        ServerFrame::RemindersChanged => {
            fetch_until_held(
                sh,
                "reminders",
                |sh| async move { sh.refresh_reminders().await },
            );
        }
        ServerFrame::VoiceSnapshot { states } => {
            // The counts of reports come before it.
            crate::reports::all_told(sh);
            crate::voice::learn_unknown(sh, states.iter().map(|s| s.user_id));
            sh.voice.replace(sh.user.id, states);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
            crate::declines::recheck(sh);
            // A change kept while offline (or that failed) goes now.
            crate::voice::tell_kept(sh);
        }
        ServerFrame::VoiceJoined(seat) => {
            crate::voice::learn_unknown(sh, [seat.user_id]);
            sh.voice.joined(sh.user.id, seat);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
            crate::declines::recheck(sh);
        }
        ServerFrame::VoiceLeft {
            user_id,
            channel_id,
        } => {
            sh.voice.left_channel(user_id, channel_id);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
            crate::declines::recheck(sh);
        }
        ServerFrame::VoiceSeat { channel_id } => {
            crate::voice::seat_said(sh, channel_id);
            crate::voice::give_up_seat(sh);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
            // Muted, if the seat went where nobody said it would.
            crate::voice::tell_kept(sh);
        }
        ServerFrame::VoicePings { channel_id, pings } => {
            crate::call::received_pings(sh, channel_id, pings);
        }
        ServerFrame::CallRings { rings } => {
            crate::voice::learn_unknown(sh, rings.iter().map(|r| r.from));
            crate::rings::replace(sh, rings);
        }
        ServerFrame::CallRinging(ring) => {
            crate::voice::learn_unknown(sh, [ring.from]);
            crate::rings::ringing(sh, ring);
        }
        ServerFrame::CallRingEnded { channel_id, reason } => {
            crate::rings::stopped(sh, channel_id, reason);
        }
        ServerFrame::CallDeclined {
            channel_id,
            user_id,
        } => {
            crate::voice::learn_unknown(sh, [user_id]);
            crate::declines::declined(sh, channel_id, user_id);
        }
        ServerFrame::CallRung {
            channel_id,
            user_id,
            rest_s,
        } => {
            crate::voice::learn_unknown(sh, [user_id]);
            let rest = crate::ring_again::rest(rest_s);
            crate::declines::rung_again(sh, channel_id, user_id, Instant::now(), rest);
        }
        ServerFrame::CallDirect { channel_id, direct } => {
            sh.calls.direct_said(channel_id, direct);
        }
        ServerFrame::CallSignal {
            channel_id,
            from,
            signal,
        } => match Signal::read(&signal.0) {
            Some(signal) => sh.calls.direct_word(DirectWord::Signal {
                room: channel_id,
                from,
                signal,
            }),
            // Not what it says: it's from the other person, and may name addresses.
            None => tracing::debug!("a direct call's signal this app doesn't read; ignored"),
        },
        ServerFrame::PlayCardChanged(change) => {
            if let Err(e) = crate::play_cards::changed(sh, *change).await {
                tracing::warn!(error = %e, "storing a game people were asked to failed");
                return Some(Outcome::Retry);
            }
        }
        ServerFrame::EventChanged(change) => {
            if let Err(e) = crate::channel_events::changed(sh, *change).await {
                tracing::warn!(error = %e, "storing who's going to an event failed");
                return Some(Outcome::Retry);
            }
        }
        ServerFrame::EventsChanged => crate::channel_events::read_again(sh),
        ServerFrame::PasskeysChanged => crate::passkeys::changed(sh),
        ServerFrame::RecoveryCodeMade { at } => crate::recovery_codes::code_made(sh, at),
        ServerFrame::InboxChanged => sh.inbox.want_read(),
        // Before the seat's own word: until the app has said who moved you, your
        // microphone stays closed.
        ServerFrame::VoiceMoved { by, from, to } => {
            crate::voice::learn_unknown(sh, [by]);
            sh.voice.moved(by, from, to);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
        }
        ServerFrame::VoiceDisconnected { by, channel_id } => {
            crate::voice::learn_unknown(sh, [by]);
            let _ = sh
                .events
                .send(ClientEvent::VoiceDisconnected { by, channel_id });
        }
        ServerFrame::VoiceRights {
            channel_id,
            sources,
            reason,
            until,
        } => {
            let why = crate::voice_host::HeldBack::from_rights(&sources, reason, until);
            sh.voice.set_held_back(channel_id, why);
            let _ = sh.events.send(ClientEvent::VoiceChanged);
        }
        ServerFrame::LinkCardChanged(change) => match sh.cache.apply_link_cards(change).await {
            Ok(delta) => sh.applied(&delta),
            Err(e) => {
                tracing::warn!(error = %e, "storing a message's link cards failed");
                return Some(Outcome::Retry);
            }
        },
        ServerFrame::TerminalWatchers {
            id,
            watchers,
            fresh,
        } => {
            crate::voice::learn_unknown(sh, watchers.iter().copied());
            crate::call::terminals::listed(sh, id, watchers, fresh);
        }
        ServerFrame::VoiceCompany(now) => crate::call::company::received(sh, now),
        ServerFrame::TerminalUnwatched { id, .. } => crate::call::terminals::unwatched(sh, id),
    }
    None
}

async fn reset_channel(
    sh: &Arc<Shared>,
    channel: ChannelId,
    latest: Seq,
) -> Result<(), ClientError> {
    let ours = sh
        .cache
        .resume_map()?
        .get(&channel)
        .copied()
        .unwrap_or(Seq::ZERO);
    if latest < ours {
        // The server's history is behind our cache (e.g. restored from backup).
        sh.cache.purge_channel_history(channel).await?;
    }
    let page = sh.api.history(channel, Page::Latest).await?;
    sh.cache
        .adopt_latest_page(Timeline::Channel(channel), page.messages)
        .await?;
    sh.messages_changed(channel);
    Ok(())
}

// ---- outbox ---------------------------------------------------------------------------

pub(crate) async fn outbox_loop(sh: Arc<Shared>) {
    // Messages held for Undo Send when the app last quit go now: their Undo went with it.
    if let Err(e) = sh.cache.release_holds(now_ms()).await {
        tracing::warn!(error = %e, "releasing held sends failed");
    }
    let mut state_rx = sh.state.subscribe();
    loop {
        if sh.auth_expired() {
            // Sends stay queued; a new login will deliver them.
            sh.cancel.cancelled().await;
            return;
        }
        // What waits goes on waiting while you try out a role; stopping wakes this.
        let trying_out = sh.api.trying_out().is_on();
        let items = match sh.cache.next_outbox(now_ms()) {
            Ok(_) if trying_out => Vec::new(),
            Ok(items) => items,
            Err(ClientError::Closed) => return,
            Err(e) => {
                tracing::warn!(error = %e, "reading outbox failed");
                Vec::new()
            }
        };
        if !items.is_empty() {
            // One head per channel: channels proceed in parallel, each in FIFO order.
            let sends = items.into_iter().map(|it| send_one(&sh, it));
            tokio::select! {
                _ = futures_util::future::join_all(sends) => {}
                () = sh.cancel.cancelled() => return,
            }
            continue;
        }
        let wait = match sh.cache.next_outbox_due() {
            Ok(Some(due)) if !trying_out => {
                Duration::from_millis(u64::try_from(due - now_ms()).unwrap_or(0).max(10))
            }
            _ => Duration::from_secs(60),
        };
        tokio::select! {
            () = sh.outbox_wake.notified() => {}
            () = tokio::time::sleep(wait) => {}
            r = state_rx.changed() => if r.is_err() { return },
            () = sh.cancel.cancelled() => return,
        }
    }
}

pub(crate) fn send_backoff_ms(attempts: i64) -> i64 {
    let ceiling = SEND_RETRY_BASE_MS
        .saturating_mul(1 << attempts.clamp(0, 6))
        .min(SEND_RETRY_CAP_MS);
    fastrand::i64(0..=ceiling)
}

async fn send_one(sh: &Arc<Shared>, it: OutboxItem) {
    // Picked: from here on Undo Send can't take it back, whatever the clock says. One
    // taken back since it was read is not sent.
    match sh.cache.claim_send(it.local_id).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            tracing::warn!(error = %e, "marking a queued send as on its way failed");
            return;
        }
    }
    let result = match it.title.clone() {
        // A post is never held: the word filter blocks anything with a title instead.
        Some(title) => sh
            .api
            .create_post(
                it.channel_id,
                &yapp_protocol::forum::CreatePostRequest {
                    client_message_id: it.client_message_id,
                    title,
                    body: it.body.clone(),
                    attachment_ids: it.attachments.clone(),
                    reply_to: it.reply_to,
                    gif: None,
                },
            )
            .await
            .map(|m| crate::api::Sent::Message(Box::new(m))),
        None => send_message(sh, &it).await,
    };
    store_sent(sh, it, result).await;
}

/// `it`, a message (not a post), as `POST /v1/channels/{id}/messages`: sent, or held
/// for a moderator (beta slice 5b).
async fn send_message(sh: &Shared, it: &OutboxItem) -> Result<crate::api::Sent, ApiError> {
    sh.api
        .send_message(
            it.channel_id,
            &PostMessageRequest {
                client_message_id: it.client_message_id,
                body: it.body.clone(),
                attachment_ids: it.attachments.clone(),
                reply_to: it.reply_to,
                // GIFs aren't queued: they're sent at once (see `gifs.rs`).
                gif: None,
                thread_root: it.thread_root,
                // Queued for a server that turned out not to take it (it would refuse
                // the field): the reply goes to the thread alone rather than nowhere.
                also_in_channel: it.also_in_channel
                    && sh
                        .server_threads_also
                        .load(std::sync::atomic::Ordering::Relaxed),
                poll: None,
                silent: it.silent,
                // A server without `inbox.v1` refuses the field.
                thread_read_seq: it.thread_read_seq.filter(|_| sh.inbox.is_on()),
                // Never left out: an older server refuses them, and without them an agent could do
                // more than you chose.
                way: it.choice.as_ref().and_then(|choice| choice.way),
                model: it.choice.as_ref().and_then(|choice| choice.model.clone()),
                effort: it.choice.as_ref().and_then(|choice| choice.effort.clone()),
            },
        )
        .await
}

/// Keep what became of sending `it`: the server's copy, a failure, or a retry.
async fn store_sent(sh: &Arc<Shared>, it: OutboxItem, result: Result<crate::api::Sent, ApiError>) {
    let stored = match result {
        // Held for a moderator by the word filter (beta slice 5b): kept here, marked,
        // not sent again; a release arrives as the message itself.
        Ok(crate::api::Sent::Held) => sh.cache.mark_held(it.local_id).await,
        Ok(crate::api::Sent::Message(message)) => {
            // The server counted it, so slow mode starts now (thread replies count
            // too): before the cache says Sent, which the gateway's copy may even
            // have said already.
            sh.peace.posted(it.channel_id, Instant::now());
            match sh.cache.apply_messages(vec![*message]).await {
                Ok(delta) => {
                    sh.applied(&delta);
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        // Refused for good: a time-out or a lockdown's read-only hour (403) too, which
        // retrying can't change (beta slice 5b).
        Err(ApiError::Status {
            status: 400 | 403 | 404 | 413,
            code,
            message,
            ..
        }) => {
            // Rules this device didn't know of yet (offline at start): learn of them, so
            // the app can show them.
            if code == yapp_protocol::http::ErrorCode::RulesNotAccepted
                && let Err(e) = sh.refresh_directory().await
            {
                let e = ClientError::from(e);
                tracing::debug!(error = %e, "refreshing the workspace list failed");
            }
            sh.cache
                .mark_failed(it.local_id, crate::error::refusal_reason(code, &message))
                .await
        }
        Err(ApiError::Status { status: 401, .. }) => {
            sh.set_state(ConnectionState::AuthExpired);
            Ok(())
        }
        Err(ApiError::Status {
            status: 429,
            retry_after_s,
            limit,
            ..
        }) => {
            if limit == Some(yapp_protocol::http::RateLimitKind::SlowMode) {
                sh.peace
                    .told_to_wait(it.channel_id, Instant::now(), retry_after_s.unwrap_or(1));
            }
            let wait = i64::try_from(retry_after_s.unwrap_or(1))
                .unwrap_or(60)
                .saturating_mul(1000);
            sh.cache
                .schedule_retry(it.local_id, now_ms() + wait, "rate_limited".into())
                .await
        }
        Err(e) => {
            tracing::debug!(error = %e, attempts = it.attempts, "send failed; will retry");
            let reason = match e {
                ApiError::Transport(_) => "network".to_owned(),
                ApiError::TryingOut => "trying_out".to_owned(),
                ApiError::Status { status, .. } => format!("http_{status}"),
            };
            sh.cache
                .schedule_retry(it.local_id, now_ms() + send_backoff_ms(it.attempts), reason)
                .await
        }
    };
    match stored {
        // Its row's delivery state changed (sent rows were announced above).
        Ok(()) => {
            sh.inbox.answer_settled();
            sh.local_changed(it.channel_id, it.thread_root, it.also_in_channel);
        }
        Err(e) => tracing::warn!(error = %e, "updating outbox failed"),
    }
}

// ---- hole filler ----------------------------------------------------------------------

pub(crate) async fn hole_filler(sh: Arc<Shared>) {
    let mut first_seen: HashMap<(ChannelId, i64), Instant> = HashMap::new();
    // Threads are queued for catching up when a connection starts.
    let mut was_online = false;
    let mut tick = tokio::time::interval(HOLE_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = sh.cancel.cancelled() => return,
        }
        if *sh.state.borrow() != ConnectionState::Online {
            was_online = false;
            continue;
        }
        if !was_online {
            was_online = true;
            crate::threads::on_connect(&sh);
        }
        let Ok(channels) = sh.cache.resume_map() else {
            continue;
        };
        let mut present = HashSet::new();
        for channel in channels.into_keys() {
            let Ok(holes) = sh.cache.holes(channel) else {
                continue;
            };
            for hole in holes {
                let key = (channel, hole.start().get());
                present.insert(key);
                // A hole younger than HOLE_MIN_AGE is usually a frame still in flight.
                let since = *first_seen.entry(key).or_insert_with(Instant::now);
                if since.elapsed() >= HOLE_MIN_AGE {
                    fill_hole(&sh, channel, hole).await;
                }
            }
        }
        first_seen.retain(|k, _| present.contains(k));
        // Threads (ADR-0015): the one shown and those you're in; others wait to be opened.
        crate::threads::catch_up_due(&sh).await;
    }
}

async fn fill_hole(sh: &Arc<Shared>, channel: ChannelId, hole: RangeInclusive<Seq>) {
    let mut after = hole.start().get() - 1;
    while after < hole.end().get() {
        let Ok(cursor) = Seq::try_from(after) else {
            return;
        };
        let page = match sh.api.history(channel, Page::After(cursor)).await {
            Ok(p) => p,
            Err(e) => {
                tracing::debug!(error = %e, "hole fill failed");
                return;
            }
        };
        // History pages are of channel messages, which all have a seq.
        let Some(last) = page
            .messages
            .iter()
            .filter_map(|m| m.seq)
            .map(Seq::get)
            .max()
        else {
            return;
        };
        let has_more = page.has_more;
        if let Err(e) = sh.cache.apply_messages(page.messages).await {
            tracing::warn!(error = %e, "storing backfill failed");
            return;
        }
        sh.messages_changed(channel);
        after = last;
        if !has_more {
            return;
        }
    }
}

/// `origin` as a bare http(s) origin, the way [`Url::origin`](url::Url::origin) writes
/// it; `None` if it isn't one.
pub(crate) fn web_origin(origin: &str) -> Option<String> {
    let url = url::Url::parse(origin).ok()?;
    matches!(url.scheme(), "https" | "http").then(|| url.origin().ascii_serialization())
}

#[cfg(test)]
mod web_origin_tests {
    use super::web_origin;

    #[test]
    fn only_http_origins_are_kept() {
        assert_eq!(
            web_origin("https://Chat.Example.org/").as_deref(),
            Some("https://chat.example.org")
        );
        assert_eq!(web_origin("ftp://chat.example.org"), None);
        assert_eq!(web_origin("not an address"), None);
    }
}

#[cfg(test)]
mod skipped_frames_tests {
    use super::SkippedFrames;

    #[test]
    fn each_unknown_frame_type_is_logged_once() {
        let mut skipped = SkippedFrames::default();
        let forum = r#"{"t":"forum.post_updated","d":{"x":1}}"#;
        assert_eq!(
            skipped.first_time(forum).as_deref(),
            Some("forum.post_updated")
        );
        assert_eq!(skipped.first_time(forum), None, "once");
        let other = r#"{"t":"future.thing","d":{}}"#;
        assert_eq!(skipped.first_time(other).as_deref(), Some("future.thing"));
    }

    #[test]
    fn it_remembers_a_bounded_number_of_types() {
        let mut skipped = SkippedFrames::default();
        for n in 0..SkippedFrames::MAX + 10 {
            skipped.first_time(&format!(r#"{{"t":"x.{n}","d":{{}}}}"#));
        }
        assert_eq!(skipped.0.len(), SkippedFrames::MAX);
    }
}

#[cfg(test)]
mod way_back_tests {
    use super::*;

    /// The longest wait between two tries in a call, one try that hangs, and time to sign
    /// in and ask.
    #[test]
    fn the_servers_moment_covers_the_slowest_way_back_into_a_call() {
        let wait = Duration::from_millis(RECONNECT_CAP_IN_CALL_MS);
        let hangs =
            crate::ClientConfig::new(url::Url::parse("http://localhost").unwrap(), PathBuf::new())
                .request_timeout;
        let moment = yapp_server::voice::restart::MOMENT;
        assert!(moment >= wait + hangs + Duration::from_secs(5));
    }
}
