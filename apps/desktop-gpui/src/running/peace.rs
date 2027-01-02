//! Keeping the peace (beta slice 5b), each for those whose
//! role allows it on a server that has it:
//! - **Time out…** from a person's menu: how long (5 min to a week) and why, here;
//! - **Keep the peace:** the lockdown (Lock down, asked first; or Lift) and who is timed
//!   out now, each with Lift;
//! - **Held for review:** messages the word filter held, with Release or Delete;
//! - **Word filter** (owners and admins): its words, each blocking or holding, adding
//!   and removing them, and the note blocked senders see.

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{HeldMessageId, Power, Standing, UserId, WordFilterEntryId, WorkspaceId};
use yapp_protocol::http::{MemberDto, UserDto};
use yapp_protocol::peace::{FilterAction, HeldForReviewDto, TimeoutDto, WordFilterResponse};

use super::pages::{PEACE, WORD_FILTER};
use super::{After, RunPanel, card, entry_id, standing};
use crate::blocking::shown_name;
use crate::confirm::asks;
use crate::form;
use crate::icons::Icon;
use crate::message_list::moment_label;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::danger_icon_button;
use crate::ui::in_view::{in_view, in_view_with};
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;
use crate::ui::waiting::loading;

/// How long a time-out lasts, in minutes, with its label.
pub const TIME_OUT_FOR: [(u32, &str); 4] = [
    (5, "5 minutes"),
    (60, "1 hour"),
    (24 * 60, "1 day"),
    (7 * 24 * 60, "1 week"),
];

/// A held message, and the name of its channel.
pub(super) type HeldHere = (HeldForReviewDto, String);

/// What the panel knows and is typing for keeping the peace.
pub(super) struct PeaceState {
    /// Counts the times this was asked for, so an older answer never replaces a newer one.
    asks: u64,
    /// Who is timed out now, for those who time people out.
    pub(super) timeouts: Option<Remote<Vec<TimeoutDto>>>,
    /// Messages held for review, for those who work reports.
    pub(super) held: Option<Remote<Vec<HeldHere>>>,
    /// The word filter, for the owner and admins.
    pub(super) filter: Option<Remote<WordFilterResponse>>,
    /// The word or prefix to add, and what it does.
    filter_word: Entity<TextInput>,
    filter_action: FilterAction,
    /// The note blocked senders see.
    pub(super) filter_note: Entity<TextInput>,
    /// The note as the server last said it: the field has something else once you type.
    kept_note: String,
    /// The time-out being set up.
    timing_out: Option<TimingOut>,
    timeout_reason: Entity<TextInput>,
    /// The card for it, which has the keys as it opens.
    timeout_card: FocusHandle,
}

/// A time-out being set up: for whom, and for how long.
struct TimingOut {
    user: UserDto,
    minutes: u32,
    /// It was asked for elsewhere in the app, so it's at the top of People: their row may be
    /// far down, or not there yet.
    top: bool,
    /// What had the keys before, which gets them back.
    restore: Option<FocusHandle>,
}

/// Said of a held message by someone who isn't below you, or your own.
const NOT_YOURS_TO_DECIDE: &str = "Someone above its author decides about this one.";

/// What you may do here, and whether the server has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeacePowers {
    pub time_out: bool,
    pub lockdown: bool,
    pub held: bool,
    pub filter: bool,
}

impl PeacePowers {
    pub fn of(standing: Standing, moderation: bool) -> PeacePowers {
        let may = |p| moderation && standing.may(p);
        PeacePowers {
            time_out: may(Power::TimeOut),
            lockdown: may(Power::Lockdown),
            held: may(Power::WorkReports),
            filter: may(Power::ManageWordFilter),
        }
    }
}

/// The list of words as one line each: "darn* (holds)".
pub fn filter_line(pattern: &str, action: FilterAction) -> String {
    match action {
        FilterAction::Hold => format!("{pattern} (holds for review)"),
        FilterAction::Block | FilterAction::Unknown => format!("{pattern} (blocks)"),
    }
}

