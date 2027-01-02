//! How "Make your own" looks: what it's to be, then the three steps that get it going.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use super::line::System;
use super::{Asked, Code, Helper, Kind, Making, Say, Start, Step};
use crate::form;
use crate::going_here::State;
use crate::icons::{Icon, icon};
use crate::rich_text::MONO;
use crate::segmented::{segment, segmented};
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button, secondary_button_if};
use crate::ui::check_box::check_row;
use crate::ui::in_view::in_view;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::updates;

/// What lets a bot write in the chat, by the one name it has: here, on the app's card, and in
/// what the helper on their computer says when it's off.
pub(in crate::running::apps) const WRITES: &str = "Write messages in the chat";

/// As wide as words are read well.
const WIDTH: f32 = 520.0;
/// A step's number, or its tick.
const MARK: f32 = 20.0;

impl Render for Making {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.keys_here) {
            window.focus(&self.focus, cx);
        }
        let t = self.theme;
        let parts = match &self.step {
            Step::Say(say) => self.render_say(say, window, cx),
            Step::Start(start) => self.render_start(start, cx),
        };
        div()
            .id("making")
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(self.title())
            .max_w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.small))
            .children(parts)
    }
}

/// Where another kind of computer is to run it.
const ELSEWHERE: &str = "On that computer, open this page in YAPP and copy the line there. YAPP puts \
                         what it starts in place.";

type Does = fn(&mut Making, &mut Context<Making>);

impl Making {
    // ---- what it's to be -----------------------------------------------------------

    fn render_say(&self, say: &Say, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        if let Some(game) = &say.game {
            return self.render_game(say, game, window, cx);
        }
        let place = say.place();
        let private = place
            .filter(|place| place.private)
            .map(|place| match say.kind {
                Kind::Panel => format!("It gets to see {}, to show its panel there.", place.name),
                Kind::Bot => format!("It becomes a member of {}, to answer there.", place.name),
            });
        let open = (say.kind == Kind::Bot && private.is_none())
            .then(|| "You try it there first. It works in every open channel here.".to_owned());
        let private = private.or(open).map(|line| helper_text(line, &t));
        let bot = say.kind == Kind::Bot;
        let under_name = match bot {
            true => self.render_command(say, window, cx),
            false => vec![helper_text("The name on its tab.", &t).into_any_element()],
        };
        let name = div()
            .flex()
            .flex_col()
            .gap(Theme::space(if bot { 2 } else { 1 }))
            .child(form::field("What's it called?", &say.name, &t, window, cx))
            .children(under_name);
        let place = div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(label("Where does it go?", &t))
            .child(say.picker.clone())
            .children(private);
        let writes = match say.kind {
            Kind::Panel => check_row("making-writes", WRITES, say.writes, &t)
                .debug_selector(|| "making-writes".into())
                .on_click(cx.listener(|this, _, _, cx| this.flip_writes(cx)))
                .into_any_element(),
            Kind::Bot => self.render_answers(say, cx).into_any_element(),
        };
        let button = match self.is_asking() {
            true => "Making it…",
            false => "Make it",
        };
        let button = primary_button("making-make", button, !self.is_asking(), &t)
            .debug_selector(|| "making-make".into())
            .on_click(cx.listener(|this, _, _, cx| this.make(cx)));
        let does = match (say.kind, say.bots) {
            (Kind::Panel, false) => "what it should show",
            (Kind::Panel | Kind::Bot, _) => "what it should do",
        };
        let kinds = (say.bots || say.games)
            .then(|| in_view("making-kinds-part", self.render_kinds(say, cx)).into_any_element());
        let quiet = match say.kind {
            Kind::Panel => "the panel goes quiet",
            Kind::Bot => "the bot doesn't answer",
        };
        let first = helper_text(
            format!(
                "You say {does}, an AI you already use writes it, and a computer of yours keeps \
                 it going. You don't need to know how to code."
            ),
            &t,
        );
        let parts = vec![
            in_view("making-name-part", name).into_any_element(),
            in_view("making-place-part", place).into_any_element(),
            in_view(
                "making-system-part",
                self.render_system(cx).child(helper_text(
                    format!("This one is fine to start with. While it sleeps or is off, {quiet}."),
                    &t,
                )),
            )
            .into_any_element(),
            in_view("making-writes-part", writes).into_any_element(),
            in_view(
                "making-end-part",
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(Theme::space(3))
                    .child(
                        div()
                            .text_color(t.colors.muted)
                            .child(self.what_it_gets(say, cx)),
                    )
                    .children(self.problem.clone().map(|why| problem(why, &t)))
                    .child(button),
            )
            .into_any_element(),
        ];
        std::iter::once(first.into_any_element())
            .chain(kinds)
            .chain(parts)
            .collect()
    }

