//! Where the chat of your call is: under it, beside it, or away. What you choose is kept on
//! this computer and holds for every call, with something large or not. Until you choose, it's
//! beside what's large and under the tiles. Beside needs room: in a narrow window the chat
//! goes under the call, and back beside it once there is room again.

use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use yapp_client_core::call::ChatPlace;
use yapp_domain::{ChannelId, MessageId};

use crate::composer::ComposeTarget;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::stage::{TileAction, item as tile_item};
use crate::thread_panel::PANEL_WIDTH;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem, Opener};

/// The narrowest the chat beside a picture gets.
const CHAT_MIN: f32 = 300.0;
/// How much of the room beside the sidebar the chat takes, between that and a thread's
/// width.
const CHAT_PART: f32 = 0.36;
/// How many times the chat's width the picture has at least, and once you asked for the
/// chat beside it.
const PICTURE_OVER_CHAT: f32 = 1.4;
const ASKED_FOR: f32 = 1.2;

/// Where the chat is while your call is in view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Chat {
    /// Under the call, as in any channel.
    Below,
    /// Beside the call, this wide.
    Beside(f32),
    /// Its last message, under the picture.
    LastMessage,
    /// Nowhere.
    Away,
}

/// What decides where the chat goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Around {
    /// Beside the sidebar.
    pub width: f32,
    /// Something is large.
    pub large: bool,
    /// There's something in the chat you want to see now.
    pub needed: bool,
    pub chosen: Option<ChatPlace>,
}

pub(super) fn chat(around: Around) -> Chat {
    let Around {
        width,
        large,
        needed,
        chosen,
    } = around;
    let wide = (width * CHAT_PART).clamp(CHAT_MIN, PANEL_WIDTH);
    let beside = |least: f32| (width - wide >= wide * least).then_some(Chat::Beside(wide));
    match chosen {
        Some(ChatPlace::Below) => Chat::Below,
        Some(ChatPlace::Beside) => beside(ASKED_FOR).unwrap_or(Chat::Below),
        Some(ChatPlace::Away) if !needed => Chat::Away,
        // Back from away, it goes where it does until you choose.
        None | Some(ChatPlace::Away) if large => {
            beside(PICTURE_OVER_CHAT).unwrap_or(match needed {
                true => Chat::Below,
                false => Chat::LastMessage,
            })
        }
        None | Some(ChatPlace::Away) => Chat::Below,
    }
}

pub(crate) type ChatPlaceMenu = ContextMenu<()>;

/// What the empty stage offers.
#[derive(Clone, PartialEq)]
enum Offers {
    Tidy,
    Chat(ChatPlace),
}

/// Why the chat isn't beside the call though you want it there.
const TOO_NARROW: &str = "The window is too narrow for the chat beside the call now.";

pub(crate) fn named(place: ChatPlace) -> &'static str {
    match place {
        ChatPlace::Below => "Chat below",
        ChatPlace::Beside => "Chat beside",
        ChatPlace::Away => "Only the call",
    }
}

impl Shell {
    /// Whether a call of yours is in view, large or in tiles.
    fn call_is_shown(&self) -> bool {
        self.watching_large() || self.call_stage_in_view()
    }

    /// Whether something in the chat has to be seen: a thread, a panel, or what you asked
    /// for since you put it away.
    fn chat_needed(&self) -> bool {
        self.thread.is_some() || self.open_panel().is_some() || self.stage_look.chat_asked_for
    }

    /// Where you want the chat of what's in view. Away is for your calls alone: beside a game
    /// in another channel nothing would bring it back.
    pub(crate) fn chat_chosen(&self) -> Option<ChatPlace> {
        let in_the_call = self.client.voice_here() == self.channel;
        (self.stage_look.chat).filter(|place| in_the_call || *place != ChatPlace::Away)
    }

    /// Whether you put the chat of the call in view away.
    pub(crate) fn only_the_call(&self) -> bool {
        self.chat_chosen() == Some(ChatPlace::Away) && !self.chat_needed() && self.call_is_shown()
    }

    /// Where the chat is, in a window as big as at the last draw; `None` where no call of
    /// yours is in view.
    pub(crate) fn chat_is(&self) -> Option<Chat> {
        if self.picture_alone() {
            return Some(Chat::Away);
        }
        self.call_is_shown().then(|| {
            chat(Around {
                width: self.room_of_the_channel(),
                large: self.watching_large(),
                needed: self.chat_needed(),
                chosen: self.chat_chosen(),
            })
        })
    }

    /// Whether the call has the chat's room, so that nothing of it is seen but a line.
    pub(crate) fn chat_unseen(&self) -> bool {
        matches!(self.chat_is(), Some(Chat::LastMessage | Chat::Away))
    }

    /// Whether the call has nothing under it but its buttons.
    pub(crate) fn call_fills(&self) -> bool {
        !matches!(self.chat_is(), None | Some(Chat::Below))
    }

