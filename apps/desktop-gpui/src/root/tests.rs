//! An invite's card and what the chat under it opens by itself.

use gpui::{TestAppContext, VisualTestContext};
use yapp_domain::Role;
use yapp_protocol::invite::parse_app_link;

use super::*;
use crate::form::testing::offline_client_with;
use crate::shell::ModalKind;
use crate::shell_fixture::workspace;

struct App_<'a> {
    root: Entity<Root>,
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn invite(host: &str) -> AppInvite {
    parse_app_link(&format!("yapp://invite/{host}/yapp_i_abc")).expect("a link")
}

/// The app, started from links to `hosts`, signed in where a welcome page waits for you.
fn started<'a>(cx: &'a mut TestAppContext, hosts: &[&str]) -> App_<'a> {
    cx.update(crate::keys::bind_keys);
    let home = workspace("Home", Role::Member, &["general"]);
    let ws = home.id;
    let (rt, client, dir) = offline_client_with(|cache| async move {
        let kept = cache.upsert_directory(vec![home], Vec::new()).await;
        kept.expect("workspaces kept");
    });
    client.pretend_welcome_waits(ws);
    let (handle, servers) = (
        crate::job::Jobs::on(rt.handle()),
        Servers::new(None, dir.path().into()),
    );
    let waiting: Vec<AppInvite> = hosts.iter().map(|host| invite(host)).collect();
    let (root, cx) = cx.add_window_view(|window, cx| {
        let (_, links) = tokio::sync::mpsc::unbounded_channel();
        let source = Source::Live {
            servers: Box::new(servers),
        };
        let mut root = Root::new(handle.clone(), source, None, links, window, cx);
        root.pending.extend(waiting);
        let shell = cx.new(|cx| {
            Shell::new(
                handle,
                client.clone(),
                false,
                None,
                Rc::default(),
                window,
                cx,
            )
        });
        root.screen = Screen::Chat {
            _sub: cx.subscribe(&shell, |_, _, _: &SignedOut, _| {}),
            view: shell,
            client,
            _capture: None,
        };
        root.screen_changed(window, cx);
        root
    });
    cx.run_until_parked();
    let shell = root.read_with(cx, |root, _| match &root.screen {
        Screen::Chat { view, .. } => view.clone(),
        _ => panic!("the chat"),
    });
    App_ {
        root,
        shell,
        cx,
        _rt: rt,
        _dir: dir,
    }
}

impl App_<'_> {
    fn welcomes(&mut self) -> bool {
        self.cx.run_until_parked();
        (self.shell).read_with(self.cx, |s, _| s.modal_is(ModalKind::Welcome))
    }

    /// The host of the invite that's asked about, which has the keys.
    fn asks_about(&mut self) -> Option<String> {
        self.cx.run_until_parked();
        let root = self.root.clone();
        self.cx.update(|window, cx| {
            let (card, _) = root.read(cx).offer.as_ref()?;
            let has_keys = card.focus_handle(cx).contains_focused(window, cx);
            assert!(has_keys, "the card has the keys");
            Some(card.read(cx).invite().host.clone())
        })
    }

    /// "Cancel" on the card.
    fn cancel(&mut self) {
        let root = self.root.clone();
        self.cx
            .update(|window, cx| root.update(cx, |root, cx| root.close_offer(window, cx)));
    }
}

/// Behind the card it would take the keys, and Enter agree to rules nobody saw.
#[gpui::test]
fn a_welcome_waits_until_every_invite_is_answered(cx: &mut TestAppContext) {
    let mut w = started(cx, &["one.example.org", "two.example.org"]);
    for host in ["one.example.org", "two.example.org"] {
        assert_eq!(w.asks_about().as_deref(), Some(host));
        assert!(!w.welcomes(), "under {host}'s");
        w.cancel();
    }
    assert_eq!(w.asks_about(), None);
    assert!(w.welcomes());
}

#[gpui::test]
fn started_from_a_link_the_link_comes_first(cx: &mut TestAppContext) {
    let mut w = started(cx, &["one.example.org"]);
    assert_eq!(w.asks_about().as_deref(), Some("one.example.org"));
    assert!(!w.welcomes());
    // Another link takes the card's place, and still nothing comes under it.
    let root = w.root.clone();
    w.cx.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.invite_arrived(invite("two.example.org"), window, cx)
        })
    });
    assert_eq!(w.asks_about().as_deref(), Some("two.example.org"));
    assert!(!w.welcomes());
    w.cancel();
    assert!(w.welcomes());
}

#[gpui::test]
fn without_a_link_the_welcome_comes_at_once(cx: &mut TestAppContext) {
    let mut w = started(cx, &[]);
    assert_eq!(w.asks_about(), None);
    assert!(w.welcomes());
}

/// Show, once a picture is sent: also where its channel's call has the chat's room.
#[gpui::test]
fn what_you_sent_is_shown_also_in_a_call(cx: &mut TestAppContext) {
    let w = started(cx, &[]);
    let (root, shell) = (w.root.clone(), w.shell.clone());
    let channel = w.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            let channel = s.workspaces[0].channels[0].id;
            let ada = yapp_domain::UserId::new();
            let seats = [(ada, true), (s.client.user_id(), false)]
                .map(|(user, shares)| crate::watch_and_talk::tests::seat(channel, user, shares));
            s.client.pretend_in_voice(channel, seats.into());
            s.client.watch_share(ada);
            s.select_channel(channel, cx);
            s.enlarged_share = Some(ada.into());
            s.place_chat(yapp_client_core::call::ChatPlace::Away, window, cx);
            channel
        })
    });
    w.cx.run_until_parked();
    assert!(!shell.read_with(w.cx, |s, _| s.chat_in_sight()));
    w.cx.update(|_, cx| root.update(cx, |root, cx| root.show_captured(channel, cx)));
    w.cx.run_until_parked();
    assert!(shell.read_with(w.cx, |s, _| s.chat_in_sight()));
}
