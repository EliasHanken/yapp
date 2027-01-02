//! The message field as it asks an agent, as pictures, and what it costs while the agent works.

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{Keystroke, MouseExitEvent, MouseMoveEvent, PlatformInput, point, px};
use time::OffsetDateTime;
use yapp_client_core::Appearance;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agents::AgentDto;

use super::ball::{an_hour, save, with_pictures};
use crate::ai_field::made_up::{agent, offering};
use crate::ai_field::tint_of;
use crate::appearance::choose;
use crate::ball::Pattern;
use crate::composer::ComposeTarget;

/// Draws on for `ms`, a frame at a time, and what each took.
pub(super) fn goes_on(chat: &mut super::Chat, ms: u64) -> Result<Vec<Duration>, String> {
    let mut took = Vec::new();
    for _ in 0..ms / 8 {
        chat.cx.advance_clock(Duration::from_millis(8));
        took.extend(chat.frames(1, |_, _, _, cx| cx.notify())?);
    }
    Ok(took)
}

/// Puts the pictures of the chat over `fixture` in `folder`, and prints what a frame costs at
/// rest and while the agent works, and then an hour of that.
pub fn run(folder: &Path, fixture: &Path) -> Result<(), String> {
    let (mut chat, client, _rt) = super::open(fixture, super::WIDE, with_pictures)?;
    let places = client.workspaces().map_err(|e| e.to_string())?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?.id;
    let window = chat.window;
    let me = client.user_id();
    // Its ball and its tint are always the same ones, so that pictures can be compared.
    let mut atlas = std::iter::repeat_with(|| agent("Atlas", me, true))
        .find(|one| Pattern::of(one.bot.id) == Pattern::Even && tint_of(one.bot.id) == 0)
        .expect("there's always another");
    atlas.computer_label = Some("Mac mini".into());
    let atlas = offering(atlas, channel);
    client.pretend_server_agents_ways(true);
    let bot = atlas.bot.id;
    let agents = vec![atlas, agent("Forge", me, false)];
    for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        chat.cx.update(|cx| choose(how, cx));
        let agents = agents.clone();
        chat.frames(1, move |_, shell, window, cx| {
            window.activate_window();
            shell.select_channel(channel, cx);
            shell.pretend_agents(agents.clone(), cx);
            window.focus(&shell.list_focus, cx);
            shell.let_boxes_rest();
        })?;
        goes_on(&mut chat, 500)?;
        let picture = |chat: &mut super::Chat, name: &str| {
            let to = folder.join(format!("field-{theme}-{name}.png"));
            save(&mut chat.cx, window.into(), &to)
        };
        picture(&mut chat, "0-one-line")?;
        chat.frames(1, |_, shell, window, cx| {
            shell.focus_composer_of(ComposeTarget::Channel, window, cx)
        })?;
        goes_on(&mut chat, 500)?;
        picture(&mut chat, "1-rests")?;
        chat.frames(1, |_, shell, _, cx| {
            let words = "The start page looks good now.\nShall we show it to the others tomorrow?";
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text(words, cx));
            cx.notify();
        })?;
        goes_on(&mut chat, 600)?;
        picture(&mut chat, "1-two-lines")?;
        chat.frames(1, |_, shell, _, cx| {
            let words = "The start page looks good now.\nIt fits on a phone.\n\nShall we show it?";
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text(words, cx));
        })?;
        goes_on(&mut chat, 600)?;
        chat.frames(1, |_, shell, window, cx| shell.open_add_menu(window, cx))?;
        goes_on(&mut chat, 600)?;
        picture(&mut chat, "1-adds")?;
        chat.frames(1, |_, shell, window, cx| {
            shell.close_add_menu(window, cx);
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text("", cx));
        })?;
        goes_on(&mut chat, 600)?;
        chat.frames(1, |_, shell, window, cx| shell.turn_to_ai(true, window, cx))?;
        // The same moments as the demo's.
        let mut took = Vec::new();
        for (name, ms) in [("2-opens-a", 24), ("2-opens-b", 72), ("2-opens-c", 96)] {
            took.extend(goes_on(&mut chat, ms)?);
            picture(&mut chat, name)?;
        }
        took.extend(goes_on(&mut chat, 2000)?);
        super::print(&format!("{theme}, opens"), &took);
        picture(&mut chat, "3-ai")?;
        super::print(
            "lit, at rest",
            &chat.frames(300, |_, _, _, cx| cx.notify())?,
        );
        chat.frames(1, |_, shell, _, cx| {
            let words = "Make the start page work on a phone, and show me how it looks";
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text(words, cx));
            cx.notify();
        })?;
        goes_on(&mut chat, 600)?;
        picture(&mut chat, "3-written")?;
        // Past +, Chat and AI to the round button.
        for _ in 0..4 {
            let tab = Keystroke::parse("tab").map_err(|e| e.to_string())?;
            let pressed = (chat.cx).update_window(window.into(), |_, window, cx| {
                window.dispatch_keystroke(tab, cx)
            });
            pressed.map_err(|e| e.to_string())?;
        }
        goes_on(&mut chat, 600)?;
        picture(&mut chat, "3-keys")?;
        chat.frames(1, |_, shell, window, cx| {
            shell.focus_composer_of(ComposeTarget::Channel, window, cx)
        })?;
        chat.frames(1, |_, shell, _, cx| {
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text("", cx));
            shell.client.pretend_typing(channel, bot, true);
            cx.notify();
        })?;
        goes_on(&mut chat, 1500)?;
        picture(&mut chat, "4-at-work")?;
        super::print("at work", &chat.frames(300, |_, _, _, cx| cx.notify())?);
        chat.frames(1, |_, shell, window, cx| {
            shell.turn_to_ai(false, window, cx)
        })?;
        let took = goes_on(&mut chat, 1500)?;
        super::print(&format!("{theme}, goes back"), &took);
        picture(&mut chat, "5-chat-again")?;
        chat.frames(1, |_, shell, _, cx| {
            let input = shell.composer.input.clone();
            input.update(cx, |input, cx| input.set_text("", cx));
            shell.client.pretend_typing(channel, bot, false);
        })?;
    }
    for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        chat.cx.update(|cx| choose(how, cx));
        moods(&mut chat, folder, theme, channel, bot)?;
        ways(&mut chat, folder, theme, &agents)?;
    }
    // The field remembers whom you asked last, so it's the same ones there.
    narrow(folder, fixture, &agents)?;
    costs(&mut chat, channel, bot)
}

