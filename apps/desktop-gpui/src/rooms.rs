//! Temporary voice rooms in the app (docs/plans/2026-12-22-temporary-rooms.md): making
//! one and being in it with one press, from under the workspace's channels, ⌘K or ⇧⌘J;
//! what it says about its messages; and ending it, asked first. In the lists and once
//! you're in it, a room is a voice channel.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_domain::{ChannelId, ChannelKind, Power, WorkspaceId};

use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;
use crate::ui::row::Row;

/// What you may do with a room beyond a voice channel's own actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RoomPowers {
    pub rename: bool,
    pub end: bool,
}

impl RoomPowers {
    /// Its maker does both; else it's by what you may do in the workspace.
    pub(crate) fn of(mine: bool, standing: yapp_domain::Standing) -> RoomPowers {
        RoomPowers {
            rename: mine || standing.may(Power::ManageChannels),
            end: mine || standing.may(Power::EndRooms),
        }
    }
}

/// The composer's placeholder in the room `name`: what's written goes when it ends.
pub(crate) fn placeholder(name: &str) -> String {
    format!("Message #{name} (deleted when the room ends)")
}

/// The same for the box of a thread, in a room or not.
pub(crate) fn thread_placeholder(in_room: bool) -> &'static str {
    match in_room {
        true => "Reply in the thread (deleted when the room ends)",
        false => "Reply in the thread",
    }
}

/// The rows under the channels that make a room: an open one, and beside it a private
/// one. The caller adds what a press on each does.
fn start_buttons(t: &Theme) -> (Stateful<Div>, Stateful<Div>) {
    let open = Row::new("start-room", "Start a voice room")
        .lead(icon(Icon::Add, t.layout.icon, t.colors.muted))
        .build(t)
        .role(Role::Button)
        .aria_label("Start a voice room");
    let private = icon_button(
        "start-private-room",
        Icon::PrivateChannel,
        "Start a private voice room",
        t,
    );
    (open, private)
}

impl Shell {
    /// Whether to offer making a room in the workspace on screen.
    pub(crate) fn offers_rooms(&self) -> bool {
        !self.fixture
            && self
                .shown_workspace()
                .is_some_and(|ws| self.client.may_start_rooms(ws))
    }

    /// The workspace on screen.
    pub(crate) fn shown_workspace(&self) -> Option<WorkspaceId> {
        self.workspaces.get(self.ws_ix).map(|w| w.id)
    }

    /// "Start a voice room", last under the channels, while you may and have none open.
    pub(crate) fn render_start_room(&self, cx: &mut Context<Self>) -> Option<Div> {
        let has_one = |ws| self.client.my_room(ws).is_some();
        if !self.offers_rooms() || self.shown_workspace().is_some_and(has_one) {
            return None;
        }
        let (open, private) = start_buttons(&self.theme);
        Some(
            div()
                .debug_selector(|| "start-room".into())
                .flex()
                .items_center()
                .child(div().flex_1().min_w_0().child(open.on_click(
                    cx.listener(|this, _, window, cx| this.start_room(false, window, cx)),
                )))
                .child(private.on_click(
                    cx.listener(|this, _, window, cx| this.start_room(true, window, cx)),
                )),
        )
    }

