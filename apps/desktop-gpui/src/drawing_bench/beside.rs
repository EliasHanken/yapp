//! Who's in a channel, in the panel beside it, as pictures: agents at work and at rest, and people.
//! It's the made-up team of the first demo.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_client_core::cache::Cache;
use yapp_client_core::{Appearance, ClientError, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId, Status, UserId, WorkspaceId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind as Kind};
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::{MessageDto, UserDto, WorkspaceDto};

use super::ball::{an_hour, save, with_pictures};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;

/// As wide as the demo.
const WIDE: f32 = 1440.0;
/// The times after a change at which there are pictures of it on its way.
const ON_THE_WAY: [u64; 5] = [32, 112, 208, 320, 480];

struct Team {
    general: ChannelId,
    studio: ChannelId,
    agents: Vec<AgentDto>,
    /// Kim, who looks, Mika, Robin and Noor.
    people: Vec<UserDto>,
}

impl Team {
    fn new() -> Team {
        // The one who looks, as `open` has it.
        let you = UserId::from_uuid(uuid::Uuid::nil());
        let person = |id, name: &str| UserDto {
            id,
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        };
        let others = ["Mika", "Robin", "Noor"].map(|name| person(UserId::new(), name));
        let agents = [
            "Atlas",
            "Bolt",
            "Reviewer",
            "Claude Code",
            "Codex",
            "Gemini",
        ];
        Team {
            general: ChannelId::new(),
            studio: ChannelId::new(),
            agents: agents.map(|name| agent(name, you, true)).into(),
            people: [person(you, "Kim")].into_iter().chain(others).collect(),
        }
    }

    fn readers(&self) -> Vec<UserDto> {
        let agents = self.agents.iter().map(|agent| agent.bot.clone());
        self.people.iter().cloned().chain(agents).collect()
    }

    /// Keeps the team, its channels and what was said there in the store at `path`.
    fn keep(&self, path: &Path) -> Result<(), String> {
        let said = |e: &dyn std::fmt::Display| e.to_string();
        let home = WorkspaceId::from_uuid(uuid::Uuid::from_u128(7));
        let channel = |(name, id, medium, seq): (&str, ChannelId, &str, i64)| {
            json!({ "id": id, "workspace_id": home, "name": name, "kind": "public",
                "medium": medium, "latest_seq": seq, "last_read_seq": seq })
        };
        let channels: Vec<Value> = [
            ("general", self.general, "text", 2),
            ("releases", ChannelId::new(), "text", 0),
            ("design", ChannelId::new(), "text", 0),
            ("Studio", self.studio, "voice", 0),
        ]
        .map(channel)
        .into();
        let places = json!([{ "id": home, "name": "Northlight", "role": "member",
            "channels": channels }]);
        let words = [
            (&self.people[1], "The new backup copies only what changed."),
            (
                &self.people[3],
                "Then we can test the server without waiting for it.",
            ),
        ];
        let message = |(n, (author, body)): (i64, (&UserDto, &str))| {
            let at = OffsetDateTime::now_utc() - time::Duration::minutes(20 - n);
            let at = at.format(&time::format_description::well_known::Rfc3339);
            json!({ "id": MessageId::new(), "channel_id": self.general, "seq": n,
                "author": author, "client_message_id": uuid::Uuid::now_v7(), "body": body,
                "created_at": at.unwrap_or_default() })
        };
        let messages: Value = (1..).zip(words).map(message).collect();
        let places: Vec<WorkspaceDto> = serde_json::from_value(places).map_err(|e| said(&e))?;
        let messages: Vec<MessageDto> = serde_json::from_value(messages).map_err(|e| said(&e))?;
        let rt = tokio::runtime::Runtime::new().map_err(|e| said(&e))?;
        let kept = rt.block_on(async {
            let cache = Cache::open(path)?;
            cache.upsert_directory(places, Vec::new()).await?;
            cache.apply_messages(messages).await?;
            cache.close().await;
            Ok::<_, ClientError>(())
        });
        kept.map_err(|e| said(&e))
    }

