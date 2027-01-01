//! What you write leaves the field and lands in the channel, to people and to an agent: as
//! pictures on its way, and what each frame of it costs.

use std::path::Path;
use std::time::{Duration, Instant};

use yapp_client_core::{Appearance, ClientEvent};
use yapp_domain::ChannelId;

use super::ball::{save, with_pictures};
use crate::ai_field::made_up::agent;
use crate::appearance::choose;
use crate::composer::ComposeTarget;

const WORDS: &str = "Make the start page work on a phone, and show me how it looks";

/// The chat, and the channel in it.
struct Stage {
    chat: super::Chat,
    channel: ChannelId,
    /// What each frame took.
    took: Vec<Duration>,
}

impl Stage {
    fn goes_on(&mut self, ms: u64) -> Result<(), String> {
        for _ in 0..ms / 8 {
            self.chat.cx.advance_clock(Duration::from_millis(8));
            self.took
                .extend(self.chat.frames(1, |_, _, _, cx| cx.notify())?);
        }
        Ok(())
    }

    /// Waits until what was just sent is a row here.
    fn has_sent(&mut self, rows: usize) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(5);
        let channel_id = self.channel;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
            let mut now = 0;
            self.chat.frames(1, |_, shell, _, cx| {
                shell.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
                now = shell.list.as_ref().map_or(0, |list| list.len());
            })?;
            if now > rows {
                return Ok(());
            }
        }
        Err("it wasn't sent".into())
    }

    fn rows(&mut self) -> Result<usize, String> {
        let mut rows = 0;
        self.chat.frames(1, |_, shell, _, _| {
            rows = shell.list.as_ref().map_or(0, |list| list.len());
        })?;
        Ok(rows)
    }
}

/// Puts the pictures of it over `fixture` in `folder`, in dark and light.
pub fn run(folder: &Path, fixture: &Path) -> Result<(), String> {
    let (chat, client, _rt) = super::open(fixture, super::WIDE, with_pictures)?;
    let places = client.workspaces().map_err(|e| e.to_string())?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?.id;
    let me = client.user_id();
    let atlas = agent("Atlas", me, true);
    let mut stage = Stage {
        chat,
        channel,
        took: Vec::new(),
    };
    let window = stage.chat.window.into();
    for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        stage.chat.cx.update(|cx| choose(how, cx));
        let agents = vec![atlas.clone(), agent("Forge", me, false)];
        stage.chat.frames(1, move |_, shell, window, cx| {
            window.activate_window();
            shell.select_channel(channel, cx);
            shell.pretend_agents(agents.clone(), cx);
            shell.turn_to_ai(false, window, cx);
        })?;
        stage.goes_on(800)?;
        let picture = |stage: &mut Stage, name: &str| {
            let to = folder.join(format!("{theme}-{name}.png"));
            save(&mut stage.chat.cx, window, &to)
        };
        for (what, ai, words) in [
            ("1-chat", false, "I'm on my way, start without me"),
            ("2-ai", true, WORDS),
        ] {
            stage.chat.frames(1, |_, shell, window, cx| {
                if ai {
                    shell.turn_to_ai(true, window, cx);
                }
                let input = shell.composer.input.clone();
                input.update(cx, |input, cx| input.set_text(words, cx));
                shell.focus_composer_of(ComposeTarget::Channel, window, cx);
            })?;
            stage.goes_on(1200)?;
            picture(&mut stage, &format!("{what}-0-written"))?;
            let rows = stage.rows()?;
            stage
                .chat
                .frames(1, |_, shell, window, cx| shell.submit(window, cx))?;
            stage.has_sent(rows)?;
            stage.took.clear();
            for (name, ms) in [("1-leaves", 24), ("2-a-third", 72), ("3-two-thirds", 72)] {
                stage.goes_on(ms)?;
                picture(&mut stage, &format!("{what}-{name}"))?;
            }
            stage.goes_on(900)?;
            picture(&mut stage, &format!("{what}-4-landed"))?;
            super::print(&format!("{theme}, {what} lands"), &stage.took);
        }
    }
    Ok(())
}
