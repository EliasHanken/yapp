//! Privacy: who can message you (DM safety, for your account on every device; only on a
//! server with message requests; with friends, a fourth choice, friends only) and who
//! can send you friend requests (`friend_requests`) and, where calls can go direct, whom
//! yours may connect to (`direct_calls`), each with a live preview of what
//! happens to whom; which games know you (`game_programs`); and on this device (beta slice 8) whether crash reports are sent,
//! the reports waiting and exactly what they hold, with Send and Delete. The switch is the same
//! setting as the after-crash sheet's "Always send crash reports": on is "always", off
//! is "never" (and the sheet stops asking). Development builds also get "Crash now
//! (dev)" to try it out.

use std::time::SystemTime;

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::crash_reports::Delivery;
use yapp_crash::store::{Consent, Pending, Store};
use yapp_domain::{DirectConnections, DmFrom, FriendRequestsFrom};

use super::check::Check;
use super::find::available;
use super::game_programs::Knows;
use super::{SettingsPanel, SettingsTab, helper_text, preview_frame, section};
use crate::crash_sheet::{WHATS_IN_A_REPORT, sent_text};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;

/// What each "Who can message me" choice is called, what it means, its icon, and its
/// element id. With `friends` (a server with them), each says what friends get: they
/// always come in, so the two closed choices differ only in what someone new is told.
pub(crate) fn dm_from_text(
    from: DmFrom,
    friends: bool,
) -> (&'static str, &'static str, Icon, &'static str) {
    match (from, friends) {
        (DmFrom::Workspaces, false) => (
            "Anyone in my workspaces",
            "Everyone who shares a workspace with you can start a conversation.",
            Icon::Members,
            "dm-from-workspaces",
        ),
        (DmFrom::Workspaces, true) => (
            "Anyone in my workspaces",
            "Everyone who shares a workspace with you, and your friends, can start a \
             conversation.",
            Icon::Members,
            "dm-from-workspaces",
        ),
        (DmFrom::Requests, false) => (
            "Ask me first",
            "People you don't already talk to send a request; you choose to accept it.",
            Icon::Message,
            "dm-from-requests",
        ),
        (DmFrom::Requests, true) => (
            "Ask me first",
            "Friends and people you talk to come straight in; anyone else in your \
             workspaces asks first.",
            Icon::Message,
            "dm-from-requests",
        ),
        (DmFrom::Existing, false) => (
            "Only people I already talk to",
            "Nobody new can start a conversation with you.",
            Icon::PrivateChannel,
            "dm-from-existing",
        ),
        (DmFrom::Existing, true) => (
            "Only people I already talk to",
            "Friends come in too. Anyone new is told you only take messages from people \
             you already talk to.",
            Icon::PrivateChannel,
            "dm-from-existing",
        ),
        (DmFrom::Friends, _) => (
            "Only friends and people I already talk to",
            "Anyone new is told you take messages from friends, so they know a friend \
             request is the way in.",
            Icon::AddFriend,
            "dm-from-friends",
        ),
        // A newer server's choice: none of these is picked, and it isn't sent back.
        (DmFrom::Unknown, _) => (
            "Set by a newer version",
            "Your choice was made in a newer version of YAPP.",
            Icon::Info,
            "dm-from-unknown",
        ),
    }
}

/// Coming in at once.
const COMES_IN: &str = "Comes straight in";

/// The preview under "Who can message me": what happens, under `from`, to a friend
/// (with `friends`), to someone you already talk to, and to someone new in your
/// workspaces, who under a closed choice reads the server's own sentence about `me`.
/// Nothing for a newer version's choice.
pub(crate) fn dm_from_preview(
    from: DmFrom,
    friends: bool,
    me: &str,
) -> Vec<(&'static str, String)> {
    let someone_new = match from {
        DmFrom::Workspaces => COMES_IN.to_owned(),
        DmFrom::Requests => "Waits in your Requests until you accept".to_owned(),
        DmFrom::Existing => {
            format!("Told “{me} only takes messages from people they already talk to”")
        }
        DmFrom::Friends => {
            format!("Told “{me} only takes messages from friends and people they already talk to”")
        }
        DmFrom::Unknown => return Vec::new(),
    };
    let mut rows = Vec::new();
    if friends {
        rows.push(("A friend", COMES_IN.to_owned()));
    }
    rows.push(("Someone you already talk to", COMES_IN.to_owned()));
    rows.push(("Someone new in your workspaces", someone_new));
    rows
}

