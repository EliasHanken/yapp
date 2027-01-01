//! Test support: the whole shell over an offline client whose cache was filled first,
//! for tests of what the shell does with channels and messages. Nothing connects.

use std::rc::Rc;

use gpui::{
    Entity, EntityInputHandler as _, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext,
    VisualTestContext,
};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::Cache;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelUse, ClientMessageId, MessageId, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::channel_access::{ChannelAccessDto, LimitDto};
use yapp_protocol::http::{ChannelDto, MessageDto, UserDto, WorkspaceDto};

use crate::form::testing::{
    Asked, ClosesWindow, offline_client_with, run_jobs, run_jobs_until, serve,
};
use crate::shell::Shell;

/// Narrower than a window may be: the page has 268 of it. That's less than any gets now, and
/// what it leaves out in so little room still holds.
pub(crate) const TIGHT: f32 = crate::NARROWEST_WINDOW - 236.0;

/// An open shell; keep it all for the length of the test.
pub(crate) struct Opened<'a> {
    pub shell: Entity<Shell>,
    /// After the shell and before the runtime its client runs on.
    _closes: ClosesWindow,
    pub cx: &'a mut VisualTestContext,
    pub rt: tokio::runtime::Runtime,
    pub cache: Cache,
    /// Where its requests go.
    origin: String,
    pub dir: tempfile::TempDir,
}

impl Opened<'_> {
    /// Lay the sidebar over the page, in a window too small to have it beside.
    pub fn lay_sidebar_over(&mut self) {
        self.shell(|s, window, cx| {
            assert_eq!(s.sidebar_is(), crate::sidebar::Sits::Away);
            s.toggle_sidebar(window, cx);
        });
        self.cx.run_until_parked();
    }

    /// Do `f` to the shell, then draw.
    pub fn shell<R>(
        &mut self,
        f: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let shell = self.shell.clone();
        let done = self
            .cx
            .update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.cx.run_until_parked();
        done
    }

    /// Have the window in front, which one isn't in a test until it's asked for. What has the
    /// keys is told of it only then.
    pub fn bring_to_front(&mut self) {
        self.cx.update(|window, _| window.activate_window());
        self.cx.run_until_parked();
    }

    /// Press the focused button with `key` (Enter or Space): it acts as the key comes
    /// up, which `simulate_keystrokes` leaves out.
    pub fn press(&mut self, key: &'static str) {
        self.cx.simulate_keystrokes(key);
        self.comes_up(key);
    }

    /// `key` comes up.
    pub fn comes_up(&mut self, key: &'static str) {
        let keystroke = Keystroke::parse(key).expect("a key");
        self.cx.simulate_event(KeyUpEvent { keystroke });
    }

    /// Press `key` and hold it, until the system has repeated it `times`.
    pub fn hold(&mut self, key: &'static str, times: usize) {
        self.cx.simulate_keystrokes(key);
        self.goes_on(key, times);
    }

    /// `key`, down already, is repeated `times` more.
    pub fn goes_on(&mut self, key: &'static str, times: usize) {
        for _ in 0..times {
            self.cx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse(key).expect("a key"),
                is_held: true,
                prefer_character_input: false,
            });
            self.cx.run_until_parked();
        }
    }

    /// Tab to the control called `label`.
    pub fn tab_to(&mut self, label: &str) {
        let mut passed = Vec::new();
        for _ in 0..80 {
            self.cx.simulate_keystrokes("tab");
            let tree = crate::a11y_tree::tree(self.cx);
            let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
            let on = on.next().and_then(|n| n.label.clone());
            if on.as_deref() == Some(label) {
                return;
            }
            passed.extend(on);
        }
        panic!("Tab never reached {label}, only {passed:?}");
    }

    /// The keys go to the tile `id` of the call, as the arrows take them there: Tab goes to
    /// its buttons from there.
    pub fn keys_to_tile(&mut self, id: crate::stage::TileId) {
        self.shell(|s, window, cx| s.keys_to_tile(id, window, cx));
        self.cx.run_until_parked();
    }

    /// The app was closed and starts again: another client over the same store, for the same
    /// account and server, and a window of its own.
    pub fn restart(&mut self) {
        self.rt.block_on(self.cache.close());
        let me = self.shell(|s, _, _| s.client.user_id());
        let origin = self.origin.parse().expect("an address");
        let path = self.dir.path().join("cache.db");
        let client = ClientHandle::open_offline_at(&path, me, origin).expect("a client");
        self.cache = client.cache_for_tests();
        let handle = crate::job::Jobs::on(self.rt.handle());
        self.shell = self.cx.update(|window, cx| {
            window.replace_root(cx, |window, cx| {
                Shell::new(handle, client, false, None, Rc::default(), window, cx)
            })
        });
        self.cx.run_until_parked();
    }

    /// Run the shell's jobs until `done` says so; whether it did.
    pub fn until(&mut self, mut done: impl FnMut(&mut Shell) -> bool) -> bool {
        let shell = self.shell.clone();
        run_jobs_until(&self.rt, self.cx, |cx| {
            cx.update(|_, cx| shell.update(cx, |s, _| done(s)))
        })
    }

    /// Run the shell's jobs for about a second, for what isn't to happen.
    pub fn run_jobs(&mut self) {
        run_jobs(&self.rt, self.cx);
    }
}

