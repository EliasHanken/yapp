//! Apps' slash commands in the channel's composer (M3 slice 5): `/` suggests the
//! commands of the apps there, with their bot's name; Enter on a draft naming one sends
//! it to its bot instead of posting it, and the line under the composer says while the
//! bot is answering, or that it didn't. Matching is `yapp_client_core::commands`.
//!
//! Only the channel's composer: a command isn't a reply in a thread.

use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::commands::{
    Completion, Enter, Offered, PickedCommand, command_being_typed, complete, matching_commands,
    on_enter,
};
use yapp_client_core::interactions::{
    FAILED_SHOWN, InteractionState, InteractionTarget, WAIT_FOR_ANSWER,
};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::CommandDto;

use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;

/// Commands offered over the channel's composer: those matching the `/name` being
/// typed, or (`choosing`) the apps sharing the name used, to pick the one meant.
pub(crate) struct CommandMatches {
    pub(crate) found: Vec<CommandDto>,
    pub(crate) choosing: bool,
}

impl CommandMatches {
    fn offered(&self) -> Offered<'_> {
        if self.choosing {
            Offered::Choice(&self.found)
        } else {
            Offered::Suggestions(&self.found)
        }
    }

    fn choice(found: Vec<&CommandDto>) -> Self {
        CommandMatches {
            found: found.into_iter().cloned().collect(),
            choosing: true,
        }
    }
}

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
            let _ = this.update(cx, |this, _| match result {
                Ok(Ok(commands)) => {
                    this.channel_commands.insert(channel, commands);
                }
                Ok(Err(e)) => log::warn!("loading a channel's commands: {e}"),
                Err(e) => log::warn!("loading a channel's commands: {e}"),
            });
        })
        .detach();
    }

    fn commands_here(&self) -> Option<&[CommandDto]> {
        self.channel_commands.get(&self.channel?).map(Vec::as_slice)
    }

    /// After a change in the composer: suggest commands for a `/name` being typed.
    pub(crate) fn update_command(
        &mut self,
        target: ComposeTarget,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if target != ComposeTarget::Channel {
            return;
        }
        let found = command_being_typed(text).and_then(|query| {
            let found: Vec<CommandDto> = matching_commands(query, self.commands_here()?)
                .into_iter()
                .cloned()
                .collect();
            (!found.is_empty()).then_some(CommandMatches {
                found,
                choosing: false,
            })
        });
        if found.is_some() || self.composer.command.is_some() {
            self.composer.command = found;
            cx.notify();
        }
    }

    /// `command` was picked from the suggestions: it's the one the draft uses, even if
    /// another app has the same name.
    fn use_command_match(&mut self, command: &CommandDto, cx: &mut Context<Self>) {
        self.composer.command = None;
        self.composer.picked_command = Some(PickedCommand::of(command));
        let typed = format!("/{} ", command.name);
        self.composer
            .input
            .update(cx, |c, cx| c.set_text(typed, cx));
        cx.notify();
    }

    /// Tab with commands suggested: take the first. Returns whether there were any.
    pub(crate) fn accept_first_command(
        &mut self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        if target != ComposeTarget::Channel {
            return false;
        }
        let Some(matches) = self.composer.command.take() else {
            return false;
        };
        let commands = self.commands_here().unwrap_or_default();
        let next = match matches.offered() {
            Offered::Suggestions(suggested) => match complete(suggested, commands) {
                Some(Completion::Take(command)) => Ok(command.clone()),
                Some(Completion::Choose(found)) => Err(CommandMatches::choice(found)),
                None => return true,
            },
            // Choosing: only a click (or focus and Enter) on one picks it.
            Offered::Choice(_) | Offered::Nothing => Err(matches),
        };
        match next {
            Ok(command) => self.use_command_match(&command, cx),
            Err(open) => {
                self.composer.command = Some(open);
                cx.notify();
            }
        }
        true
    }

    /// The commands suggested for the `/name` being typed, above the composer.
    pub(crate) fn render_command_matches(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let matches = self.composer.command.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let choices = matches.found.iter().enumerate().map(|(i, command)| {
            let picked = command.clone();
            let usage = command.usage.as_deref().unwrap_or_default();
            // The bot's username too: it's unique, its display name may not be.
            let bot = format!("{} · @{}", command.bot.display_name, command.bot.username);
            div()
                .id(("command-match", i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(format!(
                    "/{} {usage}, {}, from {bot}",
                    command.name, command.description
                )))
                .tab_stop(true)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(
                    div()
                        .text_size(px(t.size.body))
                        .child(format!("/{} {usage}", command.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(command.description.clone()),
                )
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(bot),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.use_command_match(&picked, cx);
                    this.focus_composer_of(ComposeTarget::Channel, window, cx);
                }))
        });
        Some(
            div()
                .id("command-matches")
                .role(Role::ListBox)
                .aria_label("Matching commands")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .mb(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.surface_base)
                .children(choices)
                .into_any_element(),
        )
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
        let offered = self
            .composer
            .command
            .as_ref()
            .map_or(Offered::Nothing, CommandMatches::offered);
        let (command, args) = match on_enter(text, commands, picked, offered) {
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
                let name = found.first().map(|c| c.name.clone()).unwrap_or_default();
                self.composer.command = Some(CommandMatches::choice(found));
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
        self.composer.command = None;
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
                c.pending,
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
