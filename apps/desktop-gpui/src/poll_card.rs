//! A poll on its message (#161), in the kit's look: the question, each option with a
//! live bar, its count and share and a check on yours (one click votes, changes or takes
//! it back), the line under it ("12 votes · Ends in 2 h", or the final result), "See
//! who voted", and the author's menu (Close poll, Edit while nobody has voted, Delete).
//! What it says is client-core's (`polls::present`); a vote shows at once from
//! client-core's overlay and goes back if the server refuses it.

use std::collections::HashMap;

use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseDownEvent,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, point, prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::polls::PollAt;
use yapp_client_core::polls::form::edit_poll_form;
use yapp_client_core::polls::present::{closed_now, percent, status_line_now};
use yapp_domain::{MessageId, PollChoice, PollOptionId, Tone};
use yapp_protocol::polls::{OptionVoters, PollDto};

use crate::command_form::FormFor;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::tone;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem};

/// The widest a poll card gets, so its bars read as a chart.
const CARD_WIDTH: f32 = 420.0;

/// Who voted for what in a poll, as far as it's been fetched.
pub(crate) enum Voters {
    Loading,
    Shown(Vec<OptionVoters>),
    Failed(String),
}

/// The polls whose voters are shown, by message.
pub(crate) type ShownVoters = HashMap<MessageId, Voters>;

/// What the author's menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollAction {
    Close,
    Edit,
    Delete,
}

/// What's marked on an option.
#[derive(Clone, Copy)]
struct Mark {
    /// Your vote is on it.
    picked: bool,
    /// The poll is over and it has the most votes.
    won: bool,
}

