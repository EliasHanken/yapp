//! The replay prompt: what `app dev` reads on stdin, and the events it makes.
//!
//! - `/hello world` uses a command, `press <custom_id>` presses a button;
//! - `send message.created [in general]` sends a built-in sample (the protocol's golden
//!   fixtures, so they can't drift from the wire), `send path/to/event.json` your own;
//! - `channel <name>` picks where replays happen (`general` to start with).
//!
//! Every replayed event gets a fresh UUIDv7 delivery id and the real app, installation
//! and workspace ids; samples get fresh message ids, the test workspace's channel, and
//! you as the person who did it. Nothing real is ever recorded to replay later: in a
//! shared test workspace that would put other people's messages on your disk.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, DeliveryId, InteractionId, MessageId};
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::bot::{BotAuthorDto, BotMemberDto};
use yapp_protocol::events::{EVENT_VERSION, Event, EventEnvelope};
use yapp_protocol::interactions::{InteractionAction, InteractionData};

/// How long a replayed interaction lasts, as a real one does.
pub const ANSWER_WINDOW: time::Duration = time::Duration::seconds(3);

/// What to type at the prompt.
pub const HELP: &str = "\
replay, as you in the bot's workspace (answers to /commands and presses are caught, not sent):
  /hello world                  use a command
  press <custom_id>             press a button on the bot's last answer
  send <event> [in <channel>]   send a sample: message.created, message.updated,
                                message.deleted, reaction.added, workspace.member.joined,
                                app.installed, app.uninstalled
  send <file.json>              send your own event (its type and data)
  channel <name>                replay in another channel
  ?                             this help        quit   stop the bot";

/// A built-in sample event: its type and its golden fixture.
pub struct Sample {
    pub kind: &'static str,
    json: &'static str,
}

macro_rules! sample {
    ($kind:literal, $file:literal) => {
        Sample {
            kind: $kind,
            json: include_str!(concat!(
                "../../../../../crates/protocol/tests/golden/",
                $file
            )),
        }
    };
}

/// Every event that isn't an interaction, from the protocol's golden fixtures.
pub const SAMPLES: &[Sample] = &[
    sample!("message.created", "event_message_created.json"),
    sample!("message.updated", "event_message_updated.json"),
    sample!("message.deleted", "event_message_deleted.json"),
    sample!("reaction.added", "event_reaction_added.json"),
    sample!(
        "workspace.member.joined",
        "event_workspace_member_joined.json"
    ),
    sample!("app.installed", "event_app_installed.json"),
    sample!("app.uninstalled", "event_app_uninstalled.json"),
];

/// One line typed at the prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `/name text`.
    Use {
        name: String,
        text: String,
    },
    /// `press <custom_id>`.
    Press {
        custom_id: String,
    },
    /// `send <sample> [in <channel>]`.
    Sample {
        kind: &'static str,
        channel: Option<String>,
    },
    /// `send <file>`.
    File(PathBuf),
    /// `channel <name>`.
    Channel(String),
    Help,
    Quit,
}

/// Read one line; `None` for an empty one.
pub fn parse(line: &str) -> Result<Option<Command>> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    if let Some(rest) = line.strip_prefix('/') {
        let (name, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if name.is_empty() {
            bail!("a command needs a name: /hello");
        }
        return Ok(Some(Command::Use {
            name: name.to_owned(),
            text: text.trim().to_owned(),
        }));
    }
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let command = match word {
        "?" | "help" => Command::Help,
        "q" | "quit" | "exit" => Command::Quit,
        "press" if !rest.is_empty() && !rest.contains(char::is_whitespace) => Command::Press {
            custom_id: rest.to_owned(),
        },
        "press" => bail!("press which button? press <custom_id>, such as `press wave`"),
        "channel" if !rest.is_empty() => Command::Channel(channel_name(rest)),
        "channel" => bail!("which channel? channel <name>"),
        "send" => send(rest)?,
        _ => bail!("not something to replay: {word} (? for help)"),
    };
    Ok(Some(command))
}

