//! How the comments beside a page are drawn.

use gpui::{
    AnyElement, Context, Div, Entity, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::format::rendered;
use yapp_domain::DocCommentId;
use yapp_protocol::docs_comments::{DocCommentDto, DocThreadDto};

use super::super::here::{face, name_of};
use super::super::nameable::Nameable;
use super::super::person::is_someone;
use super::{Asked, Comments, CommentsEvent, Place};
use crate::form::link;
use crate::icons::{Icon, icon};
use crate::rich_text::RichColors;
use crate::selectable_text::SelectableText;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::button::{ghost_button, ghost_button_if, not_yet, primary_button};
use crate::ui::card_parts::framed;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::in_view::follow;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::waiting::loading;

/// How large the picture of who wrote something is.
const FACE: f32 = 20.0;
/// Why a thread's buttons do nothing for a moment.
const WAITS: &str = "Waiting for the server";
/// So much of the words a thread is about is shown.
const QUOTED: usize = 80;

/// What's in the list, in order.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Listed {
    Thread(DocCommentId),
    /// Shows or hides the closed ones, which come after it.
    Done(usize),
}

impl Listed {
    pub(super) fn is(&self, thread: DocCommentId) -> bool {
        *self == Listed::Thread(thread)
    }
}

/// `words` on one line, cut off where they get long.
fn quoted(words: &str) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(QUOTED) {
        Some((end, _)) => format!("“{}…”", words[..end].trim_end()),
        None => format!("“{words}”"),
    }
}

fn author_of(comment: &DocCommentDto) -> SharedString {
    match &comment.author {
        Some(_) => name_of(comment.author.as_ref()),
        None => "Deleted account".into(),
    }
}

fn ms(at: OffsetDateTime) -> i64 {
    at.unix_timestamp().saturating_mul(1000)
}

/// An id for a control of the comment or thread `of`.
fn id(what: &str, of: DocCommentId) -> SharedString {
    format!("{what}-{of}").into()
}

impl Comments {
    /// The open threads, then the closed ones if they're shown.
    pub(super) fn listed(&self) -> Vec<Listed> {
        let (done, open): (Vec<_>, Vec<_>) = self.threads.iter().partition(|t| t.done_at.is_some());
        let thread = |t: &DocThreadDto| Listed::Thread(t.id);
        let mut all: Vec<Listed> = open.into_iter().map(thread).collect();
        if !done.is_empty() {
            all.push(Listed::Done(done.len()));
            if self.shows_done {
                all.extend(done.into_iter().map(thread));
            }
        }
        all
    }

    fn ask_for_pictures(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.images.set_scale(window.scale_factor());
        let comments = self.threads.iter().flat_map(|t| &t.comments);
        let authors = comments.filter_map(|c| c.author.as_ref());
        let faces: Vec<_> = authors.filter_map(|user| user.avatar).collect();
        for picture in faces {
            (self.images).picture(picture, FACE, &self.client, &self.rt, cx, |this| {
                &mut this.images
            });
        }
        let (client, rt) = (&self.client, &self.rt);
        (self.names).ask_for_pictures(client, rt, window, cx, |this| this.names.images());
    }

