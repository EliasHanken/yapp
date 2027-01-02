//! Deterministic benchmark fixtures.
//!
//! A [`FixtureSpec`] plus its seed fully determines the generated data: every number is
//! drawn from one ChaCha8 stream in a fixed order, and only raw `u64`s are taken from
//! the RNG (all sampling is done here), so a dependency's sampling algorithm can never
//! change the output. [`FixtureData::digest`] pins the result; `v1`'s digest is frozen in
//! the tests and in `docs/benchmarks/fixtures.md`, and so is `v2`'s (v1 plus threads).
//! Changing anything that alters a digest requires a new spec version, never an edit to
//! a frozen one.

use std::collections::BTreeSet;

use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::{Rng as _, SeedableRng as _};
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, MessageId, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, MessageDto, ThreadDto, UserDto, WorkspaceDto};

/// What to generate. Construct with [`FixtureSpec::v1`] or [`FixtureSpec::v2`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureSpec {
    pub version: u32,
    pub seed: u64,
    /// Instance origin the fixture pretends to come from (never contacted).
    pub origin: &'static str,
    pub users: usize,
    pub workspaces: Vec<WorkspaceSpec>,
    pub start: OffsetDateTime,
    /// Threads under channel messages, generated after every channel message so that
    /// adding them leaves the channels exactly as they were.
    pub threads: Vec<ThreadsSpec>,
}

/// Threads under messages of one channel (ADR-0015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadsSpec {
    pub channel: &'static str,
    /// How many of its messages get a thread, with `replies` replies each (inclusive).
    pub roots: usize,
    pub replies: (u64, u64),
    /// One more message gets a thread of this many replies: the stress case.
    pub big_thread: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSpec {
    pub name: &'static str,
    /// (channel name, message count)
    pub channels: Vec<(&'static str, usize)>,
}

impl FixtureSpec {
    /// The frozen v1 fixture: 50 users, 2 workspaces, 12 channels, 120,000 messages.
    pub fn v1() -> FixtureSpec {
        FixtureSpec {
            version: 1,
            seed: 0x5941_5050,
            origin: "http://fixture.invalid",
            users: 50,
            workspaces: vec![
                WorkspaceSpec {
                    name: "Dev Collective",
                    channels: vec![
                        ("general", 100_000),
                        ("development", 2_000),
                        ("design", 2_000),
                        ("random", 2_000),
                        ("releases", 2_000),
                        ("support", 2_000),
                    ],
                },
                WorkspaceSpec {
                    name: "Studio North",
                    channels: vec![
                        ("lobby", 2_000),
                        ("art", 2_000),
                        ("music", 2_000),
                        ("events", 2_000),
                        ("feedback", 2_000),
                        ("archive", 0),
                    ],
                },
            ],
            start: datetime!(2025-01-06 09:00:00 UTC),
            threads: Vec::new(),
        }
    }

    /// The frozen v2 fixture: v1 (the same seed, so the same channels and messages) plus
    /// threads in `general`: 2,000 messages with 1–30 replies each, and one with 5,000.
    pub fn v2() -> FixtureSpec {
        FixtureSpec {
            version: 2,
            threads: vec![ThreadsSpec {
                channel: "general",
                roots: 2_000,
                replies: (1, 30),
                big_thread: 5_000,
            }],
            ..FixtureSpec::v1()
        }
    }

    /// Shrink every channel (keeping at least one message where there were any) for
    /// fast tests of generator properties. Not for benchmarks.
    #[doc(hidden)]
    pub fn scale_for_tests(&mut self, factor: f64) {
        for ws in &mut self.workspaces {
            for (_, n) in &mut ws.channels {
                if *n > 0 {
                    *n = ((*n as f64 * factor).ceil() as usize).max(1);
                }
            }
        }
        for t in &mut self.threads {
            t.roots = ((t.roots as f64 * factor).ceil() as usize).max(1);
            t.big_thread = ((t.big_thread as f64 * factor).ceil() as usize).max(1);
        }
    }
}

/// Generated rows, in the shapes the server API returns.
#[derive(Debug, Clone)]
pub struct FixtureData {
    pub users: Vec<UserDto>,
    /// Workspaces with their channels (`latest_seq` set to each channel's count).
    pub workspaces: Vec<WorkspaceDto>,
    /// Ascending seq within each channel, channels in spec order; then the thread
    /// replies (no seq), thread by thread, ascending by thread seq.
    pub messages: Vec<MessageDto>,
}

impl FixtureData {
    /// SHA-256 over canonical JSON lines of all messages in (channel id, seq, thread
    /// root, thread seq) order. Thread replies (no seq) come first in their channel.
    pub fn digest(&self) -> [u8; 32] {
        let mut refs: Vec<&MessageDto> = self.messages.iter().collect();
        refs.sort_by_key(|m| {
            (
                m.channel_id.as_uuid(),
                m.seq,
                m.thread_root.map(|r| r.as_uuid()),
                m.thread_seq,
            )
        });
        let mut h = Sha256::new();
        for m in refs {
            // MessageDto serializes with a fixed field order and RFC 3339 timestamps.
            let line = serde_json::to_string(m).unwrap_or_default();
            h.update(line.as_bytes());
            h.update(b"\n");
        }
        h.finalize().into()
    }

    pub fn channels(&self) -> impl Iterator<Item = &ChannelDto> {
        self.workspaces.iter().flat_map(|w| &w.channels)
    }
}

struct Gen(ChaCha8Rng);

impl Gen {
    fn u64(&mut self) -> u64 {
        self.0.next_u64()
    }

    /// Uniform in `0..n` (modulo bias is irrelevant here and keeps the stream simple).
    fn below(&mut self, n: u64) -> u64 {
        self.u64() % n.max(1)
    }

    /// Uniform in `lo..=hi`.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    /// True with probability `per_mille / 1000`.
    fn chance(&mut self, per_mille: u64) -> bool {
        self.below(1000) < per_mille
    }

    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len() as u64) as usize]
    }

    /// A UUIDv7 with the given timestamp and generated random bits.
    fn uuid_v7(&mut self, unix_ms: u64) -> Uuid {
        let mut rand = [0u8; 10];
        rand[..8].copy_from_slice(&self.u64().to_le_bytes());
        rand[8..].copy_from_slice(&self.u64().to_le_bytes()[..2]);
        uuid::Builder::from_unix_timestamp_millis(unix_ms, &rand).into_uuid()
    }
}