impl Shell {
    /// The poll on `row`, drawn in `pane`, if it has one.
    pub(crate) fn render_poll(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let held = row.poll.as_ref()?;
        let at = PollAt {
            channel: self.channel?,
            message: row.id?,
            thread_root: row.thread_root,
        };
        let poll = self.client.poll_shown(at.message, held);
        let t = self.theme;
        let c = t.colors;
        let closed = closed_now(&poll);
        let mine = poll.mine.clone().unwrap_or_default();
        // How the end is shown goes by the tone here: Focus gives the numbers alone.
        let tone = self.tone_here();
        let won = match closed && tone != Tone::Focus {
            true => tone::winners(&poll),
            false => Vec::new(),
        };
        let cheer = (closed && tone == Tone::Play)
            .then(|| tone::cheer(&poll))
            .flatten();
        let voters = self.poll_voters.get(&at.message);
        let options = poll
            .options
            .iter()
            .enumerate()
            .map(|(i, option)| {
                let picked = mine.contains(&option.id);
                let names = match voters {
                    Some(Voters::Shown(all)) => {
                        all.iter().find(|v| v.option_id == option.id).map(names_of)
                    }
                    _ => None,
                };
                let mark = Mark {
                    picked,
                    won: won.contains(&option.id),
                };
                self.render_option(at, &poll, i, mark, closed, names, cx)
            })
            .collect::<Vec<_>>();
        let author = row.author.id == self.client.user_id();
        let menu = (author || self.may_delete(row))
            .then(|| self.render_poll_menu_button(row, pane, at, &poll, closed, author, cx));
        let footer = self.render_poll_footer(at, &poll, cx);
        Some(
            div()
                .id(SharedString::from(format!("poll-{}", at.message)))
                .role(Role::Group)
                .aria_label(SharedString::from(format!("Poll: {}", row.body)))
                .mt(Theme::space(1))
                .w_full()
                .max_w(px(CARD_WIDTH))
                .p(Theme::space(3))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(Theme::space(2))
                        .child(icon(Icon::Poll, 16.0, c.accent).mt(px(2.0)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(t.size.body))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(row.body.clone()),
                        )
                        .children(menu),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(1))
                        .children(options),
                )
                .children(cheer.map(|words| {
                    div()
                        .id(SharedString::from(format!("poll-cheer-{}", at.message)))
                        .role(Role::Note)
                        .aria_label(words.clone())
                        .text_size(px(t.size.body))
                        .font_weight(FontWeight::MEDIUM)
                        .child(words)
                }))
                .child(footer)
                .when_some(
                    match voters {
                        Some(Voters::Loading) => Some("Loading who voted…".to_owned()),
                        Some(Voters::Failed(why)) => Some(why.clone()),
                        _ => None,
                    },
                    |d, line| {
                        d.child(
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child(line),
                        )
                    },
                )
                .into_any_element(),
        )
    }

    /// One option: a bar as wide as its share, the check on yours, its words, its count
    /// and share; a click votes for it or takes your vote back. Under it, who voted for
    /// it, while that's shown.
    #[allow(clippy::too_many_arguments)]
    fn render_option(
        &self,
        at: PollAt,
        poll: &PollDto,
        index: usize,
        Mark { picked, won }: Mark,
        closed: bool,
        names: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(option) = poll.options.get(index) else {
            return div().into_any_element();
        };
        let share = percent(option.votes, poll.voters);
        let votes = match option.votes {
            1 => "1 vote".to_owned(),
            n => format!("{n} votes"),
        };
        let mark = match (picked, poll.choice) {
            (true, _) => icon(Icon::Check, 14.0, c.accent).into_any_element(),
            (false, PollChoice::One) => div()
                .size(px(12.0))
                .m(px(1.0))
                .rounded_full()
                .border_1()
                .border_color(c.muted)
                .into_any_element(),
            (false, PollChoice::Many | PollChoice::Unknown) => div()
                .size(px(12.0))
                .m(px(1.0))
                .rounded(px(t.radius.xs))
                .border_1()
                .border_color(c.muted)
                .into_any_element(),
        };
        let can_vote = !closed && !self.fixture;
        let held = poll.clone();
        let option_id = option.id;
        let spoken = format!(
            "{}, {votes}, {share} percent{}{}",
            option.text,
            if won { ", most votes" } else { "" },
            if picked { ", your vote" } else { "" }
        );
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id(SharedString::from(format!("poll-{}-{index}", at.message)))
                    .role(match poll.choice {
                        PollChoice::One => Role::RadioButton,
                        PollChoice::Many | PollChoice::Unknown => Role::CheckBox,
                    })
                    .aria_label(SharedString::from(spoken))
                    .aria_toggled(picked.into())
                    .when(can_vote, reachable)
                    .relative()
                    .overflow_hidden()
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(if picked { c.accent } else { c.line })
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(relative(share as f32 / 100.0))
                            .bg(c.accent_pill),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .px(Theme::space(2))
                            .py(px(5.0))
                            .text_size(px(t.size.small))
                            .child(mark)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c.text)
                                    .when(won, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(option.text.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(c.soft)
                                    .child(format!("{} · {share}%", option.votes)),
                            ),
                    )
                    .when(can_vote, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.border_color(c.accent))
                            .focus_visible(|s| s.border_color(c.focus_ring))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.vote(at, &held, option_id, !picked, cx)
                            }))
                    }),
            )
            .when_some(names, |d, names| {
                d.child(
                    div()
                        .pl(Theme::space(5))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(names),
                )
            })
            .into_any_element()
    }

    /// Under the options: how many voted and when it ends (or the final result), and
    /// "See who voted" once someone has.
    fn render_poll_footer(&self, at: PollAt, poll: &PollDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let shown = self.poll_voters.contains_key(&at.message);
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_size(px(t.size.caption))
            .text_color(c.muted)
            .child(status_line_now(poll))
            .when(poll.voters > 0 && !self.fixture, |d| {
                d.child("·").child(
                    crate::form::link(
                        SharedString::from(format!("poll-voters-{}", at.message)),
                        if shown {
                            "Hide who voted"
                        } else {
                            "See who voted"
                        },
                        c.accent_text,
                        &t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_voters(at, cx))),
                )
            })
            .into_any_element()
    }

    /// The ⋯ button on a poll, and its menu while it's open.
    #[allow(clippy::too_many_arguments)]
    fn render_poll_menu_button(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        at: PollAt,
        poll: &PollDto,
        closed: bool,
        author: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let open = self.poll_menu == Some(at.message);
        let deletable = self.may_delete(row);
        let mut menu = Menu::new(format!("poll-menu-{}", at.message), "Poll");
        if author && !closed {
            menu = menu.item(MenuItem::new(PollAction::Close, "Close poll").icon(Icon::Limited));
        }
        if author && !closed {
            let editable = poll.voters == 0;
            menu = menu.item(
                MenuItem::new(PollAction::Edit, "Edit")
                    .icon(Icon::Edit)
                    .enabled(editable)
                    .detail(if editable {
                        "The question and options"
                    } else {
                        "Not once someone has voted"
                    }),
            );
        }
        if deletable {
            menu = menu.separator().item(
                MenuItem::new(PollAction::Delete, "Delete")
                    .icon(Icon::Delete)
                    .danger(),
            );
        }
        let row = row.clone();
        div()
            .relative()
            .flex_none()
            .child(
                IconButton::new(
                    SharedString::from(format!("poll-more-{}", at.message)),
                    Icon::More,
                    "Poll options",
                )
                .toggled(open)
                .build(&t)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.poll_menu = match this.poll_menu {
                        Some(m) if m == at.message => None,
                        _ => Some(at.message),
                    };
                    if this.poll_menu.is_some() {
                        this.poll_menu_keys.opened(window, cx);
                    }
                    cx.notify();
                })),
            )
            .when(open, |d| {
                let built = menu
                    .build(
                        &self.poll_menu_keys,
                        |this: &mut Self| &mut this.poll_menu_keys,
                        move |this, event, window, cx| {
                            this.poll_menu = None;
                            match event {
                                MenuEvent::Chose(action) => {
                                    this.poll_action(action, &row, pane, at, window, cx)
                                }
                                MenuEvent::Back | MenuEvent::Dismissed => {
                                    this.focus_composer(window, cx)
                                }
                            }
                            cx.notify();
                        },
                        &t,
                        cx,
                    )
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.poll_menu = None;
                        cx.notify();
                    }));
                d.child(div().absolute().top_full().right_0().child(menu::floating(
                    built,
                    Anchor::TopRight,
                    point(px(0.0), px(4.0)),
                    None,
                )))
            })
            .into_any_element()
    }

    fn poll_action(
        &mut self,
        action: PollAction,
        row: &MessageView,
        pane: ComposeTarget,
        at: PollAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PollAction::Close => self.close_poll(at, cx),
            PollAction::Edit => {
                let Some(poll) = row.poll.as_ref() else {
                    return;
                };
                let options: Vec<String> = poll.options.iter().map(|o| o.text.clone()).collect();
                let form = edit_poll_form(&row.body, &options);
                self.open_form(pane, form, FormFor::EditPoll(at), cx);
                self.focus_composer_of(pane, window, cx);
            }
            PollAction::Delete => self.delete_row(row, window, cx),
        }
    }

    /// Vote for `option` (`on`) or take the vote back: shown at once; if the server
    /// refuses, the poll goes back and the composer says why.
    fn vote(
        &mut self,
        at: PollAt,
        held: &PollDto,
        option: PollOptionId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let held = held.clone();
        let job = self
            .rt
            .spawn(async move { client.vote(at, &held, option, on).await });
        self.after_poll_job(job, "Vote not counted", cx);
        // Who voted is out of date now: fetched again if it's shown.
        if self.poll_voters.contains_key(&at.message) {
            self.fetch_voters(at, cx);
        }
        cx.notify();
    }

    fn close_poll(&mut self, at: PollAt, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.close_poll(at).await });
        self.after_poll_job(job, "Poll not closed", cx);
    }

    /// Say under the composer if `job` failed.
    fn after_poll_job(
        &self,
        job: tokio::task::JoinHandle<yapp_client_core::error::Result<()>>,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => s.show_failure(Some(what), &e, cx),
                    Err(e) => s.show_problem(format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "See who voted": fetch and show them, or hide them again.
    fn toggle_voters(&mut self, at: PollAt, cx: &mut Context<Self>) {
        if self.poll_voters.remove(&at.message).is_none() {
            self.poll_voters.insert(at.message, Voters::Loading);
            self.fetch_voters(at, cx);
        }
        cx.notify();
    }

    fn fetch_voters(&mut self, at: PollAt, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.poll_voters(at).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                // Hidden meanwhile: stays hidden.
                let Some(slot) = s.poll_voters.get_mut(&at.message) else {
                    return;
                };
                *slot = match result {
                    Ok(Ok(voters)) => Voters::Shown(voters),
                    Ok(Err(e)) => Voters::Failed(crate::errors::sentence(&e.to_string())),
                    Err(e) => Voters::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

/// Who voted for an option, as a line: "Ann, Bob and 3 others", or "Nobody".
fn names_of(voters: &OptionVoters) -> String {
    let names: Vec<&str> = voters
        .voters
        .iter()
        .map(|u| {
            if u.display_name.is_empty() {
                u.username.as_str()
            } else {
                u.display_name.as_str()
            }
        })
        .collect();
    match names.as_slice() {
        [] => "Nobody".to_owned(),
        [one] => (*one).to_owned(),
        [all @ .., last] if all.len() < 5 => format!("{} and {last}", all.join(", ")),
        [first @ .., _] => {
            let shown = &first[..4];
            format!("{} and {} others", shown.join(", "), names.len() - 4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    fn voted(names: &[&str]) -> OptionVoters {
        OptionVoters {
            option_id: PollOptionId::new(),
            voters: names
                .iter()
                .map(|n| UserDto {
                    id: UserId::new(),
                    username: n.to_lowercase(),
                    display_name: (*n).to_owned(),
                    avatar: None,
                    bot: false,
                })
                .collect(),
        }
    }

    #[test]
    fn who_voted_reads_as_a_line() {
        assert_eq!(names_of(&voted(&[])), "Nobody");
        assert_eq!(names_of(&voted(&["Ann"])), "Ann");
        assert_eq!(names_of(&voted(&["Ann", "Bob", "Cy"])), "Ann, Bob and Cy");
        assert_eq!(
            names_of(&voted(&["A", "B", "C", "D", "E", "F", "G"])),
            "A, B, C, D and 3 others"
        );
    }
}