/// A live preview of who gets what under a choice: each `(who, what)` on its line, and
/// a quieter `note` under them. `label` names it for a screen reader.
pub(super) fn preview_rows(
    id: &'static str,
    label: &'static str,
    rows: impl IntoIterator<Item = (&'static str, String)>,
    note: Option<&'static str>,
    t: &Theme,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    let lines = rows.into_iter().map(|(who, what)| {
        div()
            .id(SharedString::from(format!("{id}-{who}")))
            .role(Role::Label)
            .aria_value(SharedString::from(format!("{who}: {what}")))
            .flex()
            .flex_wrap()
            .items_start()
            .gap_x(Theme::space(3))
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex_none()
                    .w(px(210.0))
                    .text_color(c.muted)
                    .child(who),
            )
            .child(
                div()
                    .debug_selector(|| "preview-what".to_owned())
                    .flex_1()
                    // With less room than this beside who it's about, it goes under that.
                    .min_w(px(140.0))
                    .text_color(c.text)
                    .child(what),
            )
    });
    preview_frame(id, label, t)
        .p(Theme::space(3))
        .gap(Theme::space(2))
        .children(lines)
        .children(note.map(|note| helper_text(note, t)))
}

/// Whether the switch shows on: only once the person chose "always".
pub(crate) fn switch_on(consent: Consent) -> bool {
    consent == Consent::Always
}

/// What the switch's line says, for the choice made so far: untouched, off still asks.
pub(crate) fn switch_detail(consent: Consent) -> &'static str {
    match consent {
        Consent::Always => "On: sent without asking.",
        Consent::Ask => "Off: you're asked after a crash, and nothing is sent unless you say so.",
        Consent::Never => "Off: none are kept or sent.",
    }
}

/// The choice the switch makes.
pub(crate) fn after_switch(on: bool) -> Consent {
    if on { Consent::Always } else { Consent::Never }
}

/// The page's view of the device's crash reports.
#[derive(Default)]
pub(super) struct PrivacyPage {
    store: Option<Store>,
    consent: Consent,
    waiting: Vec<Pending>,
    showing: bool,
    /// What the last action came to.
    result: Option<String>,
    /// Who can message you; `None` on a server without message requests.
    pub(super) dm_from: Option<Remote<DmFrom>>,
    /// Why the last choice didn't save.
    pub(super) dm_from_error: Option<String>,
    /// Who can message you as the server last confirmed it (loaded, or saved), what a
    /// choice that fails goes back to: not the one shown before it, which may itself
    /// still be on its way.
    pub(super) dm_from_saved: Option<DmFrom>,
    /// Who can send you friend requests; `None` on a server without friends (which is
    /// also when "Who can message me" doesn't offer friends only).
    pub(super) requests_from: Option<Remote<FriendRequestsFrom>>,
    /// Why the last choice didn't save.
    pub(super) requests_from_error: Option<String>,
    /// [`Self::dm_from_saved`] for who can send you friend requests.
    pub(super) requests_from_saved: Option<FriendRequestsFrom>,
    /// Who your calls may connect to directly; `None` where they can't.
    pub(super) direct: Option<Remote<DirectConnections>>,
    /// Why the last choice didn't save.
    pub(super) direct_error: Option<String>,
    /// [`Self::dm_from_saved`] for who your calls may connect to.
    pub(super) direct_saved: Option<DirectConnections>,
    /// Whether people may talk aside to you (`aside.rs`); `None` where they can't.
    pub(super) aside: Option<Remote<bool>>,
    /// Why the last change didn't save.
    pub(super) aside_error: Option<String>,
    /// [`Self::dm_from_saved`] for talking aside.
    pub(super) aside_saved: Option<bool>,
    /// What knows you by a number (`game_programs.rs`); `None` where games have no program.
    pub(super) games: Option<Remote<Vec<Knows>>>,
    /// What came of the last "Forget me here".
    pub(super) games_said: Option<Result<String, String>>,
}

impl PrivacyPage {
    pub(super) fn new() -> PrivacyPage {
        let mut page = PrivacyPage {
            store: crate::crash::store(),
            ..PrivacyPage::default()
        };
        page.reload();
        page
    }

    /// Read the choice and the waiting reports again (small files on this device).
    pub(super) fn reload(&mut self) {
        if let Some(store) = &self.store {
            self.consent = store.consent();
            self.waiting = store.pending(SystemTime::now());
        }
        if self.waiting.is_empty() {
            self.showing = false;
        }
    }
}

impl SettingsPanel {
    /// Connected: what the server offers is known now, so a card left out for want of
    /// it (Settings opened before the first connection) or that failed to load, loads.
    pub(crate) fn connected(&mut self, cx: &mut Context<Self>) {
        fn settled<T>(card: &Option<Remote<T>>) -> bool {
            matches!(card, Some(Remote::Loading | Remote::Loaded(_)))
        }
        if !settled(&self.privacy.dm_from) {
            self.load_dm_from(cx);
        }
        if !settled(&self.privacy.requests_from) {
            self.load_requests_from(cx);
        }
        if !settled(&self.privacy.direct) {
            self.load_direct_calls(cx);
        }
        if !settled(&self.privacy.aside) {
            self.load_aside(cx);
        }
        if !settled(&self.privacy.games) {
            self.load_games_that_know(cx);
        }
        cx.notify();
    }

