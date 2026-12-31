//! How starting it from this page looks: the folder, Start and Stop, how it goes and what it says.

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_domain::with_hidden_characters_written_out;
use yapp_helper_program::going::End;
use yapp_helper_program::talk::Over;

use super::here::Here;
use super::view::status;
use super::{Code, Making, Start};
use crate::form;
use crate::going_here::{One, State};
use crate::rich_text::MONO;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::check_box::check_row;
use crate::ui::focus::reachable;
use crate::ui::problem::problem;
use crate::ui::scroll_keys::{self, scrolls};

/// What it says has so much room, and scrolls.
const SAYS_HEIGHT: f32 = 180.0;

impl Making {
    /// Its step to start it, with a button.
    pub(super) fn render_here(&self, here: &Here, start: &Start, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let one = here.one(start, cx);
        let said = one.map(One::said).filter(|said| !said.is_empty());
        let state = one.map(|one| one.state.clone());
        let goes = state.as_ref().is_some_and(|state| !state.is_over());
        let folder = here.folder(start, cx);
        let was_here = here.going.read(cx).yes_to(start.installation).is_some();
        let linked = match start.code_now() {
            Code::Linked(computer) | Code::Used(computer) if !goes && !was_here => {
                Some(format!("It's linked to {}.", computer.name))
            }
            _ => None,
        };
        let linked = linked.map(|line| status("making-linked", line));
        let body = div().flex().flex_col().items_start().gap(Theme::space(2));
        let body = body.children(linked);
        let Some(folder) = folder else {
            return body
                .child("Your AI made a folder with two files in it. Show YAPP where it is.")
                .child(
                    primary_button("making-folder", "Choose the folder", true, &t)
                        .debug_selector(|| "making-folder".into())
                        .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                )
                .child(self.render_by_line(cx));
        };
        let folder = with_hidden_characters_written_out(&folder.display().to_string());
        let shows_folder = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .id("making-in-folder")
                    .role(Role::Label)
                    .aria_value(SharedString::from(format!("In the folder {folder}")))
                    .min_w_0()
                    .text_color(t.colors.muted)
                    .child(folder),
            )
            .children((!goes).then(|| {
                form::link("making-folder", "Choose another", t.colors.accent_text, &t)
                    .aria_label("Choose another folder")
                    .debug_selector(|| "making-folder".into())
                    .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx)))
            }));
        let open = here.open.unwrap_or(state.as_ref().is_some_and(shows_why));
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(Theme::space(2))
            .child(self.render_start_or_stop(here, state.as_ref(), cx))
            .children(said.is_some().then(|| {
                secondary_button("making-says", "What it says", &t)
                    .debug_selector(|| "making-says".into())
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(here) = &mut this.here {
                            here.open = Some(!open);
                            here.scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }))
            }));
        let said = said.filter(|_| open);
        let said = said.map(|said| self.render_says(here, said, cx));
        let yes = here.going.read(cx).yes_to(start.installation);
        let with_yapp = yes.map(|yes| {
            check_row("making-with-yapp", WITH_YAPP, yes.with_yapp, &t)
                .debug_selector(|| "making-with-yapp".into())
                .on_click(cx.listener(|this, _, _, cx| this.flip_with_yapp(cx)))
        });
        body.children(state.and_then(|state| self.render_how(&state, start)))
            .child(shows_folder)
            .child(buttons)
            .children(here.problem.clone().map(|why| problem(why, &t)))
            .children(said)
            .child(helper_text(WHILE_OPEN, &t))
            .children(with_yapp)
            .children((!goes).then(|| self.render_by_line(cx)))
    }

    fn render_start_or_stop(
        &self,
        here: &Here,
        state: Option<&State>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        match state.filter(|state| !state.is_over()) {
            None => {
                let ready = !here.looking && !self.is_asking();
                primary_button("making-start", "Start", ready, &t)
                    .debug_selector(|| "making-start".into())
                    .on_click(cx.listener(|this, _, _, cx| this.start_here(cx)))
            }
            Some(state) => {
                let stopping = *state == State::Stopping;
                secondary_button("making-stop", "Stop", &t)
                    .debug_selector(|| "making-stop".into())
                    .opacity(if stopping { 0.6 } else { 1.0 })
                    .on_click(cx.listener(|this, _, _, cx| this.stop_here(cx)))
            }
        }
    }

    /// Whether it runs, or why it doesn't.
    fn render_how(&self, state: &State, start: &Start) -> Option<Stateful<Div>> {
        let c = self.theme.colors;
        let noun = start.kind().noun();
        let (line, color) = match state {
            State::Starting => ("Starting…".to_owned(), c.text),
            State::Running => ("Running".to_owned(), c.success),
            State::Stopping => ("Stopping…".to_owned(), c.text),
            State::Again(seconds) => (
                format!("It stopped by itself. It starts again in {seconds} seconds."),
                c.text,
            ),
            State::Over(End::Stopped) => return None,
            State::Over(End::Broke) => (
                "It stopped by itself again and again, so YAPP doesn't start it any more.".into(),
                c.danger,
            ),
            State::Over(End::DidntStart(why)) => (format!("It didn't start: {why}"), c.danger),
            State::Over(End::Over(Over::Changed)) => (
                format!("Your {noun} starts something else than before. Press Start to see what."),
                c.text,
            ),
            State::Over(End::Over(Over::Busy)) => (
                "What's in this folder runs already: in a terminal, or in another YAPP. Stop it \
                 there first."
                    .into(),
                c.danger,
            ),
            State::Over(End::Over(Over::Said)) => {
                ("It doesn't run. This is why:".to_owned(), c.danger)
            }
        };
        let how = status("making-how", line).debug_selector(|| "making-how".into());
        Some(how.font_weight(FontWeight::MEDIUM).text_color(color))
    }

    /// The last of what it said.
    fn render_says(&self, here: &Here, said: String, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let c = t.colors;
        let copy = match here.copied {
            true => "Copied",
            false => "Copy for your AI",
        };
        let said = SharedString::from(said);
        let rows = div()
            .id("making-said")
            .debug_selector(|| "making-said".into())
            .key_context(scroll_keys::KEY_CONTEXT)
            .role(Role::Label)
            .aria_value(said.clone())
            .w_full()
            .max_h(px(SAYS_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&here.scroll)
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.sidebar)
            .font_family(MONO)
            .child(said);
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(scrolls(reachable(rows), &here.scroll))
            .child(
                secondary_button("making-copy-said", copy, &t)
                    .debug_selector(|| "making-copy-said".into())
                    .on_click(cx.listener(|this, _, _, cx| this.copy_what_it_says(cx))),
            )
            .child(helper_text(
                "It stays on this computer. What people wrote to it can be in it.",
                &t,
            ))
    }

    fn render_by_line(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        form::link("making-by-line", BY_LINE, t.colors.muted, &t)
            .debug_selector(|| "making-by-line".into())
            .on_click(cx.listener(|this, _, _, cx| this.turn_to_line(true, cx)))
    }

    /// The way back from the line, if there's one.
    pub(super) fn render_by_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let t = self.theme;
        self.here.as_ref().map(|_| {
            form::link("making-by-button", BY_BUTTON, t.colors.muted, &t)
                .debug_selector(|| "making-by-button".into())
                .on_click(cx.listener(|this, _, _, cx| this.turn_to_line(false, cx)))
        })
    }
}

/// Then what it said is open by itself.
fn shows_why(state: &State) -> bool {
    matches!(state, State::Over(End::Broke | End::Over(Over::Said)))
}

const WITH_YAPP: &str = "Start it when YAPP starts";
const WHILE_OPEN: &str = "It runs while YAPP is open.";
const BY_LINE: &str = "Use another computer, or Terminal";
const BY_BUTTON: &str = "Start it here with a button instead";
