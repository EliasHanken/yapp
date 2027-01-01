//! Link cards under a message: a public pull request, issue, workflow run, commit, release
//! or lines of a file on GitHub that it links to, with its title, its state as a word and a
//! sign, and when GitHub last said so; or a video on YouTube (`video.rs`). Everything in one
//! is a stranger's text and drawn as plain text. Pressing it opens the item's page. Whose
//! cards show where is client-core's (`link_cards`); the server asks GitHub and YouTube, this
//! app never does.

mod video;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::cache::MessageView;
use yapp_domain::ChannelId;
use yapp_protocol::link_cards::{FileLinesDto, LinkCardDto, LinkCardKind, LinkCardState};

use crate::attachments::LocalFile;
use crate::icons::{Icon, icon};
use crate::message_list::{day_label, moment_label, time_label};
use crate::rich_text::MONO;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// The widest a card gets, as a poll's.
const CARD_WIDTH: f32 = 420.0;

/// Whether `url` is where a card of `kind` may lead. Another isn't opened, whatever the server
/// says: on YouTube only a video's page, as others there sign you out or lead elsewhere.
fn may_open(kind: LinkCardKind, url: &str) -> bool {
    url.starts_with(match kind {
        LinkCardKind::YouTube => "https://www.youtube.com/watch?v=",
        _ => "https://github.com/",
    })
}

/// What on GitHub `card` is, in words; `None` for a kind this app doesn't know.
fn kind(card: &LinkCardDto) -> Option<(Icon, &'static str)> {
    match card.kind {
        LinkCardKind::PullRequest => Some((Icon::PullRequest, "Pull request")),
        LinkCardKind::Issue => Some((Icon::Issue, "Issue")),
        LinkCardKind::Run => Some((Icon::Run, "Workflow run")),
        LinkCardKind::Commit => Some((Icon::Code, "Commit")),
        LinkCardKind::Release => Some((Icon::Package, "Release")),
        LinkCardKind::File => Some((Icon::File, "File")),
        LinkCardKind::YouTube | LinkCardKind::Unknown => None,
    }
}

/// The word for `card`'s state, if this app knows it.
pub(crate) fn state_word(card: &LinkCardDto) -> Option<&'static str> {
    state(card.state).map(|(word, ..)| word)
}

/// How a state reads at a glance, besides its word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Good,
    Bad,
    Waiting,
    Quiet,
}

/// A state's word and sign; `None` for one this app doesn't know.
fn state(state: LinkCardState) -> Option<(&'static str, Icon, Tone)> {
    Some(match state {
        LinkCardState::Open => ("Open", Icon::Issue, Tone::Good),
        LinkCardState::Draft => ("Draft", Icon::Edit, Tone::Quiet),
        LinkCardState::Merged => ("Merged", Icon::Check, Tone::Good),
        LinkCardState::Closed => ("Closed", Icon::Close, Tone::Quiet),
        LinkCardState::NotPlanned => ("Not planned", Icon::Ban, Tone::Quiet),
        LinkCardState::Waiting => ("Waiting", Icon::Pending, Tone::Waiting),
        LinkCardState::Running => ("Running", Icon::Pending, Tone::Waiting),
        LinkCardState::Passed => ("Passed", Icon::Check, Tone::Good),
        LinkCardState::Failed => ("Failed", Icon::Failed, Tone::Bad),
        LinkCardState::TimedOut => ("Timed out", Icon::Failed, Tone::Bad),
        LinkCardState::Cancelled => ("Cancelled", Icon::Ban, Tone::Quiet),
        LinkCardState::Skipped => ("Skipped", Icon::Ban, Tone::Quiet),
        LinkCardState::Finished => ("Finished", Icon::Info, Tone::Quiet),
        LinkCardState::Released => ("Released", Icon::Check, Tone::Good),
        LinkCardState::PreRelease => ("Pre-release", Icon::Pending, Tone::Waiting),
        LinkCardState::Plain | LinkCardState::Unknown => return None,
    })
}

