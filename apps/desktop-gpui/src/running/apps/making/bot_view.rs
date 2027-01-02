//! How a bot that answers looks in "Make your own": what people write to it while it's named, and
//! whether it runs and who may use it once it's made.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use time::OffsetDateTime;

use super::bot::{Bot, Kind, Runs, Standing};
use super::naming::{self, NoCommand};
use super::view::{label, status};
use super::{Asked, Making, Say, Start};
use crate::form;
use crate::icons::Icon;
use crate::rich_text::MONO;
use crate::running::apps::status::State;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::in_view::in_view;
use crate::ui::problem::{not_yet, outcome, too_long};

/// Room for a few words of the hint on each line.
const CARD: Pixels = px(168.0);

impl Making {
    // ---- while it's named ----------------------------------------------------------

    /// A panel, a bot that answers, or a game.
    pub(super) fn render_kinds(&self, say: &Say, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let card = |id, glyph, title, hint: &'static str, kind| {
            form::choice_card(
                id,
                glyph,
                title,
                hint.into(),
                say.game.is_none() && say.kind == kind,
                &t,
            )
            .min_w(CARD)
        };
        div()
            .id("making-kinds")
            .role(Role::RadioGroup)
            .aria_label("What do you want to make?")
            .flex()
            // In a narrow window the last one goes below.
            .flex_wrap()
            .gap(Theme::space(2))
            .child(
                card(
                    "making-panel",
                    Icon::Apps,
                    "A panel",
                    "A page beside the chat: a score, a plan, how something is doing.",
                    Kind::Panel,
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose(Kind::Panel, cx))),
            )
            .children(say.bots.then(|| {
                card(
                    "making-bot",
                    Icon::NewMessage,
                    "A bot that answers",
                    "Someone writes \"/plants who needs water?\", and it says who.",
                    Kind::Bot,
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose(Kind::Bot, cx)))
            }))
            .children(say.games.then(|| {
                let (title, hint) = (
                    "A game",
                    "Something to play together, in a window of its own.",
                );
                form::choice_card(
                    "making-game",
                    Icon::Game,
                    title,
                    hint.into(),
                    say.game.is_some(),
                    &t,
                )
                .min_w(CARD)
                .on_click(cx.listener(|this, _, _, cx| this.choose_game(cx)))
            }))
    }

    /// Under its name: what people write to it, and what's awkward about that.
    pub(super) fn render_command(
        &self,
        say: &Say,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let name = say.name.read(cx).text().trim().to_owned();
        let refused = naming::refused(&name, self.any_name).filter(|_| !name.is_empty());
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.extend(refused.map(|why| {
            let line = match naming::too_long(&name) {
                // Its count changes at each key.
                Some(_) => too_long(why, &t),
                None => not_yet(why, &t),
            };
            line.id("making-refused").into_any_element()
        }));
        let command = say.command_now(cx);
        if say.shows_command(cx) {
            let field = form::field("What do people write?", &say.command, &t, window, cx);
            parts.push(field.into_any_element());
        }
        match command {
            Ok(command) => {
                let change = (!say.shows_command(cx)).then(|| {
                    form::link("making-command", "Change", t.colors.accent_text, &t)
                        .aria_label("Change what people write")
                        .debug_selector(|| "making-command".into())
                        .on_click(cx.listener(|this, _, window, cx| this.say_command(window, cx)))
                });
                let line = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(people_write(&command, &t))
                    .children(change);
                parts.push(line.into_any_element());
                let awkward = naming::awkward(&command, &say.others.commands);
                let awkward = awkward.map(|why| outcome(Ok(why), &t).id("making-awkward"));
                parts.extend(awkward.map(|line| line.into_any_element()));
            }
            Err(NoCommand::Unnamed) => {
                let line = "Its name is also what people write to it.";
                parts.push(helper_text(line, &t).into_any_element());
            }
            // Nothing is wrong yet: there's one more thing to say.
            Err(no @ NoCommand::NotFromName) => parts.push(
                outcome(Ok(no.says()), &t)
                    .id("making-command-more")
                    .into_any_element(),
            ),
            Err(no) => parts.push(
                not_yet(no.says(), &t)
                    .id("making-command-not")
                    .into_any_element(),
            ),
        }
        parts
    }

    /// Whether its answers may be for everyone.
    pub(super) fn render_answers(&self, say: &Say, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let name = "Who sees its answers?";
        let card = |id, glyph, title, hint: &'static str, everyone| {
            form::choice_card(id, glyph, title, hint.into(), say.writes == everyone, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.answers_everyone(everyone, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(label(name, &t))
            .child(
                div()
                    .id("making-answers")
                    .role(Role::RadioGroup)
                    .aria_label(name)
                    .flex()
                    .gap(Theme::space(2))
                    .child(card(
                        "making-asker",
                        Icon::PrivateChannel,
                        "Whoever asked",
                        "The others there don't see it. You can change this later.",
                        false,
                    ))
                    .child(card(
                        "making-everyone",
                        Icon::Members,
                        "Everyone there too",
                        "It can answer in the chat, where all can read it.",
                        true,
                    )),
            )
    }

    /// What making the bot does.
    pub(super) fn what_a_bot_gets(&self, called: &str) -> String {
        format!(
            "This adds a bot{called} to {}. It can't read the chat: it only gets what people write \
             to it, and who wrote it. Your program can keep both. At first nobody but you can use \
             it.",
            self.workspace_name
        )
    }

    // ---- once it's made ------------------------------------------------------------

    /// Its step to try it: whether it runs, and the way to it.
    pub(super) fn render_trying(
        &self,
        start: &Start,
        bot: &Bot,
        cx: &mut Context<Self>,
    ) -> (String, bool, Div) {
        let t = self.theme;
        let runs = self.runs(start, bot, cx);
        let now = runs == Runs::Now && start.asked == Asked::Fine && bot.standing == Standing::May;
        let place = self.tried_in(bot).and_then(|channel| self.name_of(channel));
        let title = match place {
            Some(place) => format!("Try it in {place}"),
            None => "Try it".to_owned(),
        };
        let line = match (start.asked, bot.standing, runs) {
            (Asked::NoAnswer, ..) => "It isn't known now whether it's running.".to_owned(),
            (_, Standing::NotYours, _) => {
                "You no longer manage apps here, so it answers nobody. Someone who does can help."
                    .to_owned()
            }
            (_, Standing::Off(State::SwitchedOff), _) => {
                "Whoever runs this server switched it off, so it answers nobody.".to_owned()
            }
            (_, Standing::Off(_), _) => {
                "It's switched off here, so it answers nobody. Enable it on its card in Apps."
                    .to_owned()
            }
            (_, _, Runs::Unknown) => "Looking whether it's running…".to_owned(),
            (_, _, Runs::NotYet) => "Waiting for your computer…".to_owned(),
            (_, _, Runs::Now) => "It's running.".to_owned(),
            (_, _, Runs::Since(at)) => format!(
                "Not running since {}. Start it again on your computer.",
                self.day_and_clock(at)
            ),
        };
        let color = match now {
            true => t.colors.success,
            false => t.colors.text,
        };
        let channel = self.tried_in(bot);
        let nowhere = match (&bot.made, now && channel.is_none()) {
            (Some(made), true) => Some(format!(
                "There's no open channel here to try it in. In a private one it's in, write \
                 /{}.",
                made.command
            )),
            _ => None,
        };
        let try_it = (now && channel.is_some()).then(|| {
            primary_button("making-try", "Try it", true, &t)
                .debug_selector(|| "making-try".into())
                .on_click(cx.listener(|this, _, _, cx| this.try_bot(cx)))
        });
        let command = bot
            .made
            .as_ref()
            .map(|made| people_write(&made.command, &t));
        let body = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(
                status("making-running", line)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color),
            )
            .children(command)
            .children(try_it)
            .children(nowhere.map(|line| status("making-nowhere", line)))
            .child(helper_text(
                "While its computer is off or asleep, it doesn't answer.",
                &t,
            ));
        (title, now, body)
    }

    /// Its step to let everyone use it.
    pub(super) fn render_who(
        &self,
        start: &Start,
        bot: &Bot,
        cx: &mut Context<Self>,
    ) -> (String, bool, Div) {
        let t = self.theme;
        let everyone = bot.made.as_ref().map(|made| !made.trying);
        let place = &self.workspace_name;
        // What's in its way comes first, as in the step to try it.
        let line = match (start.asked, bot.standing, everyone) {
            (Asked::NoAnswer | Asked::Gone, ..) => "It isn't known now who can use it.".to_owned(),
            (_, Standing::NotYours, _) => {
                "Nobody can use it while you don't manage apps here.".to_owned()
            }
            (_, _, None) => "Looking who can use it…".to_owned(),
            (_, Standing::Off(_), Some(true)) => {
                format!("Everyone in {place} can use it once it's on again.")
            }
            (_, Standing::Off(_), Some(false)) => {
                "Only you can use it, once it's on again.".to_owned()
            }
            (_, Standing::May, Some(true)) => format!("Everyone in {place} can use it."),
            (_, Standing::May, Some(false)) if self.yes_waits => {
                "Letting everyone use it…".to_owned()
            }
            (_, Standing::May, Some(false)) => {
                "Only you can use it, and only you see what it answers.".to_owned()
            }
        };
        let clear = start.asked == Asked::Fine && bot.standing == Standing::May;
        let everyone = everyone.filter(|_| clear);
        let stop = (everyone == Some(true)).then(|| {
            helper_text(
                "To stop it for a while, disable it on its card in Apps.",
                &t,
            )
        });
        let open = (everyone == Some(false) && !self.yes_waits).then(|| {
            secondary_button("making-everyone-uses", LET_EVERYONE, &t)
                .debug_selector(|| "making-everyone-uses".into())
                .on_click(cx.listener(|this, _, _, cx| this.ask_to_open(cx)))
        });
        let body = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(status("making-who", line))
            .children(stop)
            .children(open);
        ("Let others use it".to_owned(), everyone == Some(true), body)
    }

    pub(super) fn render_remove(&self, start: &Start, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // Quiet: it isn't one of the steps.
        let label = format!("Uninstall {}", start.name);
        let remove = form::link("making-remove", label, t.colors.danger, &t)
            .debug_selector(|| "making-remove".into())
            .on_click(cx.listener(|this, _, _, cx| this.ask_to_remove(cx)));
        let part = div()
            .flex()
            .pt(Theme::space(3))
            .border_t_1()
            .border_color(t.colors.line)
            .child(remove);
        in_view("making-remove-part", part).into_any_element()
    }

    fn runs(&self, start: &Start, bot: &Bot, cx: &gpui::App) -> Runs {
        let runs = bot.runs(cx.background_executor().now(), OffsetDateTime::now_utc());
        let over_here = self.here.as_ref().and_then(|here| here.over_at(start, cx));
        let heard_at = bot.made.as_ref().and_then(|made| made.heard_at);
        match (runs, over_here, heard_at) {
            // The server notices later. Another computer may have started it since.
            (Runs::Now, Some(over), Some(heard)) if heard <= over + AT_ONCE => Runs::Since(over),
            _ => runs,
        }
    }
}

/// The server may hear the last of it a moment after it's over here.
const AT_ONCE: time::Duration = time::Duration::seconds(5);

const LET_EVERYONE: &str = "Let everyone use it";

/// "People write /plants", as it's to be read while it's typed.
fn people_write(command: &str, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    status_of(format!("People write /{command}"))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(Theme::space(2))
        .child("People write")
        .child(
            div()
                .min_w_0()
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .bg(c.sidebar)
                .border_1()
                .border_color(c.line)
                .font_family(MONO)
                .text_color(c.accent_text)
                .child(format!("/{command}")),
        )
}

fn status_of(line: String) -> Stateful<Div> {
    div()
        .id("making-people-write")
        .role(Role::Status)
        .aria_label(SharedString::from(line))
}