/// Something that covers the whole window: its name, and how it's opened.
pub(crate) type Cover = (
    &'static str,
    fn(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>),
);

pub(crate) const COVERS: [Cover; 4] = [
    ("Settings", |s, window, cx| s.toggle_settings(window, cx)),
    ("search", |s, window, cx| s.toggle_search(window, cx)),
    ("What's new", |s, window, cx| s.open_whats_new(window, cx)),
    ("the image viewer", |s, window, cx| {
        let picture = crate::gallery::testing::image("cat.png");
        s.open_image_viewer(picture, window, cx)
    }),
];

/// The shell over a cache holding `workspaces`, and `messages` in their channels.
pub(crate) fn open(
    cx: &mut TestAppContext,
    workspaces: Vec<WorkspaceDto>,
    messages: Vec<MessageDto>,
) -> Opened<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client_with(|cache| async move {
        cache
            .upsert_directory(workspaces, Vec::new())
            .await
            .expect("workspaces kept");
        cache.apply_messages(messages).await.expect("messages kept");
    });
    window_of(cx, rt, client, "http://offline.invalid".into(), dir)
}

/// [`open`], over a client whose requests go to a server on this computer that answers with
/// `answer` while the shell's jobs run ([`serve`]).
pub(crate) fn open_served<A>(
    cx: &mut TestAppContext,
    workspaces: Vec<WorkspaceDto>,
    answer: impl Fn(Asked) -> A + Clone + Send + 'static,
) -> Opened<'_>
where
    A: Future<Output = (u16, Vec<u8>)> + Send + 'static,
{
    cx.update(crate::keys::bind_keys);
    let (rt, offline, dir) = offline_client_with(|cache| async move {
        cache
            .upsert_directory(workspaces, Vec::new())
            .await
            .expect("workspaces kept");
    });
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("its address"));
    rt.spawn(serve(listener, answer));
    // The same store, with somewhere to ask.
    let me = offline.user_id();
    rt.block_on(offline.cache_for_tests().close());
    drop(offline);
    let at = origin.parse().expect("an address");
    let client = ClientHandle::open_offline_at(&dir.path().join("cache.db"), me, at);
    window_of(cx, rt, client.expect("a client"), origin, dir)
}

/// The shell over a client that's really signed in, at a server on this computer that answers
/// with `answer` ([`serve`]): signing out deletes what it keeps here. Its account's folder too.
pub(crate) fn open_signed_in<A>(
    cx: &mut TestAppContext,
    answer: impl Fn(Asked) -> A + Clone + Send + 'static,
) -> (Opened<'_>, std::path::PathBuf)
where
    A: Future<Output = (u16, Vec<u8>)> + Send + 'static,
{
    cx.update(crate::keys::bind_keys);
    let rt = tokio::runtime::Builder::new_current_thread();
    let rt = { rt }.enable_all().build().expect("a runtime");
    let dir = tempfile::tempdir().expect("a folder");
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("its address"));
    rt.spawn(serve(listener, answer));
    let server = origin.parse().expect("an address");
    let kept = yapp_client_core::paths::instance_dir(dir.path(), &server);
    std::fs::create_dir_all(&kept).expect("made");
    std::fs::write(kept.join("session.token"), SIGNED_IN).expect("written");
    let config = yapp_client_core::ClientConfig::new(server, dir.path().into());
    let client = rt.block_on(ClientHandle::restore(config));
    let client = client.expect("opened").expect("signed in");
    (window_of(cx, rt, client, origin, dir), kept)
}

