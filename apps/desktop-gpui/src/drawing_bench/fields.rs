//! Every message field that asks no agent, as pictures: a channel's, a direct message's, a
//! thread's, and with a command or a code block in it.

use std::path::Path;

use gpui::{Context, EntityInputHandler as _, MouseMoveEvent, PlatformInput, Window, point, px};
use yapp_client_core::Appearance;
use yapp_client_core::cache::DirectView;
use yapp_client_core::commands::PickedCommand;
use yapp_domain::{ChannelId, Seq};
use yapp_protocol::interactions::CommandDto;

use super::ai::goes_on;
use super::ball::{save, with_pictures};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;
use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// As narrow as the app's window can be drawn with the sidebar beside the chat.
const NARROW: f32 = 640.0;

/// Where the + and the arrow are in the wide ones, for the hints they have.
const ADD: (f32, f32) = (350.0, 754.0);
const ARROW: (f32, f32) = (882.0, 754.0);

type Does = fn(&mut Shell, ChannelId, &mut Window, &mut Context<Shell>);

/// What's done to the channel's empty field for each picture.
const PLACES: [(&str, Does); 8] = [
    ("channel", |shell, _, _, cx| {
        write(
            shell,
            ComposeTarget::Channel,
            "Shall we show it?\nTomorrow would do",
            cx,
        )
    }),
    ("tip-arrow", |shell, _, window, cx| {
        write(
            shell,
            ComposeTarget::Channel,
            "Shall we show it?\nTomorrow would do",
            cx,
        );
        rests_at(ARROW, window, cx)
    }),
    ("tip-adds", |shell, _, window, cx| {
        shell.open_add_menu(window, cx);
        rests_at(ADD, window, cx);
    }),
    ("command", command),
    ("code", |shell, _, window, cx| {
        shell.composer.input.update(cx, |input, cx| {
            input.code_block(cx);
            input.replace_text_in_range(None, "cargo test", window, cx);
        })
    }),
    ("thread-empty", thread),
    ("thread", |shell, _, _, cx| {
        write(shell, ComposeTarget::Thread, "On it.\nBack in an hour", cx)
    }),
    ("direct", direct),
];

fn write(shell: &mut Shell, target: ComposeTarget, words: &str, cx: &mut Context<Shell>) {
    let Some(composer) = shell.composer(target) else {
        return;
    };
    let input = composer.input.clone();
    input.update(cx, |input, cx| input.set_text(words, cx));
}

/// The pointer comes to rest there.
fn rests_at((x, y): (f32, f32), window: &mut Window, cx: &mut Context<Shell>) {
    let there = MouseMoveEvent {
        position: point(px(x), px(y)),
        ..Default::default()
    };
    window.defer(cx, move |window, cx| {
        window.dispatch_event(PlatformInput::MouseMove(there), cx);
    });
}

fn command(shell: &mut Shell, channel: ChannelId, window: &mut Window, cx: &mut Context<Shell>) {
    shell.close_add_menu(window, cx);
    rests_at((0.0, 0.0), window, cx);
    let weather = agent("Weather", shell.client.user_id(), true);
    let app = weather.installation_id;
    let tides = CommandDto {
        installation_id: app,
        name: "tides".into(),
        description: "When it's high tide".into(),
        usage: None,
        options: Vec::new(),
        bot: weather.bot,
    };
    shell.channel_commands.insert(channel, vec![tides]);
    let picked = PickedCommand {
        installation_id: Some(app),
        name: "tides".into(),
    };
    shell.composer.use_command(picked, "Bergen", cx);
}

fn thread(shell: &mut Shell, _: ChannelId, window: &mut Window, cx: &mut Context<Shell>) {
    let list = shell.list.as_mut();
    let row = list.and_then(|list| list.row(list.len().checked_sub(1)?));
    let root = row.and_then(|row| shell.client.message(row.id?).ok()?);
    if let Some(root) = root {
        shell.open_thread(&root, window, cx);
    }
}

fn direct(shell: &mut Shell, _: ChannelId, window: &mut Window, cx: &mut Context<Shell>) {
    let id = ChannelId::new();
    let mut kim = agent("Kim", shell.client.user_id(), true).bot;
    kim.bot = false;
    shell.close_thread(window, cx);
    shell.directs.push(DirectView {
        id,
        others: vec![kim],
        latest_seq: Seq::ZERO,
        unread: 0,
        waiting: 0,
        muted: false,
        muted_until: None,
    });
    shell.select_channel(id, cx);
    shell.focus_composer(window, cx);
    write(shell, ComposeTarget::Channel, "See you at four?", cx);
}

/// Puts the pictures of the chat over `fixture` in `folder`.
pub fn run(folder: &Path, fixture: &Path) -> Result<(), String> {
    for (wide, size) in [(super::WIDE, ""), (NARROW, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let (mut chat, client, _rt) = super::open(fixture, wide, with_pictures)?;
            let places = client.workspaces().map_err(|e| e.to_string())?;
            let channel = places.iter().flat_map(|w| &w.channels).next();
            let channel = channel.ok_or("a fixture without a channel")?.id;
            chat.cx.update(|cx| choose(how, cx));
            chat.frames(1, move |_, shell, window, cx| {
                window.activate_window();
                shell.select_channel(channel, cx);
                shell.pretend_agents(Vec::new(), cx);
                shell.focus_composer(window, cx);
            })?;
            for (name, does) in PLACES {
                if name.starts_with("tip") && wide != super::WIDE {
                    continue;
                }
                chat.frames(1, move |_, shell, window, cx| {
                    shell.composer.drop_command(cx);
                    write(shell, ComposeTarget::Channel, "", cx);
                    does(shell, channel, window, cx);
                    cx.notify();
                })?;
                goes_on(&mut chat, 1000)?;
                let to = folder.join(format!("{name}-{theme}{size}.png"));
                save(&mut chat.cx, chat.window.into(), &to)?;
            }
        }
    }
    Ok(())
}
