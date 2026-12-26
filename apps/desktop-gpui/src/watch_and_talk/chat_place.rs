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

use crate::icons::Icon;
use crate::shell::Shell;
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
/// In a window lower than this a large picture leaves the chat under it one line.
const LOW: f32 = 560.0;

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
    /// Of the window.
    pub height: f32,
    /// Something is large.
    pub large: bool,
    pub chosen: Option<ChatPlace>,
}

pub(super) fn chat(around: Around) -> Chat {
    let Around {
        width,
        height,
        large,
        chosen,
    } = around;
    let wide = (width * CHAT_PART).clamp(CHAT_MIN, PANEL_WIDTH);
    let beside = |least: f32| (width - wide >= wide * least).then_some(Chat::Beside(wide));
    let below = match large && height < LOW {
        true => Chat::LastMessage,
        false => Chat::Below,
    };
    match chosen {
        None if large => beside(PICTURE_OVER_CHAT).unwrap_or(Chat::LastMessage),
        None => Chat::Below,
        Some(ChatPlace::Below) => below,
        Some(ChatPlace::Beside) => beside(ASKED_FOR).unwrap_or(below),
        Some(ChatPlace::Away) => Chat::Away,
    }
}

pub(crate) type ChatPlaceMenu = ContextMenu<()>;

/// Why the chat isn't beside the call though you want it there.
const TOO_NARROW: &str = "The window is too narrow for the chat beside the call now.";

fn named(place: ChatPlace) -> &'static str {
    match place {
        ChatPlace::Below => "Chat below",
        ChatPlace::Beside => "Chat beside",
        ChatPlace::Away => "Only the call",
    }
}

impl Shell {
    /// Where the chat is now, while your call is in view.
    pub(crate) fn chat_by_the_call(&self, window: &Window) -> Option<Chat> {
        if self.picture_alone() {
            return Some(Chat::Away);
        }
        let large = self.watching_large();
        (large || self.call_stage_in_view()).then(|| {
            chat(Around {
                width: self.room_beside_the_sidebar(window),
                height: f32::from(window.viewport_size().height),
                large,
                chosen: self.chat_chosen(),
            })
        })
    }

    /// Where you want the chat. A thread or a panel you open needs it back meanwhile.
    fn chat_chosen(&self) -> Option<ChatPlace> {
        let needed = self.thread.is_some() || self.open_panel().is_some();
        (self.stage_look.chat).filter(|place| *place != ChatPlace::Away || !needed)
    }

    /// Whether you put the chat of the call in view away.
    pub(crate) fn only_the_call(&self) -> bool {
        self.chat_chosen() == Some(ChatPlace::Away)
            && (self.watching_large() || self.call_stage_in_view())
    }

    /// Where the chat is, by the room there was at the last draw; `None` where no call of
    /// yours is in view.
    pub(crate) fn chat_is(&self) -> Option<Chat> {
        if self.picture_alone() || self.only_the_call() {
            return Some(Chat::Away);
        }
        let call = self.watching_large() || self.call_stage_in_view();
        self.chat_now.filter(|_| call)
    }

    /// Whether the call has nothing under it but its buttons.
    pub(crate) fn call_fills(&self) -> bool {
        !matches!(self.chat_is(), None | Some(Chat::Below))
    }

    /// Whether the messages are where they can be read, as of the last draw.
    pub(crate) fn chat_in_sight(&self) -> bool {
        match self.chat_is() {
            None | Some(Chat::Below) => !self.thread_covers_the_chat(),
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
        }
        self.put_chat(place, cx);
    }

    fn put_chat(&mut self, place: ChatPlace, cx: &mut Context<Self>) {
        let was_away = self.only_the_call();
        self.stage_look.chat = Some(place);
        // Until it's drawn there.
        self.chat_now = None;
        if was_away && place != ChatPlace::Away {
            self.show_what_came_meanwhile(cx);
        }
        cx.notify();
    }

    /// Something in the chat is asked for: it's there again, for now, if you had put it away.
    pub(crate) fn bring_chat_back(&mut self, cx: &mut Context<Self>) {
        if self.only_the_call() {
            self.put_chat(ChatPlace::Below, cx);
        }
    }

    /// The button that says where the chat goes, beside the call's others.
    pub(crate) fn render_chat_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let unread = self.channel.map_or(0, |channel| self.unread_of(channel));
        let waits = self.only_the_call() && unread > 0;
        let words: SharedString = match (self.only_the_call(), unread) {
            (false, _) => "Where the chat is".into(),
            (true, 0) => "The chat is away".into(),
            (true, n) => format!("The chat is away, {n} unread").into(),
        };
        let dot = waits.then(|| {
            div()
                .debug_selector(|| "chat-unread".into())
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .size(px(8.0))
                .rounded_full()
                .bg(self.theme.colors.accent)
        });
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
            .children(dot)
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
        let menu = self.chat_places(Menu::new("chat-place-menu", "Where the chat is"), |p| p);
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
                if let MenuEvent::Chose(place) = event {
                    this.place_chat(place, window, cx);
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }

    /// Before each draw: the menu closes with the call it's of.
    pub(crate) fn settle_chat_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
mod tests {
    use super::*;

    fn at(width: f32, height: f32, large: bool, chosen: Option<ChatPlace>) -> Chat {
        chat(Around {
            width,
            height,
            large,
            chosen,
        })
    }

    #[test]
    fn the_picture_is_always_larger_than_the_chat() {
        for width in (200..2400).map(|w| w as f32) {
            for chosen in [None, Some(ChatPlace::Beside)] {
                if let Chat::Beside(chat) = at(width, 800.0, true, chosen) {
                    assert!((CHAT_MIN..=PANEL_WIDTH).contains(&chat));
                    assert!(width - chat > chat, "{width}");
                }
            }
        }
        assert_eq!(
            at(428.0, 800.0, true, None),
            Chat::LastMessage,
            "a 720 point window"
        );
    }

    #[test]
    fn until_you_choose_its_beside_what_is_large_and_under_the_tiles() {
        assert!(matches!(at(1100.0, 800.0, true, None), Chat::Beside(_)));
        assert_eq!(at(500.0, 800.0, true, None), Chat::LastMessage);
        assert_eq!(at(1100.0, 800.0, false, None), Chat::Below);
    }

    #[test]
    fn beside_falls_back_to_below_where_theres_no_room() {
        let beside = Some(ChatPlace::Beside);
        for large in [true, false] {
            assert!(matches!(at(1100.0, 800.0, large, beside), Chat::Beside(_)));
            assert!(matches!(at(670.0, 800.0, large, beside), Chat::Beside(_)));
            assert_eq!(at(650.0, 800.0, large, beside), Chat::Below);
        }
    }

    #[test]
    fn a_low_window_keeps_one_line_under_what_is_large() {
        let below = Some(ChatPlace::Below);
        assert_eq!(at(1100.0, 800.0, true, below), Chat::Below);
        assert_eq!(at(1100.0, 500.0, true, below), Chat::LastMessage);
        assert_eq!(at(1100.0, 500.0, false, below), Chat::Below);
        assert_eq!(
            at(650.0, 500.0, true, Some(ChatPlace::Beside)),
            Chat::LastMessage
        );
    }

    #[test]
    fn away_is_away_however_much_room_there_is() {
        for (width, height) in [(2000.0, 1200.0), (430.0, 400.0)] {
            for large in [true, false] {
                assert_eq!(at(width, height, large, Some(ChatPlace::Away)), Chat::Away);
            }
        }
    }
}