    /// Which kind of computer keeps it going.
    fn render_system(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let choices = System::ALL.map(|system| {
            segment(system.label(), system.label(), self.system == system, &t).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.system = system;
                    cx.notify();
                }),
            )
        });
        let name = "Which computer keeps it going?";
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(label(name, &t))
            .child(segmented("making-system", name, &t).children(choices))
    }

    /// What pressing the button does, in words that follow what's chosen.
    pub(super) fn what_it_gets(&self, say: &Say, cx: &gpui::App) -> String {
        let name = say.name.read(cx).text().trim().to_owned();
        let called = match name.is_empty() {
            true => String::new(),
            false => format!(" called {name}"),
        };
        if say.kind == Kind::Bot {
            return self.what_a_bot_gets(&called);
        }
        let may = match say.writes {
            true => {
                "It can show panels and write messages in the channels it can see. It can't read \
                 messages."
            }
            false => {
                "It can show panels in the channels it can see. It can't read or write messages."
            }
        };
        format!("This adds a bot{called} to {}. {may}", self.workspace_name)
    }

    // ---- getting it going ----------------------------------------------------------

    fn render_start(&self, start: &Start, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        if start.asked == Asked::Gone {
            let gone = format!("{} isn't here any more.", start.name);
            return vec![status("making-gone", gone).into_any_element()];
        }
        let code = start.code_now();
        let linked = matches!(code, Code::Linked(_) | Code::Used(_));
        let came = start.came_from().is_some();
        let away = (start.asked == Asked::NoAnswer).then(|| {
            let line = "Can't reach the server now. This goes on once it's back.".to_owned();
            status("making-away", line)
                .text_color(t.colors.muted)
                .into_any_element()
        });
        let write = (
            "Have your AI write it".to_owned(),
            linked,
            self.render_brief(start, cx),
        );
        let begin = match self.is_started_here() {
            Some(here) => {
                let runs = here
                    .one(start, cx)
                    .is_some_and(|o| o.state == State::Running);
                (linked || runs, self.render_here(here, start, cx))
            }
            None => {
                let back = self.render_by_button(cx);
                (linked, self.render_line(code, cx).children(back))
            }
        };
        let begin = ("Start it".to_owned(), begin.0, begin.1);
        let steps = match &start.bot {
            None => {
                let see = (self.see_it(start), came, self.render_running(start, cx));
                vec![write, begin, see]
            }
            Some(bot) => {
                let trying = self.render_trying(start, bot, cx);
                let who = self.render_who(start, bot, cx);
                match start.just_made {
                    true => vec![write, begin, trying, who],
                    // They come back to see how it is: that's first.
                    false => vec![trying, who, begin, write],
                }
            }
        };
        let numbered = start.bot.is_none() || start.just_made;
        let steps = steps
            .into_iter()
            .enumerate()
            .map(|(i, (title, done, body))| {
                let part = step(i + 1, numbered, title, done, body, &t);
                in_view(("making-step", i + 1), part).into_any_element()
            });
        let remove = (start.bot.is_some()).then(|| self.render_remove(start, cx));
        away.into_iter()
            .chain(steps)
            .chain(
                (self.problem.clone())
                    .map(|why| in_view("making-problem", problem(why, &t)).into_any_element()),
            )
            .chain(remove)
            .collect()
    }

    /// What to give the AI.
    fn render_brief(&self, start: &Start, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let copy = match start.briefed == Some(self.system) {
            true => "Copied",
            false => "Copy for your AI",
        };
        let what = match start.kind() {
            Kind::Panel => "what the panel should show",
            Kind::Bot => "what people will write and what the bot should answer",
        };
        let known = start.bot.as_ref().is_none_or(|bot| bot.made.is_some());
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(to_do(
                format!(
                    "Paste this into an AI you already use, and tell it {what}. It makes a \
                     folder with two files in it."
                ),
                &t,
            ))
            .child(
                primary_button("making-brief", copy, known && !self.helper_is_coming(), &t)
                    .debug_selector(|| "making-brief".into())
                    .on_click(cx.listener(|this, _, _, cx| this.brief(cx))),
            )
            .child(helper_text(self.what_the_ai_gets(start.kind()), &t))
    }

    /// That the text names a folder of this computer, if it does.
    pub(super) fn says_folder(&self) -> String {
        let folder = self.helper_here().and_then(|h| h.says_folder.as_ref());
        let folder = folder.map(|folder| {
            let folder = folder.display();
            format!(" To check it, the folder of YAPP's helper is in it too: {folder}.")
        });
        folder.unwrap_or_default()
    }

    /// What's in the text for the AI, all of it.
    fn what_the_ai_gets(&self, kind: Kind) -> String {
        let (how, this) = match kind {
            Kind::Panel => ("how panels work", "where it goes"),
            Kind::Bot => ("how such bots work", "what people write to it"),
        };
        format!(
            "It says {how}, what this one is called, {this}, which kind of computer runs it and \
             how to check it.{} Nothing else from here is in it.",
            self.says_folder()
        )
    }

    /// The line that links a computer and starts the program there, and what became of its code.
    fn render_line(&self, code: Code<'_>, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let body = div().flex().flex_col().items_start().gap(Theme::space(2));
        match code {
            Code::Waits(until) => {
                let body = body.child(self.render_system(cx));
                if self.system != System::this_one() {
                    return body.child(to_do(ELSEWHERE, &t));
                }
                if let Some(none) = self.render_no_helper(cx) {
                    return body.child(none);
                }
                let Some(line) = self.line() else {
                    let why = "This server sent something that doesn't belong in a terminal.";
                    return body.child(problem(why, &t));
                };
                let how = self.system.terminal_in_folder();
                body.child(to_do(format!("{how} Then paste this line."), &t))
                    .child(line_box("making-line", line.clone(), &t))
                    .child(
                        buttons()
                            .child(self.render_copy(&line, cx))
                            .child(self.render_new_code(cx)),
                    )
                    .child(helper_text(
                        format!(
                            "The code in it works once, until {}. After that, press New code.",
                            self.clock(until)
                        ),
                        &t,
                    ))
                    .child(helper_text(
                        "This runs what your AI wrote on this computer. Start only what you asked \
                         for.",
                        &t,
                    ))
            }
            Code::None => body
                .child(to_do("A code links the computer that keeps it going.", &t))
                .child(self.render_new_code(cx)),
            Code::Over => body
                .child(status(
                    "making-code",
                    "The code ran out. Make a new one.".to_owned(),
                ))
                .child(self.render_new_code(cx)),
            Code::Used(computer) => body
                .child(status(
                    "making-code",
                    format!(
                        "The code was used, by {} at {}. Not your computer? Make a new code and \
                         start it again: that ends the other one.",
                        computer.name,
                        self.clock(computer.linked_at)
                    ),
                ))
                .child(self.render_new_code(cx)),
            Code::Linked(computer) => {
                let linked = format!("It's linked to {}.", computer.name);
                let again = match (self.render_no_helper(cx), self.line()) {
                    (Some(none), _) => div().child(to_do(linked, &t)).child(none),
                    (None, None) => div().child(to_do(format!("{linked} {ELSEWHERE}"), &t)),
                    (None, Some(line)) => {
                        let how = self.system.terminal_in_folder();
                        let says = format!(
                            "{linked} To start it there again, open this page on that computer. \
                             {how} Then paste this line."
                        );
                        div()
                            .child(to_do(says, &t))
                            .child(line_box("making-again", line.clone(), &t))
                            .child(buttons().child(self.render_copy(&line, cx)))
                    }
                };
                let again = again.flex().flex_col().gap(Theme::space(2));
                body.child(again.w_full())
                    .child(to_do(
                        "To move it to another computer, make a code. That ends the other one.",
                        &t,
                    ))
                    .child(self.render_new_code(cx))
            }
        }
    }

    fn render_copy(&self, line: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let copied =
            matches!(&self.step, Step::Start(start) if start.copied.as_deref() == Some(line));
        let copy = if copied { "Copied" } else { "Copy the line" };
        primary_button("making-copy", copy, true, &self.theme)
            .debug_selector(|| "making-copy".into())
            .on_click(cx.listener(|this, _, _, cx| this.copy_line(cx)))
    }

    /// Why there's no line yet, and what to do. The panel itself is fine.
    pub(super) fn render_no_helper(&self, cx: &mut Context<Self>) -> Option<Div> {
        // What was made is fine without it.
        let fine = match &self.step {
            Step::Start(start) => format!("Your {} is there. ", start.kind().noun()),
            Step::Say(_) => String::new(),
        };
        let (line, does) = match &self.helper {
            Helper::There(_) => return None,
            Helper::Coming { .. } => ("Getting YAPP's helper ready…".to_owned(), None),
            Helper::Missing => {
                let line = format!(
                    "{fine}What starts it is a small helper that didn't come with \
                     this YAPP. {}",
                    updates::HOW_TO_GET_IT
                );
                let open =
                    |_: &mut Self, cx: &mut Context<Self>| cx.open_url(updates::DOWNLOAD_PAGE);
                (line, Some((updates::GO_TO_DOWNLOAD, open as Does)))
            }
            Helper::Failed(why) => {
                let line = format!(
                    "{fine}YAPP's helper, which starts it, couldn't be put on this \
                     computer: {why}."
                );
                (line, Some(("Try again", Making::get_helper as Does)))
            }
        };
        let button = does.map(|(name, does)| {
            secondary_button("making-helper", name, &self.theme)
                .debug_selector(|| "making-helper".into())
                .on_click(cx.listener(move |this, _, _, cx| does(this, cx)))
        });
        let said = div().flex().flex_col().items_start().gap(Theme::space(2));
        Some(
            said.child(status("making-no-helper", line))
                .children(button),
        )
    }

    fn render_new_code(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let waits = self.is_asking();
        secondary_button_if(!waits, "making-new-code", "New code", &self.theme)
            .debug_selector(|| "making-new-code".into())
            .on_click(cx.listener(|this, _, _, cx| this.new_code(cx)))
    }

    /// "See it in #volleyball", where that's known.
    fn see_it(&self, start: &Start) -> String {
        match self.place_of(start) {
            Some(place) => format!("See it in {place}"),
            None => "See it".to_owned(),
        }
    }

    fn render_running(&self, start: &Start, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let line = match start.came_from() {
            Some(computer) => format!("{} has sent its page.", computer.name),
            None => "Waiting for it to start…".to_owned(),
        };
        let there = start.link.as_ref().is_some_and(|link| link.panel.is_some());
        let open = (there && start.came_from().is_some()).then(|| {
            primary_button("making-open", "Open it", true, &t)
                .debug_selector(|| "making-open".into())
                .on_click(cx.listener(|this, _, _, cx| this.open(cx)))
        });
        let note = match there {
            true => "Only you see it until you show it to everyone.",
            false => "Its panel is in no channel now. Add it from a channel's Details.",
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(status("making-running", line))
            .children(open)
            .child(helper_text(note, &t))
    }
}

