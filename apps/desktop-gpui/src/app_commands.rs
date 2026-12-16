//! Apps' slash commands in the channel's composer (M3 slice 5): `/` suggests the
//! commands of the apps there, with their bot's name (the composer's action engine, see
//! `suggestions.rs`); Tab or Enter takes one by #163's rules
//! (`yapp_client_core::commands`); Enter on a draft naming one sends it to its bot
//! instead of posting it, and the line under the composer says while the bot is
//! answering, or that it didn't.
//!
//! Only the channel's composer: a command isn't a reply in a thread.

use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::commands::{
    Completion, Enter, Offered, PickedCommand, complete, name_range, on_enter, with_name,
};
use yapp_client_core::composer::sources::app_command_action;
use yapp_client_core::composer::{Effect, Section, Session, Suggesting, Trigger};
use yapp_client_core::interactions::{
    FAILED_SHOWN, InteractionState, InteractionTarget, WAIT_FOR_ANSWER,
};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::CommandDto;

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;

impl Shell {
    /// Fetch the commands you may use in `channel`. Kept from the last fetch meanwhile;
    /// without it there are no suggestions, and a `/` draft is sent as a message.
    pub(crate) fn load_channel_commands(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.commands(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(commands)) => {
                    this.channel_commands.insert(channel, commands);
                    // An open palette lists them.
                    this.refresh_actions();
                    cx.notify();
                }
                Ok(Err(e)) => log::warn!("loading a channel's commands: {e}"),
                Err(e) => log::warn!("loading a channel's commands: {e}"),
            });
        })
        .detach();
    }

    /// The commands you may use in the open channel, as last fetched.
    pub(crate) fn commands_here(&self) -> Option<&[CommandDto]> {
        self.channel_commands.get(&self.channel?).map(Vec::as_slice)
    }

    /// The commands the list over the channel's composer offers, for #163's rules: those
    /// suggested for the `/name` being typed, or the apps to choose between, with the
    /// one highlighted.
    fn offered(&self) -> Offered<'_> {
        let Some(list) = self.composer.suggestions() else {
            return Offered::Nothing;
        };
        let commands = self.commands_here().unwrap_or_default();
        let command_at = |at: usize| match &list.get(at)?.effect {
            Effect::UseCommand(picked) => picked.find_in(commands),
            _ => None,
        };
        let highlighted = list.highlighted().and_then(command_at);
        if list.choosing() {
            let found = (0..list.suggestions().len())
                .filter_map(command_at)
                .collect();
            return Offered::Choice { found, highlighted };
        }
        match highlighted {
            Some(highlighted) => Offered::Suggestions {
                highlighted,
                chosen: list.chosen(),
            },
            None => Offered::Nothing,
        }
    }

    /// `command` was picked: it's the one the draft uses, even if another app has the
    /// same name. The draft names it and keeps what followed the name.
    pub(crate) fn use_command_match(&mut self, command: &CommandDto, cx: &mut Context<Self>) {
        self.composer.stop_suggesting(cx);
        self.composer.picked_command = Some(PickedCommand::of(command));
        self.suggestion_recents
            .note(app_command_action(command).key);
        let typed = with_name(self.composer.input.read(cx).text(), &command.name);
        self.composer
            .input
            .update(cx, |c, cx| c.set_text(typed, cx));
        cx.notify();
    }

    /// Ask which of `found`, apps sharing a command name, is meant: nothing is taken
    /// until the person picks one (#163).
    fn offer_choice(&mut self, found: &[CommandDto], cx: &mut Context<Self>) {
        let text = self.composer.input.read(cx).text();
        let session = Session {
            trigger: Trigger::Command,
            range: name_range(text).unwrap_or_default(),
            query: found.first().map(|c| c.name.clone()).unwrap_or_default(),
        };
        let actions = found.iter().map(app_command_action).collect();
        let choice = Suggesting::choice(session, Section::Apps, actions);
        self.composer.show(Some(choice), cx);
        cx.notify();
    }

    /// Tab with commands offered: take the one highlighted, unless the person didn't
    /// choose it and other apps share its name; then ask which (#163).
    pub(crate) fn complete_command(&mut self, cx: &mut Context<Self>) {
        let commands = self.commands_here().unwrap_or_default();
        let next = match complete(self.offered(), commands) {
            Some(Completion::Take(command)) => Ok(command.clone()),
            Some(Completion::Choose(found)) => Err(found.into_iter().cloned().collect::<Vec<_>>()),
            None => return,
        };
        match next {
            Ok(command) => self.use_command_match(&command, cx),
            Err(found) => self.offer_choice(&found, cx),
        }
    }

    /// Enter with `text` in the channel's composer, for apps' commands: complete a name
    /// being typed (as Tab), send a command to its bot, offer the apps that share a name,
    /// or refuse a `/name` no app here has. The text to post as a message if it's none
    /// of those (`//text` posts `/text`); `None` when it was handled here.
    pub(crate) fn command_or_message(
        &mut self,
        channel: ChannelId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let commands = self.commands_here().unwrap_or_default();
        let picked = self.composer.picked_command.as_ref();
        let (command, args) = match on_enter(text, commands, picked, self.offered()) {
            Enter::Message(text) => return Some(text.to_owned()),
            Enter::Use(command, args) => (command.clone(), args.to_owned()),
            Enter::Complete(command) => {
                let command = command.clone();
                self.use_command_match(&command, cx);
                return None;
            }
            Enter::NoSuchCommand(name) => {
                let line = format!("No app here has /{name}. Start with // to post a slash.");
                self.show_problem(line);
                cx.notify();
                return None;
            }
            Enter::Choose(found) => {
                let found: Vec<CommandDto> = found.into_iter().cloned().collect();
                let name = found.first().map(|c| c.name.clone()).unwrap_or_default();
                self.offer_choice(&found, cx);
                self.show_problem(format!(
                    "More than one app has /{name}: pick the one you mean."
                ));
                cx.notify();
                return None;
            }
        };
        self.send_to_app(channel, text, command, args, window, cx);
        None
    }

    /// Send `command` with `args` (the draft was `text`) to its bot, and say so.
    fn send_to_app(
        &mut self,
        channel: ChannelId,
        text: &str,
        command: CommandDto,
        args: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_problem();
        self.composer.stop_suggesting(cx);
        let sent = text.to_owned();
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .use_command(channel, &command, &args)
                .await
                .map(|()| command)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                match result {
                    Ok(Ok(_)) => {
                        // Gone once sent, unless you moved on or wrote something else.
                        let same = s.composer.input.read(cx).text() == sent;
                        if s.channel == Some(channel) && same {
                            s.composer.picked_command = None;
                            s.composer.input.update(cx, |c, cx| c.clear(window, cx));
                        }
                        s.redraw_when_interactions_change(cx);
                    }
                    Ok(Err(e)) => s.show_failure(Some("Not sent to the app"), &e, cx),
                    Err(e) => s.show_problem(format!("Not sent to the app: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// After using an app: redraw when its answer would be late (it then shows it
    /// failed), and when that's no longer shown.
    pub(crate) fn redraw_when_interactions_change(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let nudge = Duration::from_millis(50);
            for wait in [WAIT_FOR_ANSWER + nudge, FAILED_SHOWN] {
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The line under the composer while a command you used is waiting for its bot, or
    /// after it didn't answer.
    pub(crate) fn render_command_state(&self) -> Option<AnyElement> {
        let channel = self.channel?;
        let shown = self
            .client
            .interaction(&InteractionTarget::Command { channel })?;
        let c = self.theme.colors;
        let (glyph, tone, line) = match shown.state {
            InteractionState::Waiting => (
                Icon::Pending,
                c.muted,
                format!("Waiting for {}…", shown.bot),
            ),
            InteractionState::Failed => (
                Icon::Failed,
                c.danger,
                format!("{} didn't answer.", shown.bot),
            ),
        };
        Some(
            div()
                .id("command-state")
                .role(Role::Status)
                .aria_label(SharedString::from(line.clone()))
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .text_color(tone)
                .child(icon(glyph, 12.0, tone))
                .child(line)
                .into_any_element(),
        )
    }
}