fn send(rest: &str) -> Result<Command> {
    if rest.is_empty() {
        bail!("send what? a sample such as `send message.created`, or a file (? for help)");
    }
    let (first, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    if let Some(sample) = SAMPLES.iter().find(|s| s.kind == first) {
        let more = more.trim();
        let channel = match more.strip_prefix("in") {
            _ if more.is_empty() => None,
            Some(name) if name.starts_with(char::is_whitespace) && !name.trim().is_empty() => {
                Some(channel_name(name.trim()))
            }
            _ => bail!(
                "after a sample, only `in <channel>`: send {} in general",
                sample.kind
            ),
        };
        return Ok(Command::Sample {
            kind: sample.kind,
            channel,
        });
    }
    Ok(Command::File(PathBuf::from(rest)))
}

fn channel_name(name: &str) -> String {
    name.trim_start_matches('#').to_owned()
}

/// Who and where replays come from: the bot's installation, and you.
#[derive(Debug, Clone)]
pub struct Context {
    pub bot: BotSelfDto,
    /// The person replays come from: you.
    pub me: BotMemberDto,
}

/// A replayed event's envelope, for `event` happening `now`.
pub fn envelope(ctx: &Context, event: Event, now: OffsetDateTime) -> EventEnvelope {
    EventEnvelope {
        delivery_id: DeliveryId::new(),
        event,
        version: EVENT_VERSION,
        app_id: ctx.bot.app_id,
        installation_id: ctx.bot.installation_id,
        workspace_id: ctx.bot.workspace_id,
        occurred_at: now,
    }
}

/// An interaction: you did `action` in `channel`, just now.
pub fn interaction(
    ctx: &Context,
    channel: ChannelId,
    action: InteractionAction,
    now: OffsetDateTime,
) -> EventEnvelope {
    let data = InteractionData {
        interaction_id: InteractionId::new(),
        channel_id: channel,
        user: ctx.me.clone(),
        expires_at: now + ANSWER_WINDOW,
        action,
    };
    envelope(ctx, Event::Interaction(data), now)
}

/// The sample `kind`, as if you just did it in `channel`.
pub fn sample(
    ctx: &Context,
    kind: &str,
    channel: ChannelId,
    now: OffsetDateTime,
) -> Result<EventEnvelope> {
    let sample = SAMPLES
        .iter()
        .find(|s| s.kind == kind)
        .ok_or_else(|| anyhow!("no sample {kind}"))?;
    let golden: EventEnvelope =
        serde_json::from_str(sample.json).context("a built-in sample doesn't read")?;
    let me = BotAuthorDto {
        id: ctx.me.id,
        bot: false,
    };
    let event = match golden.event {
        Event::MessageCreated(mut d) | Event::MessageUpdated(mut d) => {
            d.channel_id = channel;
            d.message.id = MessageId::new();
            d.message.channel_id = channel;
            d.message.author = me;
            d.message.created_at = now;
            if d.message.edited_at.is_some() {
                d.message.edited_at = Some(now);
            }
            if kind == "message.created" {
                Event::MessageCreated(d)
            } else {
                Event::MessageUpdated(d)
            }
        }
        Event::MessageDeleted(mut d) => {
            d.channel_id = channel;
            d.message_id = MessageId::new();
            Event::MessageDeleted(d)
        }
        Event::ReactionAdded(mut d) => {
            d.channel_id = channel;
            d.message_id = MessageId::new();
            d.user = me;
            Event::ReactionAdded(d)
        }
        Event::WorkspaceMemberJoined(mut d) => {
            d.member = ctx.me.clone();
            Event::WorkspaceMemberJoined(d)
        }
        Event::AppInstalled(mut d) => {
            d.version.clone_from(&ctx.bot.version);
            d.scopes.clone_from(&ctx.bot.scopes);
            Event::AppInstalled(d)
        }
        other => other,
    };
    Ok(envelope(ctx, event, now))
}

/// The most `send <file>` reads: an event is far smaller.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// The text of the event file at `path`, refused past [`MAX_FILE_BYTES`].
pub fn read_file(path: &Path) -> Result<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .with_context(|| format!("reading {}", path.display()))?;
    if text.len() as u64 > MAX_FILE_BYTES {
        bail!("{} is over 1 MiB; an event is far smaller", path.display());
    }
    Ok(text)
}