impl PeaceState {
    /// Who is timed out, where that's known.
    pub(super) fn timed_out(&self) -> impl Iterator<Item = &UserDto> {
        let timeouts = self.timeouts.as_ref().and_then(Remote::loaded);
        timeouts.into_iter().flatten().map(|timeout| &timeout.user)
    }

    /// With no section yet: which there are is for where you stand to say.
    pub(super) fn new(
        colors: crate::text_input::InputColors,
        cx: &mut Context<RunPanel>,
    ) -> PeaceState {
        let input = |placeholder: &'static str, cx: &mut Context<RunPanel>| {
            cx.new(|cx| TextInput::new(placeholder, colors, cx))
        };
        PeaceState {
            asks: 0,
            timeouts: None,
            held: None,
            filter: None,
            filter_word: input("A word, or a prefix ending in *", cx),
            filter_action: FilterAction::Block,
            filter_note: input("This message has words this workspace doesn't allow", cx),
            kept_note: String::new(),
            timing_out: None,
            timeout_reason: input("Why (optional; they don't see it)", cx),
            timeout_card: cx.focus_handle(),
        }
    }
}

impl PeaceState {
    /// The server says the note is `note`: the field follows, unless you're writing there.
    fn note_arrived(&mut self, note: &str, cx: &mut Context<RunPanel>) {
        let untouched = self.filter_note.read(cx).text().trim() == self.kept_note.trim();
        if untouched {
            self.filter_note.update(cx, |i, cx| i.set_text(note, cx));
        }
        self.kept_note = note.to_owned();
    }

    pub(super) fn set_colors(
        &self,
        colors: crate::text_input::InputColors,
        cx: &mut Context<RunPanel>,
    ) {
        for input in [&self.filter_word, &self.filter_note, &self.timeout_reason] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
    }
}

/// Fetch what's shown of keeping the peace in `ws`.
async fn fetch(
    client: ClientHandle,
    ws: WorkspaceId,
    asks: (bool, bool, bool),
) -> (
    Option<Result<Vec<TimeoutDto>, yapp_client_core::ClientError>>,
    Option<Result<Vec<HeldHere>, yapp_client_core::ClientError>>,
    Option<Result<WordFilterResponse, yapp_client_core::ClientError>>,
) {
    let (timeouts, held, filter) = asks;
    let timeouts = match timeouts {
        true => Some(client.timeouts(ws).await),
        false => None,
    };
    let held = match held {
        true => Some(client.held(ws).await.map(|list| {
            let channels: Vec<_> = client
                .workspaces()
                .ok()
                .into_iter()
                .flatten()
                .flat_map(|w| w.channels)
                .collect();
            list.into_iter()
                .map(|h| {
                    let name = channels
                        .iter()
                        .find(|c| c.id == h.channel_id)
                        .map_or_else(|| "a channel".to_owned(), |c| format!("#{}", c.name));
                    (h, name)
                })
                .collect()
        })),
        false => None,
    };
    let filter = match filter {
        true => Some(client.word_filter(ws).await),
        false => None,
    };
    (timeouts, held, filter)
}

