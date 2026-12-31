//! A command being written (M3 slice 11, step 1): once the draft starts with a
//! command's name and a space (or Tab takes one from the list), the name becomes a chip
//! before the text, the command's usage waits faintly after it, and the tool row says
//! who answers, with Esc to cancel and Run. ⌫ at the text's start turns the chip back
//! into text. A `/name` nothing here has gets a quiet "did you mean" line instead, and
//! Enter never posts it. What's a command, the hint and the spelling check are
//! client-core's (`yapp_client_core::commands`); this view applies and draws them.

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::commands::{
    Command, OptionForm, PickedCommand, command_typed, ghost, unchipped, unknown_command,
};
use yapp_client_core::composer::sources::builtin_command_action;
use yapp_client_core::composer::{Chip, Visual};

use crate::composer::ComposeTarget;
use crate::composer_tools::TOOL_ROW;
use crate::shell::Shell;
use crate::text_input::MESSAGE_ROW;
use crate::theme::Theme;
use crate::ui::fitting::fitting;
use crate::ui::keycap::keycap;

impl Shell {
    /// The command `target`'s draft uses, if its chip's command is still offered here.
    pub(crate) fn chip_command(&self, target: ComposeTarget, cx: &App) -> Option<Command<'_>> {
        let picked = self.composer(target)?.command()?;
        picked.find_in(self.commands_in(target, cx))
    }

    /// After a change in `target`'s composer: a finished command name becomes a chip
    /// (the input then holds what follows it). Returns whether it did; that change of
    /// the input does the rest.
    pub(crate) fn chip_typed_command(
        &mut self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(composer) = self.composer(target) else {
            return false;
        };
        let editing = matches!(composer.model().chip(), Some(Chip::Edit(_)));
        if composer.command().is_some() || composer.model().form().is_some() || editing {
            return false;
        }
        let text = composer.input.read(cx).text().to_owned();
        let Some((command, args)) = command_typed(&text, self.commands_in(target, cx), None) else {
            return false;
        };
        let (picked, args) = (PickedCommand::of_command(command), args.to_owned());
        let with_options = match command {
            Command::App(dto) if !dto.options.is_empty() => Some(dto.clone()),
            _ => None,
        };
        if let Some(composer) = self.composer_mut(target) {
            composer.use_command(picked, &args, cx);
        }
        if let Some(dto) = with_options {
            self.start_options(target, &dto, &args, cx);
        }
        true
    }

    /// The faint hint after `target`'s text: what its command takes, from the part
    /// being typed on.
    pub(crate) fn refresh_command_hint(&self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some(composer) = self.composer(target) else {
            return;
        };
        // Pills say their own hints.
        if composer.options.is_some() {
            return;
        }
        let usage = self.chip_command(target, cx).map(|c| match c {
            Command::Builtin(b) => b.usage.to_owned(),
            Command::App(a) => a.usage.clone().unwrap_or_default(),
        });
        let args = composer.input.read(cx).text();
        let hint = usage
            .and_then(|usage| ghost(&usage, args))
            .map(SharedString::from);
        composer
            .input
            .update(cx, |input, cx| input.set_ghost(hint, cx));
    }

    /// ⌫ before the text: the chip becomes text again, the caret after the name.
    pub(crate) fn unchip_command(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        // In a pill after the first, ⌫ at its start goes back a pill instead.
        if self.option_backspace(target, cx) {
            return;
        }
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(name) = composer.command().map(|c| c.name.clone()) else {
            return;
        };
        let pills = composer.options.as_ref().map(OptionForm::line);
        composer.drop_command(cx);
        let args = match pills {
            Some(line) => {
                let line_ = line.clone();
                composer
                    .input
                    .update(cx, |input, cx| input.set_text(line_, cx));
                line
            }
            None => composer.input.read(cx).text().to_owned(),
        };
        let (text, caret) = unchipped(&name, &args);
        let named = text.get(..caret).unwrap_or_default().to_owned();
        // In front of what's typed, so the caret lands right after the name.
        composer
            .input
            .update(cx, |input, cx| input.replace(0..0, &named, cx));
        cx.notify();
    }

    /// Esc with a command: it's cancelled, its text with it.
    pub(crate) fn cancel_command(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.drop_command(cx);
        composer
            .input
            .update(cx, |input, cx| input.clear(window, cx));
        cx.notify();
    }

    /// Tab with a misspelt `/name` and a name close to it: fixed. Returns whether it was.
    pub(crate) fn fix_command_typo(
        &mut self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(composer) = self.composer(target) else {
            return false;
        };
        let text = composer.input.read(cx).text().to_owned();
        let fixed = unknown_command(&text, self.commands_in(target, cx))
            .filter(|typo| typo.finished || composer.typo_asked)
            .and_then(|typo| typo.fixed(&text));
        let Some(fixed) = fixed else {
            return false;
        };
        // Its own command may be on its way: Tab waits for it.
        if self.looking_for_commands(target) {
            return true;
        }
        if let Some(composer) = self.composer_mut(target) {
            composer.stop_suggesting(cx);
            composer
                .input
                .update(cx, |input, cx| input.set_text(fixed, cx));
        }
        true
    }

    /// The text line of `target`'s composer: the command's chip, if there's one, then
    /// the input (with its hint after the text).
    pub(crate) fn render_text_row(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(composer) = self.composer(target) else {
            return div().into_any_element();
        };
        let chip = composer.command().map(|command| {
            div()
                .id("command-chip")
                .role(Role::Label)
                .aria_value(SharedString::from(format!(
                    "Command /{}. Backspace turns it back into text",
                    command.name
                )))
                .flex_none()
                .h(px(24.0))
                .px(Theme::space(2))
                .flex()
                .items_center()
                .rounded(px(t.radius.sm))
                .bg(c.accent_pill)
                .text_color(c.accent_text)
                .font_family(crate::rich_text::MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(12.5))
                .child(format!("/{}", command.name))
        });
        let row = div()
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .line_height(px(MESSAGE_ROW))
            .children(chip);
        match self.render_option_pills(target, cx) {
            Some(pills) => row.child(pills).into_any_element(),
            None => row
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .capture_any_mouse_down(cx.listener(
                            move |this, press: &MouseDownEvent, _, _| {
                                if press.button == MouseButton::Left {
                                    this.clicked_into(target);
                                }
                            },
                        ))
                        .child(composer.input.clone()),
                )
                .into_any_element(),
        }
    }

    /// The channel composer's row while a command is written: who answers it and
    /// where, Esc to cancel if there's room to say so, and Run (Send's split, labelled
    /// for a command).
    pub(crate) fn render_command_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.composer(ComposeTarget::Channel)?.command()?;
        let row = cx.processor(|this, with_hint, _, cx| {
            (this.command_row(with_hint, cx)).unwrap_or_else(|| div().into_any_element())
        });
        Some(fitting(&[true, false], TOOL_ROW, row).into_any_element())
    }

    fn command_row(&self, with_hint: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = ComposeTarget::Channel;
        let picked = self.composer(target)?.command()?;
        let t = self.theme;
        let c = t.colors;
        let (who, visual) = match self.chip_command(target, cx) {
            Some(Command::App(app)) => {
                let name = app.bot.display_name.clone();
                (Some(name.clone()), Visual::App(name))
            }
            Some(Command::Builtin(b)) => (None, builtin_command_action(b).visual),
            None => (None, Visual::None),
        };
        let place = self
            .channel
            .map(|channel| self.place_name(channel))
            .filter(|place| place.starts_with('#'));
        let line = match (&who, place) {
            (Some(_), Some(place)) => format!(" answers in {place}"),
            (Some(_), None) => " answers here".to_owned(),
            (None, _) => format!("/{} is built in", picked.name),
        };
        let spoken = format!("{}{line}", who.clone().unwrap_or_default());
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(2.0))
                .px(Theme::space(2))
                .pt(px(4.0))
                .pb(Theme::space(2))
                .child(
                    div()
                        .id("command-answers")
                        .role(Role::Status)
                        .aria_label(SharedString::from(spoken))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .pl(px(6.0))
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(crate::composer_palette::action_visual(&visual, &t))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .children(who.map(|who| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(c.soft)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(who)
                                }))
                                .child(div().min_w_0().truncate().child(line)),
                        ),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .when(with_hint, |d| {
                            d.child(key_hint(crate::keys::LEAVE_TEXT.shown(), "cancel", &t))
                        })
                        .child(self.render_send_split("Run", true, cx)),
                )
                .into_any_element(),
        )
    }

    /// The line in place of the tool row when the draft names a command nothing here
    /// has: once its name is done (a space after it), or Enter was pressed on it. While
    /// the commands are being fetched, that it's being looked for.
    pub(crate) fn render_typo_line(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = self.composer(target)?;
        if composer.command().is_some() || composer.model().form().is_some() {
            return None;
        }
        let text = composer.input.read(cx).text();
        let typo = unknown_command(text, self.commands_in(target, cx))
            .filter(|typo| typo.finished || composer.typo_asked)?;
        let t = self.theme;
        let c = t.colors;
        let looking = self.looking_for_commands(target);
        let line = match looking {
            true => looking_for(typo.name),
            false => typo.line(),
        };
        let fix = typo.suggestion.is_some() && !looking;
        Some(
            div()
                .id("command-typo")
                .role(Role::Status)
                .aria_label(SharedString::from(match fix {
                    true => format!("{line} Tab fixes it."),
                    false => line.clone(),
                }))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(px(14.0))
                .pt(px(2.0))
                .pb(px(10.0))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(div().flex_1().min_w_0().child(line))
                .when(fix, |d| {
                    d.child(key_hint(crate::keys::FILL_IN.shown(), "to fix", &t))
                })
                .into_any_element(),
        )
    }
}

/// Said of a name nothing here has while the commands there are now are on their way.
pub(crate) fn looking_for(name: &str) -> String {
    format!("Looking for /{name}…")
}

/// A keycap and what it does, as the tool row teaches one key at a time.
pub(crate) fn key_hint(keys: &str, what: &'static str, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(t.size.caption - 0.5))
        .text_color(t.colors.muted)
        .debug_selector(|| "composer-key-hint".into())
        .child(keycap(keys, t))
        .child(what)
}