/// Your own event from a file's `json`: its `type` and `data` as written (an
/// interaction's id and deadline made fresh); the envelope's ids and time are always
/// this replay's.
pub fn from_file(ctx: &Context, json: &str, now: OffsetDateTime) -> Result<EventEnvelope> {
    let mut value: serde_json::Value =
        serde_json::from_str(json).context("that file isn't JSON")?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| anyhow!("an event is a JSON object with `type` and `data`"))?;
    let kind = object
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or_else(|| anyhow!("the event has no `type`"))?
        .to_owned();
    if !Event::KNOWN.contains(&kind.as_str()) {
        bail!(
            "this yapp-cli doesn't know events of type {kind:?}; known: {}",
            Event::KNOWN.join(", ")
        );
    }
    object.entry("data").or_insert(serde_json::json!({}));
    // Placeholders, replaced below with this replay's own.
    let placeholder = serde_json::json!(DeliveryId::new());
    for field in ["delivery_id", "app_id", "installation_id", "workspace_id"] {
        object.insert(field.to_owned(), placeholder.clone());
    }
    object.insert("version".to_owned(), serde_json::json!(EVENT_VERSION));
    object.insert(
        "occurred_at".to_owned(),
        serde_json::json!("2000-01-01T00:00:00Z"),
    );
    let read: EventEnvelope = serde_json::from_value(value)
        .map_err(|e| anyhow!("that isn't a {kind} event the server would send: {e}"))?;
    let event = match read.event {
        Event::Interaction(mut d) => {
            d.interaction_id = InteractionId::new();
            d.expires_at = now + ANSWER_WINDOW;
            Event::Interaction(d)
        }
        other => other,
    };
    Ok(envelope(ctx, event, now))
}

#[cfg(test)]
mod tests {
    use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
    use yapp_protocol::http::UserDto;

    use super::*;

    fn ctx() -> Context {
        let me = BotMemberDto {
            id: UserId::new(),
            username: "alice".into(),
            display_name: "Alice".into(),
            avatar: None,
            bot: false,
        };
        Context {
            bot: BotSelfDto {
                user: UserDto {
                    id: UserId::new(),
                    username: "dice-bot".into(),
                    display_name: "Dice".into(),
                    avatar: None,
                    bot: true,
                },
                installation_id: InstallationId::new(),
                app_id: AppId::new(),
                workspace_id: WorkspaceId::new(),
                version: "0.2.0".into(),
                scopes: vec!["commands".into()],
                features: Vec::new(),
                owner: None,
            },
            me,
        }
    }

    #[test]
    fn the_prompt_reads_commands_presses_and_sends() {
        let ok = |l: &str| parse(l).unwrap().unwrap();
        assert_eq!(
            ok("/hello world  "),
            Command::Use {
                name: "hello".into(),
                text: "world".into()
            }
        );
        assert_eq!(
            ok("/hello"),
            Command::Use {
                name: "hello".into(),
                text: String::new()
            }
        );
        assert_eq!(
            ok("press vote:pizza"),
            Command::Press {
                custom_id: "vote:pizza".into()
            }
        );
        assert_eq!(
            ok("send message.created in #general"),
            Command::Sample {
                kind: "message.created",
                channel: Some("general".into())
            }
        );
        assert_eq!(
            ok("send reaction.added"),
            Command::Sample {
                kind: "reaction.added",
                channel: None
            }
        );
        assert_eq!(
            ok("send events/my event.json"),
            Command::File(PathBuf::from("events/my event.json"))
        );
        assert_eq!(ok("channel random"), Command::Channel("random".into()));
        assert_eq!(ok("?"), Command::Help);
        assert_eq!(ok("quit"), Command::Quit);
        assert_eq!(parse("   ").unwrap(), None);
    }

    #[test]
    fn the_prompt_says_what_it_wants_for_a_bad_line() {
        for (line, says) in [
            ("/", "needs a name"),
            ("press", "press which button"),
            ("press two words", "press which button"),
            ("send", "send what"),
            ("send message.created to general", "only `in <channel>`"),
            ("send message.created in", "only `in <channel>`"),
            ("channel", "which channel"),
            ("hello", "not something to replay"),
        ] {
            let err = parse(line).unwrap_err().to_string();
            assert!(err.contains(says), "{line:?}: {err}");
        }
    }