    /// Whether the messages are where they can be read, as of the last draw.
    pub(crate) fn chat_in_sight(&self) -> bool {
        match self.chat_is() {
            None | Some(Chat::Below) => !self.side_covers_the_chat(),
            Some(Chat::Beside(_)) => self.thread.is_none(),
            Some(Chat::LastMessage | Chat::Away) => false,
        }
    }

    /// Have the chat of your calls in `place` from now on.
    pub(crate) fn place_chat(
        &mut self,
        place: ChatPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.client.keep_chat_place(place);
        if place == ChatPlace::Away {
            if self.thread.is_some() {
                self.close_thread(window, cx);
            }
            self.leave_panel(cx);
            self.doc_beside_leaves(cx);
        }
        self.put_chat(place, cx);
    }

    fn put_chat(&mut self, place: ChatPlace, cx: &mut Context<Self>) {
        let was_unseen = self.chat_unseen();
        self.stage_look.chat = Some(place);
        self.stage_look.chat_asked_for = false;
        if was_unseen && !self.chat_unseen() {
            self.show_what_came_meanwhile(cx);
        }
        cx.notify();
    }

    /// Something in the chat of the open channel is asked for, so it's there again, for now,
    /// if a call or a thread has its place. Where you want it otherwise stays as you chose,
    /// and the thread keeps its draft.
    pub(crate) fn bring_chat_back(&mut self, cx: &mut Context<Self>) {
        if self.chat_in_sight() {
            return;
        }
        if self.chat_unseen() {
            self.end_picture_alone();
        }
        if !self.chat_in_sight() {
            self.leave_thread(cx);
            self.leave_panel(cx);
        }
        self.stage_look.chat_asked_for |= self.chat_unseen();
        self.show_what_came_meanwhile(cx);
    }

    /// Something in the open thread is asked for: only a picture alone can be over it.
    fn bring_thread_back(&mut self, cx: &mut Context<Self>) {
        self.end_picture_alone();
        cx.notify();
    }

