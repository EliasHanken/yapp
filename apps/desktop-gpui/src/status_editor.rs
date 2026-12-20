//! Setting your status sentence from the status menu ("Set a status…"): a small editor
//! over the user bar with the sentence (at most 80 characters, counted under it), when
//! it clears by itself, and Set; Clear status while one is set. It saves at once, as
//! choosing a status in the menu does, and closes once the server has it; if it didn't
//! take, it stays open saying why.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_domain::StatusText;
use yapp_protocol::profile::StatusTextDto;

use crate::errors;
use crate::form;
use crate::shell::input_colors;
use crate::status_sentence::{self, StatusEnd};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;

/// The editor's width.
pub const WIDTH: f32 = 320.0;

pub enum StatusEditorEvent {
    /// The server has the new sentence (or its clearing): close.
    Done,
    /// Cancel or Escape.
    Dismiss,
}

impl EventEmitter<StatusEditorEvent> for StatusEditor {}

pub struct StatusEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    input: Entity<TextInput>,
    /// When it clears, once picked; until then the sentence keeps the end it had.
    end: Option<StatusEnd>,
    /// The sentence shown now, if one is: Clear status is offered then.
    current: Option<StatusTextDto>,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl StatusEditor {
    /// The editor, filled with your sentence if you have one, the keys in its field.
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = client.status_text_of(client.user_id());
        let text = current.as_ref().map(|s| s.text.clone()).unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input =
                TextInput::new("On a train until 3", input_colors(&theme), cx).with_text(text);
            input.set_label("What you're up to", cx);
            input
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Submit, _, cx| this.set(cx)),
            cx.subscribe(&input, |_, _, _: &Cancel, cx| {
                cx.emit(StatusEditorEvent::Dismiss)
            }),
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        window.focus(&input.focus_handle(cx), cx);
        StatusEditor {
            theme,
            rt,
            client,
            input,
            end: None,
            current,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    /// The sentence to set and when it ends, from what's typed at `now`; or why it can't
    /// be set.
    fn request(
        &self,
        cx: &gpui::App,
        now: OffsetDateTime,
    ) -> Result<(String, Option<OffsetDateTime>), String> {
        let typed = self.input.read(cx).text();
        let text = match StatusText::parse(typed) {
            Ok(text) => text.as_str().to_owned(),
            Err(yapp_domain::StatusTextError::Empty) => {
                return Err("Write a few words first.".into());
            }
            Err(e) => return Err(errors::sentence(&e.to_string())),
        };
        Ok((
            text,
            status_sentence::clear_at(self.end, self.kept_end(), now),
        ))
    }

    /// The end your sentence has now, if it has one.
    fn kept_end(&self) -> Option<OffsetDateTime> {
        self.current.as_ref().and_then(|s| s.clear_at)
    }

    fn choose_end(&mut self, end: StatusEnd, cx: &mut Context<Self>) {
        self.end = Some(end);
        cx.notify();
    }

    /// Set the sentence typed; close once the server has it.
    fn set(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (text, clear_at) = match self.request(cx, OffsetDateTime::now_utc()) {
            Ok(request) => request,
            Err(why) => {
                self.error = Some(why);
                cx.notify();
                return;
            }
        };
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_status_text(&text, clear_at).await.map(|_| ()) });
        self.run(job, "Couldn't set your status", cx);
    }

    /// Stop showing a sentence; close once the server has it.
    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.clear_status_text().await.map(|_| ()) });
        self.run(job, "Couldn't clear your status", cx);
    }

    fn run(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        failed: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(())) => cx.emit(StatusEditorEvent::Done),
                    Ok(Err(e)) => {
                        this.error = Some(format!(
                            "{failed}: {}",
                            errors::user_message(&e, "the server")
                        ));
                    }
                    Err(e) => this.error = Some(format!("{failed}: {e}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Focusable for StatusEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for StatusEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let typed = self.input.read(cx).text().to_owned();
        let over = status_sentence::too_long(&typed);
        let can_set = !self.busy && !over && !typed.trim().is_empty();
        let now = OffsetDateTime::now_utc();
        // Until another is picked, the end it keeps (if still ahead) is said under the strip.
        let kept = self.kept_end().filter(|at| self.end.is_none() && *at > now);
        let set_label: SharedString = if self.busy { "Saving…" } else { "Set status" }.into();
        form::trap_focus(div().id("status-editor"), &self.focus)
            .role(Role::Dialog)
            .aria_label("Set a status")
            .w(px(WIDTH))
            .p(Theme::space(4))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_lg()
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(
                div()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Set a status"),
            )
            .child(form::field(
                "What you're up to",
                &self.input,
                &t,
                window,
                cx,
            ))
            .child(status_sentence::counter_label(
                "status-editor-counter",
                &typed,
                &t,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Clear it"))
                    .child(status_sentence::end_strip(
                        "status-editor-end",
                        self.end.or(kept.is_none().then_some(StatusEnd::Never)),
                        &t,
                        cx,
                        Self::choose_end,
                    ))
                    .children(kept.map(|at| {
                        status_sentence::clears_note("status-editor-clears", at, now, &t)
                    })),
            )
            .when_some(self.error.clone(), |d, why| {
                d.child(
                    div()
                        .id("status-editor-error")
                        .role(Role::Alert)
                        .aria_label(SharedString::from(why.clone()))
                        .whitespace_normal()
                        .text_color(c.danger)
                        .font_weight(FontWeight::MEDIUM)
                        .child(why),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .when(self.current.is_some(), |d| {
                        d.child(
                            button::ghost_button("status-editor-clear", "Clear status", &t)
                                .debug_selector(|| "status-editor-clear".to_owned())
                                .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button::secondary_button("status-editor-cancel", "Cancel", &t)
                            .debug_selector(|| "status-editor-cancel".to_owned())
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(StatusEditorEvent::Dismiss)),
                            ),
                    )
                    .child(
                        button::primary_button("status-editor-set", set_label, can_set, &t)
                            .debug_selector(|| "status-editor-set".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.set(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::offline_client;

    type Heard = Rc<RefCell<Vec<&'static str>>>;

    struct Opened<'a> {
        view: Entity<StatusEditor>,
        cx: &'a mut VisualTestContext,
        heard: Heard,
        _keep: (tokio::runtime::Runtime, tempfile::TempDir),
    }

    fn open<'a>(cx: &'a mut TestAppContext, current: Option<&str>) -> Opened<'a> {
        // The editor awaits the client's tokio job, so a job that ends after the task
        // first polls it wakes the task from tokio's thread. The test scheduler takes
        // that for non-determinism unless parking is allowed (CI's slower runners hit it).
        cx.executor().allow_parking();
        cx.update(|cx| {
            form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
        });
        let (rt, client, dir) = offline_client();
        let handle = rt.handle().clone();
        let current = current.map(|text| StatusTextDto {
            text: text.into(),
            clear_at: None,
        });
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let mut editor = StatusEditor::new(handle, client, Theme::load(false), window, cx);
            if let Some(current) = current {
                editor
                    .input
                    .update(cx, |i, cx| i.set_text(current.text.clone(), cx));
                editor.current = Some(current);
            }
            editor
        });
        let heard = Heard::default();
        let log = heard.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &StatusEditorEvent, _| {
                log.borrow_mut().push(match event {
                    StatusEditorEvent::Done => "done",
                    StatusEditorEvent::Dismiss => "dismiss",
                });
            })
            .detach();
        });
        cx.run_until_parked();
        Opened {
            view,
            cx,
            heard,
            _keep: (rt, dir),
        }
    }

    fn type_text(o: &mut Opened<'_>, text: &str) {
        let view = o.view.clone();
        o.cx.update(|_, cx| {
            let input = view.read(cx).input.clone();
            input.update(cx, |i, cx| i.set_text(text.to_owned(), cx));
        });
        o.cx.run_until_parked();
    }

    fn click(o: &mut Opened<'_>, selector: &'static str) {
        let at =
            o.cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} drawn"));
        o.cx.simulate_click(at.center(), gpui::Modifiers::none());
        o.cx.run_until_parked();
    }

    /// Wait for the offline client's answer to reach the editor.
    fn settle(o: &mut Opened<'_>) {
        for _ in 0..50 {
            o.cx.run_until_parked();
            let busy = o.cx.update(|_, cx| o.view.read(cx).busy);
            if !busy {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn every_control_is_named_and_the_keys_start_in_the_field(cx: &mut TestAppContext) {
        let o = open(cx, None);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.one("Dialog").label.as_deref(), Some("Set a status"));
        let field = tree.labelled("What you're up to");
        assert_eq!(field.role, "TextInput");
        assert_eq!(tree.focus.as_deref(), Some(field.key.as_str()));
        for end in ["Never", "In 1 hour", "End of today"] {
            assert_eq!(tree.labelled(end).role, "RadioButton", "{end}");
        }
        for button in ["Cancel", "Set status"] {
            assert_eq!(tree.labelled(button).role, "Button", "{button}");
        }
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("Clear status")),
            "nothing to clear"
        );
        tree.labelled("0/80");
    }

    #[gpui::test]
    fn the_counter_follows_the_typing_and_says_when_its_too_long(cx: &mut TestAppContext) {
        let mut o = open(cx, None);
        type_text(&mut o, "On a train");
        a11y_tree::tree(o.cx).labelled("10/80");
        type_text(&mut o, &"a".repeat(81));
        a11y_tree::tree(o.cx).labelled("81/80, too long");
        click(&mut o, "status-editor-set");
        let busy = o.cx.update(|_, cx| o.view.read(cx).busy);
        assert!(!busy, "nothing is sent");
    }

    #[gpui::test]
    fn set_asks_for_the_sentence_and_its_end(cx: &mut TestAppContext) {
        let mut o = open(cx, None);
        type_text(&mut o, "  Focusing ");
        click(&mut o, "status-editor-end-1");
        let now = time::macros::datetime!(2026-12-19 13:00 UTC);
        let request = o.cx.update(|_, cx| o.view.read(cx).request(cx, now));
        assert_eq!(
            request,
            Ok((
                "Focusing".to_owned(),
                Some(time::macros::datetime!(2026-12-19 14:00 UTC))
            ))
        );
        // Offline, the client can't set it: the editor stays open and says why.
        click(&mut o, "status-editor-set");
        settle(&mut o);
        let tree = a11y_tree::tree(o.cx);
        let alert = tree.one("Alert");
        assert!(
            alert
                .label
                .as_deref()
                .unwrap_or("")
                .starts_with("Couldn't set your status"),
            "{alert:?}"
        );
        assert!(o.heard.borrow().is_empty(), "not closed");
    }

    #[gpui::test]
    fn editing_the_words_keeps_the_sentences_end_unless_another_is_picked(cx: &mut TestAppContext) {
        let mut o = open(cx, None);
        let now = OffsetDateTime::now_utc();
        let ends = now + time::Duration::hours(3);
        o.cx.update(|_, cx| {
            o.view.update(cx, |editor, _| {
                editor.current = Some(StatusTextDto {
                    text: "Focusing".into(),
                    clear_at: Some(ends),
                });
            })
        });
        type_text(&mut o, "Focusing hard");
        let end = |o: &mut Opened| {
            o.cx.update(|_, cx| o.view.read(cx).request(cx, now).map(|r| r.1))
        };
        assert_eq!(end(&mut o), Ok(Some(ends)), "a typo fixed keeps its end");
        a11y_tree::tree(o.cx).labelled(&status_sentence::clears_line(ends, now));
        click(&mut o, "status-editor-end-0");
        assert_eq!(end(&mut o), Ok(None), "Never, once picked");
    }

    #[gpui::test]
    fn an_empty_sentence_isnt_sent(cx: &mut TestAppContext) {
        let o = open(cx, None);
        let now = OffsetDateTime::now_utc();
        let request = o.cx.update(|_, cx| o.view.read(cx).request(cx, now));
        assert_eq!(request, Err("Write a few words first.".to_owned()));
    }

    #[gpui::test]
    fn a_sentence_set_can_be_cleared(cx: &mut TestAppContext) {
        let mut o = open(cx, Some("Back Monday"));
        a11y_tree::tree(o.cx).labelled("Clear status");
        click(&mut o, "status-editor-clear");
        settle(&mut o);
        let tree = a11y_tree::tree(o.cx);
        assert!(
            tree.one("Alert")
                .label
                .as_deref()
                .unwrap_or("")
                .starts_with("Couldn't clear your status"),
            "offline: it asked the client, which couldn't"
        );
    }

    #[gpui::test]
    fn escape_and_cancel_close_it(cx: &mut TestAppContext) {
        let mut o = open(cx, None);
        o.cx.simulate_keystrokes("escape");
        assert_eq!(*o.heard.borrow(), ["dismiss"]);
        click(&mut o, "status-editor-cancel");
        assert_eq!(*o.heard.borrow(), ["dismiss", "dismiss"]);
    }
}