    #[test]
    fn every_sample_reads_and_is_made_fresh() {
        let ctx = ctx();
        let channel = ChannelId::new();
        let now = OffsetDateTime::now_utc();
        for s in SAMPLES {
            let golden: EventEnvelope = serde_json::from_str(s.json).unwrap();
            let e = sample(&ctx, s.kind, channel, now).unwrap();
            assert_eq!(e.event.type_name(), s.kind);
            assert_ne!(e.delivery_id, golden.delivery_id, "a fresh delivery id");
            assert_eq!(e.delivery_id.as_uuid().get_version_num(), 7, "UUIDv7");
            assert_eq!(
                (e.app_id, e.installation_id, e.workspace_id),
                (
                    ctx.bot.app_id,
                    ctx.bot.installation_id,
                    ctx.bot.workspace_id
                ),
                "the real ids"
            );
            let json = serde_json::to_string(&e).unwrap();
            assert!(
                !json.contains("01900000-0000-7000-8000"),
                "no fixture id left: {json}"
            );
        }
        let Event::MessageCreated(d) = sample(&ctx, "message.created", channel, now).unwrap().event
        else {
            panic!()
        };
        assert_eq!((d.channel_id, d.message.channel_id), (channel, channel));
        assert_eq!(d.message.author.id, ctx.me.id);
    }

    #[test]
    fn a_replayed_command_comes_from_you_and_lasts_three_seconds() {
        let ctx = ctx();
        let now = OffsetDateTime::now_utc();
        let e = interaction(
            &ctx,
            ChannelId::new(),
            InteractionAction::Command {
                name: "hello".into(),
                text: "world".into(),
                options: Vec::new(),
            },
            now,
        );
        let Event::Interaction(d) = &e.event else {
            panic!()
        };
        assert_eq!(d.user, ctx.me);
        assert_eq!(d.expires_at, now + ANSWER_WINDOW);
        assert_eq!(d.interaction_id.as_uuid().get_version_num(), 7);
    }

    #[test]
    fn an_event_file_is_read_up_to_one_mib() {
        let dir = std::env::temp_dir().join(format!("yapp-cli-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.json");
        std::fs::write(&small, r#"{"type":"app.uninstalled"}"#).unwrap();
        assert!(read_file(&small).unwrap().contains("app.uninstalled"));
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        let err = read_file(&big).unwrap_err().to_string();
        assert!(err.contains("over 1 MiB"), "{err}");
        assert!(read_file(&dir.join("none.json")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn your_own_file_keeps_its_data_and_gets_this_replays_ids() {
        let ctx = ctx();
        let golden = include_str!(
            "../../../../../crates/protocol/tests/golden/event_interaction_button.json"
        );
        let e = from_file(&ctx, golden, OffsetDateTime::now_utc()).unwrap();
        let Event::Interaction(d) = &e.event else {
            panic!()
        };
        assert!(
            matches!(&d.action, InteractionAction::Button { custom_id, .. } if custom_id == "vote:pizza")
        );
        assert_ne!(
            d.interaction_id.to_string(),
            "01900000-0000-7000-8000-000000000047"
        );
        assert_eq!(e.installation_id, ctx.bot.installation_id);

        let bare = r#"{"type":"app.uninstalled"}"#;
        assert_eq!(
            from_file(&ctx, bare, OffsetDateTime::now_utc())
                .unwrap()
                .event
                .type_name(),
            "app.uninstalled"
        );
        for (bad, says) in [
            ("[]", "JSON object"),
            ("{}", "no `type`"),
            (r#"{"type":"app.exploded"}"#, "doesn't know"),
            (
                r#"{"type":"message.created","data":{}}"#,
                "isn't a message.created",
            ),
            ("nope", "isn't JSON"),
        ] {
            let err = from_file(&ctx, bad, OffsetDateTime::now_utc())
                .unwrap_err()
                .to_string();
            assert!(err.contains(says), "{bad}: {err}");
        }
    }
}
