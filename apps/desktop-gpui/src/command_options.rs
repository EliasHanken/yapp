//! A command's typed options as pills after its chip (M3 slice 11, step 2): one pill
//! per option, the composer's input in the one with the caret, Tab and ⇧Tab between
//! them. A person, channel or choice pill lists what fits what's typed; an empty time
//! pill offers In 1 hour, Tomorrow morning, Monday and Pick a time…. Run with a
//! required pill empty says which, under the box. The form itself is client-core's
//! [`OptionForm`]; this view keeps the input in step with it and draws it.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::commands::{Candidate, Known, OptionForm};
use yapp_client_core::composer::ListKey;
use yapp_protocol::interactions::{CommandDto, OptionInputDto, OptionKindDto};

use crate::composer::ComposeTarget;
use crate::local_time;
use crate::shell::Shell;
use crate::text_input::MESSAGE_ROW;
use crate::theme::Theme;

impl Shell {
    /// `command` became `target`'s chip with `args` after it: with options, they're
    /// pills from now on, filled from `args`.
    pub(crate) fn start_options(
        &mut self,
        target: ComposeTarget,
        command: &CommandDto,
        args: &str,
        cx: &mut Context<Self>,
    ) {
        if command.options.is_empty() {
            return;
        }
        let form = OptionForm::new(command.options.clone(), args, local_time::now());
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.options = Some(form);
        composer.sync_list_open(cx);
        self.show_focused_pill(target, cx);
    }

    /// The input shows the focused pill's value, its hint while it's empty.
    fn show_focused_pill(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(form) = &composer.options else {
            return;
        };
        let (value, hint) = (form.focused_value().to_owned(), pill_ghost(form));
        // A pill changed: what the line under the box said about them may be stale.
        self.drop_problem_in(target);
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        // The change this makes finds the form already holding it.
        composer.input.update(cx, |input, cx| {
            input.set_ghost(hint, cx);
            if input.text() != value {
                input.set_text(value, cx);
            }
        });
        cx.notify();
    }

    /// The input changed while `target` has pills: it's the focused pill's value. A
    /// space after a one-word option (or a pasted line) moves on. Returns whether the
    /// pills took it.
    pub(crate) fn options_typed(&mut self, target: ComposeTarget, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut(target) else {
            return false;
        };
        let text = composer.input.read(cx).text().to_owned();
        let Some(form) = composer.options.as_mut() else {
            return false;
        };
        if form.focused_value() == text {
            return true;
        }
        if form.type_text(&text, local_time::now()) {
            self.show_focused_pill(target, cx);
        } else {
            let hint = pill_ghost(form);
            composer
                .input
                .update(cx, |input, cx| input.set_ghost(hint, cx));
        }
        cx.notify();
        true
    }

    /// A key in `target`'s input while it has pills: ↑ ↓ through a pill's list, Tab to
    /// take from it or go on, Enter to take or run. Returns whether the pills took it.
    pub(crate) fn options_key(
        &mut self,
        target: ComposeTarget,
        key: ListKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let candidates = self.option_candidates(target);
        let Some(form) = self.composer_mut(target).and_then(|c| c.options.as_mut()) else {
            return false;
        };
        // The row drawn lit (the best match once typed, or where ↑ ↓ went) is what Tab
        // and Enter take; with none lit, or the lit one already in the pill, Tab goes
        // on and Enter runs.
        let chosen = form.to_take(&candidates);
        match key {
            ListKey::Up | ListKey::Down => {
                let by = if key == ListKey::Up { -1 } else { 1 };
                form.move_highlight(by, candidates.len());
            }
            ListKey::Tab | ListKey::Enter if chosen.is_some() => {
                if let Some(chosen) = chosen {
                    form.take(chosen);
                }
                self.show_focused_pill(target, cx);
            }
            ListKey::Tab => {
                form.next(local_time::now());
                self.show_focused_pill(target, cx);
            }
            ListKey::Enter => self.submit_in(target, false, window, cx),
            ListKey::Escape => self.cancel_command(target, window, cx),
            ListKey::Home | ListKey::End => return false,
        }
        cx.notify();
        true
    }

    /// ⇧Tab in `target`'s input: the pill before, or (without pills) out of the input.
    pub(crate) fn options_back(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.composer_mut(target).and_then(|c| c.options.as_mut()) {
            Some(form) => {
                form.prev();
                self.show_focused_pill(target, cx);
            }
            None => window.focus_prev(cx),
        }
    }

    /// ⌫ at the start of a pill after the first: the caret goes back a pill. Returns
    /// whether it did (at the first pill, the chip becomes text instead).
    pub(crate) fn option_backspace(
        &mut self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(form) = self.composer_mut(target).and_then(|c| c.options.as_mut()) else {
            return false;
        };
        if form.focus() == 0 {
            return false;
        }
        form.prev();
        self.show_focused_pill(target, cx);
        true
    }

    /// What `target`'s pills send, or the name of a required one left empty.
    pub(crate) fn option_inputs(
        &self,
        target: ComposeTarget,
    ) -> Result<Vec<OptionInputDto>, String> {
        let Some(form) = self.composer(target).and_then(|c| c.options.as_ref()) else {
            return Ok(Vec::new());
        };
        form.to_send(local_time::now(), local_time::typed_instant)
    }

