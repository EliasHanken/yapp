//! A forum channel in the desktop app (forum slice 1b): its posts in place of the
//! message list, by recent activity or newest first, and a title field above the
//! composer, which writes a new post. A post opens in the thread panel, where its
//! replies are written. The list reads from the cache (`ClientHandle::forum_posts`), so
//! it shows at once and offline; the server's first page is fetched on opening, and the
//! next one from the end of the list.

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::ClientError;
use yapp_client_core::cache::{DeliveryState, PostView, Timeline};
use yapp_domain::{ChannelId, ChannelMedium, PostTitle};
use yapp_protocol::forum::ForumSort;

use crate::composer::{ComposeTarget, Sent, notice_line};
use crate::icons::Icon;
use crate::segmented::{segment, segmented};
use crate::shell::{Shell, input_colors};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::button::secondary_button;
use crate::ui::empty_state::{empty_state, failed_state, moves_row, not_connected};
use crate::ui::in_view::{follow, in_view};
use crate::ui::scrollbar::Scrolls as _;

/// The most posts listed from the cache at once.
const LISTED: usize = 200;

/// The open forum.
pub(crate) struct ForumView {
    pub(crate) channel: ChannelId,
    pub(crate) sort: ForumSort,
    /// As the cache holds them, by `sort`.
    pub(crate) posts: Vec<PostView>,
    /// A new post's title (its body is the channel's composer).
    pub(crate) title: Entity<TextInput>,
    /// Why the list couldn't be read or fetched.
    pub(crate) error: Option<String>,
    /// How far the list is scrolled.
    scroll: ScrollHandle,
    /// Where the server's next page starts, once a page said there's more.
    next: Option<String>,
    /// A page is on its way.
    loading: bool,
}

impl ForumView {
    /// The server was asked for posts and hasn't answered yet.
    pub(crate) fn is_loading(&self) -> bool {
        self.loading
    }

    /// The list is at its top, where a new post comes.
    pub(crate) fn is_at_top(&self) -> bool {
        self.scroll.offset().y > px(-1.0)
    }
}