    fn render_head(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div()
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .id("doc-comments-title")
                    .role(Role::Heading)
                    .aria_label("Comments")
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Comments"),
            )
            .child(
                icon_button("doc-comments-close", Icon::Close, "Close the comments", &t)
                    .debug_selector(|| "doc-comments-close".to_owned())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CommentsEvent::Close))),
            )
    }

    /// What a new comment is about.
    fn render_about(&self, cx: &mut Context<Self>) -> Div {
        let (t, c) = (self.theme, self.theme.colors);
        let line = div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.small))
            .text_color(c.muted);
        let Some(words) = &self.about else {
            return line.child("About this page");
        };
        line.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(format!("About {}", quoted(words))),
        )
        .child(
            icon_button(
                "doc-comment-about-page",
                Icon::Close,
                "Comment on the page instead",
                &t,
            )
            .debug_selector(|| "doc-comment-about-page".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.about_the_page(cx))),
        )
    }

    /// Why the last thing at `place` wasn't done.
    fn render_wrong(&self, place: Place) -> Option<Stateful<Div>> {
        let wrong = self.wrong.as_ref().filter(|(at, _)| *at == place);
        let refused = || match place {
            Place::In(thread) => match self.asked.get(&thread)? {
                Asked::Refused(why) => Some(why),
                Asked::Waiting => None,
            },
            Place::New => None,
        };
        let why = wrong.map(|(_, why)| why).or_else(refused)?;
        let t = self.theme;
        Some(problem(why.clone(), &t).text_size(px(t.size.small)))
    }

    /// The people whose names may be meant, under the box they're typed in.
    fn render_names(
        &self,
        place: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.offers_names(place, window, cx) {
            return None;
        }
        let id = "doc-comment-names";
        Some((self.names).list(id, &self.theme, cx, Self::take_name))
    }

    /// A box with its button, `named`.
    fn render_box(
        &self,
        place: Place,
        input: &Entity<TextInput>,
        named: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let is_sending = self.sending == Some(place);
        let is_ready = self.sending.is_none() && !input.read(cx).text().trim().is_empty();
        let (key, words) = match (place, is_sending) {
            (Place::New, false) => ("doc-comment-send", named),
            (Place::In(_), false) => ("doc-answer-send", named),
            (Place::New, true) => ("doc-comment-send", "Sending…"),
            (Place::In(_), true) => ("doc-answer-send", "Sending…"),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(framed(input.clone(), &t))
            .children(self.render_names(place, window, cx))
            .children(self.render_wrong(place))
            .child(
                div().flex().justify_end().child(
                    primary_button(key, words, is_ready, &t)
                        .debug_selector(move || key.to_owned())
                        .on_click(cx.listener(move |this, _, _, cx| this.send(place, cx))),
                ),
            )
    }

    fn render_new(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id("doc-comment-new")
            .debug_selector(|| "doc-comment-new".to_owned())
            .flex_none()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            // What's selected in the page is still that: the keys only go here now.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.is_free(cx) {
                        cx.emit(CommentsEvent::Begins);
                    }
                }),
            )
            .child(self.render_about(cx))
            .child(self.render_box(Place::New, &self.new, "Comment", window, cx))
            .children(self.not_told.clone().map(|says| {
                div()
                    .id("doc-comment-not-told")
                    .role(Role::Status)
                    .aria_label(SharedString::from(says.clone()))
                    .text_size(px(t.size.small))
                    .text_color(t.colors.muted)
                    .child(says)
            }))
    }

    /// Who wrote `comment`, with their card and their menu.
    fn render_author(&self, comment: &DocCommentDto, cx: &mut Context<Self>) -> AnyElement {
        let (t, who) = (self.theme, author_of(comment));
        let selector = format!("doc-comment-by: {who}");
        let shown = div()
            .id(id("doc-comment-by", comment.id))
            .debug_selector(move || selector)
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(face(comment.author.as_ref(), FACE, &self.images, &t))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(who.clone()),
            );
        let Some(author) = &comment.author else {
            return shown.into_any_element();
        };
        let this = cx.entity().downgrade();
        is_someone(reachable(shown), author, move |someone, _, cx| {
            let _ = this.update(cx, |_, cx| cx.emit(CommentsEvent::Someone(someone)));
        })
        .role(Role::Button)
        .aria_label(SharedString::from(format!("{who}’s profile")))
        .hover(|s| s.underline())
        .focus_visible(|s| s.underline())
        .into_any_element()
    }

    fn render_comment(
        &self,
        thread: DocCommentId,
        comment: &DocCommentDto,
        answers: usize,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let (of, who) = (comment.id, author_of(comment));
        let (is_folded, waits) = (self.is_folded(comment), self.waits(thread));
        let at = ms(comment.at);
        let shown = rendered(&comment.text);
        let spoken = ago_spoken(at, now, &self.tz);
        let says = match is_folded {
            true => format!("{who}, {spoken}: comment from someone you blocked"),
            false => format!("{who}, {spoken}: {}", shown.text),
        };
        let words = match is_folded {
            true => div()
                .flex()
                .flex_wrap()
                .gap(Theme::space(2))
                .text_color(c.muted)
                .child("Comment from someone you blocked.")
                .child(
                    link(id("doc-comment-show", of), "Show", c.accent_text, &t)
                        .debug_selector(|| "doc-comment-show".to_owned())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shown_anyway.insert(of);
                            cx.notify();
                        })),
                )
                .into_any_element(),
            false => {
                let this = cx.entity().downgrade();
                let on = this.clone();
                let workspace = self.live.now().doc.map(|doc| doc.workspace_id);
                let people = Nameable::of(&self.client, workspace, cx);
                let named = people.pills_in(&shown.text, &shown.segments);
                SelectableText::read_only(shown.text, c.text)
                    .formatted(shown.segments, RichColors::of(&t, c.text))
                    .mentions(named, &t)
                    .on_mention(move |who, at, _, cx| {
                        let _ = on.update(cx, |_, cx| cx.emit(CommentsEvent::Name(who, at)));
                    })
                    .on_link(move |text, address, _, cx| {
                        let _ = this.update(cx, |_, cx| {
                            cx.emit(CommentsEvent::Link(text, address));
                        });
                    })
                    .into_any_element()
            }
        };
        div()
            .id(id("doc-comment", of))
            .role(Role::Article)
            .aria_label(SharedString::from(says))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(self.render_author(comment, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(ago(at, now, &self.tz)),
                    )
                    .when(comment.may_delete, |d| {
                        let label = SharedString::from(format!("Delete the comment by {who}"));
                        let named = "Delete the comment";
                        let delete =
                            IconButton::new(id("doc-comment-delete", of), Icon::Delete, named);
                        let delete = match waits {
                            true => delete.hint(WAITS).not_yet(),
                            false => delete,
                        };
                        d.child(
                            delete
                                .build(&t)
                                .aria_label(label)
                                .debug_selector(|| "doc-comment-delete".to_owned())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.waits(thread) {
                                        cx.emit(CommentsEvent::Delete(of, answers));
                                    }
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "doc-comment-text".to_owned())
                    .text_size(px(t.size.small))
                    .child(words),
            )
    }

    /// The words a thread is about: pressed, they come into view in the page.
    fn render_words(&self, thread: &DocThreadDto, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, c, of) = (self.theme, self.theme.colors, thread.id);
        if thread.words.trim().is_empty() {
            return None;
        }
        let words = quoted(&thread.words);
        let quote = div()
            .pl(Theme::space(2))
            .border_l_2()
            .border_color(c.warning)
            .text_size(px(t.size.small))
            .text_color(c.muted);
        if thread.at.is_none() {
            let gone = format!("About {words}, which isn’t in the page any more");
            return Some(quote.child(gone).into_any_element());
        }
        let shown = reachable(quote.id(id("doc-comment-words", of)))
            .debug_selector(|| "doc-comment-words".to_owned())
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Go to {words}")))
            .cursor_pointer()
            .hover(|s| s.text_color(c.text))
            .focus_visible(|s| s.bg(c.hover))
            .truncate()
            .on_click(cx.listener(move |this, _, _, cx| this.choose(of, cx)))
            .child(words);
        Some(shown.into_any_element())
    }

    fn render_thread(
        &self,
        thread: &DocThreadDto,
        now: i64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c, of) = (self.theme, self.theme.colors, thread.id);
        let is_done = thread.done_at.is_some();
        let comments: Vec<_> = (thread.comments.iter().enumerate())
            .map(|(ix, comment)| {
                let answers = if ix == 0 {
                    thread.comments.len() - 1
                } else {
                    0
                };
                self.render_comment(of, comment, answers, now, cx)
            })
            .collect();
        let answering = self.input(Place::In(of)).cloned();
        let done = match is_done {
            true => ("doc-thread-reopen", "Open again"),
            false => ("doc-thread-done", "Done"),
        };
        let done_by = thread.done_at.map(|at| {
            let who = name_of(thread.done_by.as_ref());
            format!("Done · {who}, {}", ago(ms(at), now, &self.tz))
        });
        let about = match thread.words.trim() {
            "" => "this page".to_owned(),
            words => quoted(words),
        };
        // Each thread has both buttons: they say which one they're for.
        let spoken = |does: &str| SharedString::from(format!("{does}: about {about}"));
        let (answer, close) = (spoken("Answer"), spoken(done.1));
        div()
            .id(id("doc-thread", of))
            .debug_selector(|| "doc-thread".to_owned())
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("About {about}")))
            .flex_none()
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(match self.chosen == Some(of) {
                true => c.warning,
                false => c.line,
            })
            .bg(c.panel)
            .children(self.render_words(thread, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .children(comments),
            )
            .children(done_by.map(|says| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(says)
            }))
            .map(|d| match answering {
                Some(input) => {
                    d.child(self.render_box(Place::In(of), &input, "Answer", window, cx))
                }
                None => d.children(self.render_wrong(Place::In(of))).child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(Theme::space(1))
                        .child(
                            ghost_button(id("doc-thread-answer", of), "Answer", &t)
                                .aria_label(answer)
                                .debug_selector(|| "doc-thread-answer".to_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.answer_in(of, window, cx)
                                })),
                        )
                        .child(
                            ghost_button_if(!self.waits(of), id(done.0, of), done.1, &t)
                                .aria_label(close)
                                .debug_selector(move || done.0.to_owned())
                                .when(self.waits(of), |d| not_yet(d, WAITS))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_done(of, !is_done, cx);
                                })),
                        ),
                ),
            })
            .into_any_element()
    }

    /// Shows or hides the closed threads.
    fn render_fold(&self, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let does = if self.shows_done { "Hide" } else { "Show" };
        div()
            .flex_none()
            .child(
                ghost_button("doc-comments-done", format!("{does} {count} done"), &t)
                    .debug_selector(|| "doc-comments-done".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shows_done = !this.shows_done;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// Why there's nothing to list.
    fn render_nothing(&self) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let says = match (self.live.knows_threads(), self.is_offline()) {
            (false, false) => return loading("Loading…", &t).small().into_any_element(),
            (true, _) => "No comments yet. Select some words in the page to comment on them.",
            (false, true) => "Not connected. The comments come as soon as the server answers.",
        };
        div()
            .id("doc-comments-none")
            .role(Role::Status)
            .aria_label(says)
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(icon(Icon::Thread, t.layout.icon, c.muted).flex_none())
            .child(div().min_w_0().child(says))
            .into_any_element()
    }
}

impl Render for Comments {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ask_for_pictures(window, cx);
        if self
            .gone_box
            .take()
            .is_some_and(|gone| gone.is_focused(window))
        {
            window.focus(&self.new.focus_handle(cx), cx);
        }
        let (t, c) = (self.theme, self.theme.colors);
        let now = ms(OffsetDateTime::now_utc());
        let listed = self.listed().into_iter();
        let mut rows: Vec<AnyElement> = listed
            .filter_map(|listed| match listed {
                Listed::Thread(id) => {
                    let thread = self.thread(id)?.clone();
                    Some(self.render_thread(&thread, now, window, cx))
                }
                Listed::Done(count) => Some(self.render_fold(count, cx)),
            })
            .collect();
        if rows.is_empty() {
            rows.push(self.render_nothing());
        }
        div()
            .id("doc-comments")
            .debug_selector(|| "doc-comments".to_owned())
            .role(Role::Complementary)
            .aria_label("Comments")
            .size_full()
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .bg(c.sidebar)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .child(self.render_head(cx))
            .child(self.render_new(window, cx))
            .child(
                div()
                    .on_children_prepainted(follow(&self.scroll))
                    .id("doc-comments-list")
                    .role(Role::List)
                    .aria_label("Comments on this page")
                    .flex_1()
                    .min_h_0()
                    // The scrollbar is beside the comments.
                    .mr(-Theme::space(3))
                    .pr(Theme::space(3))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(rows)
                    .scrolls_with(&self.scroll, &t),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_are_quoted_on_one_line_and_cut_off() {
        assert_eq!(quoted("bring\n  jam"), "“bring jam”");
        let long = quoted(&"word ".repeat(40));
        assert!(long.ends_with("word…”") && long.chars().count() <= QUOTED + 3);
    }
}