/// Atlas does `kind`, with so many helpers, or nothing.
fn does(
    chat: &mut super::Chat,
    (channel, bot, order): (ChannelId, UserId, MessageId),
    kind: Option<(AgentDoingKind, Option<u32>)>,
) -> Result<(), String> {
    let now = AgentDoing {
        channel_id: channel,
        agent_id: bot,
        order,
        doing: kind.map(|(kind, helpers)| AgentDoingDto {
            kind,
            helpers,
            since: OffsetDateTime::now_utc(),
        }),
    };
    chat.frames(1, |_, shell, _, cx| {
        shell.client.pretend_agent_doing(now);
        cx.notify();
    })?;
    Ok(())
}

/// The pointer is at `at` in the window.
fn points(chat: &mut super::Chat, at: Option<[f32; 2]>) -> Result<(), String> {
    let [x, y] = at.unwrap_or([0.0; 2]).map(px);
    let position = point(x, y);
    let moved = match at {
        Some(_) => PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        None => PlatformInput::MouseExited(MouseExitEvent {
            position,
            pressed_button: None,
            modifiers: Default::default(),
        }),
    };
    let window = chat.window.into();
    let told = (chat.cx).update_window(window, |_, window, cx| window.dispatch_event(moved, cx));
    told.map(|_| ()).map_err(|e| e.to_string())
}