const WORDS: &[&str] = &[
    "the",
    "build",
    "is",
    "green",
    "again",
    "after",
    "we",
    "fixed",
    "flaky",
    "test",
    "can",
    "someone",
    "review",
    "my",
    "branch",
    "today",
    "deploy",
    "looks",
    "good",
    "on",
    "staging",
    "latency",
    "dropped",
    "by",
    "half",
    "nice",
    "work",
    "meeting",
    "moved",
    "to",
    "three",
    "please",
    "check",
    "logs",
    "for",
    "errors",
    "release",
    "notes",
    "are",
    "ready",
    "design",
    "feedback",
    "welcome",
    "here",
    "a",
    "quick",
    "question",
    "about",
    "cache",
    "invalidation",
    "and",
    "naming",
    "things",
    "thanks",
    "everyone",
    "shipping",
    "this",
    "week",
    "maybe",
    "next",
    "sprint",
    "coffee",
    "anyone",
    "lunch",
    "plan",
    "draft",
    "updated",
    "spec",
    "agreed",
    "blocked",
    "waiting",
    "merge",
    "conflict",
    "resolved",
    "benchmark",
    "numbers",
    "look",
    "promising",
    "rollback",
    "done",
    "ok",
];

/// Every fragment contains at least one scalar in U+1F300..=U+1FAFF or a regional
/// indicator, so tests can detect the overlay.
const EMOJI: &[&str] = &[
    "👨\u{200d}👩\u{200d}👧\u{200d}👦",
    "🧑🏿\u{200d}💻",
    "👍🏽",
    "🚀",
    "🎉🎉",
    "🇳🇴",
    "🇯🇵 🇧🇷",
    "🏳\u{fe0f}\u{200d}🌈",
    "😂",
    "🙏🏻 thanks",
];
const CJK: &[&str] = &[
    "今日は良い天気ですね",
    "我们明天发布",
    "テストが通りました",
    "請檢查這個問題",
    "東京で会いましょう",
];
const RTL: &[&str] = &[
    "مرحبا بالجميع",
    "שלום לכולם",
    "تم النشر بنجاح",
    "the release מוכן now",
    "build رقم 42 passed",
];
const COMBINING: &[&str] = &[
    "e\u{301}cole",
    "n\u{303}an\u{303}a",
    "Z\u{36b}\u{33e}\u{35b}algo",
    "a\u{30a}ngstro\u{308}m",
];
const MARKUP: &[&str] = &[
    "<script>alert(1)</script>",
    "<img src=x onerror=alert(1)>",
    "**bold** <script>document.cookie</script>",
];

