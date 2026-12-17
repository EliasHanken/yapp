//! Slash commands in the composers: the app's own (`/poll`, #161) everywhere, and the
//! channel's apps' (M3 slice 5) in the channel itself, a command not being a reply in
//! a thread. `/` suggests them (the composer's action engine, see `suggestions.rs`);
//! Tab or Enter takes one by #163's rules (`yapp_client_core::commands`). Enter on a
//! draft naming an app's sends it to its bot instead of posting it, and the line under
//! the composer says while the bot is answering, or that it didn't; the app's own opens
//! its argument form (`command_form.rs`).

use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::commands::{
    BUILTIN_COMMANDS, BuiltinCommand, Command, Commands, Completion, Enter, Offered, PickedCommand,
    args_of, complete, name_range, on_enter, with_name,
};
use yapp_client_core::composer::sources::{app_command_action, builtin_command_action};
use yapp_client_core::composer::{Action, Effect, Section, Session, Suggesting, Trigger};
use yapp_client_core::interactions::{
    FAILED_SHOWN, InteractionState, InteractionTarget, WAIT_FOR_ANSWER,
};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::CommandDto;

use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;

/// A command taken out of the list, owned so the shell can change while it's used.
#[derive(Debug, Clone)]
pub(crate) enum Chosen {
    Builtin(BuiltinCommand),
    App(CommandDto),
}

impl Chosen {
    fn of(command: Command<'_>) -> Chosen {
        match command {
            Command::Builtin(b) => Chosen::Builtin(*b),
            Command::App(c) => Chosen::App(c.clone()),
        }
    }

    fn name(&self) -> &str {
        match self {
            Chosen::Builtin(b) => b.name,
            Chosen::App(c) => &c.name,
        }
    }

    fn action(&self) -> Action {
        match self {
            Chosen::Builtin(b) => builtin_command_action(b),
            Chosen::App(c) => app_command_action(c),
        }
    }

    /// The command `picked` names among `commands`, if it's still offered there.
    pub(crate) fn find(picked: &PickedCommand, commands: Commands<'_>) -> Option<Chosen> {
        picked.find_in(commands).map(Chosen::of)
    }
}

/// What Enter does ([`Enter`]), owned.
enum Owned {
    Message(String),
    Use(Chosen, String),
    Complete(Chosen),
    NoSuchCommand(String),
    Choose(Vec<Chosen>),
}

impl Owned {
    fn of(enter: Enter<'_>) -> Owned {
        match enter {
            Enter::Message(text) => Owned::Message(text.to_owned()),
            Enter::Use(command, args) => Owned::Use(Chosen::of(command), args.to_owned()),
            Enter::Complete(command) => Owned::Complete(Chosen::of(command)),
            Enter::NoSuchCommand(name) => Owned::NoSuchCommand(name.to_owned()),
            Enter::Choose(found) => Owned::Choose(found.into_iter().map(Chosen::of).collect()),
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

    /// The commands you may use in `target`'s composer: the app's own everywhere, and
    /// the channel's apps' in the channel itself (a command isn't a reply in a thread).
    pub(crate) fn commands_in(&self, target: ComposeTarget) -> Commands<'_> {
        let apps = match target {
            ComposeTarget::Channel => self.commands_here().unwrap_or_default(),
            ComposeTarget::Thread => &[],
        };
        Commands::new(BUILTIN_COMMANDS, apps)
    }

    /// The commands the list over `target`'s composer offers, for #163's rules: those
    /// suggested for the `/name` being typed, or the commands to choose between, with
    /// the one highlighted.
    fn offered(&self, target: ComposeTarget) -> Offered<'_> {
        let Some(list) = self.composer(target).and_then(|c| c.suggestions()) else {
            return Offered::Nothing;
        };
        let commands = self.commands_in(target);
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

    /// `command` was picked for `target`'s composer: it's the one the draft uses, even if
    /// another has the same name. An app's: the draft names it and keeps what followed
    /// the name. The app's own: its arguments open as a form.
    pub(crate) fn use_command(
        &mut self,
        target: ComposeTarget,
        command: Chosen,
        cx: &mut Context<Self>,
    ) {
        self.suggestion_recents.note(command.action().key);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.stop_suggesting(cx);
        let text = composer.input.read(cx).text().to_owned();
        match command {
            Chosen::Builtin(builtin) => {
                self.open_command_form(target, builtin, args_of(&text), cx);
            }
            Chosen::App(command) => {
                composer.picked_command = Some(PickedCommand::of(&command));
                let typed = with_name(&text, &command.name);
                composer.input.update(cx, |c, cx| c.set_text(typed, cx));
            }
        }
        cx.notify();
    }

    /// Ask which of `found`, commands sharing a name, is meant: nothing is taken until
    /// the person picks one (#163).
    fn offer_choice(&mut self, target: ComposeTarget, found: &[Chosen], cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let text = composer.input.read(cx).text();
        let session = Session {
            trigger: Trigger::Command,
            range: name_range(text).unwrap_or_default(),
            query: found
                .first()
                .map(|c| c.name().to_owned())
                .unwrap_or_default(),
        };
        let actions = found.iter().map(Chosen::action).collect();
        let choice = Suggesting::choice(session, Section::Apps, actions);
        composer.show(Some(choice), cx);
        cx.notify();
    }

    /// Tab with commands offered: take the one highlighted, unless the person didn't
    /// choose it and another shares its name; then ask which (#163).
    pub(crate) fn complete_command(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let next: Result<Chosen, Vec<Chosen>> =
            match complete(self.offered(target), self.commands_in(target)) {
                Some(Completion::Take(command)) => Ok(Chosen::of(command)),
                Some(Completion::Choose(found)) => Err(found.into_iter().map(Chosen::of).collect()),
                None => return,
            };
        match next {
            Ok(command) => self.use_command(target, command, cx),
            Err(found) => self.offer_choice(target, &found, cx),
        }
    }

    /// Enter with `text` in `target`'s composer, for commands: complete a name being
    /// typed (as Tab), use a command (an app's goes to its bot, the app's own opens its
    /// form), offer the commands that share a name, or refuse a `/name` nothing here
    /// has. The text to post as a message if it's none of those (`//text` posts
    /// `/text`); `None` when it was handled here.
    pub(crate) fn command_or_message(
        &mut self,
        target: ComposeTarget,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let picked = self.composer(target)?.picked_command.clone();
        let commands = self.commands_in(target);
        let enter = on_enter(text, commands, picked.as_ref(), self.offered(target));
        match Owned::of(enter) {
            Owned::Message(text) => return Some(text),
            Owned::Use(Chosen::Builtin(builtin), args) => {
                self.open_command_form(target, builtin, &args, cx);
            }
            Owned::Use(Chosen::App(command), args) => {
                let channel = self.channel?;
                self.send_to_app(channel, text, command, args, window, cx);
            }
            Owned::Complete(command) => self.use_command(target, command, cx),
            Owned::NoSuchCommand(name) => {
                let line = format!("Nothing here has /{name}. Start with // to post a slash.");
                self.show_problem_in(target, line);
                cx.notify();
            }
            Owned::Choose(found) => {
                let name = found
                    .first()
                    .map(|c| c.name().to_owned())
                    .unwrap_or_default();
                self.offer_choice(target, &found, cx);
                self.show_problem_in(
                    target,
                    format!("More than one command is called /{name}: pick the one you mean."),
                );
                cx.notify();
            }
        }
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