/// Each moment of the light, and what the agent's pill opens.
fn moods(
    chat: &mut super::Chat,
    folder: &Path,
    theme: &str,
    channel: ChannelId,
    bot: UserId,
) -> Result<(), String> {
    use AgentDoingKind as Kind;
    let (window, order) = (chat.window, MessageId::new());
    let job = (channel, bot, order);
    let picture = |chat: &mut super::Chat, name: &str| {
        let to = folder.join(format!("field-{theme}-{name}.png"));
        save(&mut chat.cx, window.into(), &to)
    };
    chat.frames(1, |_, shell, window, cx| {
        shell.client.pretend_online();
        shell.turn_to_ai(true, window, cx);
    })?;
    points(chat, Some([40.0, 300.0]))?;
    goes_on(chat, 4000)?;
    picture(chat, "7-rests")?;
    points(chat, Some([880.0, 640.0]))?;
    goes_on(chat, 1500)?;
    picture(chat, "7-near")?;
    points(chat, None)?;
    goes_on(chat, 1500)?;
    chat.frames(1, |_, shell, _, cx| {
        let input = shell.composer.input.clone();
        input.update(cx, |input, cx| {
            input.set_text("", cx);
            input.insert("Make the start page work on a phone", cx)
        });
    })?;
    goes_on(chat, 600)?;
    picture(chat, "7-you-write")?;
    chat.frames(1, |_, shell, _, cx| {
        let input = shell.composer.input.clone();
        input.update(cx, |input, cx| input.set_text("", cx));
    })?;
    for (name, kind, helpers) in [
        ("7-thinks", Kind::Thinking, None),
        ("7-builds", Kind::Editing, None),
        ("7-helpers-2", Kind::Helpers, Some(2)),
        ("7-helpers-9", Kind::Helpers, Some(9)),
        ("7-needs-you", Kind::WaitingForYes, None),
    ] {
        does(chat, job, Some((kind, helpers)))?;
        goes_on(chat, 3500)?;
        picture(chat, name)?;
    }
    does(chat, job, Some((Kind::Editing, None)))?;
    goes_on(chat, 2500)?;
    chat.frames(1, |_, shell, _, _| shell.ai_field.just_done())?;
    does(chat, job, None)?;
    for (name, ms) in [("7-done-a", 700), ("7-done-b", 400), ("7-done-c", 3000)] {
        goes_on(chat, ms)?;
        picture(chat, name)?;
    }
    chat.frames(1, |_, shell, window, cx| shell.open_agents_menu(window, cx))?;
    goes_on(chat, 800)?;
    picture(chat, "8-menu")?;
    chat.frames(1, |_, shell, window, cx| {
        shell.turn_to_ai(false, window, cx)
    })?;
    goes_on(chat, 1000)?;
    Ok(())
}

/// Ask, Plan and Build, and how fast.
fn ways(
    chat: &mut super::Chat,
    folder: &Path,
    theme: &str,
    agents: &[AgentDto],
) -> Result<(), String> {
    let window = chat.window;
    let picture = |chat: &mut super::Chat, name: &str| {
        let to = folder.join(format!("field-{theme}-{name}.png"));
        save(&mut chat.cx, window.into(), &to)
    };
    chat.frames(1, |_, shell, window, cx| shell.turn_to_ai(true, window, cx))?;
    for (word, way) in [
        ("build", AgentWay::Build),
        ("ask", AgentWay::Ask),
        ("plan", AgentWay::Plan),
    ] {
        chat.frames(1, |_, shell, _, cx| shell.choose_way(way, cx))?;
        goes_on(chat, 90)?;
        picture(chat, &format!("9-{word}-on-its-way"))?;
        goes_on(chat, 1500)?;
        picture(chat, &format!("9-{word}"))?;
    }
    chat.frames(1, |_, shell, window, cx| shell.open_speeds_menu(window, cx))?;
    goes_on(chat, 800)?;
    picture(chat, "9-fast-or-deep")?;
    // Its owner hasn't said yet which is which.
    let mut agents = agents.to_vec();
    (agents[0].quick_model, agents[0].deep_model) = (None, None);
    chat.frames(1, move |_, shell, _, cx| {
        shell.pretend_agents(agents.clone(), cx)
    })?;
    goes_on(chat, 800)?;
    picture(chat, "9-models")?;
    chat.frames(1, |_, shell, window, cx| {
        shell.turn_to_ai(false, window, cx)
    })?;
    goes_on(chat, 1000)?;
    Ok(())
}

