//! An agent at work, from the order to the result, as pictures: a made-up team has it build a
//! small app for their lifting.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_client_core::Appearance;
use yapp_client_core::cache::Cache;
use yapp_domain::{ChannelId, MessageId, UserId, WorkspaceId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::http::{MessageDto, UserDto, WorkspaceDto};
use yapp_protocol::panels::PanelDto;
use yapp_protocol::widgets::WidgetNode;

use super::ball::{save, with_pictures};
use crate::appearance::choose;

const TITLE: &str = "Liftbook";
const PLAN: [&str; 7] = [
    "Read how the team logs its lifts today",
    "Sketch the three screens",
    "Keep each lift on our server",
    "Make the big buttons",
    "Draw the last eight weeks",
    "Try it on a small phone",
    "Write down how to start it",
];
/// What a large plan has after those.
const MORE: [&str; 23] = [
    "Sign in with the team's accounts",
    "Show who lifted today",
    "Add notes to a lift",
    "Work out the next weight",
    "Count the sets",
    "A timer for the rest between sets",
    "Large text",
    "A dark look",
    "Work without the internet",
    "Send what waited once it's back",
    "Import the old paper lists",
    "Let people fix a wrong lift",
    "Ask before one is removed",
    "Keep a copy each night",
    "Try to bring a copy back",
    "Show the best lift of the year",
    "Share a week with the team",
    "Kilos or pounds",
    "Test ten people at once",
    "Find what's slow",
    "Read every word once more",
    "Put it on the server",
    "Tell the team it's there",
];

/// Who's in the picture, and where.
pub(super) struct World {
    pub channel: ChannelId,
    pub order: MessageId,
    pub tab: PanelDto,
    /// The one who looks, and Mika.
    pub people: Vec<UserDto>,
}

/// How the job stands at one moment.
struct Scene {
    name: &'static str,
    /// How many steps are done.
    past: usize,
    does: Option<(AgentDoingKind, Option<u32>)>,
    says: (&'static str, &'static str),
    note: &'static str,
    over: bool,
    /// Its steps, or its files, are unfolded.
    opens: Option<&'static str>,
    plan: Vec<&'static str>,
    /// Somebody else asked for it.
    theirs: bool,
}

fn scenes() -> Vec<Scene> {
    use AgentDoingKind::{Editing, Helpers, Reading, WaitingForYes};
    let working = |name, past, does| Scene {
        name,
        past,
        does: Some(does),
        says: ("Working", "busy"),
        note: "Kim asked for it",
        over: false,
        opens: None,
        plan: PLAN.to_vec(),
        theirs: false,
    };
    let over = |name, past, says, note| Scene {
        does: None,
        says,
        note,
        over: true,
        ..working(name, past, (Reading, None))
    };
    let mut changed = PLAN.to_vec();
    changed[5] = "Try it on two phones";
    changed.insert(4, "Ask Noor which colours");
    let long = [&PLAN[..], &MORE[..]].concat();
    vec![
        working("1-begins", 0, (Reading, None)),
        working("2-middle", 2, (Editing, None)),
        working("3-folded", 4, (Helpers, Some(3))),
        Scene {
            opens: Some("job-steps-done"),
            ..working("3b-unfolded", 4, (Helpers, Some(3)))
        },
        Scene {
            plan: changed,
            ..working("3c-plan-changed", 4, (Editing, None))
        },
        Scene {
            says: ("Waits for its owner", "warning"),
            note: "Kim asked for it. The question is at Kim's computer",
            ..working("4-waits", 5, (WaitingForYes, None))
        },
        over(
            "5-done",
            7,
            ("Done", "good"),
            "Kim asked for it. It took 24 minutes",
        ),
        Scene {
            opens: Some("job-files"),
            ..over(
                "5b-done-files",
                7,
                ("Done", "good"),
                "Kim asked for it. It took 24 minutes",
            )
        },
        over(
            "6-trouble",
            5,
            ("Cut off", "bad"),
            "Kim asked for it. Its program ended in the middle",
        ),
        Scene {
            says: ("Waits for its owner", "warning"),
            note: "Mika asked for it. The question is at Mika's computer",
            theirs: true,
            ..working("7-waits-for-mika", 5, (WaitingForYes, None))
        },
        Scene {
            plan: long.clone(),
            ..working("8-thirty-steps", 11, (Editing, None))
        },
        Scene {
            plan: long,
            opens: Some("job-steps-later"),
            ..working("8b-thirty-steps-unfolded", 11, (Editing, None))
        },
    ]
}

/// The page as the server writes it for `scene`.
fn page(scene: &Scene) -> Result<Vec<WidgetNode>, String> {
    let (value, tone) = scene.says;
    let mut content = vec![json!({ "type": "rows", "rows": [{
        "id": "job", "icon": "code", "title": TITLE, "note": scene.note,
        "value": value, "tone": tone,
        "value_note": format!("{} of {} done", scene.past, scene.plan.len()),
        "bar": scene.past * 100 / scene.plan.len(),
    }] })];
    let is_done = scene.past == scene.plan.len();
    let sentence = match is_done {
        true => {
            "You can log a lift with one press, and see the last eight weeks. It keeps \
             everything on our own server."
        }
        false => "A small app to log a lift with one press, that keeps everything on our server.",
    };
    content.push(json!({ "type": "text", "text": sentence }));
    if is_done {
        content.push(json!({ "type": "rows", "rows": [{
            "id": "not-checked", "title": "Not checked",
            "note": "How it looks on a phone with large text.",
            "value": "The agent says so", "tone": "unsure",
        }] }));
    }
    if !is_done {
        let step = |(n, title): (usize, &&str)| {
            let mut row = json!({ "id": format!("step-{n}"), "lead": (n + 1).to_string(),
                "title": title });
            let stands = match (n.cmp(&scene.past), scene.over) {
                (std::cmp::Ordering::Less, _) => Some(("Done", "good")),
                (std::cmp::Ordering::Equal, false) => Some(("Now", "busy")),
                (std::cmp::Ordering::Equal, true) => Some(("Not finished", "off")),
                _ => None,
            };
            if let Some((value, tone)) = stands {
                row["value"] = value.into();
                row["tone"] = tone.into();
            }
            row
        };
        let plan: Vec<Value> = scene.plan.iter().enumerate().map(step).collect();
        content.push(json!({ "type": "heading", "text": "The plan" }));
        content.push(json!({ "type": "rows", "rows": plan }));
    }
    let changes = if scene.over {
        "What changed"
    } else {
        "What changes"
    };
    content.push(json!({ "type": "heading", "text": changes }));
    let files = [
        (
            "app/today.tsx",
            "142 new",
            "The first screen, with one large button for each lift.",
        ),
        ("app/weeks.tsx", "88 new", "The last eight weeks as bars."),
        (
            "server/lifts.rs",
            "61 new, 4 gone",
            "Keeps each lift, and who did it.",
        ),
        ("README.md", "12 new", "How to start it."),
    ];
    let files = files.iter().take(scene.past).enumerate();
    let files: Vec<Value> = files
        .map(|(n, (name, lines, why))| {
            json!({ "id": format!("file-{n}"), "title": name, "value": lines, "note": why })
        })
        .collect();
    content.push(match files.is_empty() {
        true => json!({ "type": "text", "small": true,
            "text": "What changes shows here, file by file." }),
        false => json!({ "type": "rows", "rows": files }),
    });
    serde_json::from_value(content.into()).map_err(|e| e.to_string())
}

fn person(id: UserId, name: &str, bot: bool) -> Value {
    json!({ "id": id, "username": name.to_lowercase(), "display_name": name, "bot": bot })
}

/// Keeps the team, its channel and what was said there in the store at `path`.
pub(super) fn world(path: &Path, answered: bool) -> Result<World, String> {
    let said = |e: &dyn std::fmt::Display| e.to_string();
    // The same each time, since the place's colour comes from it.
    let workspace = WorkspaceId::from_uuid(uuid::Uuid::from_u128(7));
    let (channel, order) = (ChannelId::new(), MessageId::new());
    // The one who looks, as `open` has it.
    let you = person(UserId::from_uuid(uuid::Uuid::nil()), "Kim", false);
    let atlas = person(UserId::new(), "Atlas", true);
    let (mika, noor) = (UserId::new(), UserId::new());
    let now = OffsetDateTime::now_utc();
    let message = |n: i64, id: MessageId, author: &Value, body: &str, reply: Value| {
        let at = now - time::Duration::minutes(20 - n);
        let at = at.format(&time::format_description::well_known::Rfc3339);
        let mut message = json!({ "id": id, "channel_id": channel, "seq": n, "author": author,
            "client_message_id": uuid::Uuid::now_v7(), "body": body,
            "created_at": at.unwrap_or_default() });
        if !reply.is_null() {
            message["reply_to"] = reply;
        }
        message
    };
    let none = || Value::Null;
    let mut messages = json!([
        message(
            1,
            MessageId::new(),
            &person(mika, "Mika", false),
            "I still write my lifts on paper, and then I lose the paper.",
            none()
        ),
        message(
            2,
            MessageId::new(),
            &person(noor, "Noor", false),
            "Then we make our own. Three screens, big buttons, and it keeps everything on our server.",
            none()
        ),
        message(
            3,
            order,
            &you,
            "@atlas build a small lifting app, with a server that keeps everyone's lifts",
            none()
        ),
        message(
            4,
            MessageId::new(),
            &atlas,
            "I'll build it. 7 steps · watch it on the tab **Liftbook**",
            json!({ "id": order, "seq": 3 })
        ),
    ]);
    if !answered && let Some(messages) = messages.as_array_mut() {
        messages.pop();
    }
    let channels: Vec<Value> = [("general", channel, 4), ("design", ChannelId::new(), 0)]
        .map(|(name, id, seq)| {
            json!({ "id": id, "workspace_id": workspace, "name": name, "kind": "public",
                "latest_seq": seq, "last_read_seq": seq })
        })
        .into();
    let places = json!([{ "id": workspace, "name": "Northlight", "role": "owner",
        "channels": channels }]);
    let places: Vec<WorkspaceDto> = serde_json::from_value(places).map_err(|e| said(&e))?;
    let messages: Vec<MessageDto> = serde_json::from_value(messages).map_err(|e| said(&e))?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| said(&e))?;
    let kept = rt.block_on(async {
        let cache = Cache::open(path)?;
        cache.upsert_directory(places, Vec::new()).await?;
        cache.apply_messages(messages).await?;
        cache.close().await;
        Ok::<_, yapp_client_core::ClientError>(())
    });
    kept.map_err(|e| said(&e))?;
    let tab = json!({ "installation_id": uuid::Uuid::now_v7(), "panel_id": "job",
        "title": TITLE, "bot": atlas, "state": "shown", "rev": 1,
        "job": { "order": order, "owner": UserId::from_uuid(uuid::Uuid::nil()) } });
    let tab = serde_json::from_value(tab).map_err(|e| said(&e))?;
    let people = json!([you, person(mika, "Mika", false), atlas]);
    let people = serde_json::from_value(people).map_err(|e| said(&e))?;
    Ok(World {
        channel,
        order,
        tab,
        people,
    })
}

