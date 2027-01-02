//! Before the program of a game may know you: the question that comes as you press Play in a
//! channel, and "Forget me here". What they say is in [`Whose`] and [`Ask`]s made from it.
//!
//! It's asked once for a game's program in a community. A guest isn't asked again until YAPP
//! quits, and can still say yes from the game's list.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, GamePlace, ProgramThere};
use yapp_domain::UserId;
use yapp_protocol::apps::WorkspaceAppDto;
use yapp_protocol::games::GameDto;

use super::Sitting;
use super::dialog::GamesDialog;
use super::showing::shortened;
use crate::confirm::{Ask, Confirmation};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem};
use crate::ui::problem::problem;

/// Whose a game's program is, as far as the server says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Whose {
    game: String,
    maker: String,
    /// The program is YAPP's own, and runs on this server.
    official: bool,
    /// So is the page: it's the one that comes with the server.
    page_is_ours: bool,
    /// "You", or who added it here by name.
    added_by: Option<String>,
    /// Its bot reads what people write.
    reads: bool,
}

impl Whose {
    /// `app`: what the server tells members of it. Without that it's a stranger's.
    fn of(game: &GameDto, app: Option<&WorkspaceAppDto>, me: UserId) -> Whose {
        let added_by = app.and_then(|app| app.added_by.as_ref());
        let added_by = added_by.map(|who| match who.id == me {
            true => "You".to_owned(),
            false => shortened(&who.display_name),
        });
        Whose {
            game: game.name.to_string(),
            maker: game.maker.to_string(),
            official: app.is_some_and(|app| app.official),
            page_is_ours: game.comes_with_server,
            added_by,
            reads: app.is_some_and(|app| app.scopes.iter().any(|s| s == "messages:read")),
        }
    }

    fn title(&self) -> String {
        format!("May {} know you again next time?", self.game)
    }

    /// What a yes means, and what the program gets either way.
    fn about(&self) -> String {
        let Whose { game, maker, .. } = self;
        if self.official && self.page_is_ours {
            return format!(
                "{game} comes with YAPP and its program runs on this server. If you say yes, it \
                 gets a number that stands for you in this community, what it keeps for you is \
                 there again on your other computers, and its panel may show your name, such as in \
                 a list of the best. From the game its program never gets your name, picture or \
                 address. If you press a button on that panel, the program is told who you are."
            );
        }
        let runs = match &self.added_by {
            _ if self.official => "Its program is YAPP's own, but the game isn't.".to_owned(),
            Some(who) => format!("{who} added its program here, and YAPP doesn't run it."),
            None => "YAPP doesn't run its program.".to_owned(),
        };
        format!(
            "{game} is made by {maker}. {runs} It can keep what it's told, and whoever runs it \
             could work out who you are if they see you play, or read your name on its panel. If \
             you say yes, it gets a number that stands for you in this community. What it keeps \
             for you is there again on your other computers, and its panel may show your name, \
             such as in a list of the best: YAPP puts it there. From the game the program gets \
             what you do in it, and never your name, picture or address. If you press a button on \
             that panel, the program is told who you are."
        )
    }

    /// What it is to be a guest.
    fn guest_is(&self) -> &'static str {
        match self.official && self.page_is_ours {
            true => GUEST_IS_SEEN,
            false => GUEST_IS,
        }
    }

    fn reads(&self) -> Option<&'static str> {
        (self.reads).then_some("Its bot can also read messages in the channels it's in.")
    }
}

/// "Forget me here": `name`'s program in `community`, if you're still in it.
pub(crate) fn forget_ask(name: &str, community: Option<&str>, official: bool) -> Ask {
    let place = match community {
        Some(community) => format!("in {community}"),
        None => "in a community you've left".to_owned(),
    };
    let sure = match official {
        true => "",
        false => " YAPP can't check that it does.",
    };
    Ask {
        title: format!("Should {name} forget you {place}?"),
        detail: format!(
            "You get up from its table, and a game that's going on may count as lost. {name} is \
             asked to delete what it has about you here.{sure} Its panel doesn't show your name \
             any more. If you play again, you start as \
             somebody new."
        ),
        action: FORGET,
    }
}

pub(crate) const FORGET: &str = "Forget me here";

/// Said once it's done.
pub(crate) fn forgotten(name: &str) -> String {
    format!("{name} was asked to forget you.")
}

/// What the server tells members of the app `there`. `None`: it doesn't, or didn't answer.
async fn app_there(client: &ClientHandle, there: ProgramThere) -> Option<WorkspaceAppDto> {
    let all = client.workspace_apps(there.workspace).await.ok()?;
    all.apps.into_iter().find(|a| a.app_id == Some(there.app))
}

/// The answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Said {
    Yes,
    Guest,
    NotNow,
}

impl Said {
    fn label(self) -> &'static str {
        match self {
            Said::Yes => "Yes, know me",
            Said::Guest => "Play as a guest",
            Said::NotNow => "Not now",
        }
    }
}

/// The question answers nothing for so long: what you press then was meant for what was there.
const SETTLES: Duration = Duration::from_millis(500);