const FIRST: &[&str] = &[
    "Ada", "Bo", "Chen", "Dana", "Émile", "Farah", "Gus", "Hana", "Ivo", "Jun",
];
const LAST: &[&str] = &["Okafor", "Lindqvist", "Nakamura", "García", "Søndergaard"];

fn body(g: &mut Gen) -> String {
    let class = g.below(100);
    let (target, exact) = match class {
        0..70 => (g.range(5, 80), false),
        70..90 => (g.range(80, 400), false),
        90..98 => (g.range(400, 2000), false),
        _ => (4000, true),
    };
    let mut fragments = Vec::new();
    if g.chance(150) {
        fragments.push(g.pick(EMOJI));
    }
    if g.chance(50) {
        fragments.push(g.pick(CJK));
    }
    if g.chance(30) {
        fragments.push(g.pick(RTL));
    }
    if g.chance(20) {
        fragments.push(g.pick(COMBINING));
    }
    if g.chance(10) {
        fragments.push(g.pick(MARKUP));
    }
    // Overlays go first so truncation to an exact length never removes them.
    let mut s = String::new();
    let mut n = 0u64;
    for f in fragments {
        if !s.is_empty() {
            s.push(' ');
            n += 1;
        }
        s.push_str(f);
        n += f.chars().count() as u64;
    }
    while n < target {
        if !s.is_empty() {
            let sep = if target > 200 && g.chance(15) {
                "\n\n"
            } else {
                " "
            };
            s.push_str(sep);
            n += sep.len() as u64;
        }
        let w = g.pick(WORDS);
        s.push_str(w);
        n += w.len() as u64;
    }
    if exact {
        s = s.chars().take(4000).collect();
        // Never end on whitespace: bodies are stored as normalized by MessageBody.
        if s.ends_with(char::is_whitespace) {
            s.pop();
            s.push('x');
            if s.ends_with(char::is_whitespace) {
                s.pop();
                s.push('x');
            }
        }
    }
    s
}

fn gap_seconds(g: &mut Gen) -> i64 {
    let s = match g.below(100) {
        0..80 => g.range(5, 120),
        80..95 => g.range(121, 1800),
        _ => g.range(1801, 7200),
    };
    s as i64
}

fn unix_ms(t: OffsetDateTime) -> u64 {
    u64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(0)
}

/// Generate the fixture. Same spec, same output, on every platform.
pub fn generate(spec: &FixtureSpec) -> FixtureData {
    let mut g = Gen(ChaCha8Rng::seed_from_u64(spec.seed));
    let t0 = unix_ms(spec.start);
    let users: Vec<UserDto> = (0..spec.users)
        .map(|i| UserDto {
            id: UserId::from_uuid(g.uuid_v7(t0)),
            username: format!("user{i:02}"),
            display_name: format!(
                "{} {}",
                FIRST[i % FIRST.len()],
                LAST[(i / FIRST.len()) % LAST.len()]
            ),
            avatar: None,
            bot: false,
        })
        .collect();

    let mut workspaces = Vec::new();
    let mut messages = Vec::new();
    let mut channel_index = 0i64;
    for ws_spec in &spec.workspaces {
        let ws_id = WorkspaceId::from_uuid(g.uuid_v7(t0));
        let mut channels = Vec::new();
        for (name, count) in &ws_spec.channels {
            let ch_id = ChannelId::from_uuid(g.uuid_v7(t0));
            // Stagger channel start times so channels interleave in time.
            let mut at = spec.start + time::Duration::minutes(7 * channel_index);
            channel_index += 1;
            let mut author = 0usize;
            let mut run_left = 0u64;
            for seq in 1..=*count as i64 {
                if run_left == 0 {
                    author = g.below(users.len() as u64) as usize;
                    run_left = g.range(1, 6);
                }
                run_left -= 1;
                if seq > 1 {
                    at += time::Duration::seconds(gap_seconds(&mut g));
                }
                let ms = unix_ms(at);
                messages.push(MessageDto {
                    forum_post: None,
                    forwarded: None,
                    components: Vec::new(),
                    play: None,
                    ask: None,
                    silent: false,
                    id: MessageId::from_uuid(g.uuid_v7(ms)),
                    channel_id: ch_id,
                    seq: Some(Seq::try_from(seq).unwrap_or(Seq::ZERO)),
                    author: users[author].clone(),
                    client_message_id: ClientMessageId::from_uuid(g.uuid_v7(ms)),
                    body: body(&mut g),
                    created_at: at,
                    edited_at: None,
                    deleted: false,
                    rev: 0,
                    attachments: Vec::new(),
                    reply_to: None,
                    reactions: None,
                    gif: None,
                    call: None,
                    thread_root: None,
                    thread_seq: None,
                    thread: None,
                    poll: None,
                    event: None,
                    link_cards: None,
                });
            }
            channels.push(ChannelDto {
                id: ch_id,
                workspace_id: ws_id,
                name: (*name).to_owned(),
                kind: ChannelKind::Public,
                medium: Default::default(),
                latest_seq: Seq::try_from(*count as i64).unwrap_or(Seq::ZERO),
                last_read_seq: Seq::ZERO,
                topic: String::new(),
                muted: false,
                muted_until: None,
                slow_mode_s: 0,
                room: None,
                access: Default::default(),
                repository: None,
            });
        }
        workspaces.push(WorkspaceDto {
            id: ws_id,
            name: ws_spec.name.to_owned(),
            role: Role::Member,
            sign_up_allowed: false,
            channels,
            lockdown: None,
            timed_out_until: None,
            rules_pending: false,
            welcome_waits: false,
            everyone_moves: false,
            may_start_rooms: false,
            may_make_events: false,
            everyone_starts_rooms: false,
            everyone_makes_events: false,
            link_cards_off: false,
            games_off: false,
            kept_out: Vec::new(),
            tone: Default::default(),
            soundboard: false,
            standing: None,
            sections: Vec::new(),
            look: Default::default(),
        });
    }
    for threads in &spec.threads {
        let Some(channel) = workspaces
            .iter()
            .flat_map(|w| &w.channels)
            .find(|c| c.name == threads.channel)
            .map(|c| c.id)
        else {
            continue;
        };
        add_threads(&mut g, threads, channel, &users, &mut messages);
    }
    FixtureData {
        users,
        workspaces,
        messages,
    }
}

