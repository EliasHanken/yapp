//! An agent at work in its message in the channel, at the moments of the first demo of it, standing
//! and on the way from one to the next.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_client_core::Appearance;
use yapp_domain::{DocId, DocPictureId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::agent_tabs::{
    JobDto, JobMadeDto, JobStepDto, MadePageDto, StepCountDto, StepStands,
};
use yapp_protocol::widgets::WidgetNode;

use super::ball::{save, with_pictures};
use super::work::{World, goes_on, world};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;
use crate::avatar::render_image;

/// The times after a change at which there are pictures of it on its way.
const ON_THE_WAY: [u64; 6] = [32, 112, 208, 320, 480, 896];

/// How many trips of the ball are timed.
const TRIPS: usize = 10;

/// The plan, and which helper does each.
const PLAN: [(&str, Option<u32>); 11] = [
    ("Reading what you wrote down", None),
    ("Looking up what the phones can do", None),
    ("Splitting the work in two", None),
    ("Making the three screens", None),
    ("Making a place for the lifts", Some(1)),
    ("Making the buttons work", None),
    ("Opening it to the internet", Some(1)),
    ("Signing in for the first time", None),
    ("Signing in another way", None),
    ("Testing the server", Some(1)),
    ("Building it, in the background", None),
];

/// The one of them that doesn't work, and the next is done for it.
const FAILS: usize = 7;

/// How the job stands at one moment.
struct Scene {
    name: &'static str,
    past: usize,
    /// How many are under way after those.
    now: usize,
    does: Option<(AgentDoingKind, Option<u32>)>,
    says: (&'static str, &'static str),
    note: &'static str,
    over: bool,
    /// Which of the pictures of what's made there is.
    made: Option<u128>,
}

fn scenes() -> Vec<Scene> {
    use AgentDoingKind::{Editing, Reading, Running, WaitingForYes};
    let working = |name, past, now, does, made| Scene {
        name,
        past,
        now,
        does: Some(does),
        says: ("Working", "busy"),
        note: "Kim asked for it",
        over: false,
        made,
    };
    vec![
        working("1-first", 0, 1, (Reading, None), None),
        working("2-step", 3, 1, (Editing, None), None),
        working("3-picture", 4, 2, (Editing, Some(1)), Some(1)),
        Scene {
            says: ("Waits for its owner", "warning"),
            note: "Kim asked for it. The question is at Kim's computer",
            ..working("4-asks", 6, 0, (WaitingForYes, None), Some(1))
        },
        working("5-fails", 8, 0, (Running, None), Some(2)),
        working("6-goes-round", 8, 1, (Running, None), Some(2)),
        working("7-goes-on", 9, 2, (Running, None), Some(2)),
        Scene {
            does: None,
            says: ("Done", "good"),
            note: "Kim asked for it. It took 24 minutes",
            over: true,
            ..working("8-card", 11, 0, (Running, None), Some(2))
        },
        Scene {
            does: None,
            says: ("Done", "good"),
            note: "Kim asked for it. It took 24 minutes",
            over: true,
            ..working("9-done-in-words", 11, 0, (Running, None), None)
        },
        Scene {
            does: None,
            says: ("Cut off", "bad"),
            note: "Kim asked for it. Its program ended in the middle",
            over: true,
            ..working("10-trouble", 6, 1, (Running, None), None)
        },
        // Something small, made without a single step.
        Scene {
            does: None,
            says: ("Done", "good"),
            note: "Kim asked for it. It took 1 minute",
            over: true,
            ..working("11-small", 0, 0, (Running, None), Some(2))
        },
    ]
}

fn page(scene: &Scene, doc: DocId) -> Result<(Vec<WidgetNode>, JobDto), String> {
    let (value, tone) = scene.says;
    let plan = match scene.over && scene.past == 0 {
        true => &PLAN[..0],
        false => &PLAN[..],
    };
    let mut content: Vec<Value> = vec![json!({ "type": "rows", "rows": [{
        "id": "job", "icon": "code", "title": "Liftbook", "note": scene.note,
        "value": value, "tone": tone,
        "value_note": format!("{} of {} done", scene.past - usize::from(scene.past > FAILS), plan.len()),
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
    }
    let content = serde_json::from_value(content.into()).map_err(|e| e.to_string())?;
    let steps = plan.iter().enumerate().map(|(n, (title, by))| JobStepDto {
        title: (*title).into(),
        how: match n {
            n if n < scene.past => StepStands::Past,
            n if n < scene.past + scene.now && scene.over => StepStands::Unfinished,
            n if n < scene.past + scene.now => StepStands::Now,
            _ => StepStands::Open,
        },
        by: *by,
        failed: n == FAILS && scene.past > FAILS,
        count: (n == scene.past && scene.name == "7-goes-on")
            .then_some(StepCountDto { done: 26, of: 40 }),
        instead: (n == FAILS && scene.past > FAILS).then_some(FAILS as u32 + 2),
    });
    let made = scene.made.map(|picture| MadePageDto {
        doc,
        title: "Liftbook".into(),
        picture: Some(DocPictureId::from_uuid(uuid::Uuid::from_u128(picture))),
        says: Some("The first screen, with today's lifts.".into()),
    });
    let made = JobMadeDto {
        pages: made.into_iter().collect(),
        hidden: 0,
    };
    let steps = steps.collect();
    Ok((content, JobDto { steps, made }))
}

/// Puts the pictures in `folder`. What the agent made are `made-1.png` and then `made-2.png` in the
/// folder `made`.
pub(super) fn run(folder: &Path, made: Option<&Path>) -> Result<(), String> {
    let chat = folder.join("chat");
    std::fs::create_dir_all(chat.join("moves")).map_err(|e| e.to_string())?;
    for (wide, size) in [(1440.0, ""), (700.0, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let named = format!("{theme}{size}");
            for answered in [false, true] {
                let store = tempfile::tempdir().map_err(|e| e.to_string())?;
                let store = store.path().join("world.db");
                let world = world(&store, answered)?;
                job(&chat, (&store, world), made, (wide, how, &named), answered)?;
            }
        }
    }
    Ok(())
}

fn job(
    folder: &Path,
    (store, world): (&Path, World),
    made: Option<&Path>,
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
    let doc = DocId::new();
    for n in [1_u128, 2] {
        let Some(made) = made else { break };
        let file = made.join(format!("made-{n}.png"));
        let picture = image::open(file).map_err(|e| e.to_string())?;
        let picture = Arc::new(render_image(vec![image::Frame::new(picture.to_rgba8())]));
        let id = DocPictureId::from_uuid(uuid::Uuid::from_u128(n));
        chat.frames(1, |_, shell, _, _| {
            shell.picture_made_for_bench((doc, id), picture.clone())
        })?;
    }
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
        says(Some((AgentDoingKind::Thinking, None)));
        on_the_way(&mut chat, "0-took-it-up")?;
        return trips(&mut chat, asks, says, named);
    }
    says(Some((AgentDoingKind::Thinking, None)));
    goes_on(&mut chat, 1500)?;
    for scene in scenes() {
        says(scene.does);
        let mut now = tab.clone();
        if let Some(job) = &mut now.job {
            job.over = scene.over;
        }
        let page = page(&scene, doc)?;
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
    says: impl Fn(Option<(AgentDoingKind, Option<u32>)>),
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
        says(Some((AgentDoingKind::Thinking, None)));
        super::ai::goes_on(chat, 200)?;
    }
    super::print(&format!("{named}, its ball sets out"), &took);
    Ok(())
}