/// A session as it's saved, and as the server answers signing in: Ida's.
pub(crate) const SIGNED_IN: &str = r#"{"token":"made-up","expires_at":"2099-01-01T00:00:00Z",
    "user":{"id":"01890a5d-ac96-774b-bcce-b302099a8057","username":"ida",
            "display_name":"Ida"}}"#;

fn window_of(
    cx: &mut TestAppContext,
    rt: tokio::runtime::Runtime,
    client: ClientHandle,
    origin: String,
    dir: tempfile::TempDir,
) -> Opened<'_> {
    let cache = client.cache_for_tests();
    let handle = crate::job::Jobs::on(rt.handle());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    Opened {
        shell,
        _closes: ClosesWindow::of(cx),
        cx,
        rt,
        cache,
        origin,
        dir,
    }
}

/// An input method is in the middle of a word ("ni"), after what's in the channel's message
/// box.
pub(crate) fn composing(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let input = shell.read_with(cx, |s, _| s.composer.input.clone());
    cx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ni", None, window, cx)
        })
    });
    cx.run_until_parked();
}

/// What the notice with what you had written says to a screen reader, and its buttons.
pub(crate) fn to_copy(cx: &mut VisualTestContext) -> Option<(String, Vec<String>)> {
    let tree = crate::a11y_tree::tree(cx);
    let mut said = tree.with_role("Status").into_iter();
    let said = said.find_map(|n| n.label.clone().filter(|l| l.contains("You had written")))?;
    let buttons = tree.buttons_in(&said);
    Some((said, buttons))
}

pub(crate) fn person(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.to_lowercase(),
        display_name: name.into(),
        avatar: None,
        bot: false,
    }
}

/// A workspace you're a `role` of, with public text channels called `channels`.
pub(crate) fn workspace(name: &str, role: Role, channels: &[&str]) -> WorkspaceDto {
    let id = WorkspaceId::new();
    let channel = |name: &&str| ChannelDto {
        id: ChannelId::new(),
        workspace_id: id,
        name: (*name).into(),
        kind: ChannelKind::Public,
        medium: Default::default(),
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
        muted_until: None,
        slow_mode_s: 0,
        room: None,
        access: Default::default(),
        repository: None,
    };
    WorkspaceDto {
        id,
        name: name.into(),
        role,
        sign_up_allowed: false,
        channels: channels.iter().map(channel).collect(),
        lockdown: None,
        timed_out_until: None,
        rules_pending: false,
        welcome_waits: false,
        everyone_moves: false,
        may_start_rooms: false,
        may_make_events: false,
        everyone_starts_rooms: false,
        everyone_makes_events: false,
        link_cards_off: false,
        youtube_cards_off: false,
        games_off: false,
        kept_out: Vec::new(),
        tone: Default::default(),
        soundboard: false,
        standing: None,
        sections: Vec::new(),
        look: Default::default(),
    }
}

pub(crate) fn seq(n: i64) -> Seq {
    Seq::try_from(n).expect("a seq")
}

/// The `n`th message of `channel`, a minute after the one before it.
pub(crate) fn message(channel: ChannelId, n: i64, author: &UserDto, body: &str) -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        components: Vec::new(),
        id: MessageId::new(),
        channel_id: channel,
        seq: Some(seq(n)),
        author: author.clone(),
        client_message_id: ClientMessageId::new(),
        body: body.into(),
        created_at: OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(29_000_000 + n),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: Vec::new(),
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        poll: None,
        event: None,
        play: None,
        silent: false,
        link_cards: None,
    }
}

/// `what` is for others in a channel.
pub(crate) fn not_for_you(what: ChannelUse) -> ChannelAccessDto {
    ChannelAccessDto {
        limits: vec![LimitDto {
            what,
            roles: Vec::new(),
            you_may: false,
        }],
        ..ChannelAccessDto::default()
    }
}

#[gpui::test]
fn what_a_test_opened_goes_with_it(cx: &mut TestAppContext) {
    let app = open(cx, vec![], vec![]);
    let shell = app.shell.downgrade();
    drop(app);
    assert!(shell.upgrade().is_none(), "something still holds the shell");
    assert!(cx.windows().is_empty());
}
