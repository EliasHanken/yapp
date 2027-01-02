//! What's going on in the open channel, over its people: who's in voice nearby, what's
//! pinned, and the latest files and links. A section with nothing in it isn't there.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::files_and_links::{Brought, Find};
use yapp_domain::{ChannelId, ChannelMedium};
use yapp_protocol::http::{MessageDto, UserDto};

use super::STACKED;
use crate::icons::{Icon, icon};
use crate::message_list::{now_ms, past_label};
use crate::remote::Remote;
use crate::replies::preview;
use crate::room_row::join_word;
use crate::search::Target;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;

/// How many pinned messages show; the rest are in their own list.
const PINNED: usize = 3;
/// How many files and links show before "Show all".
const FOUND: usize = 5;
/// How many rooms show. The sidebar has them all.
const ROOMS: usize = 3;

/// One message to go to, as listed here.
struct Row {
    id: (&'static str, usize),
    icon: Icon,
    text: String,
    who: String,
    when: String,
    target: Target,
}

/// A link as it's read: where it goes, without the scheme or a lone slash.
fn shown(address: &str) -> &str {
    let bare = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))
        .unwrap_or(address);
    bare.strip_suffix('/').unwrap_or(bare)
}

fn section(id: &'static str, label: &'static str, t: &Theme) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::List)
        .aria_label(label)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_label(label, t))
}

impl Shell {
    /// When something was said, as shortly as is clear.
    fn moment(&self, at: time::OffsetDateTime) -> String {
        let ms = (at.unix_timestamp_nanos() / 1_000_000) as i64;
        past_label(ms, now_ms(), &self.tz)
    }

    /// The other voice rooms here with people in them, each with a way in if it's yours.
    pub(super) fn render_rooms_alive(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let here = self.channel?;
        let home = (self.workspaces.iter()).find(|w| w.channels.iter().any(|c| c.id == here))?;
        let rooms: Vec<(ChannelId, String)> = (home.channels.iter())
            .filter(|c| c.medium == ChannelMedium::Voice && c.id != here)
            .map(|c| (c.id, c.name.clone()))
            .collect();
        let alive: Vec<_> = (rooms.into_iter())
            .filter(|(room, _)| self.goes_on_without_you(*room))
            .collect();
        // The steady look of a Join goes with it, so it comes back as something new.
        let joinable: Vec<_> = (alive.iter().map(|(room, _)| *room))
            .filter(|room| self.joinable(*room))
            .collect();
        (self.details_joins).retain(|room, _| joinable.contains(room));
        if alive.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = (alive.into_iter().take(ROOMS))
            .map(|(room, name)| self.render_room_alive(room, &name, cx))
            .collect();
        Some(
            section("details-rooms", "In voice now", &t)
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_room_alive(
        &mut self,
        room: ChannelId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let people: Vec<UserDto> = (self.client.voice_in(room).iter())
            .filter_map(|seat| self.client.known_user(seat.user_id))
            .collect();
        let count = self.client.voice_in(room).len();
        let join = self
            .joinable(room)
            .then(|| self.render_details_join(room, name, cx));
        div()
            .id(SharedString::from(format!("details-room-{room}")))
            .debug_selector(|| "details-room".into())
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{count} in {name}")))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(self.render_faces(
                &people[..people.len().min(STACKED)],
                self.theme.colors.sidebar,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.colors.soft)
                    .child(format!("{count} in {name}")),
            )
            .children(join)
            .into_any_element()
    }

    fn render_details_join(
        &mut self,
        room: ChannelId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let word = join_word(room, self.client.my_voice_channel());
        let steady = self.details_joins.entry(room).or_default().clone();
        steady
            .watch(
                secondary_button(SharedString::from(format!("details-join-{room}")), word, &t)
                    .debug_selector(|| "details-join".to_owned())
                    .aria_label(SharedString::from(match word {
                        "Switch" => format!("Switch to {name}"),
                        _ => format!("Join {name}"),
                    }))
                    .flex_none()
                    .px(Theme::space(2))
                    .py(px(0.0))
                    .text_size(px(t.size.small)),
            )
            // It turns up by itself: a press before it could be seen was for what was there.
            .on_click(cx.listener(move |this, click, _, cx| {
                cx.stop_propagation();
                if steady.meant(click) {
                    this.join_voice(room, cx);
                }
            }))
            .into_any_element()
    }

