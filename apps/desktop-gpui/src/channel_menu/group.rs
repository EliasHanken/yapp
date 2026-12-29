//! The menu for a group conversation: right-click it in the sidebar, or press the Menu key
//! or ⇧F10 on its row. It's the channel menu with the rows a group can have: Mark as read,
//! and Mute with its times. A conversation with one other person has their menu instead
//! (`crate::person_menu`).

use gpui::{
    Context, Div, InteractiveElement as _, MouseButton, ParentElement as _, Stateful, Styled as _,
};
use time::PrimitiveDateTime;
use yapp_client_core::cache::DirectView;
use yapp_domain::ChannelId;

use super::opening::{ChannelMenuTarget, Place, shown_end};
use super::{ChannelAction, MuteFor, WIDTH, keep_row, mark_read_row, mute_for_row, unmute_row};
use crate::icons::Icon;
use crate::people::conversation_name;
use crate::shell::Shell;
use crate::ui::menu::{Menu, MenuItem, ShowMenu};

/// What the menu needs to know about the group.
#[derive(Debug, Clone)]
pub(super) struct GroupFacts {
    pub name: String,
    /// Opened from its face in the rail: whether that keeps its spot.
    pub kept: Option<bool>,
    pub unread: u32,
    pub muted: bool,
    /// When the mute ends by itself, as you'd read it ("today 17:00").
    pub muted_until: Option<String>,
    /// The server mutes for a while (`mute.timed.v1`).
    pub timed_mute: bool,
}

/// The menu for the group `f`; `now` is the wall clock, for when a mute for a while would
/// end.
pub(super) fn group_menu(f: &GroupFacts, now: PrimitiveDateTime) -> Menu<ChannelAction> {
    let menu = Menu::new("group-menu", f.name.clone()).width(WIDTH);
    let menu = match f.kept {
        None => menu,
        Some(kept) => menu.item(keep_row(!kept)).separator(),
    };
    let menu = match f.unread {
        0 => menu,
        _ => menu.item(mark_read_row()).separator(),
    };
    menu.item(match f.muted {
        true => unmute_row(f.muted_until.as_deref()),
        false => mute_row(f, now),
    })
}

/// Mute: with a submenu of how long where the server mutes for a while, or at once.
fn mute_row(f: &GroupFacts, now: PrimitiveDateTime) -> MenuItem<ChannelAction> {
    let row = |label: &'static str| MenuItem::new(ChannelAction::Mute, label).icon(Icon::BellOff);
    if !f.timed_mute {
        return row("Mute");
    }
    let times = Menu::new("mute-for", format!("Mute {}", f.name)).width(WIDTH);
    let times = MuteFor::ALL.into_iter().fold(times, |menu, how_long| {
        menu.item(mute_for_row(how_long, now))
    });
    row("Mute…").submenu(times)
}

impl Shell {
    /// The conversation `id`, if it's a group's: any but one with a single other person.
    pub(super) fn group(&self, id: ChannelId) -> Option<&DirectView> {
        let direct = self.directs.iter().find(|d| d.id == id)?;
        (direct.others.len() != 1).then_some(direct)
    }

    /// `row`, `channel`'s in the sidebar or its face in the rail (`place`), with its menu if
    /// that's a group.
    pub(crate) fn with_group_menu(
        &self,
        row: Stateful<Div>,
        channel: ChannelId,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(group) = self.group(channel) else {
            return row;
        };
        let open = self.channel_menu.target() == Some(&ChannelMenuTarget { channel, place });
        let menu = open.then(|| {
            let facts = GroupFacts {
                name: conversation_name(&group.others),
                kept: (place == Place::Rail).then(|| self.keeps_face(channel)),
                unread: group.unread,
                muted: group.muted,
                muted_until: group.muted_until.map(shown_end),
                timed_mute: self.client.server_has_timed_mute(),
            };
            let menu = group_menu(&facts, crate::local_time::now());
            let menu = match place {
                Place::Rail => menu.headed(self.theme.colors.muted),
                _ => menu,
            };
            self.channel_menu.render(
                menu,
                |this: &mut Self| &mut this.channel_menu,
                |this, event, window, cx| this.channel_menu_chose(event, window, cx),
                &self.theme,
                cx,
            )
        });
        row.relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.channel_right_clicked(channel, place, press, window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.channel_keyed(channel, place, window, cx)
            }))
            .children(menu.flatten())
    }

    /// Do what was chosen in the group `id`'s menu.
    pub(super) fn do_with_group(
        &mut self,
        id: ChannelId,
        action: ChannelAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            ChannelAction::KeepHere(keep) => self.keep_face(id, keep, cx),
            ChannelAction::MarkRead => self.mark_channel_read(id, cx),
            // Only where the server mutes on and off: otherwise Mute has a submenu.
            ChannelAction::Mute => self.mute_channel(id, MuteFor::Unmuted, cx),
            ChannelAction::MuteFor(how_long) => self.mute_channel(id, how_long, cx),
            ChannelAction::Unmute => self.unmute_channel(id, cx),
            // The other rows are a channel's.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::tests::{NOW, items, items_in, shown_menu};
    use super::*;

    fn facts() -> GroupFacts {
        GroupFacts {
            name: "Mira, Tom".into(),
            kept: None,
            unread: 0,
            muted: false,
            muted_until: None,
            timed_mute: true,
        }
    }

    #[gpui::test]
    fn mute_asks_how_long_where_the_server_mutes_for_a_while(cx: &mut TestAppContext) {
        let (cx, _) = shown_menu(cx, || group_menu(&facts(), NOW));
        assert_eq!(items(cx), ["Mute…"]);
        cx.simulate_keystrokes("down right");
        assert_eq!(
            items_in("Mute Mira, Tom", cx),
            [
                "For 1 hour",
                "For 8 hours",
                "For a day",
                "Until I turn it back on"
            ]
        );
    }

    #[gpui::test]
    fn a_muted_group_is_unmuted(cx: &mut TestAppContext) {
        let muted = GroupFacts {
            unread: 3,
            muted: true,
            ..facts()
        };
        let (cx, _) = shown_menu(cx, move || group_menu(&muted, NOW));
        assert_eq!(items(cx), ["Mark as read", "Unmute"]);
    }
}