impl RunPanel {
    /// Fetch what your role lets you see of keeping the peace.
    pub(super) fn load_peace(&mut self, cx: &mut Context<Self>) {
        self.peace.asks += 1;
        let p = &self.peace;
        let this_ask = p.asks;
        let asks = (p.timeouts.is_some(), p.held.is_some(), p.filter.is_some());
        if asks == (false, false, false) {
            return;
        }
        let job = self
            .rt
            .spawn(fetch(self.client.clone(), self.target.workspace, asks));
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_ask != this.peace.asks {
                    return;
                }
                match result {
                    Ok((timeouts, held, filter)) => {
                        let p = &mut this.peace;
                        if let Some(Ok(f)) = &filter {
                            p.note_arrived(&f.note, cx);
                        }
                        standing::fill(&mut p.timeouts, timeouts);
                        standing::fill(&mut p.held, held);
                        standing::fill(&mut p.filter, filter);
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// `workspace`'s held messages changed on the server: fetch them again, if shown.
    pub fn held_changed(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if self.peace.held.is_some() && workspace == self.target.workspace {
            self.load_peace(cx);
        }
    }

    /// Time out… was chosen for `user`, at their row or, from elsewhere in the app, at the
    /// `top` of People: ask how long and why there. The keys go to the card, and not to
    /// something in it, so another Enter does nothing.
    pub(crate) fn start_time_out(
        &mut self,
        user: UserDto,
        top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.peace.timing_out = Some(TimingOut {
            user,
            minutes: TIME_OUT_FOR[1].0,
            top,
            restore: window.focused(cx),
        });
        window.focus(&self.peace.timeout_card, cx);
        self.peace
            .timeout_reason
            .update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    /// The card goes, and the keys go back to where they were; what was set in it.
    fn close_time_out(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<TimingOut> {
        let setting = self.peace.timing_out.take()?;
        if let Some(restore) = &setting.restore {
            window.focus(restore, cx);
        }
        cx.notify();
        Some(setting)
    }

    fn time_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TimingOut { user, minutes, .. }) = self.close_time_out(window, cx) else {
            return;
        };
        let reason = self.peace.timeout_reason.read(cx).text().trim().to_owned();
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.time_out(ws, user.id, minutes, &reason).await },
            After::Reload,
            cx,
        );
    }

    fn lift_timeout(&mut self, user: UserId, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.lift_timeout(ws, user).await },
            After::Reload,
            cx,
        );
    }

    fn lock_down(&mut self, cx: &mut Context<Self>) {
        let ask = asks::lock_down(&self.target.workspace_name);
        self.ask(ask, cx, |this, _, cx| {
            let (client, ws) = (this.client.clone(), this.target.workspace);
            this.act(
                async move { client.start_lockdown(ws, "").await },
                After::Stay,
                cx,
            );
        });
    }

    fn lift_lockdown(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.lift_lockdown(ws).await },
            After::Stay,
            cx,
        );
    }

    /// Whether what `author` wrote is yours to release or delete: not your own, nor that of
    /// someone who isn't below you. `None` until it's known where they stand.
    fn may_decide(&self, author: UserId) -> Option<bool> {
        let Remote::Loaded(members) = &self.members else {
            return None;
        };
        let theirs = members.iter().find(|m| m.user.id == author);
        let level = theirs.map(MemberDto::stands_at);
        Some(author != self.me && self.target.standing.level().outranks(level))
    }

    fn release(&mut self, id: HeldMessageId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.act(
            async move { client.release_held(id).await },
            After::Reload,
            cx,
        );
    }

    fn delete_held(&mut self, id: HeldMessageId, author: &UserDto, cx: &mut Context<Self>) {
        let ask = asks::delete_held(shown_name(author));
        self.ask(ask, cx, move |this, _, cx| {
            let client = this.client.clone();
            this.act(
                async move { client.delete_held(id).await },
                After::Reload,
                cx,
            );
        });
    }

    fn add_filtered_word(&mut self, cx: &mut Context<Self>) {
        let pattern = self.peace.filter_word.read(cx).text().trim().to_owned();
        if pattern.is_empty() {
            return;
        }
        self.peace
            .filter_word
            .update(cx, |i, cx| i.set_text("", cx));
        let (client, ws, action) = (
            self.client.clone(),
            self.target.workspace,
            self.peace.filter_action,
        );
        self.act(
            async move {
                client
                    .add_filtered_word(ws, &pattern, action)
                    .await
                    .map(drop)
            },
            After::Reload,
            cx,
        );
    }

    fn remove_filtered_word(&mut self, entry: WordFilterEntryId, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.remove_filtered_word(ws, entry).await },
            After::Reload,
            cx,
        );
    }

    fn save_filter_note(&mut self, cx: &mut Context<Self>) {
        let note = self.peace.filter_note.read(cx).text().trim().to_owned();
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.set_filter_note(ws, &note).await },
            After::Reload,
            cx,
        );
    }

    /// The time-out being set up, under the row of `whom` it's for, or with none at the top
    /// of People: how long, why, and Time out or Cancel.
    pub(super) fn render_time_out(
        &self,
        whom: Option<UserId>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let setting = self.peace.timing_out.as_ref()?;
        let TimingOut {
            user, minutes, top, ..
        } = setting;
        if whom != (!top).then_some(user.id) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let chosen = *minutes;
        let lengths = segmented("time-out-for", "How long", &t).children(
            TIME_OUT_FOR.iter().enumerate().map(|(i, (m, label))| {
                let m = *m;
                segment(("time-out-for", i), *label, m == chosen, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(setting) = this.peace.timing_out.as_mut() {
                            setting.minutes = m;
                        }
                        cx.notify();
                    },
                ))
            }),
        );
        let title = format!("Time out {}", shown_name(user));
        let keys = &self.peace.timeout_card;
        let card = crate::settings::choice_card(&t)
            .id("time-out-card")
            .role(Role::Group)
            .aria_label(title.clone())
            .track_focus(keys)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(section_label(title, &t))
            .child(note(
                "They can still read, but can't post, react, vote or start conversations \
                 until it ends.",
                &t,
            ))
            .child(in_view("time-out-for-part", lengths))
            .child(
                div()
                    .px(Theme::space(2))
                    .py(Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(c.line)
                    .child(self.peace.timeout_reason.clone()),
            )
            .child(in_view(
                "time-out-buttons",
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("time-out-cancel", "Cancel", &t).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.close_time_out(window, cx);
                            }),
                        ),
                    )
                    .child(
                        button::primary_button("time-out-confirm", "Time out", !self.busy, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.time_out(window, cx))),
                    ),
            ));
        Some(in_view_with("time-out-part", keys, card).into_any_element())
    }

    /// The lockdown and who is timed out now.
    pub(super) fn render_keep_the_peace(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let powers = PeacePowers::of(self.target.standing, self.client.server_has_moderation());
        if !powers.lockdown && !powers.time_out {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let line = |words: &str| note(words.to_owned(), &t).flex_1().min_w_0();
        let since = |at: time::OffsetDateTime| {
            let at = moment_label(at.unix_timestamp() * 1000, &self.tz);
            format!("Locked down since {at}.")
        };
        let lockdown = powers
            .lockdown
            .then(|| match self.client.lockdown(self.target.workspace) {
                Some(l) => div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(line(&since(l.since)).text_color(c.text))
                    .child(
                        button::secondary_button("members-lift-lockdown", "Lift lockdown", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.lift_lockdown(cx))),
                    ),
                None => div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    // `min_w_0` lets the sentence wrap beside the button instead of
                    // pushing it out of the sheet.
                    .child(line(
                        "If a raid starts: pause invites, make newcomers read-only and slow \
                         every channel, until you lift it.",
                    ))
                    .child(
                        button::danger_button("members-lock-down", "Lock down", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.lock_down(cx))),
                    ),
            });
        let timeouts = self.peace.timeouts.as_ref().map(|list| match list {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => {
                div().child(note("No one is timed out.", &t))
            }
            Remote::Loaded(list) => {
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(list.iter().map(|to| {
                        let id = to.user.id;
                        let until = moment_label(to.until.unix_timestamp() * 1000, &self.tz);
                        let why = match to.reason.is_empty() {
                            true => format!("Timed out until {until}"),
                            false => format!("Timed out until {until}: {}", to.reason),
                        };
                        let row = div()
                            .flex()
                            .flex_col()
                            .gap(Theme::space(1))
                            .child(
                                super::person_row(
                                    &to.user,
                                    self.client.is_agent(id),
                                    None,
                                    None,
                                    &self.images,
                                    false,
                                    &t,
                                )
                                .child(
                                    form::link(
                                        entry_id("lift-timeout", id),
                                        "Lift",
                                        c.accent_text,
                                        &t,
                                    )
                                    .aria_label(format!("Lift {}'s time-out", shown_name(&to.user)))
                                    .debug_selector(|| "lift-timeout".to_owned())
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.lift_timeout(id, cx)
                                        }),
                                    ),
                                ),
                            )
                            .child(
                                note(why, &t)
                                    .id(entry_id("timeout-why", id))
                                    .pl(Theme::space(8)),
                            );
                        in_view(entry_id("timeout-part", id), row)
                    }))
            }
        });
        Some(
            card(PEACE, &t)
                .children(lockdown.map(|line| in_view("lockdown-part", line)))
                .children(timeouts)
                .into_any_element(),
        )
    }

    /// Messages the word filter held, with Release and Delete.
    pub(super) fn render_held(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let held = self.peace.held.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let body = match held {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => div().child(note("Nothing is held.", &t)),
            Remote::Loaded(list) => {
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .children(list.iter().map(|(h, channel)| {
                        let (id, author) = (h.id, h.author.clone());
                        let who = shown_name(&h.author);
                        let yours = self.may_decide(author.id);
                        let when = moment_label(h.held_at.unix_timestamp() * 1000, &self.tz);
                        let whose = SharedString::from(format!("{who} in {channel}"));
                        div()
                            .id(entry_id("held", id))
                            .role(Role::Group)
                            .aria_label(whose.clone())
                            .flex()
                            .flex_col()
                            .gap(Theme::space(1))
                            .child(div().font_weight(FontWeight::MEDIUM).child(whose))
                            .child(
                                note(h.body.clone(), &t)
                                    .id(entry_id("held-body", id))
                                    .text_color(c.text),
                            )
                            .child(
                                note(format!("Matched “{}”, {when}", h.matched), &t)
                                    .id(entry_id("held-matched", id)),
                            )
                            .children((yours == Some(false)).then(|| {
                                note(NOT_YOURS_TO_DECIDE, &t).id(entry_id("held-not-yours", id))
                            }))
                            .children((yours == Some(true)).then(|| {
                                let buttons = div()
                                    .flex()
                                    .gap(Theme::space(2))
                                    .child(
                                        button::secondary_button(
                                            entry_id("held-release", id),
                                            "Release",
                                            &t,
                                        )
                                        .aria_label(format!("Release {who}'s message"))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.release(id, cx)),
                                        ),
                                    )
                                    .child(
                                        button::danger_button(
                                            entry_id("held-delete", id),
                                            "Delete",
                                            &t,
                                        )
                                        .aria_label(format!("Delete {who}'s message"))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.delete_held(id, &author, cx)
                                            }),
                                        ),
                                    );
                                in_view(entry_id("held-buttons", id), buttons)
                            }))
                    }))
            }
        };
        Some(div().child(body).into_any_element())
    }

    /// The word filter: its words, adding one, and the note.
    pub(super) fn render_word_filter(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let filter = self.peace.filter.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let field = |input: &Entity<TextInput>| {
            div()
                .flex_1()
                .px(Theme::space(2))
                .py(Theme::space(1))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(c.line)
                .child(input.clone())
        };
        let body = match filter {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(f) if f.entries.is_empty() => div().child(note(
                "No words yet. Messages with a word here are blocked, or held for a moderator.",
                &t,
            )),
            Remote::Loaded(f) => {
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .children(f.entries.iter().map(|e| {
                        let id = e.id;
                        let row = div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(3))
                            .child(div().flex_1().child(filter_line(&e.pattern, e.action)))
                            .child(
                                danger_icon_button(
                                    entry_id("filter-remove", id),
                                    Icon::Delete,
                                    format!("Remove “{}”", e.pattern),
                                    &t,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.remove_filtered_word(id, cx),
                                )),
                            );
                        in_view(entry_id("filter-part", id), row)
                    }))
            }
        };
        let chosen = self.peace.filter_action;
        let actions = segmented("filter-action", "What it does", &t).children(
            [
                (FilterAction::Block, "Block"),
                (FilterAction::Hold, "Hold for review"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (action, label))| {
                segment(("filter-action", i), label, action == chosen, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.peace.filter_action = action;
                        cx.notify();
                    },
                ))
            }),
        );
        Some(
            card(WORD_FILTER, &t)
                .child(body)
                .child(in_view(
                    "filter-add-part",
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(field(&self.peace.filter_word))
                        .child(
                            button::secondary_button("filter-add", "Add", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.add_filtered_word(cx))),
                        ),
                ))
                .child(in_view("filter-action-part", actions))
                .child(
                    note(
                        "Matches whole words, whatever their case, accents or look-alike \
                         letters. Moderators, admins and the owner aren't filtered.",
                        &t,
                    )
                    .text_size(px(t.size.caption)),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child("What a blocked sender sees"),
                )
                .child(in_view(
                    "filter-note-part",
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(field(&self.peace.filter_note))
                        .child(
                            button::secondary_button("filter-note-save", "Save", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.save_filter_note(cx))),
                        ),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::Role;

    #[test]
    fn who_keeps_the_peace_follows_their_role_on_a_server_that_has_it() {
        let owner = PeacePowers::of(Standing::before_roles(Role::Owner), true);
        assert!(owner.time_out && owner.lockdown && owner.held && owner.filter);
        let moderator = PeacePowers::of(Standing::before_roles(Role::Moderator), true);
        assert!(moderator.time_out && moderator.lockdown && moderator.held);
        assert!(
            !moderator.filter,
            "the word filter is the owner's and admins'"
        );
        assert_eq!(
            PeacePowers::of(Standing::before_roles(Role::Member), true),
            PeacePowers::default()
        );
        assert_eq!(
            PeacePowers::of(Standing::before_roles(Role::Owner), false),
            PeacePowers::default(),
            "an older server has none of it"
        );
    }

    #[test]
    fn a_filter_word_says_what_it_does() {
        assert_eq!(
            filter_line("darn*", FilterAction::Hold),
            "darn* (holds for review)"
        );
        assert_eq!(filter_line("heck", FilterAction::Block), "heck (blocks)");
    }

    /// The panel of a moderator, with a message held from each of a member, another
    /// moderator and someone who left.
    #[gpui::test]
    fn a_held_message_is_offered_only_to_those_above_its_author(cx: &mut gpui::TestAppContext) {
        use crate::role_look::tests::a_member;
        use yapp_domain::{ChannelId, Role};
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = crate::form::testing::offline_client();
        let target = super::super::RunTarget {
            workspace: WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::built_in(Role::Moderator),
            private_channel: None,
            open_channel: None,
            landing: None,
            page: crate::running::RunPage::Held,
        };
        client.pretend_all_to_run(target.workspace, target.standing);
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            RunPanel::new(handle, client, Theme::load(false), target, window, cx)
        });
        let [tom, mo, gone] = [
            a_member("Tom", Role::Member, &[]),
            a_member("Mo", Role::Moderator, &[]),
            a_member("Gone", Role::Member, &[]),
        ];
        let held = [&tom, &mo, &gone].map(|m| {
            let held = HeldForReviewDto {
                id: HeldMessageId::new(),
                channel_id: ChannelId::new(),
                author: m.user.clone(),
                body: "oh heck".into(),
                thread_root: None,
                matched: "heck".into(),
                held_at: time::OffsetDateTime::UNIX_EPOCH,
            };
            (held, "#general".to_owned())
        });
        let shown = |cx: &mut gpui::VisualTestContext, members: Remote<Vec<MemberDto>>| {
            view.update(cx, |p, cx| {
                p._tasks.clear();
                p.members = members;
                p.peace.held = Some(Remote::Loaded(held.to_vec()));
                cx.notify();
            });
            cx.run_until_parked();
            let tree = crate::a11y_tree::tree(cx);
            let buttons = tree.with_role("Button").into_iter();
            let release = |n: &&crate::a11y_tree::A11yNode| {
                (n.label.as_deref()).is_some_and(|l| l.starts_with("Release "))
            };
            buttons.filter(release).count()
        };
        assert_eq!(shown(cx, Remote::Loading), 0, "not known yet");
        assert_eq!(shown(cx, Remote::Loaded(vec![tom.clone(), mo.clone()])), 2);
        // Each is read: whose it is, what it says and why it's held.
        let tree = crate::a11y_tree::tree(cx);
        assert_eq!(tree.labelled("Tom in #general").role, "Group");
        assert_eq!(tree.times_said("oh heck"), 3);
        tree.explains(&[super::NOT_YOURS_TO_DECIDE]);
        let mos = view.read_with(cx, |p, _| p.may_decide(mo.user.id));
        assert_eq!(mos, Some(false));
    }
}
