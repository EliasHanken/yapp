//! Slash commands in the composers: the app's own (`/poll`, `/gif`, #161) where they
//! work, and the channel's apps' (M3 slice 5) in the channel itself, a command not
//! being a reply in a thread. `/` suggests them (the composer's action engine, see
//! `suggestions.rs`); Tab fills one in as a chip (`command_chip.rs`) and Enter runs it,
//! by #163's rules (`yapp_client_core::commands`). Enter on a draft naming an app's
//! sends it to its bot instead of posting it, and the line under the composer says
//! while the bot is answering, or that it didn't; `/poll` opens its argument form
//! (`command_form.rs`), `/gif` the GIF picker.

use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::commands::{
    BuiltinCommand, Command, Commands, Completion, Enter, Offered, OptionForm, PickedCommand,
    args_of, builtin_commands, complete, name_range, on_enter,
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
    /// The one highlighted in the list runs, with what follows its name.
    Complete(Chosen, String),
    NoSuchCommand,
    Choose(Vec<Chosen>),
}

impl Owned {
    fn of(enter: Enter<'_>, text: &str) -> Owned {
        match enter {
            Enter::Message(text) => Owned::Message(text.to_owned()),
            Enter::Use(command, args) => Owned::Use(Chosen::of(command), args.to_owned()),
            Enter::Complete(command) => {
                Owned::Complete(Chosen::of(command), args_of(text).to_owned())
            }
            Enter::NoSuchCommand(_) => Owned::NoSuchCommand,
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
                    // An open palette lists them; a draft brought back before they came
                    // gets its chip (and pills) now.
                    this.refresh_actions();
                    if this.channel == Some(channel)
                        && this.chip_typed_command(ComposeTarget::Channel, cx)
                    {
                        this.refresh_command_hint(ComposeTarget::Channel, cx);
                    }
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
        let (builtins, apps) = match target {
            ComposeTarget::Channel => (builtin_commands(false), self.commands_here()),
            ComposeTarget::Thread => (builtin_commands(true), None),
        };
        Commands::new(builtins, apps.unwrap_or_default())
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

    /// `command` was picked for `target`'s composer (Tab, a click, the palette): it's
    /// the one the draft uses, even if another has the same name. An app's becomes the
    /// draft's chip, what was typed after the name its argument. The app's own runs:
    /// `/poll` opens its form, `/gif` the GIF picker.
    pub(crate) fn use_command(
        &mut self,
        target: ComposeTarget,
        command: Chosen,
        window: &mut Window,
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
                self.run_builtin_command(target, builtin, args_of(&text), window, cx);
            }
            Chosen::App(command) => {
                let args = args_of(&text).to_owned();
                composer.use_command(PickedCommand::of(&command), &args, cx);
                self.start_options(target, &command, &args, cx);
            }
        }
        cx.notify();
    }

    /// Run one of the app's own commands in `target`'s composer, with `args`.
    fn run_builtin_command(
        &mut self,
        target: ComposeTarget,
        builtin: BuiltinCommand,
        args: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if builtin == yapp_client_core::commands::GIF {
            if let Some(composer) = self.composer_mut(target) {
                composer.drop_command(cx);
                composer.input.update(cx, |c, cx| c.clear(window, cx));
            }
            // In the composer it was typed in: a thread's `/gif` goes into the thread.
            let into = crate::emoji_picker::EmojiTarget::Composer(target);
            self.open_gif_picker_for(into, window, cx);
        } else {
            self.open_command_form(target, builtin, args, cx);
        }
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
    pub(crate) fn complete_command(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next: Result<Chosen, Vec<Chosen>> =
            match complete(self.offered(target), self.commands_in(target)) {
                Some(Completion::Take(command)) => Ok(Chosen::of(command)),
                Some(Completion::Choose(found)) => Err(found.into_iter().map(Chosen::of).collect()),
                None => return,
            };
        match next {
            Ok(command) => self.use_command(target, command, window, cx),
            Err(found) => self.offer_choice(target, &found, cx),
        }
    }

    /// Enter with `text` (the draft, a chip's name in front) in `target`'s composer, for
    /// commands: run the one highlighted in the list, use the command (an app's goes to
    /// its bot, the app's own opens its form or picker), offer the commands that share
    /// a name, or keep a `/name` nothing here has (the line saying so shows). The text
    /// to post as a message if it's none of those (`//text` posts `/text`); `None` when
    /// it was handled here.
    pub(crate) fn command_or_message(
        &mut self,
        target: ComposeTarget,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let picked = self.composer(target)?.command().cloned();
        let commands = self.commands_in(target);
        let enter = on_enter(text, commands, picked.as_ref(), self.offered(target));
        match Owned::of(enter, text) {
            Owned::Message(text) => return Some(text),
            Owned::Use(command, args) | Owned::Complete(command, args) => {
                if let Some(composer) = self.composer_mut(target) {
                    composer.stop_suggesting(cx);
                }
                match command {
                    Chosen::Builtin(builtin) => {
                        self.run_builtin_command(target, builtin, &args, window, cx)
                    }
                    Chosen::App(command) => {
                        let channel = self.channel?;
                        self.send_to_app(target, channel, text, command, args, window, cx);
                    }
                }
            }
            Owned::NoSuchCommand => {
                // The line in the composer says so, with the name it may have meant.
                if let Some(composer) = self.composer_mut(target) {
                    composer.typo_asked = true;
                    composer.stop_suggesting(cx);
                }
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
    #[allow(clippy::too_many_arguments)]
    fn send_to_app(
        &mut self,
        target: ComposeTarget,
        channel: ChannelId,
        text: &str,
        command: CommandDto,
        args: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_problem_in(target);
        if let Some(composer) = self.composer_mut(target) {
            composer.stop_suggesting(cx);
        }
        // A required option left empty: it stays put, and the line under it says which.
        let options = match self.option_inputs(target) {
            Ok(options) => options,
            Err(missing) => {
                self.show_problem_in(target, format!("Fill in {missing} first"));
                cx.notify();
                return;
            }
        };
        // With pills, the text is what they say (the draft's place-keepers left out).
        let args =
            (self.composer(target).and_then(|c| c.options.as_ref())).map_or(args, OptionForm::line);
        let offset = crate::local_time::offset_minutes();
        let sent = text.to_owned();
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .use_command(channel, &command, &args, options, offset)
                .await
                .map(|()| command)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                match result {
                    Ok(Ok(_)) => {
                        // Gone once sent, unless you moved on or wrote something else.
                        let here = s.channel == Some(channel);
                        if let Some(composer) = s.composer_mut(target)
                            && here
                            && composer.draft_text(cx) == sent
                        {
                            composer.drop_command(cx);
                            composer.input.update(cx, |c, cx| c.clear(window, cx));
                        }
                        s.redraw_when_interactions_change(cx);
                    }
                    Ok(Err(e)) => s.show_failure_in(target, "Not sent to the app", &e, cx),
                    Err(e) => s.show_problem_in(target, format!("Not sent to the app: {e}")),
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