    /// Something is about to happen in the message box you wrote in last: it's in sight, with
    /// the keys.
    pub(crate) fn bring_writing_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.writing_in() {
            ComposeTarget::Channel if !self.chat_in_sight() => self.go_to_chat(window, cx),
            ComposeTarget::Thread if self.picture_alone() => {
                self.bring_thread_back(cx);
                self.focus_composer_of(ComposeTarget::Thread, window, cx);
            }
            ComposeTarget::Channel | ComposeTarget::Thread => {}
        }
    }

    /// Open `channel` to read what's in it. To be in its call, only select it.
    pub(crate) fn go_and_read(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.go_and_read_in(channel, None, cx);
    }

    /// The same for a reply that's only in the thread under `root`, which stays if it's open.
    pub(crate) fn go_and_read_in(
        &mut self,
        channel: ChannelId,
        root: Option<MessageId>,
        cx: &mut Context<Self>,
    ) {
        self.select_channel(channel, cx);
        let reads_it = |root| self.thread.as_ref().is_some_and(|t| t.shows(channel, root));
        match root.is_some_and(reads_it) {
            true => self.bring_thread_back(cx),
            false => self.bring_chat_back(cx),
        }
    }

    /// How many messages wait in the chat you put away, if any do.
    pub(crate) fn unread_while_away(&self) -> Option<u32> {
        let channel = self.channel.filter(|_| self.only_the_call())?;
        Some(self.unread_of(channel)).filter(|unread| *unread > 0)
    }

    /// Says so, on the button that has where the chat goes.
    pub(crate) fn render_unread_dot(&self) -> Option<Div> {
        self.unread_while_away()?;
        let dot = div().debug_selector(|| "chat-unread".into());
        let dot = dot.absolute().top(px(2.0)).right(px(2.0));
        Some((dot.size(px(8.0)).rounded_full()).bg(self.theme.colors.accent))
    }

    /// The button that says where the chat goes, beside the call's others.
    pub(crate) fn render_chat_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let words: SharedString = match (self.only_the_call(), self.unread_while_away()) {
            (false, _) => "Where the chat is".into(),
            (true, None) => "The chat is away".into(),
            (true, Some(n)) => format!("The chat is away, {n} unread").into(),
        };
        let button = IconButton::new("chat-place", Icon::Message, words)
            .look(Look::open(self.chat_place_menu.target().is_some()))
            .ring_outside()
            .build(&self.theme)
            .debug_selector(|| "chat-place".into())
            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                this.chat_place_menu.button_clicked((), click, window, cx);
                cx.notify();
            }));
        let menu = match self.chat_place_menu.opener() {
            Some(Opener::Button) => self.render_chat_place_menu(cx),
            _ => None,
        };
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(self.render_unread_dot())
            .children(menu)
            .into_any_element()
    }

    /// `stage`, whose empty places answer a right-click with the same menu.
    pub(crate) fn chat_place_by_right_click(
        &self,
        stage: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let menu = match self.chat_place_menu.opener() {
            Some(Opener::Button) => None,
            _ => self.render_chat_place_menu(cx),
        };
        stage
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, press, window, cx| {
                    cx.stop_propagation();
                    this.chat_place_menu.right_clicked((), press, window, cx);
                    cx.notify();
                }),
            )
            .children(menu)
    }

    /// `menu` with where the chat can go: what you chose is ticked, also while there's no
    /// room for it there, which is said.
    pub(crate) fn chat_places<T: Clone + PartialEq + 'static>(
        &self,
        menu: Menu<T>,
        row: impl Fn(ChatPlace) -> T,
    ) -> Menu<T> {
        let now = match self.chat_is() {
            Some(Chat::Beside(_)) => ChatPlace::Beside,
            Some(Chat::Away) => ChatPlace::Away,
            Some(Chat::Below | Chat::LastMessage) | None => ChatPlace::Below,
        };
        let chosen = self.stage_look.chat.unwrap_or(now);
        let menu = ChatPlace::ALL.into_iter().fold(menu, |menu, place| {
            menu.item(MenuItem::new(row(place), named(place)).checked(place == chosen))
        });
        match chosen == ChatPlace::Beside && now != ChatPlace::Beside {
            true => menu.note(TOO_NARROW, self.theme.colors.muted),
            false => menu,
        }
    }

    fn render_chat_place_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.chat_place_menu.target()?;
        // The button is for the chat alone.
        let on_the_stage = self.chat_place_menu.opener() != Some(Opener::Button);
        let menu = match on_the_stage && self.stage_look.is_arranged() {
            false => Menu::new("chat-place-menu", "Where the chat is"),
            true => Menu::new("chat-place-menu", "The call")
                .item(tile_item(TileAction::Tidy, |_| Offers::Tidy))
                .separator(),
        };
        let menu = self.chat_places(menu, Offers::Chat);
        // Where nothing is under the bar, there's no room under it.
        let edge = match self.call_fills() {
            true => Edge::RightAbove,
            false => Edge::Right,
        };
        self.chat_place_menu.render_along(
            edge,
            menu,
            |this: &mut Self| &mut this.chat_place_menu,
            |this, event, window, cx| {
                this.chat_place_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(Offers::Tidy) => this.tidy_tiles(cx),
                    MenuEvent::Chose(Offers::Chat(place)) => this.place_chat(place, window, cx),
                    _ => {}
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }

    /// Before each draw: the menu closes with the call it's of.
    pub(crate) fn settle_chat_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage_look.chat_asked_for &= self.call_is_shown();
        let large = self.watching_large() && !self.picture_alone();
        if self.chat_place_menu.target().is_some() && !large && !self.call_stage_in_view() {
            self.chat_place_menu.dismiss();
        }
        self.chat_place_menu.settle(window, cx);
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod asked_tests;

#[cfg(test)]
mod left_edits_tests;

#[cfg(test)]
mod reached_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn at(width: f32, large: bool, chosen: Option<ChatPlace>) -> Chat {
        chat(Around {
            width,
            large,
            needed: false,
            chosen,
        })
    }

    #[test]
    fn the_picture_is_always_larger_than_the_chat() {
        for width in (200..2400).map(|w| w as f32) {
            for chosen in [None, Some(ChatPlace::Beside)] {
                if let Chat::Beside(chat) = at(width, true, chosen) {
                    assert!((CHAT_MIN..=PANEL_WIDTH).contains(&chat));
                    assert!(width - chat > chat, "{width}");
                }
            }
        }
        assert_eq!(
            at(428.0, true, None),
            Chat::LastMessage,
            "a 720 point window"
        );
    }

    #[test]
    fn until_you_choose_its_beside_what_is_large_and_under_the_tiles() {
        assert!(matches!(at(1100.0, true, None), Chat::Beside(_)));
        assert_eq!(at(500.0, true, None), Chat::LastMessage);
        assert_eq!(at(1100.0, false, None), Chat::Below);
    }

    #[test]
    fn beside_falls_back_to_below_where_theres_no_room() {
        let beside = Some(ChatPlace::Beside);
        for large in [true, false] {
            assert!(matches!(at(1100.0, large, beside), Chat::Beside(_)));
            assert!(matches!(at(670.0, large, beside), Chat::Beside(_)));
            assert_eq!(at(650.0, large, beside), Chat::Below);
        }
    }

    #[test]
    fn away_is_away_however_much_room_there_is() {
        for width in [2000.0, 430.0] {
            for large in [true, false] {
                assert_eq!(at(width, large, Some(ChatPlace::Away)), Chat::Away);
            }
        }
    }

    #[test]
    fn what_you_want_to_see_there_always_has_room() {
        let places = ChatPlace::ALL.into_iter().map(Some).chain([None]);
        for chosen in places {
            for (width, large) in [
                (2000.0, true),
                (2000.0, false),
                (430.0, true),
                (430.0, false),
            ] {
                let is = chat(Around {
                    width,
                    large,
                    needed: true,
                    chosen,
                });
                let seen = matches!(is, Chat::Below | Chat::Beside(_));
                assert!(seen, "{chosen:?}, {width}: {is:?}");
            }
        }
    }
}