/// Give `spec.roots + 1` distinct messages of `channel` a thread each, the first drawn
/// getting the big one, and append their replies to `messages`.
fn add_threads(
    g: &mut Gen,
    spec: &ThreadsSpec,
    channel: ChannelId,
    users: &[UserDto],
    messages: &mut Vec<MessageDto>,
) {
    let in_channel: Vec<usize> = (0..messages.len())
        .filter(|i| messages[*i].channel_id == channel && messages[*i].seq.is_some())
        .collect();
    let wanted = (spec.roots + 1).min(in_channel.len());
    let mut taken = BTreeSet::new();
    let mut roots = Vec::with_capacity(wanted);
    while roots.len() < wanted {
        let ix = in_channel[g.below(in_channel.len() as u64) as usize];
        if taken.insert(ix) {
            roots.push(ix);
        }
    }
    for (n, root_ix) in roots.into_iter().enumerate() {
        let count = if n == 0 {
            spec.big_thread as u64
        } else {
            g.range(spec.replies.0, spec.replies.1)
        };
        let root_id = messages[root_ix].id;
        let mut at = messages[root_ix].created_at;
        // Newest first, distinct, at most three.
        let mut repliers: Vec<UserDto> = Vec::new();
        for thread_seq in 1..=count as i64 {
            let author = &users[g.below(users.len() as u64) as usize];
            at += time::Duration::seconds(gap_seconds(g));
            let ms = unix_ms(at);
            messages.push(MessageDto {
                forum_post: None,
                forwarded: None,
                components: Vec::new(),
                play: None,
                ask: None,
                silent: false,
                id: MessageId::from_uuid(g.uuid_v7(ms)),
                channel_id: channel,
                seq: None,
                author: author.clone(),
                client_message_id: ClientMessageId::from_uuid(g.uuid_v7(ms)),
                body: body(g),
                created_at: at,
                edited_at: None,
                deleted: false,
                rev: 0,
                attachments: Vec::new(),
                reply_to: None,
                reactions: None,
                gif: None,
                call: None,
                thread_root: Some(root_id),
                thread_seq: Some(Seq::try_from(thread_seq).unwrap_or(Seq::ZERO)),
                thread: None,
                poll: None,
                event: None,
                link_cards: None,
            });
            repliers.retain(|u| u.id != author.id);
            repliers.insert(0, author.clone());
            repliers.truncate(3);
        }
        messages[root_ix].thread = Some(ThreadDto {
            root_id,
            channel_id: channel,
            last_seq: Seq::try_from(count as i64).unwrap_or(Seq::ZERO),
            reply_count: u32::try_from(count).unwrap_or(u32::MAX),
            last_reply_at: at,
            repliers,
            rev: 0,
        });
    }
}
