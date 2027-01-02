//! The Webhooks page as assistive technology and the keyboard get it: New webhook's
//! fields, a webhook's card and actions, and the URL box that offers to copy secrets
//! without ever showing them.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Focusable as _, TestAppContext, VisualTestContext};
use time::macros::datetime;
use yapp_client_core::ClientHandle;
use yapp_client_core::webhooks::NewWebhook;
use yapp_domain::{ChannelId, Role, Standing, UserId, WebhookId, WorkspaceId};
use yapp_protocol::http::UserDto;
use yapp_protocol::webhooks::WebhookDto;

use super::{Copyable, Shown, WebhooksEvent, WebhooksPage, new_webhook, outlived};
use crate::a11y_tree;
use crate::confirm::Confirmation;
use crate::form::testing::{ClosesWindow, client_served, press, run_jobs_until};
use crate::password_sheet::testing::{again, give, says};
use crate::remote::Remote;
use crate::theme::Theme;

fn user(username: &str, display_name: &str, bot: bool) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: username.into(),
        display_name: display_name.into(),
        avatar: None,
        bot,
    }
}

fn github(channel: ChannelId) -> WebhookDto {
    WebhookDto {
        id: WebhookId::new(),
        workspace_id: WorkspaceId::new(),
        channel_id: channel,
        name: "GitHub".into(),
        bot: user("github-hook", "GitHub", true),
        created_by: Some(user("ada", "Ada", false)),
        created_at: datetime!(2026-12-19 09:00:00 UTC),
        last_used_at: None,
        needs_address: false,
    }
}

/// Stand-ins shaped like the real thing, never a real secret.
const URL: &str = "https://chat.example/v1/hooks/id/yapp_wh_test-url-not-real";
const GITHUB_URL: &str = "https://chat.example/v1/hooks/id/yapp_wh_test-url-not-real/github";
const SECRET: &str = "yapp_whsig_test-secret-not-real";

/// The page with `#deploys` to post in and `webhooks` listed.
fn page(
    cx: &mut TestAppContext,
    channel: ChannelId,
    webhooks: Vec<WebhookDto>,
) -> (
    gpui::Entity<WebhooksPage>,
    &mut VisualTestContext,
    tokio::runtime::Runtime,
) {
    cx.update(crate::keys::bind_keys);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("c.sqlite3"),
            UserId::new(),
        ))
        .unwrap();
    let handle = crate::job::Jobs::on(rt.handle());
    let (view, cx) = cx.add_window_view(move |_, cx| {
        let mut p = WebhooksPage::new(
            handle,
            client,
            Theme::load(false),
            (WorkspaceId::new(), "Friends".into()),
            cx,
        );
        p.set_channels(vec![(channel, "deploys".into())], cx);
        p.webhooks = Remote::Loaded(webhooks);
        p
    });
    (view, cx, rt)
}

