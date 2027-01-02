//! How it looks: a row for each bot, agent and webhook with its End, and End all under them.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_protocol::keys::{BotKeyDto, WebhookKeyDto};

use super::super::ai_tools::{day, notice_line};
use super::super::{helper_text, section};
use super::{NAME, StillSignIn, Which};
use crate::confirm::asks;
use crate::form;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::pill;
use crate::ui::waiting::loading;

const INTRO: &str = "You made what they sign in or post with. When you change your password, bots \
    and webhooks go on, and agents need linking again. End any you don't know or need.";
const NONE: &str = "Nothing: no bot, agent or webhook works with something you made.";
const UNLINKS: &str = "Ending it unlinks its computer.";
/// A workspace you aren't in.
const LEFT: &str = "a workspace you're not in";

/// A row's words.
struct Row {
    which: Which,
    name: String,
    place: String,
    /// What it is.
    kind: &'static str,
    line: String,
    /// What else goes with it.
    note: Option<&'static str>,
}

/// "used today", "used 22 Dec 2026", or `never`.
fn when(did: &str, at: Option<OffsetDateTime>, never: &str, tz: &TimeZone) -> String {
    match at.map(|at| day(tz, at)) {
        None => never.to_owned(),
        Some(on) if on == day(tz, OffsetDateTime::now_utc()) => format!("{did} today"),
        Some(on) => format!("{did} {on}"),
    }
}

fn bot_row(bot: &BotKeyDto, tz: &TimeZone) -> Row {
    let place = bot.workspace.as_deref().unwrap_or(LEFT);
    let since = day(tz, bot.made_at);
    let heard = when("last heard", bot.heard_at, "not heard yet", tz);
    let on = (bot.computer.as_ref()).map_or(String::new(), |c| format!(" · on {c}"));
    Row {
        which: Which::Bot(bot.installation_id),
        name: bot.name.clone(),
        place: place.to_owned(),
        kind: if bot.agent { "Agent" } else { "Bot" },
        line: format!("In {place}{on} · since {since} · {heard}"),
        note: (bot.agent || bot.computer.is_some()).then_some(UNLINKS),
    }
}

fn webhook_row(hook: &WebhookKeyDto, tz: &TimeZone) -> Row {
    let place = hook.workspace.as_deref().unwrap_or(LEFT);
    let posts = match &hook.channel {
        Some(channel) => format!("Posts in #{channel}, {place}"),
        None => format!("Posts in {place}"),
    };
    let since = day(tz, hook.made_at);
    let used = when("last used", hook.last_used_at, "not used yet", tz);
    Row {
        which: Which::Webhook(hook.webhook_id),
        name: hook.name.clone(),
        place: place.to_owned(),
        kind: "Webhook",
        line: format!("{posts} · since {since} · {used}"),
        note: None,
    }
}

impl Render for StillSignIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let body = match &self.list {
            Remote::Loading => {
                let loading = loading("Loading…", &t);
                vec![loading.into_any_element()]
            }
            Remote::Failed(why) => vec![
                load_failed(
                    why.clone(),
                    retry_button("still-retry", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    &t,
                )
                .into_any_element(),
            ],
            Remote::Loaded(list) => {
                let bots = list.bots.iter().map(|b| bot_row(b, &self.tz));
                let hooks = list.webhooks.iter().map(|w| webhook_row(w, &self.tz));
                let rows: Vec<_> = (bots.chain(hooks).enumerate())
                    .map(|(ix, row)| in_view(("still", ix), self.row(ix, row, cx)))
                    .map(IntoElement::into_any_element)
                    .collect();
                let several = rows.len() > 1;
                match rows.is_empty() {
                    true => vec![helper_text(NONE, &t).into_any_element()],
                    false => [div()
                        .id("still-list")
                        .role(Role::List)
                        .aria_label("What can still sign in")
                        .flex()
                        .flex_col()
                        .gap(Theme::space(3))
                        .children(form::with_dividers(rows, &t))
                        .into_any_element()]
                    .into_iter()
                    .chain(several.then(|| self.end_all(cx)))
                    .collect(),
                }
            }
        };
        // One reason is enough: an End that failed says it already.
        let stale = self.stale.clone().filter(|_| !self.failure_shows());
        section(&t, NAME)
            .child(div().text_color(t.colors.muted).child(INTRO))
            .children(body)
            .children(notice_line("still-notice", self.notice.clone().map(Ok), &t))
            .children(notice_line("still-stale", stale.map(Err), &t))
    }
}

impl StillSignIn {
    fn row(&self, ix: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let quiet = |line: String| {
            div()
                .text_size(px(t.size.caption))
                .text_color(t.colors.muted)
                .child(line)
        };
        let Row {
            which,
            name,
            place,
            kind,
            line,
            note,
        } = row;
        let said = match note {
            Some(note) => format!("{name}, {kind}. {line}. {note}"),
            None => format!("{name}, {kind}. {line}"),
        };
        let end = SharedString::from(format!("End {name} in {place}"));
        let ends = name.clone();
        div()
            .id(("still-row", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(said))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .child(pill::tag(kind, &t)),
                    )
                    .child(quiet(line))
                    .children(note.map(|note| quiet(note.to_owned())))
                    .children(self.why_not(which)),
            )
            .child(
                button::ghost_button(("still-end", ix), "End", &t)
                    .debug_selector(move || format!("still-end-{ix}"))
                    .aria_label(end)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let ask = match (which, note) {
                            (Which::Webhook(_), _) => asks::end_webhook_key(&ends, &place),
                            (_, Some(_)) => asks::end_linked_key(&ends, &place),
                            _ => asks::end_bot_key(&ends, &place),
                        };
                        this.ask_to_end(which, ask, format!("{ends} is ended."), cx)
                    })),
            )
            .into_any_element()
    }

    /// Why `which` couldn't be ended, beside its End, which has the keys again.
    fn why_not(&self, which: Which) -> Option<AnyElement> {
        let (_, why) = self.failed.as_ref().filter(|(tried, _)| *tried == which)?;
        notice_line("still-failed", Some(Err(why.clone())), &self.theme)
    }

    fn end_all(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = self.busy.unwrap_or("End all");
        let button = button::secondary_button("still-end-all", label, &self.theme)
            .debug_selector(|| "still-end-all".into())
            .on_click(cx.listener(|this, _, _, cx| this.ask_to_end_all(cx)));
        let part = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(button)
            .children(self.why_not(Which::All));
        in_view("still-all", part).into_any_element()
    }
}