/// What a screen reader says for a post's row: "<title>, by <author>, <n> replies,
/// active <when>", with "deleted", "sending" or "not sent" when they apply.
pub fn post_name(post: &PostView, now_ms: i64, tz: &TimeZone) -> String {
    let root = &post.root;
    let title = post.title.as_deref().unwrap_or("Deleted post");
    let replies = match root.thread.as_ref().map_or(0, |t| t.reply_count) {
        0 => "no replies".to_owned(),
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    let by = match post.title {
        Some(_) => format!(", by {}", root.author.display_name),
        None => String::new(),
    };
    let state = match &root.state {
        DeliveryState::Sent => "",
        DeliveryState::Pending => ", sending",
        DeliveryState::Failed { .. } => ", not sent",
        // A titled post is blocked rather than held, so this is only for completeness.
        DeliveryState::Held => ", held for review",
    };
    let when = ago_spoken(post.last_activity_ms, now_ms, tz);
    format!("{title}{by}, {replies}, active {when}{state}")
}

impl Shell {
    /// Whether `channel` is a forum.
    pub(crate) fn is_forum(&self, channel: ChannelId) -> bool {
        (self.workspaces.iter())
            .flat_map(|w| w.channels.iter())
            .any(|c| c.id == channel && c.medium == ChannelMedium::Forum)
    }

    /// Show `channel` as a forum if it is one (or stop showing the last one): its posts
    /// as held, then the server's first page.
    pub(crate) fn open_forum(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.forum.as_ref().is_some_and(|f| f.channel == channel) {
            return;
        }
        if !self.is_forum(channel) {
            self.forum = None;
            return;
        }
        let colors = input_colors(&self.theme);
        let title = cx.new(|cx| TextInput::new("Title of a new post", colors, cx));
        self.forum = Some(ForumView {
            channel,
            sort: ForumSort::Activity,
            posts: Vec::new(),
            title,
            error: None,
            scroll: ScrollHandle::default(),
            next: None,
            loading: false,
        });
        self.refresh_forum();
        self.load_forum_page(None, cx);
    }

    /// Re-read the open forum's posts from the cache.
    pub(crate) fn refresh_forum(&mut self) {
        let Some(forum) = self.forum.as_mut() else {
            return;
        };
        match self.client.forum_posts(forum.channel, forum.sort, LISTED) {
            Ok(posts) => forum.posts = posts,
            Err(e) => forum.error = Some(format!("Could not read the posts: {e}")),
        }
    }

    /// Fetch a page of the open forum from the server: the first, or the one after
    /// `before`.
    fn load_forum_page(&mut self, before: Option<String>, cx: &mut Context<Self>) {
        let Some(forum) = self.forum.as_mut().filter(|f| !f.loading) else {
            return;
        };
        forum.loading = true;
        let (client, channel, sort) = (self.client.clone(), forum.channel, forum.sort);
        let job = self.rt.spawn(async move {
            client
                .load_forum_page(channel, sort, before.as_deref())
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(forum) = this.forum.as_mut().filter(|f| f.channel == channel) else {
                    return;
                };
                forum.loading = false;
                match result {
                    Ok(Ok(page)) => {
                        forum.next = page.next_cursor;
                        forum.error = None;
                    }
                    // Offline: what's held is shown, and the next opening tries again.
                    Ok(Err(e)) => log::info!("fetching a forum's posts: {e}"),
                    Err(e) => forum.error = Some(format!("Could not fetch the posts: {e}")),
                }
                this.refresh_forum();
                cx.notify();
            });
        })
        .detach();
    }

    fn set_forum_sort(&mut self, sort: ForumSort, cx: &mut Context<Self>) {
        let Some(forum) = self.forum.as_mut().filter(|f| f.sort != sort) else {
            return;
        };
        forum.sort = sort;
        forum.next = None;
        self.refresh_forum();
        self.load_forum_page(None, cx);
        cx.notify();
    }

    /// Open the post at `ix` in the list in the thread panel.
    fn open_post(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = (self.forum.as_ref())
            .and_then(|f| f.posts.get(ix))
            .map(|p| p.root.clone())
        else {
            return;
        };
        self.open_thread(&root, window, cx);
    }

    /// Send the composer's draft as a new post titled as the title field says: queued
    /// (text alone) or after its files upload; the draft and title stay until it's
    /// queued.
    pub(crate) fn submit_post(
        &mut self,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = ComposeTarget::Channel;
        let (Some(forum), Some(composer)) = (self.forum.as_ref(), self.composer(target)) else {
            return;
        };
        let title = forum.title.read(cx).text().to_owned();
        if let Err(e) = PostTitle::parse(&title) {
            self.show_problem_in(target, format!("Can't post: {e}"));
            return cx.notify();
        }
        let text = composer.input.read(cx).text().to_owned();
        let files: Vec<PathBuf> = (composer.model().attachments().iter())
            .map(|f| f.path.clone())
            .collect();
        let approved = composer.model().approved();
        if text.trim().is_empty() && files.is_empty() {
            self.show_problem_in(target, "Write the post first, then send it");
            return cx.notify();
        }
        let channel = forum.channel;
        let timeline = Timeline::Channel(channel);
        if !self.sending.insert(timeline) {
            return;
        }
        self.drop_problem_in(target);
        let (client, sent_files, sent_text) = (self.client.clone(), files.clone(), text.clone());
        let job = self.rt.spawn(async move {
            let uploaded = client
                .upload_attachments(channel, &files, &approved)
                .await?;
            client.create_post(channel, &title, &text, uploaded).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.sending.remove(&timeline);
                let at = notice_line(s.composer_showing(timeline));
                match result {
                    Ok(Ok(_)) => {
                        let sent = Sent {
                            text: sent_text,
                            files: sent_files,
                            gif: None,
                            answered: None,
                        };
                        s.clear_sent(timeline, sent, window, cx);
                        if let Some(forum) = s.forum.as_ref().filter(|f| f.channel == channel) {
                            forum.title.update(cx, |t, cx| t.clear(window, cx));
                        }
                        s.refresh_forum();
                    }
                    Ok(Err(ClientError::NotesStay { files }))
                        if s.composer_showing(timeline) == Some(target) =>
                    {
                        s.ask_to_send_with_notes(files, target, silent, window, cx);
                    }
                    Ok(Err(e)) => s.show_failure_in(at, "Not posted", &e, cx),
                    Err(e) => s.show_problem_in(at, format!("Not posted: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The new post's title field, above the composer.
    pub(crate) fn render_post_title(&self) -> Option<AnyElement> {
        let forum = self.forum.as_ref()?;
        let t = self.theme;
        Some(
            div()
                .id("post-title")
                .role(Role::Group)
                .aria_label("New post")
                .px(Theme::space(4))
                .pt(Theme::space(2))
                .child(
                    div()
                        .px(Theme::space(3))
                        .py(Theme::space(2))
                        .rounded(px(t.radius.md))
                        .border_1()
                        .border_color(t.colors.line)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(forum.title.clone()),
                )
                .into_any_element(),
        )
    }

    /// The open forum's posts in place of the message list.
    pub(crate) fn render_forum(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let forum = self.forum.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let sort = forum.sort;
        let sorts = segmented("forum-sort", "Order of posts", &t)
            .w(px(260.0))
            .child(
                segment(
                    "sort-activity",
                    "Recent activity",
                    sort == ForumSort::Activity,
                    &t,
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_forum_sort(ForumSort::Activity, cx)),
                ),
            )
            .child(
                segment("sort-new", "Newest", sort == ForumSort::New, &t).on_click(
                    cx.listener(|this, _, _, cx| this.set_forum_sort(ForumSort::New, cx)),
                ),
            );
        let bar = div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(4))
            .py(Theme::space(2))
            .child(sorts)
            .children(forum.loading.then(|| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child("Fetching posts…")
            }));
        let now = crate::message_list::now_ms();
        let first = self.composer_note(cx).is_none().then(|| {
            secondary_button("first-post", "Write the first post", &t).on_click(cx.listener(
                |this, _, window, cx| {
                    if let Some(forum) = &this.forum {
                        window.focus(&forum.title.focus_handle(cx), cx);
                    }
                },
            ))
        });
        let first = moves_row(first);
        let body = if let Some(e) = &forum.error {
            failed_state(e.clone(), &t).into_any_element()
        } else if forum.posts.is_empty()
            && let Some(page) = not_connected(&self.client, "The posts show here once you are.", &t)
        {
            page.into_any_element()
        } else if forum.posts.is_empty() {
            empty_state(
                Icon::Channel,
                "No posts yet",
                Some("Each post is a conversation of its own, under a title.".into()),
                &t,
            )
            .children(first)
            .id("no-posts")
            .role(Role::Status)
            .aria_label("No posts yet")
            .into_any_element()
        } else {
            let rows: Vec<AnyElement> = (forum.posts.iter().enumerate())
                .map(|(ix, post)| {
                    let row = self.render_post_row(ix, post, now, cx);
                    in_view(("post", ix), row).into_any_element()
                })
                .collect();
            let more = forum.next.clone().map(|cursor| {
                div()
                    .id("forum-more")
                    .debug_selector(|| "forum-more".into())
                    .role(Role::Button)
                    .aria_label("Show older posts")
                    .focusable()
                    .tab_stop(true)
                    .px(Theme::space(4))
                    .py(Theme::space(2))
                    .text_size(px(t.size.small))
                    .text_color(c.accent_text)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.load_forum_page(Some(cursor.clone()), cx);
                        cx.notify();
                    }))
                    .child("Show older posts")
            });
            div()
                .on_children_prepainted(follow(&forum.scroll))
                .id("forum-posts")
                .debug_selector(|| "forum-posts".into())
                .role(Role::List)
                .aria_label("Posts")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .children(rows)
                .children(more.map(|more| in_view("more", more)))
                .scrolls_with(&forum.scroll, &t)
                .into_any_element()
        };
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(bar)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_post_row(
        &self,
        ix: usize,
        post: &PostView,
        now_ms: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let root = &post.root;
        let replies = root.thread.as_ref().map_or(0, |t| t.reply_count);
        let meta = match replies {
            0 => format!(
                "{} · {}",
                root.author.display_name,
                ago(post.last_activity_ms, now_ms, &self.tz)
            ),
            1 => format!(
                "{} · 1 reply · {}",
                root.author.display_name,
                ago(post.last_activity_ms, now_ms, &self.tz)
            ),
            n => format!(
                "{} · {n} replies · {}",
                root.author.display_name,
                ago(post.last_activity_ms, now_ms, &self.tz)
            ),
        };
        let title: SharedString = post
            .title
            .clone()
            .unwrap_or_else(|| "Deleted post".into())
            .into();
        div()
            .id(("forum-post", ix))
            .debug_selector(|| format!("forum-post-{ix}"))
            .role(Role::Button)
            .aria_label(SharedString::from(post_name(post, now_ms, &self.tz)))
            .focusable()
            .tab_stop(true)
            .mx(Theme::space(2))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open_post(ix, window, cx)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(post.title.is_none(), |d| d.text_color(c.muted))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(meta),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};
    use yapp_client_core::cache::{MessageView, ThreadSummary};
    use yapp_domain::{MessageId, Role, UserId};
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::shell_fixture::{Opened, open, workspace};

    const MINUTE: i64 = 60_000;

    fn post(title: Option<&str>, replies: u32, state: DeliveryState) -> PostView {
        PostView {
            root: MessageView {
                local_id: 1,
                id: Some(MessageId::new()),
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                    bot: false,
                },
                body: "since the update".into(),
                created_at_ms: 0,
                state,
                held_until_ms: None,
                edited: false,
                attachments: Vec::new(),
                reactions: Vec::new(),
                reply_to: None,
                gif: None,
                call: None,
                thread_root: None,
                thread_seq: None,
                thread: (replies > 0).then(|| ThreadSummary {
                    reply_count: replies,
                    last_reply_at_ms: 0,
                    repliers: Vec::new(),
                }),
                components: Vec::new(),
                poll: None,
                event: None,
                play: None,
                silent: false,
                forwarded: None,
                deleted: title.is_none(),
                link_cards: Vec::new(),
            },
            title: title.map(str::to_owned),
            last_activity_ms: 0,
        }
    }

    #[test]
    fn the_row_names_title_author_replies_and_when() {
        let tz = TimeZone::UTC;
        let sent = post(Some("ALSA crackles"), 2, DeliveryState::Sent);
        assert_eq!(
            post_name(&sent, 5 * MINUTE, &tz),
            "ALSA crackles, by Alice, 2 replies, active 5 minutes ago"
        );
        let one = post(Some("Fan noise"), 1, DeliveryState::Pending);
        assert_eq!(
            post_name(&one, 0, &tz),
            "Fan noise, by Alice, 1 reply, active just now, sending"
        );
        let failed = post(Some("Q"), 0, DeliveryState::Failed { reason: "x".into() });
        assert_eq!(
            post_name(&failed, 0, &tz),
            "Q, by Alice, no replies, active just now, not sent"
        );
        // A deleted post's title and author are gone with it.
        let deleted = post(None, 3, DeliveryState::Sent);
        assert_eq!(
            post_name(&deleted, 0, &tz),
            "Deleted post, 3 replies, active just now"
        );
    }

    #[gpui::test]
    fn the_posts_follow_tab(cx: &mut TestAppContext) {
        let mut home = workspace("Home", Role::Member, &["help"]);
        home.channels[0].medium = ChannelMedium::Forum;
        let mut o = open(cx, vec![home], vec![]);
        o.cx.simulate_resize(size(px(1000.0), px(500.0)));
        let loads = |o: &mut Opened<'_>| o.shell(|s, _, _| s.forum.as_ref().unwrap().loading);
        for _ in 0..50 {
            if !loads(&mut o) {
                break;
            }
            o.run_jobs();
        }
        assert!(!loads(&mut o));
        o.shell(|s, _, cx| {
            let forum = s.forum.as_mut().unwrap();
            let sent = |i| post(Some(&format!("P{i:02}")), 0, DeliveryState::Sent);
            forum.posts = (0..20).map(sent).collect();
            forum.next = Some("more".into());
            cx.notify();
        });
        o.cx.run_until_parked();
        let row = |i| (format!("P{i:02}, by"), format!("forum-post-{i}"));
        let more = ("Show older posts".to_owned(), "forum-more".to_owned());
        let rows: Vec<_> = (0..20).map(row).chain([more]).collect();
        crate::reach_tests::tab_shows_each(&mut o, "forum-posts", &rows);
    }
}
