//! The message field as it asks an agent, as pictures, and what it costs while the agent works.

use std::path::Path;
use std::time::Duration;

use gpui::Keystroke;
use yapp_client_core::Appearance;
use yapp_protocol::agents::AgentDto;

use super::ball::{an_hour, save, with_pictures};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;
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
    let mut atlas = agent("Atlas", me, true);
    atlas.computer_label = Some("Mac mini".into());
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
    chat.frames(1, |_, shell, window, cx| {
        shell.turn_to_ai(true, window, cx);
        shell.ai_field.works_on = true;
    })?;
    goes_on(&mut chat, 1500)?;
    // The field remembers whom you asked last, so it's the same ones there.
    narrow(folder, fixture, &agents)?;
    an_hour(&mut chat);
    Ok(())
}

/// The field where there's least room.
fn narrow(folder: &Path, fixture: &Path, agents: &[AgentDto]) -> Result<(), String> {
    let (mut chat, client, _rt) = super::open(fixture, 640.0, with_pictures)?;
    let places = client.workspaces().map_err(|e| e.to_string())?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?.id;
    let window = chat.window;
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
