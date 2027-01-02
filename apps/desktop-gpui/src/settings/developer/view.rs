//! How the Developer page looks: your apps as a list, and an app's page in named cards
//! (Status, What it may do, Workspaces, Deliveries, Webhook secret), each with a few
//! short words and its controls. Built from the kit (`crate::ui`) and the Apps page's
//! review and handover box.
//!
//! Secrets are never drawn: the handover box only offers to copy them.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::apps::{AppDto, AppLogEntryDto, DeveloperInstallationDto};

use super::words::{self, AppState, AppSummary};
use super::{DeveloperEvent, DeveloperPage, Said};
use crate::form;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::running::apps::status::delivery_line;
use crate::running::apps::{card, handover_box, review_card, scope_list};
use crate::segmented::{segment, segmented};
use crate::settings::{helper_text, section};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};
use crate::ui::empty_state::drawn_empty_state;
use crate::ui::focus::reachable;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::note::note;
use crate::ui::problem::{outcome, problem};
use crate::ui::section_label::section_label;
use crate::ui::switch::switch_row;

/// Wide enough for "All" and "Errors only" side by side, unclipped.
const LOG_FILTER_WIDTH: f32 = 200.0;

impl Render for DeveloperPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hand_keys(window, cx);
        let t = self.theme;
        let body = match self.open_app_dto().cloned() {
            Some(app) => self.render_app(&app, cx).into_any_element(),
            None => div()
                .flex()
                .flex_col()
                .gap(Theme::space(4))
                .children(self.render_notice(Said::Top))
                .child(self.render_list(cx))
                .children(crate::play::offered(cx).then(|| self.render_try_a_game(cx)))
                .children(crate::games::can_be_inside(cx).then(|| self.render_games_inside(cx)))
                .into_any_element(),
        };
        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.small))
            .child(body)
    }
}

impl DeveloperPage {
    /// The last action's outcome, if `at` is where it belongs, said aloud as it changes:
    /// a confirmation as a status, a failure as an alert.
    fn render_notice(&self, at: Said) -> Option<Stateful<Div>> {
        let said = self.notice.clone().filter(|(place, _)| *place == at);
        said.map(|(_, n)| outcome(n, &self.theme))
    }