#[gpui::test]
fn a_webhook_shows_where_it_posts_and_offers_a_new_url_and_delete(cx: &mut TestAppContext) {
    let deploys = ChannelId::new();
    let (_view, cx, _rt) = page(cx, deploys, vec![github(deploys)]);

    let tree = a11y_tree::tree(cx);
    tree.labelled("GitHub (bot), posts in #deploys, last used Never");
    for action in ["New URL for GitHub", "Delete GitHub", "Make webhook"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    assert_eq!(tree.labelled("Name").role, "TextInput");
    let channel = tree.labelled("Channel");
    assert_eq!(channel.value.as_deref(), Some("#deploys"), "{channel:?}");
}

#[gpui::test]
fn enter_in_the_name_says_what_is_missing(cx: &mut TestAppContext) {
    let deploys = ChannelId::new();
    let (view, cx, _rt) = page(cx, deploys, Vec::new());
    cx.update(|window, cx| {
        let name = view.read(cx).name.focus_handle(cx);
        window.focus(&name, cx);
    });

    cx.simulate_keystrokes("enter");

    assert_eq!(
        a11y_tree::tree(cx)
            .labelled("Give the webhook a name.")
            .role,
        "Alert"
    );
}

#[gpui::test]
fn with_no_channel_to_post_in_the_button_still_says_so(cx: &mut TestAppContext) {
    let (view, cx, _rt) = page(cx, ChannelId::new(), Vec::new());
    view.update(cx, |p, cx| {
        p.set_channels(Vec::new(), cx);
        p.name.update(cx, |name, cx| name.set_text("Deploys", cx));
    });
    cx.run_until_parked();
    assert!(!a11y_tree::tree(cx).labelled("Make webhook").disabled);
    press(cx, "webhook-create");
    assert!(a11y_tree::tree(cx).has("Alert", "Pick the channel it posts in."));
}

#[gpui::test]
fn the_new_url_is_offered_to_copy_and_never_shown(cx: &mut TestAppContext) {
    let deploys = ChannelId::new();
    let hook = github(deploys);
    let (view, cx, _rt) = page(cx, deploys, vec![hook.clone()]);
    cx.update(|_, cx| {
        view.update(cx, |p, cx| {
            p.shown = Some(Shown::new(NewWebhook {
                webhook: hook,
                url: URL.into(),
                github_url: GITHUB_URL.into(),
                github_secret: SECRET.into(),
            }));
            cx.notify();
        })
    });

    let tree = a11y_tree::tree(cx);
    tree.labelled("URL for GitHub");
    tree.explains(&[
        "Copy it now: it's shown only once, and anyone who has it can post in #deploys. A script \
         posts JSON like {\"text\": \"Deployed\"} to the URL. For GitHub, use the GitHub URL as the \
         Payload URL, application/json, and the secret as the Secret.",
    ]);
    for action in ["Copy URL", "Copy GitHub URL", "Copy GitHub secret", "Done"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    let leaks = tree
        .nodes
        .iter()
        .flat_map(|n| [&n.label, &n.value])
        .flatten()
        .filter(|text| text.contains("yapp_wh"))
        .count();
    assert_eq!(leaks, 0, "no URL or secret is on the page");

    cx.update(|_, cx| view.update(cx, |p, cx| p.forget_shown(cx)));
    let tree = a11y_tree::tree(cx);
    assert!(
        tree.nodes
            .iter()
            .all(|n| n.label.as_deref() != Some("URL for GitHub")),
        "Done forgets it"
    );
    assert!(view.read_with(cx, |p, _| p.shown.is_none()));
}

#[test]
fn a_new_webhook_needs_a_proper_name_and_a_channel() {
    let deploys = ChannelId::new();
    assert_eq!(
        new_webhook("  GitHub  ", Some(deploys)),
        Ok(("GitHub".to_owned(), deploys))
    );
    assert_eq!(
        new_webhook("   ", Some(deploys)),
        Err("Give the webhook a name.".to_owned())
    );
    assert_eq!(
        new_webhook(&"x".repeat(65), Some(deploys)),
        Err("Keep the name to 64 characters.".to_owned())
    );
    assert_eq!(
        new_webhook("CI", None),
        Err("Pick the channel it posts in.".to_owned())
    );
}

#[test]
fn a_webhook_is_marked_once_its_maker_couldnt_make_it() {
    let maker = UserId::new();
    let says = |known: Option<Option<bool>>| {
        let makers = known.map(|may| (maker, may)).into_iter().collect();
        outlived(maker, &makers)
    };
    assert!(says(None).unwrap().contains("has left"));
    assert!(
        says(Some(Some(false)))
            .unwrap()
            .contains("can't make webhooks")
    );
    assert_eq!(says(Some(Some(true))), None);
    assert_eq!(says(Some(None)), None, "nothing is said on a guess");
}

#[test]
fn a_webhook_may_post_in_text_channels_only() {
    use yapp_client_core::cache::ChannelSummary;
    use yapp_domain::{ChannelKind, ChannelMedium, Seq};
    let channel = |name: &str, kind, medium| ChannelSummary {
        id: ChannelId::new(),
        workspace_id: WorkspaceId::new(),
        name: name.into(),
        kind,
        medium,
        latest_seq: Seq::ZERO,
        contiguous_seq: Seq::ZERO,
        unread: 0,
        mentions: 0,
        topic: String::new(),
        muted: false,
        muted_until: None,
    };
    let channels = [
        channel("random", ChannelKind::Public, ChannelMedium::Text),
        channel("ops", ChannelKind::Private, ChannelMedium::Text),
        channel("lounge", ChannelKind::Public, ChannelMedium::Voice),
        channel("later", ChannelKind::Unknown, ChannelMedium::Text),
        channel("deploys", ChannelKind::Public, ChannelMedium::Text),
    ];
    let names: Vec<_> = super::channel_choices(&channels)
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    assert_eq!(names, ["deploys", "ops", "random"]);
}

/// A webhook just made, with all there is to copy.
fn new_webhook_made() -> Shown {
    Shown::new(NewWebhook {
        webhook: github(ChannelId::new()),
        url: URL.into(),
        github_url: GITHUB_URL.into(),
        github_secret: SECRET.into(),
    })
}

impl WebhooksPage {
    /// A webhook was just made, and its URL is on screen.
    pub(in crate::running) fn pretend_new_url(&mut self, cx: &mut gpui::Context<Self>) {
        self.shown = Some(new_webhook_made());
        cx.notify();
    }

    /// Its URL was copied.
    pub(in crate::running) fn pretend_copied(&mut self, cx: &mut gpui::Context<Self>) {
        self.copy(Copyable::Url, cx);
    }
}

#[test]
fn a_url_is_enough_to_have_copied_and_github_takes_both() {
    use Copyable::{GithubSecret, GithubUrl, Url};
    for (copied, enough) in [
        (&[][..], false),
        (&[Url], true),
        (&[GithubUrl], false),
        (&[GithubSecret, GithubSecret], false),
        (&[GithubSecret, GithubUrl], true),
    ] {
        let mut shown = new_webhook_made();
        shown.copied = copied.to_vec();
        assert_eq!(shown.is_copied(), enough, "{copied:?}");
    }
}

/// What a server said to each request, and what it was sent.
type Sent = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

struct Asking<'a> {
    view: gpui::Entity<WebhooksPage>,
    _closes: ClosesWindow,
    rt: tokio::runtime::Runtime,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    sent: Sent,
    asked: Rc<RefCell<Vec<Confirmation>>>,
    _dir: tempfile::TempDir,
}

/// The page on a server that takes "right" for the password, where `GitHub` has no URL.
fn asking(cx: &mut TestAppContext) -> Asking<'_> {
    cx.update(crate::keys::bind_keys);
    let sent = Sent::default();
    let log = sent.clone();
    let channel = ChannelId::new();
    let mut hook = github(channel);
    hook.needs_address = true;
    let listed = hook.clone();
    let (rt, client, dir) = client_served(move |request| {
        let answer = match request.method.as_str() {
            "GET" => (200, serde_json::json!({"webhooks": [listed]}).to_string()),
            _ => {
                let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
                let right = body["proof"]["password"] == "right";
                log.lock().unwrap().push((request.path, body));
                match right {
                    true => (200, made(&listed)),
                    false => (403, WRONG.to_owned()),
                }
            }
        };
        async move { answer }
    });
    let friends = (WorkspaceId::new(), "Friends".to_owned());
    client.pretend_all_to_run(friends.0, Standing::built_in(Role::Owner));
    client.pretend_server_has_keys(true);
    let (handle, shown) = (crate::job::Jobs::on(rt.handle()), client.clone());
    let (view, cx) = cx.add_window_view(move |_, cx| {
        let mut p = WebhooksPage::new(handle, shown, Theme::load(false), friends, cx);
        p.set_channels(vec![(channel, "deploys".into())], cx);
        p.webhooks = Remote::Loaded(vec![hook]);
        p
    });
    let asked: Rc<RefCell<Vec<Confirmation>>> = Rc::default();
    let hears = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &WebhooksEvent, _| {
            let WebhooksEvent::Confirm(question) = event;
            hears.borrow_mut().push(question.clone());
        })
        .detach();
    });
    Asking {
        _closes: ClosesWindow::of(cx),
        view,
        cx,
        rt,
        client,
        sent,
        asked,
        _dir: dir,
    }
}