    /// Fetch who can message you, if the server has message requests.
    pub(super) fn load_dm_from(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_dm_requests() {
            self.privacy.dm_from = None;
            return;
        }
        self.privacy.dm_from = Some(Remote::Loading);
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.dm_from().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let from = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.privacy.dm_from_saved = from.loaded().copied();
                this.privacy.dm_from = Some(from);
                cx.notify();
            });
        }));
    }

    /// Pick `from`: shown at once, saved to the server, and if that fails put back to
    /// what the server last confirmed (choices made quickly can overlap).
    pub(super) fn choose_dm_from(&mut self, from: DmFrom, cx: &mut Context<Self>) {
        let Some(Remote::Loaded(before)) = self.privacy.dm_from else {
            return;
        };
        if before == from {
            return;
        }
        self.privacy.dm_from_saved.get_or_insert(before);
        self.privacy.dm_from = Some(Remote::Loaded(from));
        self.privacy.dm_from_error = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.set_dm_from(from).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match done {
                    Ok(Ok(())) => {
                        this.privacy.dm_from_saved = Some(from);
                        return;
                    }
                    Ok(Err(e)) => errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                // Unless another choice came since (its own answer settles it), go back.
                if matches!(this.privacy.dm_from, Some(Remote::Loaded(now)) if now == from)
                    && let Some(saved) = this.privacy.dm_from_saved
                {
                    this.privacy.dm_from = Some(Remote::Loaded(saved));
                }
                this.privacy.dm_from_error = Some(format!("Couldn't save that: {why}"));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The "Who can message me" card, on a server with message requests.
    fn render_dm_from(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        const NAME: &str = "Who can message me";
        if !available(&self.client, SettingsTab::Privacy, NAME) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let card = section(&t, NAME);
        let card = match self.privacy.dm_from.as_ref()? {
            Remote::Loading => card.child(div().text_color(c.muted).child("Loading…")),
            Remote::Failed(why) => card.child(load_failed(
                why.clone(),
                retry_button("dm-from-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.load_dm_from(cx))),
                &t,
            )),
            Remote::Loaded(current) => {
                let current = *current;
                // Friends only is offered on a server with friends; chosen there and
                // seen from one without, it shows as picked.
                let friends = self.privacy.requests_from.is_some();
                let offered = DmFrom::ALL
                    .into_iter()
                    .filter(move |f| friends || *f != DmFrom::Friends || *f == current);
                let options = offered.map(|from| {
                    let (title, hint, glyph, id) = dm_from_text(from, friends);
                    form::choice_card(id, glyph, title, hint.into(), from == current, &t)
                        .debug_selector(move || id.to_owned())
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_dm_from(from, cx)))
                });
                card.child(
                    div()
                        .id("dm-from")
                        .role(Role::RadioGroup)
                        .aria_label("Who can message me")
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(options),
                )
                .when(current == DmFrom::Unknown, |d| {
                    d.child(helper_text(dm_from_text(DmFrom::Unknown, friends).1, &t))
                })
                .map(|d| {
                    let me = crate::blocking::shown_name(&self.client.user()).to_owned();
                    let preview = dm_from_preview(current, friends, &me);
                    match preview.is_empty() {
                        true => d,
                        false => d.child(preview_rows(
                            "dm-from-preview",
                            "Preview: who can message you",
                            preview,
                            None,
                            &t,
                        )),
                    }
                })
                .child(helper_text(
                    "For your account, on every device. Conversations you already have stay \
                     as they are.",
                    &t,
                ))
            }
        };
        Some(
            card.children(
                self.privacy
                    .dm_from_error
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
            .into_any_element(),
        )
    }

    fn switch_crash_reports(&mut self, on: bool, cx: &mut Context<Self>) {
        let page = &mut self.privacy;
        if let Some(store) = &page.store {
            page.result = store
                .set_consent(after_switch(on))
                .err()
                .map(|e| format!("Couldn't save that: {e}"));
        }
        page.reload();
        cx.notify();
    }

    fn delete_crash_reports(&mut self, cx: &mut Context<Self>) {
        let page = &mut self.privacy;
        if let Some(store) = &page.store {
            for report in &page.waiting {
                store.remove(report);
            }
        }
        page.result = Some("Deleted.".into());
        page.reload();
        cx.notify();
    }

    fn send_crash_reports(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.privacy.store.clone() else {
            return;
        };
        let (client, reports) = (self.client.clone(), self.privacy.waiting.clone());
        let job = self.rt.spawn(async move {
            let mut sent = 0;
            for report in &reports {
                if client.send_crash_report(&store, report).await == Delivery::Sent {
                    sent += 1;
                }
            }
            sent
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sent = job.await.unwrap_or(0);
            let _ = this.update(cx, |this, cx| {
                this.privacy.result = Some(if sent > 0 {
                    "Sent. Thank you.".into()
                } else {
                    "Couldn't send them now. They'll wait.".into()
                });
                this.privacy.reload();
                cx.notify();
            });
        }));
    }

    pub(super) fn render_privacy(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let page = &self.privacy;
        let takes = self.client.server_takes_crash_reports();
        let switch = self.check_row(
            Check {
                id: "privacy-crash-reports",
                label: "Send crash reports",
                detail: switch_detail(page.consent),
                checked: switch_on(page.consent),
                enabled: page.store.is_some(),
            },
            |this, on, cx| this.switch_crash_reports(on, cx),
            cx,
        );
        let waiting = page.waiting.len();
        let see = if page.showing {
            "Hide what's sent"
        } else {
            "See what's sent"
        };
        let where_to = if takes {
            "Reports go only to the server you're signed in to, never to anyone else."
        } else {
            "This server doesn't take crash reports, so they stay on this device for 30 days."
        };
        let reports = section(&t, "Crash reports")
            .child(switch)
            .child(helper_text(format!("{WHATS_IN_A_REPORT} {where_to}"), &t))
            .when(waiting > 0, |d| {
                let label = if waiting == 1 {
                    "1 report waiting".to_owned()
                } else {
                    format!("{waiting} reports waiting")
                };
                d.child(div().h(px(1.0)).bg(c.line)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(div().flex_1().min_w_0().child(label))
                        .child(button::secondary_button("privacy-see", see, &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.privacy.showing = !this.privacy.showing;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button::answering_button("privacy-send", "Send", takes, false, &t)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.send_crash_reports(cx)),
                                ),
                        )
                        .child(
                            button::danger_button("privacy-delete", "Delete", &t).on_click(
                                cx.listener(|this, _, _, cx| this.delete_crash_reports(cx)),
                            ),
                        ),
                )
            })
            .when(page.showing, |d| {
                d.child(
                    div()
                        .id("privacy-sent-text")
                        .role(Role::Document)
                        .aria_label("What's sent")
                        .max_h(px(320.0))
                        .p(Theme::space(3))
                        .rounded(px(t.radius.sm))
                        .bg(c.hover)
                        .font_family("monospace")
                        .text_size(px(t.size.caption))
                        .child(sent_text(&page.waiting))
                        .scrolls(&t),
                )
            })
            .when_some(page.result.clone(), |d, result| {
                d.child(
                    div()
                        .id("privacy-result")
                        .role(Role::Status)
                        .aria_label(SharedString::from(result.clone()))
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(result),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(self.render_dm_from(cx))
            .children(self.render_requests_from(cx))
            .children(self.render_direct_calls(cx))
            .children(self.render_aside_card(cx))
            .children(self.render_games_that_know(cx))
            .child(reports)
            .map(|d| dev_crash_now(d, &t))
    }
}

/// "Crash now (dev)": only in development builds, never in a release.
#[cfg(debug_assertions)]
fn dev_crash_now(d: gpui::Div, t: &Theme) -> gpui::Div {
    d.child(
        section(t, "Crash now (dev)").child(
            div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    button::danger_button("privacy-dev-panic", "Panic", t)
                        .on_click(|_, _, _| crate::crash::dev::panic_now()),
                )
                .child(
                    button::danger_button("privacy-dev-native", "Native fault", t)
                        .on_click(|_, _, _| crate::crash::dev::native_fault_now()),
                ),
        ),
    )
}

#[cfg(not(debug_assertions))]
fn dev_crash_now(d: gpui::Div, _t: &Theme) -> gpui::Div {
    d
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::tests::panel;
    use super::*;
    use crate::a11y_tree;
    use crate::crash_offer::testing::a_report;
    use crate::form::testing::{press, run_jobs_until};

    #[gpui::test]
    fn send_on_a_server_that_takes_no_reports_isnt_disabled_and_says_they_wait(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Privacy);
        assert!(!client.server_takes_crash_reports());
        view.update(cx, |p, cx| {
            p.privacy.store = Some(Store::at("/nowhere"));
            p.privacy.waiting = vec![a_report()];
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!a11y_tree::tree(cx).labelled("Send").disabled);
        press(cx, "privacy-send");
        let why = "Couldn't send them now. They'll wait.";
        assert!(run_jobs_until(&rt, cx, |cx| {
            a11y_tree::tree(cx).has("Status", why)
        }));
    }
}
