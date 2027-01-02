//! The report sheet (beta slice 5a): tell a workspace's moderators about a message or a
//! person, with a reason and, if you like, a note. The server keeps what the message
//! says now, so deleting it later doesn't hide it from them. A friend request waiting on
//! you (Friends slice 4) goes to the server's admins instead, and is declined.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, MessageId, UserId, WorkspaceId};
use yapp_protocol::reports::{MAX_REPORT_NOTE_CHARS, ReportReason};

use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::segmented::{segment, segmented};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::{problem, too_long};

/// What's being reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportSubject {
    Message {
        channel: ChannelId,
        message: MessageId,
        /// Whose it is, as shown.
        author: String,
    },
    Person {
        workspace: WorkspaceId,
        user: UserId,
        name: String,
    },
    /// How a workspace looks: its icon and its name.
    Look {
        workspace: WorkspaceId,
        name: String,
    },
    /// The friend request `user` (shown as `name`) sent you.
    FriendRequest { user: UserId, name: String },
}

impl ReportSubject {
    pub fn title(&self) -> String {
        match self {
            ReportSubject::Message { author, .. } => format!("Report {author}'s message"),
            ReportSubject::Person { name, .. } => format!("Report {name}"),
            ReportSubject::Look { name, .. } => format!("Report how {name} looks"),
            ReportSubject::FriendRequest { name, .. } => format!("Report {name}'s friend request"),
        }
    }

    /// Who sees it, under the title.
    pub fn who_sees(&self) -> &'static str {
        match self {
            ReportSubject::FriendRequest { .. } => {
                "The server's admins see it, and that it came from you. Reporting also \
                 declines the request; they aren't told."
            }
            ReportSubject::Look { .. } => {
                "The server's admins see it, and that it came from you. Nobody in the workspace is \
                 told."
            }
            _ => "The workspace's moderators see it, and that it came from you.",
        }
    }

    /// The toast once it's sent.
    pub fn sent(&self) -> &'static str {
        match self {
            ReportSubject::FriendRequest { .. } => {
                "Reported, and the request declined. The server's admins will look at it."
            }
            ReportSubject::Look { .. } => "Reported. The server's admins will look at it.",
            _ => "Reported. The moderators will look at it.",
        }
    }

    /// Who the note is for, as its placeholder.
    fn note_hint(&self) -> &'static str {
        match self {
            ReportSubject::FriendRequest { .. } | ReportSubject::Look { .. } => {
                "Anything the admins should know"
            }
            _ => "Anything the moderators should know",
        }
    }
}

/// The reasons offered, in order, with their labels.
pub const REASONS: [(ReportReason, &str); 8] = [
    (ReportReason::Spam, "Spam"),
    (ReportReason::Harassment, "Harassment"),
    (ReportReason::Hate, "Hate"),
    (ReportReason::Sexual, "Sexual"),
    (ReportReason::Violence, "Violence"),
    (ReportReason::SelfHarm, "Self-harm"),
    (ReportReason::Illegal, "Illegal"),
    (ReportReason::Other, "Other"),
];

/// What's wrong with `note` to send, if anything.
pub fn note_problem(note: &str) -> Option<String> {
    let used = note.trim().chars().count();
    (used > MAX_REPORT_NOTE_CHARS)
        .then(|| format!("{} characters too long", used - MAX_REPORT_NOTE_CHARS))
}

pub enum ReportSheetEvent {
    Dismiss,
    Sent,
}

pub struct ReportSheet {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    subject: ReportSubject,
    /// None until one is picked: a report says why.
    reason: Option<ReportReason>,
    note: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<ReportSheetEvent> for ReportSheet {}

impl ReportSheet {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        subject: ReportSubject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let note =
            cx.new(|cx| TextInput::new(subject.note_hint(), input_colors(&theme), cx).multiline(4));
        let subs = vec![
            cx.subscribe_in(&note, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&note, |_, _, _: &Cancel, cx| {
                cx.emit(ReportSheetEvent::Dismiss)
            }),
            cx.subscribe(&note, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        ReportSheet {
            theme,
            rt,
            client,
            subject,
            reason: None,
            note,
            error: None,
            busy: false,
            focus,
            _subs: subs,
            _task: None,
        }
    }

    fn pick(&mut self, reason: ReportReason, cx: &mut Context<Self>) {
        self.reason = Some(reason);
        self.error = None;
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(reason) = self.reason else {
            self.error = Some("Pick what's wrong first.".into());
            return cx.notify();
        };
        let note = self.note.read(cx).text().trim().to_owned();
        if let Some(why) = note_problem(&note) {
            self.error = Some(why);
            return cx.notify();
        }
        let (client, subject) = (self.client.clone(), self.subject.clone());
        let job = self.rt.spawn(async move {
            match subject {
                ReportSubject::Message {
                    channel, message, ..
                } => client.report_message(channel, message, reason, &note).await,
                ReportSubject::Person {
                    workspace, user, ..
                } => {
                    client
                        .report_person(workspace, user, reason, &note, false)
                        .await
                }
                ReportSubject::Look { workspace, .. } => {
                    client.report_look(workspace, reason, &note).await
                }
                ReportSubject::FriendRequest { user, .. } => {
                    client.report_friend_request(user, reason, &note).await
                }
            }
        });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => cx.emit(ReportSheetEvent::Sent),
                    Ok(Err(e)) => this.error = Some(this.why(&e)),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl ReportSheet {
    /// Why sending failed, in words. A friend request's report is a friends action:
    /// offline before connecting reads as offline, as every one does.
    fn why(&self, e: &yapp_client_core::ClientError) -> String {
        match self.subject {
            ReportSubject::FriendRequest { .. } => crate::friends::why(e, &self.client),
            _ => errors::user_message(e, "the server"),
        }
    }
}

impl Focusable for ReportSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ReportSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = self.subject.title().into();
        let over = note_problem(self.note.read(cx).text());
        let button: SharedString = if self.busy { "Sending…" } else { "Report" }.into();
        let ready = self.reason.is_some() && over.is_none();
        let reasons = REASONS.iter().enumerate().map(|(i, &(reason, label))| {
            segment(("report-reason", i), label, self.reason == Some(reason), &t)
                .min_w(px(88.0))
                .on_click(cx.listener(move |this, _, _, cx| this.pick(reason, cx)))
        });
        form::trap_focus(div().id("report-sheet"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(460.0))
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
                Some(self.subject.who_sees().into()),
                icon_button("report-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ReportSheetEvent::Dismiss))),
                &t,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(div().font_weight(FontWeight::MEDIUM).child("What's wrong"))
                    .child(
                        segmented("report-reasons", "What's wrong", &t)
                            .flex_wrap()
                            .children(reasons),
                    ),
            )
            .child(form::field("Note (optional)", &self.note, &t, window, cx))
            .when_some(over, |d, over| d.child(too_long(over, &t)))
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("report-cancel", "Cancel", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ReportSheetEvent::Dismiss)),
                        ),
                    )
                    .child(
                        button::answering_button("report-send", button, ready, self.busy, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    /// The sheet for a friend request, with nothing picked.
    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ReportSheet>,
        &mut VisualTestContext,
        (tokio::runtime::Runtime, tempfile::TempDir),
    ) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = form::testing::offline_client();
        let subject = ReportSubject::FriendRequest {
            user: UserId::new(),
            name: "Markus".into(),
        };
        let handle = crate::job::Jobs::on(rt.handle());
        let (sheet, cx) = cx.add_window_view(|window, cx| {
            ReportSheet::new(handle, client, Theme::load(false), subject, window, cx)
        });
        (sheet, cx, (rt, dir))
    }

