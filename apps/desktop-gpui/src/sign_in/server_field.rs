//! The server's field, with the servers this computer has signed in to at its end: pick
//! one, type another, or have one forgotten.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use url::Url;
use yapp_client_core::ClientError;

use super::{SignIn, address};
use crate::confirm::{Answer, ConfirmDialog, asks};
use crate::form;
use crate::icons::Icon;
use crate::root::host_of;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

/// The list's button, and the list itself.
pub(super) const YOURS: &str = "Your servers";
/// At the very first start, under the empty field.
pub(super) const INVITE_BRINGS_IT: &str = "An invite link brings its server with it.";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Choice {
    Use(Url),
    Forget(Url),
}

/// Asking whether to forget a server that left something here.
pub(super) struct Forgetting {
    server: Url,
    dialog: Entity<ConfirmDialog>,
    /// What had the keys before.
    restore: Option<FocusHandle>,
    _sub: Subscription,
}

impl SignIn {
    pub(super) fn render_server_field(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let field = match self.known.is_empty() {
            true => form::field("Server", &self.server, &t, window, cx).into_any_element(),
            false => {
                let list = self.render_your_servers(cx);
                form::field_ending("Server", &self.server, list, &t, window, cx).into_any_element()
            }
        };
        if self.usual.is_some() {
            return field;
        }
        let hint = div()
            .id("invite-brings-it")
            .role(Role::Note)
            .aria_label(INVITE_BRINGS_IT)
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(INVITE_BRINGS_IT);
        (div().flex().flex_col().gap(Theme::space(1)))
            .child(field)
            .child(hint)
            .into_any_element()
    }

    /// The button at the field's end, and its list while that's open.
    fn render_your_servers(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let typed = self.server_typed(cx).ok();
        let mut menu = Menu::new("your-servers-list", YOURS);
        for known in &self.known {
            let server = &known.address;
            menu = menu.item(
                MenuItem::new(Choice::Use(server.clone()), host_of(server))
                    .checked(typed.as_ref() == Some(server)),
            );
        }
        if let Some(server) = typed.filter(|typed| self.knows(typed)) {
            let forget = format!("Forget {}", host_of(&server));
            menu = (menu.separator()).item(MenuItem::new(Choice::Forget(server), forget).danger());
        }
        let menu = self.server_menu.render(
            menu,
            |this: &mut Self| &mut this.server_menu,
            |this, event, window, cx| {
                this.server_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(Choice::Use(server)) => this.use_server(&server, window, cx),
                    MenuEvent::Chose(Choice::Forget(server)) => {
                        this.ask_to_forget(server, window, cx)
                    }
                    MenuEvent::Opened(_) | MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => {}
                }
                cx.notify();
            },
            &t,
            cx,
        );
        div()
            .relative()
            .child(
                IconButton::new("your-servers", Icon::Unfold, YOURS)
                    .build(&t)
                    .size(px(22.0))
                    .aria_expanded(self.server_menu.target().is_some())
                    .on_click(cx.listener(|this, click, window, cx| {
                        this.server_menu.button_clicked((), click, window, cx);
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    fn knows(&self, server: &Url) -> bool {
        self.known.iter().any(|k| k.address == *server)
    }

    pub(super) fn use_server(&mut self, server: &Url, window: &mut Window, cx: &mut Context<Self>) {
        self.set_server(address(server), window, cx);
        self.ask_for_passkeys(cx);
    }

    /// Forget `server`, asking first if that deletes anything.
    pub(super) fn ask_to_forget(
        &mut self,
        server: Url,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.servers.keeps_messages(&server) {
            return self.forget_server(&server, window, cx);
        }
        let (ask, theme) = (asks::forget_server(&host_of(&server)), self.theme);
        let dialog = cx.new(|cx| ConfirmDialog::new(ask, theme, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, answer: &Answer, window, cx| {
            this.answer_forgetting(*answer, window, cx)
        });
        let restore = window.focused(cx);
        window.focus(&dialog.read(cx).cancel_button(), cx);
        self.forgetting = Some(Forgetting {
            server,
            dialog,
            restore,
            _sub: sub,
        });
        cx.notify();
    }

    fn answer_forgetting(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asked) = self.forgetting.take() else {
            return;
        };
        if let Some(focus) = &asked.restore {
            window.focus(focus, cx);
        }
        if answer == Answer::Yes {
            self.forget_server(&asked.server, window, cx);
        }
        cx.notify();
    }

    /// The question, over the dimmed form.
    pub(super) fn render_forgetting(&self) -> Option<AnyElement> {
        let asked = self.forgetting.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(self.theme.colors.scrim)
                .occlude()
                .child(asked.dialog.clone())
                .into_any_element(),
        )
    }

    /// Forget `server` and what it left here, and go on with the next one there is.
    pub(super) fn forget_server(
        &mut self,
        server: &Url,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.give_up();
        if let Err(e) = self.servers.forget(server) {
            log::warn!("couldn't forget a server: {e}");
            let why = match e {
                ClientError::OpenThere => "YAPP is open there. Close it first.",
                _ => "The server couldn’t be forgotten. Try again.",
            };
            return self.fail(why.into(), cx);
        }
        crate::going_here::no_session_at(Some(server), cx);
        self.known = self.servers.known();
        self.usual = self.servers.usual();
        let next = (self.known.first()).map_or_else(String::new, |k| address(&k.address));
        self.set_server(next, window, cx);
        self.ask_for_passkeys(cx);
        window.focus(&self.server.focus_handle(cx), cx);
    }
}
