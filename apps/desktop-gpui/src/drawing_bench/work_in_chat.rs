//! An agent at work in its message in the channel, at the moments of the first demo of it, standing
//! and on the way from one to the next.

use std::path::Path;

use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_client_core::Appearance;
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::widgets::WidgetNode;

use super::ball::{save, with_pictures};
use super::work::{World, goes_on, world};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;

/// The times after a change at which there are pictures of it on its way.
const ON_THE_WAY: [u64; 6] = [32, 112, 208, 320, 480, 896];

/// How many trips of the ball are timed.
const TRIPS: usize = 10;

/// The plan.
const PLAN: [&str; 10] = [
    "Reading what you wrote down",
    "Looking up what the phones can do",
    "Splitting the work in two",
    "Making the three screens",
    "Making a place for the lifts",
    "Making the buttons work",
    "Opening it to the internet",
    "Signing in another way",
    "Testing the server",
    "Building it, in the background",
];

/// How the job stands at one moment.
struct Scene {
    name: &'static str,
    past: usize,
    /// How many are under way after those.
    now: usize,
    does: Option<AgentDoingKind>,
    says: (&'static str, &'static str),
    note: &'static str,
    over: bool,
}

fn scenes() -> Vec<Scene> {
    use AgentDoingKind::{Editing, Reading, Running, WaitingForYes};
    let working = |name, past, now, does| Scene {
        name,
        past,
        now,
        does: Some(does),
        says: ("Working", "busy"),
        note: "Kim asked for it",
        over: false,
    };
    let over = |name, past, now, says, note| Scene {
        does: None,
        says,
        note,
        over: true,
        ..working(name, past, now, Running)
    };
    vec![
        working("1-first", 0, 1, Reading),
        working("2-step", 3, 1, Editing),
        working("3-two-at-once", 4, 2, Editing),
        Scene {
            says: ("Waits for its owner", "warning"),
            note: "Kim asked for it. The question is at Kim's computer",
            ..working("4-asks", 6, 0, WaitingForYes)
        },
        working("7-goes-on", 8, 2, Running),
        over(
            "9-done-in-words",
            10,
            0,
            ("Done", "good"),
            "Kim asked for it. It took 24 minutes",
        ),
        over(
            "10-trouble",
            6,
            1,
            ("Cut off", "bad"),
            "Kim asked for it. Its program ended in the middle",
        ),
    ]
}

fn page(scene: &Scene) -> Result<Vec<WidgetNode>, String> {
    let (value, tone) = scene.says;
    let mut content: Vec<Value> = vec![json!({ "type": "rows", "rows": [{
        "id": "job", "icon": "code", "title": "Liftbook", "note": scene.note,
        "value": value, "tone": tone,
        "value_note": format!("{} of {} done", scene.past, PLAN.len()),
    }] })];
    content.push(
        json!({ "type": "text", "text": "You can log a lift with one press, and see \
        the last eight weeks. It keeps everything on our own server." }),
    );
    if scene.over && scene.past == PLAN.len() {
        content.push(json!({ "type": "rows", "rows": [{
            "id": "not-checked", "title": "Not checked",
            "note": "How it looks on a phone with large text.",
            "value": "The agent says so", "tone": "unsure",
        }] }));
    } else {
        let step = |(n, title): (usize, &&str)| {
            let tone = match n {
                n if n < scene.past => Some("good"),
                n if n < scene.past + scene.now && scene.over => Some("off"),
                n if n < scene.past + scene.now => Some("busy"),
                _ => None,
            };
            json!({ "id": format!("step-{n}"), "title": title, "tone": tone })
        };
        let rows: Vec<Value> = PLAN.iter().enumerate().map(step).collect();
        content.push(json!({ "type": "rows", "rows": rows }));
    }
    serde_json::from_value(content.into()).map_err(|e| e.to_string())
}

/// Puts the pictures in `folder`.
pub(super) fn run(folder: &Path) -> Result<(), String> {
    let chat = folder.join("chat");
    std::fs::create_dir_all(chat.join("moves")).map_err(|e| e.to_string())?;
    for (wide, size) in [(1440.0, ""), (700.0, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let named = format!("{theme}{size}");
            for answered in [false, true] {
                let store = tempfile::tempdir().map_err(|e| e.to_string())?;
                let store = store.path().join("world.db");
                let world = world(&store, answered)?;
                job(&chat, (&store, world), (wide, how, &named), answered)?;
            }
        }
    }
    Ok(())
}