/// The question. It has the keys at first, and Enter answers nothing there.
pub(super) struct KnowDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    there: ProgramThere,
    whose: Whose,
    /// Asked as you press Play. Otherwise you play as a guest already, or somebody else does.
    to_play: bool,
    /// When it came up: [`SETTLES`].
    came: Instant,
    /// Your yes is on its way.
    saving: bool,
    error: Option<String>,
    focus: FocusHandle,
    menu: ContextMenu<()>,
}

impl EventEmitter<Said> for KnowDialog {}

impl KnowDialog {
    fn answers(&self) -> &'static [Said] {
        match self.to_play {
            true => &[Said::Yes, Said::Guest, Said::NotNow],
            false => &[Said::Yes, Said::NotNow],
        }
    }

    fn answer(&mut self, said: Said, window: &mut Window, cx: &mut Context<Self>) {
        match said {
            Said::NotNow => return cx.emit(said),
            _ if self.saving => return,
            _ if cx.background_executor().now() < self.came + SETTLES => return,
            Said::Guest => {
                self.client.play_as_guest(self.there);
                return cx.emit(said);
            }
            Said::Yes => {}
        }
        (self.saving, self.error) = (true, None);
        let (client, there) = (self.client.clone(), self.there);
        let job = (self.rt).spawn(async move { client.let_know_me(there).await });
        cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match failed {
                    None => cx.emit(Said::Yes),
                    Some(why) => this.error = Some(errors::sentence(&why)),
                }
                cx.notify();
            });
        })
        .detach();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let mut menu = Menu::new("know-me-menu", "Answers");
        for said in self.answers() {
            menu = menu.item(MenuItem::new(*said, said.label()));
        }
        self.menu.render(
            menu,
            |this: &mut Self| &mut this.menu,
            |this, event, window, cx| {
                let said = match event {
                    MenuEvent::Opened(_) => return,
                    MenuEvent::Chose(said) => Some(said),
                    MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => None,
                };
                this.menu.close(window, cx);
                if let Some(said) = said {
                    this.answer(said, window, cx);
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }
}

impl Focusable for KnowDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for KnowDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        self.menu.settle(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title = self.whose.title();
        let buttons = self.answers().iter().map(|said| {
            let label = said.label();
            let button = match said {
                Said::Yes => primary_button("know-me-yes", label, !self.saving, &t),
                Said::Guest => secondary_button("know-me-guest", label, &t),
                Said::NotNow => ghost_button("know-me-not-now", label, &t),
            };
            let said = *said;
            button
                .aria_label(label)
                .debug_selector(move || format!("know-me: {label}"))
                .on_click(cx.listener(move |this, _, window, cx| this.answer(said, window, cx)))
        });
        form::trap_focus(div().id("know-me"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .debug_selector(|| "know-me".to_owned())
            .relative()
            .w(px(440.0))
            .max_w_full()
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, press: &MouseDownEvent, window, cx| {
                    this.menu.right_clicked((), press, window, cx);
                    cx.notify();
                }),
            )
            .child(in_view(
                "know-me-top",
                form::dialog_header(
                    title,
                    None,
                    icon_button("know-me-close", Icon::Close, "Close (Esc)", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Said::NotNow))),
                    &t,
                ),
            ))
            .children(
                [
                    Some(self.whose.about()),
                    self.whose.reads().map(str::to_owned),
                ]
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(i, words)| {
                    div()
                        .id(("know-me-about", i))
                        .role(Role::Label)
                        .aria_value(words.clone())
                        .child(words)
                }),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
            .child(in_view(
                "know-me-answers",
                div()
                    .debug_selector(|| "know-me-answers".to_owned())
                    .flex()
                    .flex_wrap()
                    .gap(Theme::space(2))
                    .children(buttons),
            ))
            .when(self.to_play, |d| {
                d.child(
                    div()
                        .id("know-me-guest-is")
                        .role(Role::Label)
                        .aria_value(self.whose.guest_is())
                        .text_color(c.muted)
                        .child(self.whose.guest_is()),
                )
            })
            .children(self.render_menu(cx))
    }
}

const GUEST_IS: &str = "As a guest you're somebody new each time.";
/// Our own page shows who sits there, and tells its program nothing of it.
const GUEST_IS_SEEN: &str =
    "As a guest you're somebody new each time. People at the table still see your name.";