    #[test]
    fn every_known_reason_is_offered_once() {
        let mut seen: Vec<_> = REASONS.iter().map(|(r, _)| r.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), REASONS.len());
        assert!(REASONS.iter().all(|(r, _)| *r != ReportReason::Unknown));
    }

    #[test]
    fn a_note_may_be_up_to_the_server_s_limit() {
        assert_eq!(note_problem(""), None);
        assert_eq!(note_problem(&"é".repeat(MAX_REPORT_NOTE_CHARS)), None);
        assert_eq!(
            note_problem(&"x".repeat(MAX_REPORT_NOTE_CHARS + 3)),
            Some("3 characters too long".into())
        );
    }

    #[gpui::test]
    fn report_pressed_too_early_isnt_disabled_and_says_whats_missing(cx: &mut TestAppContext) {
        let (_sheet, cx, _kept) = open(cx);
        let tree = crate::a11y_tree::tree(cx);
        assert!(!tree.labelled("Report").disabled);
        form::testing::press(cx, "report-send");
        assert!(crate::a11y_tree::tree(cx).has("Alert", "Pick what's wrong first."));
    }

    #[gpui::test]
    fn a_note_too_long_is_said_once_and_not_at_each_key(cx: &mut TestAppContext) {
        let (sheet, cx, _kept) = open(cx);
        let mut said = Vec::new();
        for over in [1, 2, 30] {
            let note = "x".repeat(MAX_REPORT_NOTE_CHARS + over);
            let count = note_problem(&note).expect("too long");
            let field = sheet.read_with(cx, |s, _| s.note.clone());
            field.update(cx, |input, cx| input.set_text(note, cx));
            let tree = crate::a11y_tree::tree(cx);
            tree.labelled(&count);
            let now = tree.said().into_iter();
            said.push(now.map(|(_, w)| w.to_owned()).collect::<Vec<_>>());
        }
        assert_eq!(said[0].len(), 1, "{said:?}");
        assert!(said.iter().all(|now| *now == said[0]), "{said:?}");
    }

    #[gpui::test]
    fn tab_goes_on_from_the_note(cx: &mut TestAppContext) {
        let (sheet, cx, _kept) = open(cx);
        let note = sheet.read_with(cx, |s, cx| s.note.focus_handle(cx));
        for key in ["tab", "shift-tab"] {
            cx.update(|window, cx| window.focus(&note, cx));
            cx.simulate_keystrokes(key);
            let caught = cx.update(|window, _| note.is_focused(window));
            assert!(!caught, "{key}");
        }
    }

    #[test]
    fn the_title_says_what_is_reported() {
        let message = ReportSubject::Message {
            channel: ChannelId::new(),
            message: MessageId::new(),
            author: "Markus".into(),
        };
        assert_eq!(message.title(), "Report Markus's message");
        let person = ReportSubject::Person {
            workspace: WorkspaceId::new(),
            user: UserId::new(),
            name: "Markus".into(),
        };
        assert_eq!(person.title(), "Report Markus");
        let look = ReportSubject::Look {
            workspace: WorkspaceId::new(),
            name: "Night Owls".into(),
        };
        assert_eq!(look.title(), "Report how Night Owls looks");
        assert!(look.who_sees().contains("Nobody in the workspace"));
        assert!(look.sent().contains("admins"));
        let request = ReportSubject::FriendRequest {
            user: UserId::new(),
            name: "Markus".into(),
        };
        assert_eq!(request.title(), "Report Markus's friend request");
        assert!(request.who_sees().contains("admins"));
        assert!(request.sent().contains("declined"));
        assert!(person.who_sees().contains("moderators"));
    }
}