/// The line over the title: "acme/app #412", and for a run its workflow and branch; what has
/// no number goes by its name, a file's lines by theirs.
fn place(card: &LinkCardDto) -> String {
    let mut line = match card.number {
        0 => card.repo.clone(),
        number => format!("{} #{number}", card.repo),
    };
    let lines = card.lines.as_ref().map(|l| match l.first == l.last {
        true => format!("line {}", l.first),
        false => format!("lines {}–{}", l.first, l.last),
    });
    for more in [&card.name, &card.workflow, &card.branch, &lines]
        .into_iter()
        .flatten()
    {
        line.push_str(" · ");
        line.push_str(more);
    }
    line
}

/// "As of 14:05", with the day unless that's today: a card isn't live, and says so.
fn as_of(card: &LinkCardDto, now_ms: i64, tz: &TimeZone) -> String {
    let at = card.as_of.unix_timestamp().saturating_mul(1000);
    match day_label(at, tz) == day_label(now_ms, tz) {
        true => format!("As of {}", time_label(at, tz)),
        false => format!("As of {}", moment_label(at, tz)),
    }
}

/// The line under the title: who has it or made it, and when GitHub said so.
fn footer(card: &LinkCardDto, now_ms: i64, tz: &TimeZone) -> String {
    let as_of = as_of(card, now_ms, tz);
    match (&card.author, card.assignees.is_empty()) {
        (Some(author), _) => format!("By {author} · {as_of}"),
        (None, false) => format!("Assigned to {} · {as_of}", card.assignees.join(", ")),
        (None, true) => as_of,
    }
}

/// A file's lines, each on one line of the card however long it is.
fn code(lines: &FileLinesDto, t: &Theme) -> impl IntoElement {
    let left = (lines.last - lines.first.min(lines.last)) as usize + 1;
    let more = left > lines.text.len();
    div()
        .w_full()
        .px(Theme::space(2))
        .py(Theme::space(1))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(t.colors.line)
        .bg(t.colors.hover)
        .font_family(MONO)
        .text_size(px(t.size.caption))
        .children((lines.text.iter().cloned()).map(|line| {
            // One without anything in it still takes its place.
            let line = if line.is_empty() {
                " ".to_owned()
            } else {
                line
            };
            div().truncate().child(line)
        }))
        .children(more.then(|| div().text_color(t.colors.muted).child("…")))
}

/// The card as a screen reader says it.
fn spoken(card: &LinkCardDto, what: &str, footer: &str) -> String {
    let state = state(card.state).map_or(String::new(), |(word, ..)| format!("{word}. "));
    let (title, place) = (&card.title, place(card));
    format!("{what} on GitHub: {title}. {state}{place}. {footer}")
}

/// `card` as it's drawn, opening through `open`; nothing for a kind this app doesn't know.
fn draw(
    card: &LinkCardDto,
    id: SharedString,
    (now_ms, tz): (i64, &TimeZone),
    t: &Theme,
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let (glyph, what) = kind(card)?;
    let c = t.colors;
    let color = |tone| -> Hsla {
        match tone {
            Tone::Good => c.success,
            Tone::Bad => c.danger,
            Tone::Waiting => c.warning,
            Tone::Quiet => c.muted,
        }
    };
    let footer = footer(card, now_ms, tz);
    let quiet = |line: String| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.caption))
            .text_color(c.muted)
            .child(line)
    };
    let shown_state = state(card.state).map(|(word, sign, tone)| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(tone))
            .child(icon(sign, 12.0, color(tone)))
            .child(word)
    });
    Some(
        reachable(div().id(id))
            .role(Role::Link)
            .aria_label(SharedString::from(spoken(card, what, &footer)))
            .w_full()
            .max_w(px(CARD_WIDTH))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .on_click(open)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(glyph, 14.0, c.muted))
                    .child(quiet(place(card)).flex_1())
                    .children(shown_state),
            )
            .child(
                div()
                    .min_w_0()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(card.title.clone()),
            )
            .children(card.lines.as_ref().map(|lines| code(lines, t)))
            .child(quiet(footer))
            .into_any_element(),
    )
}