    /// Mika and Robin are in Studio, Noor is away, and Kim wrote what they're at.
    fn is_there(&self, client: &ClientHandle) -> Result<(), String> {
        let [_, mika, robin, noor] = &self.people[..] else {
            return Ok(());
        };
        let here = [
            (mika, Status::Online),
            (robin, Status::Online),
            (noor, Status::Idle),
        ];
        client.pretend_statuses(&here.map(|(who, how)| (who.id, how)));
        client.pretend_my_sentence("Shipping things");
        let seat = |who: &UserDto| {
            json!({ "user_id": who.id, "channel_id": self.studio, "self_mute": false,
                "self_deaf": false })
        };
        let seats = serde_json::from_value(json!([seat(mika), seat(robin)]));
        client.pretend_voice(seats.map_err(|e| e.to_string())?);
        Ok(())
    }

    fn does(&self, client: &ClientHandle, nth: usize, kind: Option<Kind>) {
        client.pretend_agent_doing(AgentDoing {
            channel_id: self.general,
            agent_id: self.agents[nth].bot.id,
            order: MessageId::from_uuid(uuid::Uuid::nil()),
            doing: kind.map(|kind| AgentDoingDto {
                kind,
                helpers: None,
                since: OffsetDateTime::now_utc(),
            }),
        });
    }
}

/// Draws on for `ms`, a frame at a time.
fn goes_on(chat: &mut super::Chat, ms: u64) -> Result<(), String> {
    for _ in 0..ms / 16 {
        chat.cx.advance_clock(Duration::from_millis(16));
        chat.frames(1, |_, _, _, cx| cx.notify())?;
    }
    Ok(())
}

/// Puts the pictures in `folder`, and in `moves` those of each change on its way.
pub fn run(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder.join("moves")).map_err(|e| e.to_string())?;
    for (wide, size) in [(WIDE, ""), (1000.0, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            beside(folder, wide, how, &format!("{theme}{size}"))?;
        }
    }
    Ok(())
}

fn beside(folder: &Path, wide: f32, how: Appearance, named: &str) -> Result<(), String> {
    let store = tempfile::tempdir().map_err(|e| e.to_string())?;
    let store = store.path().join("team.db");
    let mut team = Team::new();
    team.keep(&store)?;
    let (mut chat, client, rt) = super::open(&store, wide, with_pictures)?;
    let window = chat.window;
    chat.cx.update(|cx| choose(how, cx));
    client.pretend_online();
    rt.block_on(client.pretend_people(team.people.clone()))
        .map_err(|e| e.to_string())?;
    team.is_there(&client)?;
    let (general, readers, agents) = (team.general, team.readers(), team.agents.clone());
    chat.frames(1, move |_, shell, window, cx| {
        window.activate_window();
        shell.connection = ConnectionState::Online;
        shell.left_at.details_open = true;
        shell.select_channel(general, cx);
        shell.pretend_beside(readers.clone(), agents.clone(), cx);
    })?;
    let picture = |chat: &mut super::Chat, name: &str| {
        let to = folder.join(format!("{name}-{named}.png"));
        save(&mut chat.cx, window.into(), &to)
    };
    let moves = wide == WIDE && how == Appearance::Dark;
    let changes = |chat: &mut super::Chat, name: &str| {
        let mut before = 0;
        for ms in ON_THE_WAY.into_iter().filter(|_| moves) {
            goes_on(chat, ms - before)?;
            before = ms;
            picture(chat, &format!("moves/{name}-{ms:03}ms"))?;
        }
        goes_on(chat, 1500)?;
        picture(chat, name)
    };
    goes_on(&mut chat, 1000)?;
    picture(&mut chat, "1-at-rest")?;
    if moves {
        println!("all at rest:");
        an_hour(&mut chat);
    }
    team.does(&client, 0, Some(Kind::Running));
    team.does(&client, 1, Some(Kind::Working));
    changes(&mut chat, "2-at-work")?;
    team.does(&client, 0, Some(Kind::WaitingForYes));
    team.does(&client, 1, Some(Kind::Thinking));
    changes(&mut chat, "3-waits")?;
    // One leaves the channel, and another comes back.
    let gone = team.agents.remove(3);
    let readers = team.readers();
    let lists = |chat: &mut super::Chat, readers: Vec<UserDto>, agents: Vec<AgentDto>| {
        chat.frames(1, |_, shell, _, cx| {
            shell.pretend_beside(readers.clone(), agents.clone(), cx)
        })
    };
    lists(&mut chat, readers, team.agents.clone())?;
    changes(&mut chat, "4-one-left")?;
    team.agents.push(gone);
    lists(&mut chat, team.readers(), team.agents.clone())?;
    changes(&mut chat, "5-one-came")?;
    if moves {
        team.does(&client, 0, None);
        println!("one at work:");
        an_hour(&mut chat);
    }
    Ok(())
}
