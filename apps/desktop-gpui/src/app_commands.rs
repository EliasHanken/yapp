//! Slash commands in the composers: the app's own (`/poll`, `/gif`, #161) where they
//! work, and the channel's apps' (M3 slice 5) in the channel itself, a command not
//! being a reply in a thread. `/` suggests them (the composer's action engine, see
//! `suggestions.rs`); Tab fills one in as a chip (`command_chip.rs`) and Enter runs it,
//! by #163's rules (`yapp_client_core::commands`). Enter on a draft naming an app's
//! sends it to its bot instead of posting it, and the line under the composer says
//! while the bot is answering, or that it didn't; `/poll` opens its argument form
//! (`command_form.rs`), `/gif` the GIF picker.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::cache::Timeline;
use yapp_client_core::commands::{
    BuiltinCommand, Command, Commands, Completion, Enter, Offered, OptionForm, PickedCommand,
    args_of, builtin_commands, complete, name_range, on_enter, unknown_command,
};
use yapp_client_core::composer::sources::{app_command_action, builtin_command_action};
use yapp_client_core::composer::{Action, Effect, Section, Session, Suggesting, Trigger};
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::CommandDto;

use crate::composer::ComposeTarget;
use crate::edit_lost::NOT_SENT;
use crate::icons::{Icon, icon};
use crate::one_at_a_time::OneAtATime;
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

/// How soon after asking for a channel's commands they're asked for again because
/// someone writes one.
const ASK_EVERY: Duration = Duration::from_secs(3);

/// The fetches of the commands in each channel, one at a time for a channel.
#[derive(Default)]
pub(crate) struct CommandFetches(HashMap<ChannelId, Fetch>);

#[derive(Default)]
struct Fetch {
    turn: OneAtATime,
    asked_at: Option<Instant>,
}

impl CommandFetches {
    /// `channel`'s commands are wanted: whether to fetch them now. If a fetch is
    /// running, another follows it.
    fn wanted(&mut self, channel: ChannelId, now: Instant) -> bool {
        let fetch = self.0.entry(channel).or_default();
        fetch.asked_at = Some(now);
        fetch.turn.wanted()
    }

    /// Someone writes a command in `channel`: whether to fetch its commands now, unless
    /// that's under way or was asked a moment ago.
    fn looked_for(&mut self, channel: ChannelId, now: Instant) -> bool {
        let asked_at = self.0.get(&channel).and_then(|f| f.asked_at);
        let lately = asked_at.is_some_and(|at| now.duration_since(at) < ASK_EVERY);
        !lately && !self.running(channel) && self.wanted(channel, now)
    }

    fn running(&self, channel: ChannelId) -> bool {
        self.0.get(&channel).is_some_and(|f| f.turn.running())
    }

    /// `channel`'s fetch is over: whether to start another.
    fn done(&mut self, channel: ChannelId) -> bool {
        self.0.entry(channel).or_default().turn.done()
    }
}

#[cfg(test)]
mod tests;

/// Whether `text` is a command, or the start of one, by its slash.
fn is_command(text: &str) -> bool {
    let after = text.trim_start().strip_prefix('/');
    after.is_some_and(|rest| !rest.starts_with(|c: char| c == '/' || c.is_whitespace()))
}

/// What's said while `bot` needs longer than its first seconds.
pub(crate) fn working_line(bot: &str) -> String {
    format!("{bot} is working on it…")
}

impl Shell {
    /// `target`'s draft changed. As it becomes a command, look which there are now:
    /// apps come and go while a channel is open, and nothing says so.
    pub(crate) fn command_started(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let now = is_command(composer.input.read(cx).text());
        let before = std::mem::replace(&mut composer.writes_command, now);
        if now && !before {
            self.look_for_commands(target, cx);
        }
    }

    /// Fetch the commands of `target`'s composer again, if that's a while ago.
    fn look_for_commands(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if let (ComposeTarget::Channel, Some(channel), false) = (target, self.channel, self.fixture)
            && self.command_fetches.looked_for(channel, now)
        {
            self.fetch_channel_commands(channel, cx);
        }
    }

    /// This app added, removed or changed an app: the open channel's commands with it.
    pub(crate) fn apps_changed(&mut self, cx: &mut Context<Self>) {
        self.workspace_apps.forget();
        if let Some(channel) = self.channel {
            self.load_channel_commands(channel, cx);
        }
    }

    /// Fetch the commands you may use in `channel`. Kept from the last fetch meanwhile.
    pub(crate) fn load_channel_commands(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if !self.fixture && self.command_fetches.wanted(channel, now) {
            self.fetch_channel_commands(channel, cx);
        }
    }