impl Shell {
    /// Play `place`'s game where the channel's readers see it. If it has a program that doesn't
    /// know you there, you say first who you'd be to it.
    pub(super) fn play_in_channel(
        &mut self,
        sitting: impl Into<Sitting>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sitting = sitting.into();
        let place = sitting.place;
        let client = self.client.clone();
        let said = |there| client.is_known_to(there) || client.is_guest_of(there);
        if client.program_at(place).is_none_or(said) {
            return self.play_now(sitting, cx);
        }
        let from_the_list = self.modal_is(ModalKind::Games);
        let job = self.rt.spawn(async move {
            // You may have said so on another device.
            let there = client.asks_first(place).await?;
            Some((there, app_there(&client, there).await))
        });
        // One at a time: the last game you pressed Play on.
        self.game_row.asks = Some(cx.spawn_in(window, async move |this, cx| {
            let asks = job.await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| {
                if from_the_list && !this.modal_is(ModalKind::Games) {
                    return;
                }
                match asks {
                    Some((there, app)) => {
                        this.ask_who_you_are(sitting, there, app, true, window, cx)
                    }
                    None => this.play_now(sitting, cx),
                }
            });
        }));
    }

    /// Play it, from the list of games if that's open: it says there how it goes.
    fn play_now(&mut self, sitting: Sitting, cx: &mut Context<Self>) {
        let list = self.modal_view::<GamesDialog>(ModalKind::Games);
        match list.filter(|_| sitting.card.is_none()) {
            Some(list) => list.update(cx, |list, cx| list.play_in(sitting.place, cx)),
            None => self.start_in_channel(sitting, cx),
        }
    }

    /// "Let Chess know me…": a guest changes their mind.
    pub(super) fn let_know(
        &mut self,
        place: GamePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(there) = self.client.program_at(place) else {
            return;
        };
        self.with_its_app(there, window, cx, move |this, app, window, cx| {
            this.ask_who_you_are(place.into(), there, app, false, window, cx);
        });
    }

    /// Do `then` once it's known whose the program is.
    fn with_its_app(
        &mut self,
        there: ProgramThere,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<WorkspaceAppDto>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { app_there(&client, there).await });
        self.game_row.asks = Some(cx.spawn_in(window, async move |this, cx| {
            let app = job.await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| then(this, app, window, cx));
        }));
    }

    fn ask_who_you_are(
        &mut self,
        sitting: Sitting,
        there: ProgramThere,
        app: Option<WorkspaceAppDto>,
        to_play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let games = self.client.games();
        let Some(game) = games.iter().find(|g| g.id == sitting.place.game) else {
            return self.show_toast(errors::sentence(super::row::GONE), None, cx);
        };
        let whose = Whose::of(game, app.as_ref(), self.client.user_id());
        let name = whose.game.clone();
        let (theme, rt, client) = (self.theme, self.rt.clone(), self.client.clone());
        self.open_from_modal(window, cx, |this, window, cx| {
            let dialog = cx.new(|cx| KnowDialog {
                theme,
                rt,
                client,
                there,
                whose,
                to_play,
                came: cx.background_executor().now(),
                saving: false,
                error: None,
                focus: cx.focus_handle(),
                menu: ContextMenu::new(cx),
            });
            let sub = cx.subscribe_in(&dialog, window, move |this, _, said: &Said, window, cx| {
                this.close_modal(window, cx);
                match (said, to_play) {
                    (Said::NotNow, _) => {}
                    (Said::Yes | Said::Guest, true) => this.play_now(sitting, cx),
                    (Said::Yes | Said::Guest, false) => {
                        let said = format!("{name} knows you here from the next time you open it.");
                        this.show_toast(said, None, cx);
                    }
                }
            });
            this.open_modal(ModalKind::KnowMe, dialog, sub, window, cx);
        });
    }

    /// "Forget me here", for the program of `place`'s game: asked first.
    pub(super) fn ask_to_be_forgotten(
        &mut self,
        place: GamePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(there) = self.client.program_at(place) else {
            return;
        };
        let Some(name) = self.game_name(place.game) else {
            return;
        };
        self.with_its_app(there, window, cx, move |this, app, window, cx| {
            let mut all = this.workspaces.iter();
            let community = all
                .find(|w| w.id == there.workspace)
                .map(|w| w.name.as_str());
            let ask = forget_ask(&name, community, app.is_some_and(|app| app.official));
            let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                this.be_forgotten(there, name.clone(), cx)
            });
            // It comes up after a wait, and an Enter meant for the game must not say yes.
            this.ask(confirmation.or_stay("Cancel"), window, cx);
        });
    }

    fn be_forgotten(&mut self, there: ProgramThere, name: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.forget_me(there).await });
        cx.spawn(async move |this, cx| {
            let said = match job.await {
                Ok(Ok(())) => forgotten(&name),
                Ok(Err(e)) => not_forgotten(&e),
                Err(e) => errors::sentence(&e.to_string()),
            };
            let _ = this.update(cx, |this, cx| this.show_toast(said, None, cx));
        })
        .detach();
    }
}

#[cfg(test)]
impl Shell {
    /// The question, about a game nobody plays.
    pub(crate) fn pretend_who_you_are(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let game = super::shell_tests::game("Lantern");
        let place = GamePlace {
            game: game.id,
            channel: yapp_domain::ChannelId::new(),
        };
        let there = ProgramThere {
            workspace: yapp_domain::WorkspaceId::new(),
            app: yapp_domain::AppId::new(),
        };
        self.client.pretend_games(vec![game]);
        self.ask_who_you_are(place.into(), there, None, true, window, cx);
    }
}

/// That it didn't work, and why.
pub(crate) fn not_forgotten(e: &ClientError) -> String {
    let why = errors::user_message(e, "the server");
    errors::sentence(&format!("Nothing was forgotten: {why}"))
}

#[cfg(test)]
mod tests;