const WRONG: &str = r#"{"error":{"code":"wrong_password","message":"-"}}"#;

fn made(hook: &WebhookDto) -> String {
    serde_json::json!({
        "webhook": hook,
        "secrets": {"path": "/v1/hooks/id/yapp_wh_test-not-real", "github_secret": SECRET},
    })
    .to_string()
}

/// A wrong password leaves the name as it was; the right one makes it.
#[gpui::test]
fn a_new_webhook_takes_your_password(cx: &mut TestAppContext) {
    // What's named last goes first.
    let Asking {
        _dir,
        rt,
        _closes,
        view,
        cx,
        client,
        sent,
        asked,
    } = asking(cx);
    let name =
        |cx: &mut VisualTestContext| view.read_with(cx, |p, cx| p.name.read(cx).text().to_owned());
    view.update(cx, |p, cx| {
        p.name.update(cx, |n, cx| n.set_text("Deploys", cx))
    });
    press(cx, "webhook-create");
    assert!(sent.lock().unwrap().is_empty(), "it asks first");
    let question = asked.borrow_mut().pop().expect("a question");
    assert_eq!(question.ask.title, "Make the webhook Deploys in Friends?");
    // Left there: nothing is made, and the name is still filled in.
    assert_eq!(name(cx), "Deploys");

    let sheet = give(&question, "wrong", &rt, &client, cx);
    assert!(run_jobs_until(&rt, cx, |cx| says(&sheet, cx).is_some()));
    assert_eq!(says(&sheet, cx).as_deref(), Some("That password is wrong."));
    assert_eq!(name(cx), "Deploys");
    view.read_with(cx, |p, _| assert!(p.notice.is_none() && !p.busy));

    again(&sheet, "right", cx);
    let shown = |cx: &mut VisualTestContext| view.read_with(cx, |p, _| p.shown.is_some());
    assert!(run_jobs_until(&rt, cx, shown));
    assert_eq!(name(cx), "");
    let sent = sent.lock().unwrap();
    let bodies: Vec<_> = sent
        .iter()
        .map(|(_, b)| (&b["name"], &b["proof"]["password"]))
        .collect();
    assert_eq!(
        bodies,
        [
            (&"Deploys".into(), &"wrong".into()),
            (&"Deploys".into(), &"right".into())
        ]
    );
}