    /// The newest pinned messages, and the way to the rest.
    pub(super) fn render_pinned(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let pinned: Vec<MessageDto> = match &self.going_on.pinned {
            Remote::Loading => return None,
            Remote::Failed(why) => {
                let why = problem(why.clone(), &t);
                let failed = section("details-pinned", "Pinned", &t).child(why);
                return Some(failed.into_any_element());
            }
            Remote::Loaded(pinned) => (pinned.iter())
                .filter(|m| !self.client.is_blocked(m.author.id))
                .cloned()
                .collect(),
        };
        if pinned.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = (pinned.iter().take(PINNED).enumerate())
            .filter_map(|(ix, m)| {
                let row = Row {
                    id: ("details-pin", ix),
                    icon: Icon::Pin,
                    text: preview(&m.body, &m.attachments, m.gif.is_some()),
                    who: m.author.display_name.clone(),
                    when: self.moment(m.created_at),
                    target: Target::of_server(m)?,
                };
                Some(self.render_found_row(row, cx))
            })
            .collect();
        let more = (pinned.len() > PINNED).then(|| {
            let all = format!("All {} pinned", pinned.len());
            ghost_button("details-all-pinned", all, &t)
                .on_click(cx.listener(|this, _, window, cx| this.open_pins(window, cx)))
        });
        let list = section("details-pinned", "Pinned", &t).children(rows);
        Some(list.children(more).into_any_element())
    }

    /// The latest files and links.
    pub(super) fn render_found(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        // Pinned says it when the server doesn't answer: once is enough.
        let found: Vec<Find> = (self.going_on.found.loaded()?.iter())
            .filter(|find| !self.client.is_blocked(find.author.id))
            .cloned()
            .collect();
        if found.is_empty() {
            return None;
        }
        let shows = match self.going_on.all {
            true => found.len(),
            false => FOUND,
        };
        let rows: Vec<AnyElement> = (found.iter().take(shows).enumerate())
            .map(|(ix, find)| {
                let (icon, text) = match &find.what {
                    Brought::File(name) => (Icon::File, name.clone()),
                    Brought::Link(to) => (Icon::Link, shown(&to.address).to_owned()),
                };
                let row = Row {
                    id: ("details-find", ix),
                    icon,
                    text,
                    who: find.author.display_name.clone(),
                    when: self.moment(find.at),
                    target: Target::Remote {
                        message: find.message,
                        seq: find.seq,
                    },
                };
                self.render_found_row(row, cx)
            })
            .collect();
        let more = (found.len() > FOUND).then(|| {
            let says = match self.going_on.all {
                true => "Show fewer".to_owned(),
                false => format!("Show all {}", found.len()),
            };
            ghost_button("details-all-found", says, &t).on_click(cx.listener(|this, _, _, cx| {
                this.going_on.all = !this.going_on.all;
                cx.notify();
            }))
        });
        let list = section("details-found", "Files and links", &t).children(rows);
        Some(list.children(more).into_any_element())
    }

    /// Goes to the message, where the file can be saved and the link pressed as always.
    fn render_found_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Row {
            text,
            who,
            when,
            target,
            ..
        } = row;
        div()
            .id(row.id)
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{text}, from {who}, {when}. Show the message"
            )))
            .map(reachable)
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .py(px(2.0))
            .px(Theme::space(1))
            .mx(-Theme::space(1))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(c.soft)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover).text_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(channel) = this.channel {
                    this.show_target(channel, target, window, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .pt(px(2.0))
                    .child(icon(row.icon, 14.0, c.muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(text))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(format!("{who}, {when}")),
                    ),
            )
            .into_any_element()
    }

    /// In the panel's title, where nothing else moves for it: something new came.
    pub(super) fn render_newer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        self.going_on.newer.then(|| {
            ghost_button("details-newer", "Show new", &t)
                .aria_label("Show new files and links")
                .font_weight(FontWeight::NORMAL)
                .on_click(cx.listener(|this, _, window, cx| {
                    // The button goes with the press; the keys stay in the panel's place.
                    window.focus(&this.focus, cx);
                    this.look_again(cx);
                    cx.notify();
                }))
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn a_link_is_read_without_its_scheme() {
        assert_eq!(
            shown("https://print.example/prices"),
            "print.example/prices"
        );
        assert_eq!(shown("http://print.example/"), "print.example");
    }
}