/// Draws on for `ms`, a frame at a time.
pub(super) fn goes_on(chat: &mut super::Chat, ms: u64) -> Result<(), String> {
    for _ in 0..ms / 16 {
        chat.cx.advance_clock(Duration::from_millis(16));
        chat.frames(1, |_, _, _, cx| cx.notify())?;
    }
    Ok(())
}

/// Puts the pictures in `folder`, dark and light, and those of a narrow window. In `moves` are
/// those of each change on its way.
pub fn run(folder: &Path, made: Option<&Path>) -> Result<(), String> {
    super::work_in_chat::run(folder, made)?;
    std::fs::create_dir_all(folder.join("moves")).map_err(|e| e.to_string())?;
    for (wide, size) in [(super::WIDE, ""), (640.0, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let store = tempfile::tempdir().map_err(|e| e.to_string())?;
            let named = format!("{theme}{size}");
            job(folder, &store.path().join("world.db"), wide, how, &named)?;
        }
    }
    Ok(())
}

fn job(folder: &Path, store: &Path, wide: f32, how: Appearance, named: &str) -> Result<(), String> {
    let World {
        channel,
        order,
        tab,
        people,
    } = world(store, true)?;
    let (mut chat, client, _rt) = super::open(store, wide, with_pictures)?;
    let window = chat.window;
    chat.cx.update(|cx| choose(how, cx));
    let (first, known) = (tab.clone(), people.clone());
    chat.frames(1, move |_, shell, window, cx| {
        window.activate_window();
        shell.job_tab_for_bench(channel, first.clone(), cx);
        shell.only_the_page_for_bench(channel, known.clone());
    })?;
    let says = |does: Option<(AgentDoingKind, Option<u32>)>| {
        client.pretend_agent_doing(AgentDoing {
            channel_id: channel,
            agent_id: tab.bot.id,
            order,
            doing: does.map(|(kind, helpers)| AgentDoingDto {
                kind,
                helpers,
                since: OffsetDateTime::now_utc(),
            }),
        });
    };
    let picture = |chat: &mut super::Chat, name: &str| {
        let to = folder.join(format!("{name}-{named}.png"));
        save(&mut chat.cx, window.into(), &to)
    };
    says(Some((AgentDoingKind::Reading, None)));
    goes_on(&mut chat, 1200)?;
    chat.frames(1, |_, shell, window, cx| {
        shell.open_job_for_bench(window, cx)
    })?;
    let moves = wide == super::WIDE && how == Appearance::Dark;
    for scene in scenes() {
        says(scene.does);
        let mut now = tab.clone();
        if let Some(job) = &mut now.job {
            job.over = scene.over;
            job.owner = people[usize::from(scene.theirs)].id;
        }
        let content = page(&scene)?;
        chat.frames(1, move |_, shell, _, cx| {
            shell.job_page_for_bench(channel, now.clone(), content.clone(), cx);
            shell.unfold_job_for_bench(scene.opens, cx);
        })?;
        if moves {
            for (ms, name) in [
                (32, "032"),
                (32, "064"),
                (48, "112"),
                (64, "176"),
                (96, "272"),
            ] {
                goes_on(&mut chat, ms)?;
                picture(&mut chat, &format!("moves/{}-{name}ms", scene.name))?;
            }
        }
        goes_on(&mut chat, 1500)?;
        picture(&mut chat, scene.name)?;
    }
    Ok(())
}