/// A step: its number, or a tick once it's done, what it is, and what to do. Where they aren't
/// gone through in turn they aren't `numbered`, and have only what it is and what to do.
pub(super) fn step(
    n: usize,
    numbered: bool,
    title: String,
    done: bool,
    body: Div,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let mark = || {
        div()
            .flex_none()
            .size(px(MARK))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| match done {
                true => d.bg(c.act).child(icon(Icon::Check, 12.0, c.on_act)),
                false => d
                    .border_1()
                    .border_color(c.line)
                    .text_color(c.muted)
                    .child(n.to_string()),
            })
    };
    let said = match (numbered, done) {
        (true, true) => format!("Step {n}, done: {title}"),
        (true, false) => format!("Step {n}: {title}"),
        (false, _) => title.clone(),
    };
    div()
        .id(("making-step", n))
        .role(Role::Group)
        .aria_label(SharedString::from(said))
        .flex()
        .gap(Theme::space(3))
        .children(numbered.then(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(
                    div()
                        .text_size(px(t.size.body))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(body),
        )
}

/// What to do in a step, in the colour of the text around it.
#[track_caller]
pub(super) fn to_do(words: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    note(words, t).text_color(t.colors.text)
}

/// A line to paste into a terminal, all of it to be seen.
pub(super) fn line_box(id: &'static str, line: String, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let line = SharedString::from(line);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Label)
        .aria_value(line.clone())
        .w_full()
        .px(Theme::space(3))
        .py(Theme::space(2))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.sidebar)
        .font_family(MONO)
        .child(line)
}

/// A line that a screen reader is told of when it changes.
pub(super) fn status(id: &'static str, line: String) -> Stateful<Div> {
    let line = SharedString::from(line);
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(line.clone())
        .child(line)
}

pub(super) fn label(text: &'static str, t: &Theme) -> Div {
    div()
        .text_size(px(t.size.small))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn buttons() -> Div {
    div().flex().flex_wrap().gap(Theme::space(2))
}