fn job(
    folder: &Path,
    (store, world): (&Path, World),
    (wide, how, named): (f32, Appearance, &str),
    answered: bool,
) -> Result<(), String> {
    let World {
        channel,
        order,
        tab,
        people,
    } = world;
    let (mut chat, client, _rt) = super::open(store, wide, with_pictures)?;
    let window = chat.window;
    chat.cx.update(|cx| choose(how, cx));
    let tabs = if answered { vec![tab.clone()] } else { vec![] };
    chat.frames(1, move |_, shell, window, cx| {
        window.activate_window();
        shell.tabs_for_bench(channel, tabs.clone(), cx);
        shell.only_the_page_for_bench(channel, people.clone());
    })?;
    if !answered {
        // You asked it in the field, where its ball is.
        let mut atlas = agent("Atlas", client.user_id(), true);
        atlas.bot = tab.bot.clone();
        chat.frames(1, move |_, shell, window, cx| {
            shell.pretend_agents(vec![atlas.clone()], cx);
            shell.turn_to_ai(true, window, cx);
        })?;
    }
    let says = |does: Option<AgentDoingKind>| {
        client.pretend_agent_doing(AgentDoing {
            channel_id: channel,
            agent_id: tab.bot.id,
            order,
            doing: does.map(|kind| AgentDoingDto {
                kind,
                helpers: None,
                since: OffsetDateTime::now_utc(),
            }),
        });
    };
    let picture = |chat: &mut super::Chat, name: &str| {
        let to = folder.join(format!("{name}-{named}.png"));
        save(&mut chat.cx, window.into(), &to)
    };
    let moves = wide > 1000.0 && (how == Appearance::Dark || !answered);
    let on_the_way = |chat: &mut super::Chat, name: &str| {
        let mut before = 0;
        for ms in ON_THE_WAY.into_iter().filter(|_| moves) {
            goes_on(chat, ms - before)?;
            before = ms;
            picture(chat, &format!("moves/{name}-{ms:03}ms"))?;
        }
        goes_on(chat, 1500)?;
        picture(chat, name)
    };
    goes_on(&mut chat, 800)?;
    if !answered {
        let asks = |chat: &mut super::Chat| {
            let agent = tab.bot.id;
            let drawn = chat.frames(1, move |_, shell, _, cx| {
                shell.pretend_asked(order, agent, cx);
            });
            drawn.map(drop)
        };
        // Its entry begins a little after that.
        asks(&mut chat)?;
        goes_on(&mut chat, 200)?;
        on_the_way(&mut chat, "0-sent")?;
        says(Some(AgentDoingKind::Thinking));
        on_the_way(&mut chat, "0-took-it-up")?;
        return trips(&mut chat, asks, says, named);
    }
    says(Some(AgentDoingKind::Thinking));
    goes_on(&mut chat, 1500)?;
    for scene in scenes() {
        says(scene.does);
        let mut now = tab.clone();
        if let Some(job) = &mut now.job {
            job.over = scene.over;
        }
        let page = page(&scene)?;
        chat.frames(1, move |_, shell, _, cx| {
            shell.job_in_chat_for_bench(channel, now.clone(), page.clone(), cx);
        })?;
        on_the_way(&mut chat, scene.name)?;
    }
    Ok(())
}

/// What the frames cost in which the ball goes from the field to its entry.
fn trips(
    chat: &mut super::Chat,
    asks: impl Fn(&mut super::Chat) -> Result<(), String>,
    says: impl Fn(Option<AgentDoingKind>),
    named: &str,
) -> Result<(), String> {
    let mut took = Vec::new();
    for _ in 0..TRIPS {
        // It had taken that up, so its entry goes.
        says(None);
        super::ai::goes_on(chat, 1500)?;
        asks(chat)?;
        super::ai::goes_on(chat, 200)?;
        took.extend(super::ai::goes_on(chat, 640)?);
        says(Some(AgentDoingKind::Thinking));
        super::ai::goes_on(chat, 200)?;
    }
    super::print(&format!("{named}, its ball sets out"), &took);
    Ok(())
}