/// What the light costs, a minute of each, as the app's own timers have it drawn.
fn costs(chat: &mut super::Chat, channel: ChannelId, bot: UserId) -> Result<(), String> {
    use AgentDoingKind as Kind;
    let job = (channel, bot, MessageId::new());
    chat.frames(1, |_, shell, window, cx| {
        shell.client.pretend_online();
        shell.turn_to_ai(false, window, cx);
    })?;
    goes_on(chat, 2000)?;
    a_minute(chat, "in the chat, at rest", false)?;
    chat.frames(1, |_, shell, window, cx| shell.turn_to_ai(true, window, cx))?;
    goes_on(chat, 2000)?;
    a_minute(chat, "it breathes, and you're there", true)?;
    goes_on(chat, 32_000)?;
    a_minute(chat, "nobody there", false)?;
    for (name, kind, helpers) in [
        ("it thinks", Kind::Thinking, None),
        ("it builds", Kind::Editing, None),
        ("it builds with 3 helpers", Kind::Helpers, Some(3)),
        ("it builds with 9 helpers", Kind::Helpers, Some(9)),
        ("it waits for you", Kind::WaitingForYes, None),
    ] {
        does(chat, job, Some((kind, helpers)))?;
        goes_on(chat, 4000)?;
        a_minute(chat, name, false)?;
    }
    does(chat, job, None)?;
    chat.frames(1, |_, shell, _, _| shell.ai_field.works_on = true)?;
    an_hour(chat);
    Ok(())
}

/// A minute without anybody doing anything, or with a key now and then if you're `there`.
fn a_minute(chat: &mut super::Chat, name: &str, there: bool) -> Result<(), String> {
    const STEP: Duration = Duration::from_millis(5);
    let mut took = Duration::ZERO;
    for nth in 0..60_000 / STEP.as_millis() {
        if there && nth % 2_000 == 0 {
            let here = chat
                .window
                .update(&mut chat.cx, |shell, _, cx| shell.you_are_here(cx));
            here.map_err(|e| e.to_string())?;
        }
        let from = Instant::now();
        chat.cx.advance_clock(STEP);
        chat.cx.run_until_parked();
        took += from.elapsed();
    }
    let share = took.as_secs_f64() / 60.0 * 100.0;
    println!("a minute, {name}: {share:.2} % of a core");
    Ok(())
}

/// The field where there's least room.
fn narrow(folder: &Path, fixture: &Path, agents: &[AgentDto]) -> Result<(), String> {
    let (mut chat, client, _rt) = super::open(fixture, 640.0, with_pictures)?;
    let places = client.workspaces().map_err(|e| e.to_string())?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?.id;
    let window = chat.window;
    client.pretend_server_agents_ways(true);
    for (name, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        chat.cx.update(|cx| choose(how, cx));
        let agents = agents.to_vec();
        chat.frames(1, move |_, shell, window, cx| {
            window.activate_window();
            shell.select_channel(channel, cx);
            shell.pretend_agents(agents.clone(), cx);
            shell.turn_to_ai(true, window, cx);
        })?;
        goes_on(&mut chat, 2000)?;
        let to = folder.join(format!("field-{name}-6-narrow.png"));
        save(&mut chat.cx, window.into(), &to)?;
    }
    Ok(())
}