    fn fetch_channel_commands(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.commands(channel).await });
        cx.spawn(async move |this, cx| {
            let commands = match job.await {
                Ok(Ok(commands)) => Some(commands),
                Ok(Err(e)) => {
                    log::warn!("loading a channel's commands: {e}");
                    None
                }
                Err(e) => {
                    log::warn!("loading a channel's commands: {e}");
                    None
                }
            };
            let _ = this.update(cx, |this, cx| this.commands_came(channel, commands, cx));
        })
        .detach();
    }

    /// Whether the commands of `target`'s composer are being fetched: a name that isn't
    /// known yet may be on its way.
    pub(crate) fn looking_for_commands(&self, target: ComposeTarget) -> bool {
        target == ComposeTarget::Channel
            && (self.channel).is_some_and(|channel| self.command_fetches.running(channel))
    }

    /// A fetch of `channel`'s commands is over; `None` if it failed.
    pub(crate) fn commands_came(
        &mut self,
        channel: ChannelId,
        commands: Option<Vec<CommandDto>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(commands) = commands {
            self.channel_commands.insert(channel, commands);
            // An open palette lists them.
            self.refresh_actions();
            if self.channel == Some(channel) {
                self.fit_draft_to_commands(cx);
            }
        }
        if self.command_fetches.done(channel) {
            self.load_channel_commands(channel, cx);
        }
        cx.notify();
    }

    /// The open channel's commands came. A draft whose command is gone becomes text
    /// again, one that names a command gets its chip (and pills), and the list over a
    /// name being typed shows what there is now.
    fn fit_draft_to_commands(&mut self, cx: &mut Context<Self>) {
        let target = ComposeTarget::Channel;
        if self.composer.command().is_some() && self.chip_command(target, cx).is_none() {
            let text = self.composer.draft_text(cx);
            let input = self.composer.input.clone();
            input.update(cx, |input, cx| input.set_text(text.clone(), cx));
            // An input method in the middle of a word keeps its text, and so the chip.
            if input.read(cx).text() == text {
                self.composer.drop_command(cx);
            }
        }
        if self.chip_typed_command(target, cx) {
            return self.refresh_command_hint(target, cx);
        }
        // Enter closed the list while the name wasn't known; Esc closed it for good.
        let text = self.composer.input.read(cx).text();
        let found = unknown_command(text, self.commands_in(target, cx)).is_none();
        let choosing = self
            .composer
            .suggestions()
            .is_some_and(Suggesting::choosing);
        if (self.composer.suggesting() && !choosing) || (self.composer.typo_asked && found) {
            self.refresh_suggestions(target, cx);
        }
    }

    /// The commands you may use in the open channel, as last fetched.
    pub(crate) fn commands_here(&self) -> Option<&[CommandDto]> {
        self.channel_commands.get(&self.channel?).map(Vec::as_slice)
    }

    /// The commands you may use in `target`'s composer: the app's own everywhere, and
    /// the channel's apps' in the channel itself (a command isn't a reply in a thread).
    pub(crate) fn commands_in(&self, target: ComposeTarget, cx: &App) -> Commands<'_> {
        let (builtins, apps) = match target {
            ComposeTarget::Channel => {
                let events = self.may_make_event_in(target);
                let games = self.may_ask_to_play_in(target, cx);
                (builtin_commands(false, events, games), self.commands_here())
            }
            ComposeTarget::Thread => (builtin_commands(true, false, false), None),
        };
        Commands::new(builtins, apps.unwrap_or_default())
    }

    /// The commands the list over `target`'s composer offers, for #163's rules: those
    /// suggested for the `/name` being typed, or the commands to choose between, with
    /// the one highlighted.
    fn offered(&self, target: ComposeTarget, cx: &App) -> Offered<'_> {
        let Some(list) = self.composer(target).and_then(|c| c.suggestions()) else {
            return Offered::Nothing;
        };
        let commands = self.commands_in(target, cx);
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
    /// `/poll` opens its form, `/event` and `/play` their dialogs, `/gif` the GIF picker.
    pub(crate) fn use_command(
        &mut self,
        target: ComposeTarget,
        command: Chosen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.note_pick(command.action().key);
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
        } else if builtin == yapp_client_core::commands::EVENT {
            if let Some(composer) = self.composer_mut(target) {
                composer.drop_command(cx);
                composer.input.update(cx, |c, cx| c.clear(window, cx));
            }
            self.new_event_called(target, args, window, cx);
        } else if builtin == yapp_client_core::commands::PLAY {
            if let Some(composer) = self.composer_mut(target) {
                composer.drop_command(cx);
                composer.input.update(cx, |c, cx| c.clear(window, cx));
            }
            self.ask_to_play(args, window, cx);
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
            match complete(self.offered(target, cx), self.commands_in(target, cx)) {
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
    /// a name, or keep a `/name` nothing here has (the line saying so shows, once the
    /// commands there are now were looked at). The text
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
        let commands = self.commands_in(target, cx);
        let enter = on_enter(text, commands, picked.as_ref(), self.offered(target, cx));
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
                self.look_for_commands(target, cx);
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
        // Gone at once, as a message is: the next one can be written, and run, meanwhile.
        if let Some(composer) = self.composer_mut(target) {
            composer.drop_command(cx);
            composer.input.update(cx, |c, cx| c.clear(window, cx));
        }
        let offset = crate::local_time::offset_minutes();
        let sent = text.to_owned();
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .use_command(channel, &command, &args, options, offset)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                cx.notify();
                match result {
                    Ok(Ok(())) => return s.redraw_when_interactions_change(cx),
                    Ok(Err(e)) => s.show_failure_in(target, "Not sent to the app", &e, cx),
                    Err(e) => s.show_problem_in(target, format!("Not sent to the app: {e}")),
                }
                s.put_back_unsent(Timeline::Channel(channel), &sent, NOT_SENT, cx);
            });
        })
        .detach();
    }

    /// After using an app, and when something is heard of one: redraw when what shows of it
    /// changes by itself, until nothing shows. What's heard moves that, so it starts anew.
    pub(crate) fn redraw_when_interactions_change(&mut self, cx: &mut Context<Self>) {
        self.interactions_redraw = Some(cx.spawn(async move |this, cx| {
            let nudge = Duration::from_millis(50);
            loop {
                let next = this.update(cx, |s, _| s.client.next_interaction_change());
                let Ok(Some(wait)) = next else { return };
                cx.background_executor().timer(wait + nudge).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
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
            InteractionState::Waiting if shown.at_work => {
                (Icon::Pending, c.muted, working_line(&shown.bot))
            }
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
