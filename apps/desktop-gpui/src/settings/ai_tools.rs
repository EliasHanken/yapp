//! The AI tools pages (`mcp.v1`, ADR-0020, docs/plans/2026-12-20-connect.md part 3):
//!
//! - **Settings › You › AI tools** ([`mine::AiToolsPage`]): make a personal AI token for
//!   a workspace that allows it, with your password (and two-step code); copy it, or a
//!   config block for your AI tool, from the box that shows it once; see your tokens and
//!   when each was last used; revoke one, or all.
//! - **Settings › This workspace › AI tools** ([`workspace::WorkspaceAiToolsPage`]), for
//!   owners and admins: the switch that lets members' AI tools read the workspace, the
//!   members' tokens (never a token itself, never what anyone asked), and Revoke.
//!
//! Both show only on a server that has them; the server checks every step again.

use gpui::{
    Div, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_protocol::ai_tokens::{AiScope, AiTokenDto};

use crate::theme::Theme;

pub(super) mod mine;
mod mine_view;
#[cfg(test)]
mod tests;
pub(super) mod workspace;

/// What a token reads, in a line: "Channels and messages, public channels only".
pub fn what_it_reads(token: &AiTokenDto) -> String {
    let mut parts = vec!["Channels"];
    if token.scopes.contains(&AiScope::MessagesRead) {
        parts.push("messages");
    }
    if token.scopes.contains(&AiScope::MembersRead) {
        parts.push("members");
    }
    let what = match parts.as_slice() {
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        [] => String::new(),
    };
    let reach = match token.private_channels {
        true => "public channels and your private ones",
        false => "public channels only",
    };
    format!("{what}, {reach}")
}

/// `at` as a date and time in `tz` ("21 Dec, 14:05").
pub fn when(tz: &TimeZone, at: OffsetDateTime) -> String {
    jiff::Timestamp::from_second(at.unix_timestamp())
        .map(|ts| {
            ts.to_zoned(tz.clone())
                .strftime("%-d %b, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// `at` as a date in `tz` ("20 Jan 2027").
pub fn day(tz: &TimeZone, at: OffsetDateTime) -> String {
    jiff::Timestamp::from_second(at.unix_timestamp())
        .map(|ts| ts.to_zoned(tz.clone()).strftime("%-d %b %Y").to_string())
        .unwrap_or_default()
}

/// When a token was last used, or "Never".
pub fn last_used(tz: &TimeZone, token: &AiTokenDto) -> String {
    token
        .last_used_at
        .map_or_else(|| "Never".to_owned(), |at| when(tz, at))
}

/// A framed block for one thing: a token, or the box that hands one over.
fn card(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .p(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
}

/// What a page shows while it fetches: `said`, announced as a status.
fn loading(id: &'static str, said: &'static str, t: &Theme) -> gpui::AnyElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(said)
        .text_color(t.colors.muted)
        .child(said)
        .into_any_element()
}

/// The outcome of the last action, said aloud as it changes: a confirmation as a status,
/// a failure as an alert.
pub(crate) fn notice_line(
    id: &'static str,
    notice: Option<Result<String, String>>,
    t: &Theme,
) -> Option<Stateful<Div>> {
    let c = t.colors;
    notice.map(|n| match n {
        Ok(said) => div()
            .id(id)
            .role(Role::Status)
            .aria_label(SharedString::from(said.clone()))
            .text_color(c.muted)
            .child(said),
        Err(why) => div()
            .id(id)
            .role(Role::Alert)
            .aria_label(SharedString::from(why.clone()))
            .text_color(c.danger)
            .font_weight(FontWeight::MEDIUM)
            .child(why),
    })
}