#[gpui::test]
fn one_without_a_url_says_so_and_gets_one(cx: &mut TestAppContext) {
    // What's named last goes first.
    let Asking {
        _dir,
        rt,
        _closes,
        view,
        cx,
        client,
        sent,
        asked,
    } = asking(cx);
    let tree = a11y_tree::tree(cx);
    tree.labelled("GitHub (bot), posts in #deploys, last used Never, needs a new URL");
    view.update(cx, |p, cx| {
        let hook = p.webhooks.loaded().unwrap()[0].clone();
        p.ask_for_new_url(&hook, cx);
    });
    cx.run_until_parked();
    let question = asked.borrow_mut().pop().expect("a question");
    assert!(
        question.ask.detail.contains("It has none now"),
        "{:?}",
        question.ask
    );
    let _sheet = give(&question, "right", &rt, &client, cx);
    let shown = |cx: &mut VisualTestContext| view.read_with(cx, |p, _| p.shown.is_some());
    assert!(run_jobs_until(&rt, cx, shown));
    assert!(sent.lock().unwrap()[0].0.ends_with("/regenerate"));
}

#[gpui::test]
fn a_long_name_stays_inside_its_card(cx: &mut TestAppContext) {
    let channel = ChannelId::new();
    let mut hook = github(channel);
    hook.name = "A webhook whose name is as long as a name may be, which is 64".into();
    let (_, cx, _rt) = page(cx, channel, vec![hook]);
    cx.simulate_resize(gpui::size(gpui::px(300.0), gpui::px(600.0)));
    cx.run_until_parked();
    let name = cx.debug_bounds("webhook-name").expect("drawn");
    assert!(name.right() < gpui::px(300.0), "{name:?}");
}
