//! How making a game looks: its name, and three steps, all of them there at once.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};

use super::game::Game;
use super::view::{line_box, step, to_do};
use super::{Making, Say};
use crate::form;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::in_view::in_view;

impl Making {
    pub(super) fn render_game(
        &self,
        say: &Say,
        game: &Game,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let first = "You say what you'd like to play, and an AI you already use writes it. You \
                     don't need to know how to code.";
        let name = div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(form::field("What's it called?", &say.name, &t, window, cx))
            .child(helper_text("Leave it empty to find a name later.", &t));
        let friends = body()
            .child(to_do(
                "Send the folder to whoever runs this server. They look at the game and add it. \
                 Then it's there for everybody who can play games here.",
                &t,
            ))
            .child(helper_text(
                "Games open on a Mac with macOS 15 or later for now.",
                &t,
            ))
            .child(helper_text(
                "They add it with yapp-server admin games add, and the folder's name.",
                &t,
            ));
        let steps = [
            ("Have your AI write it", self.render_game_brief(game, cx)),
            ("Try it on this computer", self.render_play_line(game, cx)),
            ("Play it with friends", friends),
        ];
        let steps = steps.into_iter().enumerate().map(|(i, (title, body))| {
            let part = step(i + 1, true, title.to_owned(), false, body, &t);
            in_view(("making-step", i + 1), part).into_any_element()
        });
        let parts = [
            helper_text(first, &t).into_any_element(),
            in_view("making-kinds-part", self.render_kinds(say, cx)).into_any_element(),
            in_view("making-name-part", name).into_any_element(),
        ];
        parts.into_iter().chain(steps).collect()
    }

    fn render_game_brief(&self, game: &Game, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let copy = match game.briefed.as_ref() == Some(&self.games_name(cx)) {
            true => "Copied",
            false => "Copy for your AI",
        };
        body()
            .child(to_do(
                "Paste this into an AI you already use, and tell it what you'd like to play. It \
                 makes a folder with the game in it.",
                &t,
            ))
            .child(
                primary_button("making-game-brief", copy, !self.helper_is_coming(), &t)
                    .debug_selector(|| "making-game-brief".into())
                    .on_click(cx.listener(|this, _, _, cx| this.brief_a_game(cx))),
            )
            .child(helper_text(self.what_the_ai_gets_of_a_game(), &t))
    }

    fn what_the_ai_gets_of_a_game(&self) -> String {
        format!(
            "It says how games work, with a whole example, what this one is called and how to try \
             it.{} Nothing else from here is in it.",
            self.says_folder()
        )
    }

    fn render_play_line(&self, game: &Game, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        if let Some(none) = self.render_no_helper(cx) {
            return body().child(none);
        }
        let Some(line) = self.play_line() else {
            return body();
        };
        let how = self.system.terminal_in_folder();
        let copy = if game.copied {
            "Copied"
        } else {
            "Copy the line"
        };
        body()
            .child(to_do(format!("{how} Then paste this line."), &t))
            .child(line_box("making-play-line", line, &t))
            .child(
                primary_button("making-play-copy", copy, true, &t)
                    .debug_selector(|| "making-play-copy".into())
                    .on_click(cx.listener(|this, _, _, cx| this.copy_play_line(cx))),
            )
            .child(helper_text(
                "It says an address. Open that in your browser: each tab there is another player, \
                 and what's wrong with the game is said there, to copy for your AI. Try only what \
                 you asked for.",
                &t,
            ))
    }
}

fn body() -> Div {
    div().flex().flex_col().items_start().gap(Theme::space(2))
}