    /// What the focused pill's list offers: the workspace's people, the channels here.
    fn option_candidates(&self, target: ComposeTarget) -> Vec<Candidate> {
        let Some(form) = self.composer(target).and_then(|c| c.options.as_ref()) else {
            return Vec::new();
        };
        let people: Vec<(String, String)> = (self.channel)
            .and_then(|c| self.channel_people.get(&c))
            .into_iter()
            .flatten()
            .filter(|p| !p.bot)
            .map(|p| (p.username.clone(), p.display_name.clone()))
            .collect();
        let mut channels: Vec<String> = (self.channels_in_workspace().iter())
            .map(|c| c.name.clone())
            .collect();
        // A room may have another's name: the server takes the channel, or the older room.
        let mut listed = HashSet::new();
        channels.retain(|name| listed.insert(name.clone()));
        form.candidates(Known {
            people: &people,
            channels: &channels,
        })
    }

    /// The pills after `target`'s chip, the focused one holding the input, and its list.
    pub(crate) fn render_option_pills(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = self.composer(target)?;
        let form = composer.options.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let list = self.render_option_list(target, form, cx);
        let pills: Vec<AnyElement> = form
            .options()
            .iter()
            .enumerate()
            .map(|(at, option)| {
                let focused = form.focus() == at;
                let value = form.values().get(at).cloned().unwrap_or_default();
                // The focused pill holds the input (the text field itself); the others
                // are buttons that move the caret there.
                let pill = div()
                    .id(("option-pill", at))
                    .role(if focused { Role::Group } else { Role::Button })
                    .aria_label(SharedString::from(format!(
                        "{}{}{}",
                        option.name,
                        if option.required { ", required" } else { "" },
                        if value.is_empty() {
                            String::new()
                        } else {
                            format!(": {value}")
                        }
                    )))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(26.0))
                    .px(Theme::space(2))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .font_weight(FontWeight::MEDIUM)
                            .child(option.name.clone()),
                    );
                match focused {
                    true => pill
                        .flex_1()
                        .min_w(px(160.0))
                        .border_color(c.focus_ring)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .line_height(px(MESSAGE_ROW))
                                .child(composer.input.clone()),
                        )
                        .into_any_element(),
                    false => pill
                        .border_color(c.line)
                        .cursor_text()
                        .hover(|s| s.bg(c.hover))
                        .map(|d| match value.is_empty() {
                            true => d.text_color(c.muted).child(pill_hint(option)),
                            false => d.text_color(c.text).child(value),
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(form) =
                                this.composer_mut(target).and_then(|c| c.options.as_mut())
                            {
                                form.focus_on(at);
                            }
                            this.show_focused_pill(target, cx);
                            this.focus_composer_of(target, window, cx);
                        }))
                        .into_any_element(),
                }
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .children(pills),
                )
                .children(list)
                .into_any_element(),
        )
    }

    /// The focused pill's list, if it offers anything.
    fn render_option_list(
        &self,
        target: ComposeTarget,
        form: &OptionForm,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let candidates = self.option_candidates(target);
        if candidates.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let lit = form.lit(candidates.len());
        let rows = candidates.into_iter().enumerate().map(|(i, candidate)| {
            div()
                .id(("option-candidate", i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(candidate.label.clone()))
                .aria_selected(Some(i) == lit)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .h(px(26.0))
                .px(Theme::space(2))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                // Lit only from the form (the pointer moves it there), so the row
                // drawn lit is always the one Enter takes.
                .when(Some(i) == lit, |d| d.bg(c.hover))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let form = this.composer_mut(target).and_then(|c| c.options.as_mut());
                    if let Some(form) = form.filter(|_| *over) {
                        form.point_at(i);
                        cx.notify();
                    }
                }))
                .child(div().text_color(c.text).child(candidate.label.clone()))
                .children(candidate.detail.clone().map(|detail| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(detail)
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(form) = this.composer_mut(target).and_then(|c| c.options.as_mut()) {
                        form.take(&candidate);
                    }
                    this.show_focused_pill(target, cx);
                    this.focus_composer_of(target, window, cx);
                }))
        });
        Some(
            div()
                .id("option-list")
                .role(Role::ListBox)
                .aria_label("Suggestions")
                .flex()
                .flex_col()
                .max_w(px(320.0))
                .p(px(3.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .children(rows)
                .into_any_element(),
        )
    }
}

/// The ghost in the focused pill: its hint while it's empty, nothing once typed in.
fn pill_ghost(form: &OptionForm) -> Option<SharedString> {
    let empty = form.focused_value().is_empty();
    form.focused()
        .filter(|_| empty)
        .map(|option| pill_hint(option).into())
}

/// What an empty pill shows: its hint, or what it takes.
fn pill_hint(option: &yapp_protocol::interactions::CommandOptionDto) -> String {
    if let Some(hint) = &option.hint {
        return hint.clone();
    }
    match option.kind {
        OptionKindDto::Person => "@someone",
        OptionKindDto::Channel => "#channel",
        OptionKindDto::Number => "a number",
        OptionKindDto::Choice => "choose",
        OptionKindDto::Time => "when",
        OptionKindDto::Text | OptionKindDto::Unknown => "text",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use yapp_protocol::interactions::CommandOptionDto;

    use super::*;

    #[test]
    fn an_empty_pill_says_its_hint_or_what_it_takes() {
        let mut option = CommandOptionDto {
            name: "who".into(),
            kind: OptionKindDto::Person,
            required: true,
            hint: None,
            choices: vec![],
        };
        assert_eq!(pill_hint(&option), "@someone");
        option.hint = Some("such as @bob".into());
        assert_eq!(pill_hint(&option), "such as @bob");
    }
}