impl Shell {
    /// The cards that show on `row`: none on a server without them, where the open channel's
    /// workspace turned that site's off, or if you want only links.
    pub(crate) fn shown_link_cards<'a>(&self, row: &'a MessageView) -> Vec<&'a LinkCardDto> {
        if row.link_cards.is_empty() {
            return Vec::new();
        }
        let Some(workspace) = self.channel.and_then(|channel| self.workspace_of(channel)) else {
            return Vec::new();
        };
        let shown = (row.link_cards.iter())
            .filter(|card| self.client.link_card_shows(workspace, card.kind));
        shown.collect()
    }

    /// The cards of `row`'s links, one under the other.
    pub(crate) fn render_link_cards(
        &mut self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = jiff::Timestamp::now().as_millisecond();
        let cards: Vec<_> = (self.shown_link_cards(row).into_iter().enumerate())
            .filter_map(|(ix, card)| {
                let id = SharedString::from(format!("link-card-{}-{ix}", row.local_id));
                let (url, kind) = (card.url.clone(), card.kind);
                let open = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if may_open(kind, &url) {
                        this.open_link(&url, &url, window, cx);
                    }
                });
                if card.kind == LinkCardKind::YouTube {
                    let (channel, message) = self.channel.zip(row.id)?;
                    let picture = self.video_picture(channel, message, card.picture, cx);
                    return Some(video::draw(card, id, picture, &self.theme, open));
                }
                draw(card, id, (now, &self.tz), &self.theme, open)
            })
            .collect();
        (!cards.is_empty()).then(|| {
            div()
                .mt(Theme::space(1))
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .children(cards)
                .into_any_element()
        })
    }

    /// Take the cards off `row`, for everyone.
    pub(crate) fn show_only_links(&mut self, row: &MessageView, cx: &mut Context<Self>) {
        let (Some(channel), Some(message)) = (self.channel, row.id) else {
            return;
        };
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.hide_link_cards(channel, message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => this.show_failure(Some("The card stays"), &e, cx),
                    Err(e) => this.show_problem(format!("The card stays: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `channel` was opened: have its old cards looked at again. Without an answer they
    /// stay as they are, with their time, so a failure isn't worth a word. A picture that
    /// didn't come is tried again too.
    pub(crate) fn look_again_at_links(&mut self, channel: ChannelId) {
        (self.link_pictures).retain(|_, file| !matches!(file, LocalFile::Failed));
        let Some(workspace) = self.workspace_of(channel) else {
            return;
        };
        let client = self.client.clone();
        self.rt.spawn(async move {
            let _ = client.look_again_at_links(workspace, channel).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Render, TestAppContext};
    use time::macros::datetime;

    use super::*;
    use crate::a11y_tree;

    fn pull() -> LinkCardDto {
        LinkCardDto {
            url: "https://github.com/acme/app/pull/412".into(),
            kind: LinkCardKind::PullRequest,
            repo: "acme/app".into(),
            number: 412,
            title: "Make **login** `faster` <b>now</b>".into(),
            state: LinkCardState::Open,
            assignees: vec!["ana".into(), "ben".into()],
            workflow: None,
            branch: None,
            name: None,
            author: None,
            lines: None,
            picture: None,
            as_of: datetime!(2026-12-22 14:05 UTC),
        }
    }

    const NEXT_DAY: i64 = datetime!(2026-12-23 09:00 UTC).unix_timestamp() * 1000;

    struct Shown {
        card: LinkCardDto,
        opened: Rc<Cell<u32>>,
    }

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.opened.clone();
            div().size_full().children(draw(
                &self.card,
                "card".into(),
                (NEXT_DAY, &TimeZone::UTC),
                &Theme::load(true),
                move |_, _, _| opened.set(opened.get() + 1),
            ))
        }
    }

    #[test]
    fn a_card_says_when_github_last_said_so() {
        let (card, utc) = (pull(), TimeZone::UTC);
        let at = card.as_of.unix_timestamp() * 1000;
        assert_eq!(as_of(&card, at + 60_000, &utc), "As of 14:05");
        assert_eq!(as_of(&card, NEXT_DAY, &utc), "As of 22 Dec 2026, 14:05");
        assert_eq!(
            footer(&card, at, &utc),
            "Assigned to ana, ben · As of 14:05"
        );
    }

    #[test]
    fn a_card_opens_pages_of_its_own_site_alone() {
        use LinkCardKind::{File, YouTube};
        let video = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s";
        let file = "https://github.com/acme/app/blob/main/a.rs";
        assert!(may_open(YouTube, video) && may_open(File, file));
        assert!(!may_open(YouTube, file) && !may_open(File, video));
        for elsewhere in [
            "https://www.youtube.com/logout",
            "https://www.youtube.com/redirect?q=https%3A%2F%2Fexample.com",
            "https://www.youtube.com/",
            "https://www.youtube.com.example.com/watch?v=dQw4w9WgXcQ",
            "http://www.youtube.com/watch?v=dQw4w9WgXcQ",
        ] {
            assert!(!may_open(YouTube, elsewhere), "{elsewhere}");
        }
    }

    #[test]
    fn a_run_names_its_workflow_and_branch() {
        let run = LinkCardDto {
            kind: LinkCardKind::Run,
            number: 77,
            workflow: Some("CI".into()),
            branch: Some("main".into()),
            ..pull()
        };
        assert_eq!(place(&run), "acme/app #77 · CI · main");
        assert_eq!(place(&pull()), "acme/app #412");
    }

    #[test]
    fn what_has_no_number_goes_by_its_name() {
        let commit = LinkCardDto {
            kind: LinkCardKind::Commit,
            number: 0,
            state: LinkCardState::Plain,
            name: Some("1a2b3c4".into()),
            author: Some("ada".into()),
            assignees: Vec::new(),
            ..pull()
        };
        assert_eq!(place(&commit), "acme/app · 1a2b3c4");
        let at = commit.as_of.unix_timestamp() * 1000;
        assert_eq!(footer(&commit, at, &TimeZone::UTC), "By ada · As of 14:05");
        let lines = |first, last| LinkCardDto {
            kind: LinkCardKind::File,
            name: Some("main".into()),
            lines: Some(FileLinesDto {
                first,
                last,
                text: vec!["go();".into()],
            }),
            ..commit.clone()
        };
        assert_eq!(place(&lines(3, 9)), "acme/app · main · lines 3–9");
        assert_eq!(place(&lines(3, 3)), "acme/app · main · line 3");
    }

    #[test]
    fn every_known_state_has_a_word_of_its_own() {
        use LinkCardState::*;
        let states = [
            Open, Draft, Merged, Closed, NotPlanned, Waiting, Running, Passed, Failed, TimedOut,
            Cancelled, Skipped, Finished, Released, PreRelease,
        ];
        let words: std::collections::BTreeSet<_> =
            states.iter().map(|&s| state(s).unwrap().0).collect();
        assert_eq!(
            words.len(),
            states.len(),
            "never told apart by colour alone"
        );
        assert_eq!(state(Unknown), None);
        assert_ne!(
            state(Finished).unwrap().2,
            Tone::Good,
            "not taken for passed"
        );
    }

    #[gpui::test]
    fn a_card_is_one_link_reads_whole_and_shows_markup_as_text(cx: &mut TestAppContext) {
        let opened = Rc::new(Cell::new(0));
        let shown = Shown {
            card: pull(),
            opened: opened.clone(),
        };
        let (view, cx) = cx.add_window_view(|_, _| shown);
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        let node = tree.labelled(
            "Pull request on GitHub: Make **login** `faster` <b>now</b>. Open. acme/app #412. \
             Assigned to ana, ben · As of 22 Dec 2026, 14:05",
        );
        assert_eq!(node.role, "Link");
        assert!(node.accepts("Click"));
        // A state from a newer server shows without a word; a kind doesn't show at all.
        view.update(cx, |v, cx| {
            v.card.state = LinkCardState::Unknown;
            cx.notify();
        });
        cx.run_until_parked();
        let labels = |cx: &mut gpui::VisualTestContext| -> Vec<String> {
            let tree = a11y_tree::tree(cx);
            tree.nodes.iter().filter_map(|n| n.label.clone()).collect()
        };
        assert!(labels(cx).iter().any(|l| l.contains("</b>. acme/app #412")));
        view.update(cx, |v, cx| {
            v.card.kind = LinkCardKind::Unknown;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!labels(cx).iter().any(|l| l.contains("acme/app")));
    }
}