    /// Make a room in the workspace on screen, show it and join its call. If you have one
    /// open there, that one when it's of the kind asked for, else a question: someone who
    /// wants a private room mustn't find themselves heard by everyone.
    pub(crate) fn start_room(
        &mut self,
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.shown_workspace() else {
            return;
        };
        if let Some(mine) = self.client.my_room(ws) {
            return match self.listed_channel(mine) {
                Some(room) if (room.kind == ChannelKind::Private) != private => {
                    self.ask_which_room(mine, window, cx)
                }
                _ => self.go_to_room(mine, cx),
            };
        }
        let client = self.client.clone();
        let press = client.pressed_to_join();
        let job = self
            .rt
            .spawn(async move { client.start_room(ws, private).await });
        cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |this, cx| {
                const WHAT: &str = "No room started";
                match made {
                    Ok(Ok(room)) => {
                        this.reload_workspaces();
                        this.select_channel(room, cx);
                        // Not if you've gone to a call on another server meanwhile.
                        if this.client.still_to_join(press) {
                            this.join_voice(room, cx);
                        }
                    }
                    Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                    Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show the room `channel` and join its call.
    fn go_to_room(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.select_channel(channel, cx);
        // Already in it here: joining again would only ask for the microphone again.
        if self.client.voice_here() != Some(channel) {
            self.join_voice(channel, cx);
        }
    }

    /// You asked for a room of the other kind than `mine`, which you have open: go to it,
    /// or end it.
    fn ask_which_room(&mut self, mine: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = self.listed_channel(mine) else {
            return;
        };
        let private = room.kind == ChannelKind::Private;
        let ask = asks::room_open_already(&room.name, private, self.others_in_call(mine));
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.end_room(mine, cx)
        })
        .or("Go to it", cx, move |this: &mut Self, _, cx| {
            this.go_to_room(mine, cx)
        });
        self.ask(confirmation, window, cx);
    }

    /// `channel` as the sidebar lists it.
    fn listed_channel(&self, channel: ChannelId) -> Option<&ChannelSummary> {
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        channels.find(|c| c.id == channel)
    }

    /// How many people besides you are in `channel`'s call.
    fn others_in_call(&self, channel: ChannelId) -> usize {
        let me = self.client.user_id();
        let in_it = self.client.voice_in(channel);
        in_it.iter().filter(|v| v.user_id != me).count()
    }

    /// What you may do with `channel` as a room; `None` for a channel that stays.
    pub(crate) fn room_powers(&self, channel: ChannelId) -> Option<RoomPowers> {
        let room = self.client.room(channel)?;
        let mine = room.made_by == Some(self.client.user_id());
        Some(RoomPowers::of(
            mine,
            self.standing_in_workspace_of(channel)?,
        ))
    }

    /// End the room `channel` for everyone, once you've said yes to losing what's in it.
    pub(crate) fn ask_to_end_room(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = self.listed_channel(channel) else {
            return;
        };
        let ask = asks::end_room(&ch.name, self.others_in_call(channel));
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.end_room(channel, cx)
        });
        self.ask(confirmation, window, cx);
    }

    /// End the room `channel` for everyone. The caller has asked.
    fn end_room(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.end_room(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                const WHAT: &str = "The room didn't end";
                match result {
                    Ok(Ok(())) => {
                        this.channels_changed(cx);
                        this.surely_ended(channel);
                    }
                    Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                    Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod press_tests;
#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, Render, TestAppContext, VisualTestContext};

    use yapp_domain::Role::{Admin, Member, Moderator};
    use yapp_domain::Standing;

    use super::*;
    use crate::a11y_tree;

    #[test]
    fn its_maker_and_moderators_end_it_and_admins_rename_it() {
        let both = RoomPowers {
            rename: true,
            end: true,
        };
        let powers = |mine, role| RoomPowers::of(mine, Standing::before_roles(role));
        assert_eq!(powers(true, Member), both);
        assert_eq!(powers(false, Admin), both);
        assert_eq!(
            powers(false, Moderator),
            RoomPowers {
                rename: false,
                end: true
            }
        );
        assert_eq!(
            powers(false, Member),
            RoomPowers {
                rename: false,
                end: false
            }
        );
    }

    #[test]
    fn the_message_box_says_what_becomes_of_it() {
        assert_eq!(
            placeholder("adas-room"),
            "Message #adas-room (deleted when the room ends)"
        );
    }

    struct Buttons;

    impl Render for Buttons {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (open, private) = start_buttons(&Theme::load(true));
            div()
                .child(open.on_click(|_, _, _| {}))
                .child(private.on_click(|_, _, _| {}))
        }
    }

    #[gpui::test]
    fn both_buttons_have_names_and_take_the_keyboard(cx: &mut TestAppContext) {
        let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(|_, _| Buttons);
        let tree = a11y_tree::tree(cx);
        for name in ["Start a voice room", "Start a private voice room"] {
            let button = tree.labelled(name);
            assert_eq!(button.role, "Button", "{name}");
            assert!(button.accepts("Click") && button.accepts("Focus"), "{name}");
        }
    }
}