    /// Playing a game you make, from its file. Only in a development build so far.
    fn render_try_a_game(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(section_label("Games", &t))
            .child(helper_text(
                "Play one you're making, from its file. It runs without internet and can't \
                 reach your files.",
                &t,
            ))
            .child(
                secondary_button("developer-try-game", crate::play::LABEL, &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DeveloperEvent::TryAGame))),
            )
            .into_any_element()
    }

    /// Games inside YAPP's window: off in case of trouble. Only where they can be there.
    fn render_games_inside(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let on = self.client.games_inside();
        switch_row(
            "developer-games-inside",
            icon(Icon::Game, 16.0, t.colors.muted),
            "Play games inside YAPP",
            Some(
                "With the chat beside them. Turn it off if one stays empty: from the next game on \
                 they have their own window."
                    .into(),
            ),
            on,
            true,
            &t,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.client.let_games_inside(!on);
            cx.notify();
        }))
        .into_any_element()
    }

    // ---- the list -------------------------------------------------------------------

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        match &self.apps {
            Remote::Loading => loading("developer-loading", "Loading your apps…", &t),
            Remote::Failed(why) => load_failed(
                why.clone(),
                retry_button("developer-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                &t,
            )
            .into_any_element(),
            Remote::Loaded(list) if list.is_empty() => {
                let hint = match self.may_register {
                    Some(false) => "This server lets only its admins make apps.",
                    _ => {
                        "Make one with yapp-cli app new, then yapp-cli app install adds it to \
                         a workspace you run. It shows up here."
                    }
                };
                div()
                    .id("developer-empty")
                    .role(Role::Group)
                    .aria_label(SharedString::from(format!("No apps yet. {hint}")))
                    .flex()
                    .child(drawn_empty_state(
                        Icon::Code,
                        "No apps yet",
                        Some(hint.into()),
                        &t,
                    ))
                    .into_any_element()
            }
            Remote::Loaded(list) => div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(section_label("Your apps", &t))
                .child(
                    div()
                        .id("developer-apps")
                        .role(Role::List)
                        .aria_label("Your apps")
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(
                            list.iter()
                                .enumerate()
                                .map(|(ix, app)| self.render_app_row(ix, app, cx)),
                        ),
                )
                .children(
                    (self.may_register == Some(false))
                        .then(|| helper_text("This server lets only its admins make more.", &t)),
                )
                .into_any_element(),
        }
    }

    fn render_app_row(&self, ix: usize, app: &AppDto, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let s = AppSummary::of(app);
        let state = AppState::of(app);
        let reach = if app.shared { "Shared" } else { "Private" };
        let id = app.id;
        div()
            .id(("developer-app", ix))
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}, {}, version {}, {}, {}",
                s.name,
                s.manifest_id,
                s.version,
                state.label(),
                reach.to_lowercase()
            )))
            .map(reachable)
            .when(self.was_open == Some(id), |d| d.track_focus(&self.row))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .p(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .cursor_pointer()
            .hover(|st| st.bg(c.hover))
            .focus_visible(|st| st.border_color(c.focus_ring))
            .debug_selector(move || format!("developer-app-{ix}"))
            .on_click(cx.listener(move |this, _, _, cx| this.open_app(id, cx)))
            .child(icon(Icon::Apps, 18.0, c.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(s.name),
                    )
                    .child(
                        div()
                            .text_color(c.muted)
                            .truncate()
                            .child(format!("{} · {} · {reach}", s.manifest_id, s.version)),
                    ),
            )
            .child(state_badge(state, &t))
    }

    // ---- an app's page --------------------------------------------------------------

    fn render_app(&self, app: &AppDto, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let c = t.colors;
        let s = AppSummary::of(app);
        let state = AppState::of(app);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(
                div()
                    .id("developer-app-header")
                    .role(Role::Group)
                    .aria_label(SharedString::from(format!(
                        "{}, {}, version {}, {}",
                        s.name,
                        s.manifest_id,
                        s.version,
                        state.label()
                    )))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(state_badge(state, &t))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c.muted)
                                    .child(format!("{} · version {}", s.manifest_id, s.version)),
                            ),
                    )
                    .children(
                        s.description
                            .clone()
                            .map(|d| note(d, &t).text_color(c.text)),
                    ),
            )
            .children(self.render_notice(Said::Top))
            .child(self.render_status(app, state, cx))
            .child(
                section(&t, "What it may do")
                    .child(scope_list(&s.scopes, &[], &t))
                    .child(helper_text(
                        "Each workspace's admins approve these when they add it.",
                        &t,
                    )),
            )
            .child(self.render_workspaces(state, cx))
            .child(self.render_log(cx))
            .child(self.render_secret(cx))
    }

    fn render_status(
        &self,
        app: &AppDto,
        state: AppState,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let id = app.id;
        let paused = app.paused;
        let (label, hint) = match paused {
            true => (
                "Resume",
                "It gets no events and its bots are refused until you resume it.",
            ),
            false => (
                "Pause",
                "Stops it in every workspace at once. Resume picks up from then.",
            ),
        };
        let shared = app.shared;
        let pause = secondary_button("developer-pause", label, &t)
            .debug_selector(|| "developer-pause".into())
            .on_click(cx.listener(move |this, _, _, cx| this.set_paused(id, !paused, cx)));
        let reach = |target: bool, key: &'static str, glyph, title, hint: &'static str| {
            form::choice_card(key, glyph, title, hint.into(), shared == target, &t)
                .debug_selector(move || key.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.set_shared(id, target, cx)))
        };
        let private = reach(
            false,
            "developer-private",
            Icon::PrivateChannel,
            "Private",
            "Only you, to workspaces you run.",
        );
        let public = reach(
            true,
            "developer-shared",
            Icon::Share,
            "Shared",
            "Admins of other workspaces too. They see you made it.",
        );
        section(&t, "Status")
            .children((state == AppState::SwitchedOff).then(|| {
                note(
                    "This server's admin switched it off everywhere. Only they can switch it \
                     back on.",
                    &t,
                )
                .text_color(t.colors.danger)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(pause)
                    .child(div().flex_1().min_w_0().child(helper_text(hint, &t))),
            )
            .child(
                div()
                    .id("developer-reach")
                    .role(Role::RadioGroup)
                    .aria_label("Who can add it")
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Who can add it"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(Theme::space(2))
                            .child(private)
                            .child(public),
                    ),
            )
    }

    fn render_workspaces(&self, state: AppState, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let list: AnyElement = match &self.installations {
            Remote::Loading => loading("developer-installations-loading", "Loading…", &t),
            Remote::Failed(why) => problem(why.clone(), &t).into_any_element(),
            Remote::Loaded(list) if list.is_empty() => {
                helper_text("It isn't in any workspace yet.", &t).into_any_element()
            }
            Remote::Loaded(list) => div()
                .id("developer-installations")
                .role(Role::List)
                .aria_label("Workspaces it's in")
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .children(
                    list.iter()
                        .enumerate()
                        .map(|(ix, i)| self.render_installation(ix, i, cx)),
                )
                .into_any_element(),
        };
        let token = self.handover.as_ref().filter(|h| h.has_token());
        section(&t, "Workspaces")
            .child(list)
            .child(self.render_add(state, cx))
            .children(self.render_notice(Said::Workspaces))
            .children(token.map(|h| {
                handover_box(
                    h,
                    "developer",
                    &t,
                    cx,
                    |this, cx| this.copy_token(cx),
                    |this, cx| this.copy_webhook_secret(cx),
                    |this, cx| this.forget_handover(cx),
                )
            }))
    }

    fn render_installation(
        &self,
        ix: usize,
        i: &DeveloperInstallationDto,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let name = words::workspace_name(i.workspace_name.as_deref()).to_owned();
        let state = words::installation_state(i);
        let (delivery, failed) = delivery_line(i.last_delivery.as_ref(), |s| self.unix_time(s));
        let (id, to) = (i.id, name.clone());
        card(&t)
            .gap(Theme::space(1))
            .id(("developer-installation", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{name}, {state}, version {}, {delivery}",
                i.version
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(div().flex_none().text_color(c.muted).child(state)),
            )
            .child(
                div()
                    .text_color(c.muted)
                    .child(format!("Version {}", i.version))
                    .children(
                        i.pending_version
                            .as_ref()
                            .map(|v| format!(" · {v} waits for its admins")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(if failed { c.danger } else { c.muted })
                            .child(delivery),
                    )
                    .children(words::takes_test_events(i).then(|| {
                        secondary_button(("developer-test", ix), "Send test event", &t)
                            .aria_label(SharedString::from(format!("Send test event to {to}")))
                            .debug_selector(move || format!("developer-test-{ix}"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.send_test(id, to.clone(), cx)
                                }),
                            )
                    })),
            )
    }

    /// Add to a workspace: a workspace you run and Review, or the review itself.
    fn render_add(&self, state: AppState, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if let Some((review, _)) = &self.adding.review {
            return review_card(
                review,
                self.busy,
                "developer",
                &t,
                cx,
                |this, cx| this.approve(cx),
                |this, cx| this.cancel_review(cx),
            )
            .into_any_element();
        }
        // Which workspaces already have it isn't known until the list is.
        if !matches!(self.installations, Remote::Loaded(_)) {
            return div().into_any_element();
        }
        let why_not = match state {
            AppState::SwitchedOff => Some("It can't be added while it's switched off."),
            AppState::Paused => Some("Resume it to add it to a workspace."),
            AppState::Working if self.workspaces.is_empty() => {
                Some("There's no other workspace you run to add it to.")
            }
            AppState::Working => None,
        };
        match why_not {
            Some(why) => helper_text(why, &t).into_any_element(),
            None => div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Add to a workspace"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.workspace_picker.clone()),
                        )
                        .child(
                            primary_button("developer-review", "Review", !self.busy, &t)
                                .debug_selector(|| "developer-review".into())
                                .on_click(cx.listener(|this, _, _, cx| this.review_add(cx))),
                        ),
                )
                .into_any_element(),
        }
    }

    // ---- the log --------------------------------------------------------------------

    fn render_log(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let errors_only = self.log.errors_only;
        let rows: AnyElement = match &self.log.rows {
            Remote::Loading => loading("developer-log-loading", "Loading…", &t),
            Remote::Failed(why) => problem(why.clone(), &t).into_any_element(),
            Remote::Loaded(rows) if rows.is_empty() => helper_text(
                if errors_only {
                    "No errors in the last 3 days."
                } else {
                    "Nothing in the last 3 days. Send a test event to see one."
                },
                &t,
            )
            .into_any_element(),
            Remote::Loaded(rows) => div()
                .id("developer-log")
                .role(Role::List)
                .aria_label("Deliveries, newest first")
                .flex()
                .flex_col()
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(ix, e)| self.render_log_row(ix, e)),
                )
                .into_any_element(),
        };
        let older = self.log.next_before.is_some().then(|| {
            div().flex().child(
                secondary_button(
                    "developer-log-older",
                    if self.log.loading_older {
                        "Loading…"
                    } else {
                        "Show older"
                    },
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
            )
        });
        section(&t, "Deliveries")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        // Segments share their strip's width: give it room for both labels.
                        div().flex_none().w(px(LOG_FILTER_WIDTH)).child(
                            segmented("developer-log-filter", "Show", &t)
                                .child(
                                    segment("developer-log-all", "All", !errors_only, &t).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.show_errors_only(false, cx)
                                        }),
                                    ),
                                )
                                .child(
                                    segment("developer-log-errors", "Errors only", errors_only, &t)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_errors_only(true, cx)
                                        })),
                                ),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        ghost_button("developer-log-refresh", "Refresh", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.load_log(cx))),
                    ),
            )
            .child(rows)
            .children(older)
            .children(self.render_notice(Said::Deliveries))
    }

    fn render_log_row(&self, ix: usize, e: &AppLogEntryDto) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let (line, failed) = words::log_line(e);
        let at = self.local_time(e.at, true);
        let place = words::workspace_name(e.workspace_name.as_deref()).to_owned();
        div()
            .id(("developer-log-row", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{at}, {place}, {line}")))
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .py(px(3.0))
            .when(ix > 0, |d| d.border_t_1().border_color(c.line))
            .child(div().flex_none().w(px(104.0)).text_color(c.muted).child(at))
            .child(
                div()
                    .flex_none()
                    .w(px(112.0))
                    .truncate()
                    .text_color(c.muted)
                    .child(place),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(if failed { c.danger } else { c.text })
                    .child(line),
            )
    }

    // ---- the webhook secret ----------------------------------------------------------

    fn render_secret(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let secret = self
            .handover
            .as_ref()
            .filter(|h| !h.has_token() && h.has_webhook_secret());
        let overlap = self
            .overlap
            .filter(|(app, _)| Some(*app) == self.open)
            .map(|(_, until)| self.local_time(until, false));
        section(&t, "Webhook secret")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        secondary_button("developer-new-secret", "New webhook secret", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.ask_for_new_secret(cx))),
                    )
                    .child(div().flex_1().min_w_0().child(helper_text(
                        "Your bot checks each event with it. The old one keeps working for a \
                         day.",
                        &t,
                    ))),
            )
            .children(self.render_notice(Said::Secret))
            .children(secret.map(|h| {
                handover_box(
                    h,
                    "developer",
                    &t,
                    cx,
                    |this, cx| this.copy_token(cx),
                    |this, cx| this.copy_webhook_secret(cx),
                    |this, cx| this.forget_handover(cx),
                )
            }))
            .children(overlap.map(|until| {
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(div().flex_1().min_w_0().child(helper_text(
                        format!("The old secret works until {until}."),
                        &t,
                    )))
                    .child(
                        secondary_button("developer-end-overlap", "End overlap now", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.end_overlap(cx))),
                    )
            }))
    }

    fn unix_time(&self, unix_seconds: i64) -> String {
        time::OffsetDateTime::from_unix_timestamp(unix_seconds)
            .map(|at| self.local_time(at, false))
            .unwrap_or_default()
    }
}

/// A line saying something is on its way, as a status.
fn loading(id: &'static str, said: &'static str, t: &Theme) -> AnyElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(said)
        .text_color(t.colors.muted)
        .child(said)
        .into_any_element()
}

/// An app's state as a coloured dot and its word.
fn state_badge(state: AppState, t: &Theme) -> Div {
    let c = t.colors;
    let tint = match state {
        AppState::Working => c.success,
        AppState::Paused => c.warning,
        AppState::SwitchedOff => c.danger,
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .text_color(tint)
        .child(div().size(px(7.0)).rounded_full().bg(tint))
        .child(state.label())
}
