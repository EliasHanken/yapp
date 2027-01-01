//! "Keep Bob out of #general": how long, why, and what it does and doesn't do; or, for
//! someone kept out already, how long from now on.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;

use super::known::{Before, Term};
use super::{FOR, Whom, when};
use crate::blocking::shown_name;
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::segmented::{segment, segmented};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::problem::problem;

pub(super) enum KeepOutEvent {
    Dismiss,
    /// The server keeps them out now.
    Done(Whom, Before),
}

pub(super) struct KeepOutDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    whom: Whom,
    /// What keeps them out now, as far as their menu knew.
    now: Option<Term>,
    /// Which of [`FOR`] is picked.
    picked: usize,
    reason: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<KeepOutEvent> for KeepOutDialog {}

impl KeepOutDialog {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        whom: Whom,
        now: Option<Term>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let reason = cx.new(|cx| {
            let mut field = TextInput::new("Optional", colors, cx);
            if let Some(term) = &now {
                field.set_text(&term.reason, cx);
            }
            field
        });
        let subs = vec![
            cx.subscribe(&reason, |this, _, _: &Submit, cx| this.submit(cx)),
            cx.subscribe(&reason, |_, _, _: &Cancel, cx| {
                cx.emit(KeepOutEvent::Dismiss)
            }),
            cx.subscribe(&reason, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        window.focus(&reason.focus_handle(cx), cx);
        // One without an end keeps none unless you pick one.
        let picked = match now.as_ref().is_some_and(|term| term.until.is_none()) {
            true => FOR.len() - 1,
            false => 0,
        };
        KeepOutDialog {
            theme,
            rt,
            client,
            whom,
            now,
            picked,
            reason,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (client, whom, minutes) = (self.client.clone(), self.whom.clone(), FOR[self.picked].0);
        let reason = self.reason.read(cx).text().trim().to_owned();
        let (channel, user) = (whom.channel, whom.user.id);
        let job = (self.rt).spawn(async move {
            let before = Before::of(&client, channel, user).await;
            let done = client.keep_out(channel, user, minutes, &reason).await;
            done.map(|()| before)
        });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(before) => cx.emit(KeepOutEvent::Done(whom, before)),
                    Err(e) => this.error = Some(errors::sentence(&e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Focusable for KeepOutDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.reason.focus_handle(cx)
    }
}

impl Render for KeepOutDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let name = shown_name(&self.whom.user).to_owned();
        let place = &self.whom.place;
        let title: SharedString = match &self.now {
            Some(_) => format!("How long {name} is kept out of {place}").into(),
            None => format!("Keep {name} out of {place}").into(),
        };
        let what_it_does: SharedString = match &self.now {
            Some(term) => {
                let now = match term.until {
                    Some(until) => format!("until {}", when(until)),
                    None => "until someone lets them back in".to_owned(),
                };
                format!("Now it's {now}. What you choose here counts from this moment.").into()
            }
            None => "The channel goes from their list, and a call there ends for them. What they \
                     wrote stays, and they keep whatever they've already seen or saved."
                .into(),
        };
        let picked = self.picked;
        let lengths = segmented("keep-out-for", "How long", &t)
            .flex_wrap()
            .children(FOR.iter().enumerate().map(|(i, (_, label))| {
                segment(("keep-out-for", i), *label, i == picked, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.picked = i;
                        this.error = None;
                        cx.notify();
                    },
                ))
            }));
        let button = match (self.now.is_some(), self.busy) {
            (false, false) => "Keep them out",
            (false, true) => "Keeping them out…",
            (true, false) => "Change",
            (true, true) => "Changing…",
        };
        form::trap_focus(div().id("keep-out"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                None,
                icon_button("keep-out-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(KeepOutEvent::Dismiss))),
                &t,
            ))
            .child(
                div()
                    .id("keep-out-does")
                    .role(Role::Status)
                    .aria_label(what_it_does.clone())
                    .child(what_it_does),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(div().font_weight(FontWeight::MEDIUM).child("How long"))
                    .child(lengths),
            )
            .child(form::field("Why", &self.reason, &t, window, cx))
            .child(note(
                "They're told that a moderator did this, not who or why. Other moderators can \
                 see both. Bots and webhooks they set up lose the channel too.",
                &t,
            ))
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("keep-out-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(KeepOutEvent::Dismiss))),
                    )
                    .child(
                        button::primary_button("keep-out-confirm", button, !self.busy, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
