//! The AI tools pages as assistive technology and the keyboard get them: each state of
//! both pages, the password form, the box that offers a token to copy without drawing
//! it and forgets it on Done or on leaving, a late answer kept off the page, and each
//! revoke asked first. Jobs run on a current-thread runtime, on the test's thread
//! (`form::testing`).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use jiff::tz::TimeZone;
use time::macros::datetime;
use yapp_client_core::ClientError;
use yapp_client_core::ai_tokens::NewAiToken;
use yapp_client_core::two_factor::NOT_A_CODE;
use yapp_domain::{AccessTokenId, Role as WorkspaceRole, Standing, UserId, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiScope, AiTokenDto, AiTokensResponse, AiToolsResponse, MemberAiTokenDto,
};
use yapp_protocol::http::UserDto;

use super::mine::{AiToolsEvent, AiToolsPage, Copyable, SWITCHED_OFF_OR_OLD, TokenForm, new_token};
use super::mine_view::{INTRO, NO_MAKING, NONE_ALLOWED};
use super::what_it_reads;
use super::workspace::{
    self, NO_SWITCHING_ON, WHAT_IT_ALLOWS, WorkspaceAiToolsEvent, WorkspaceAiToolsPage,
};
use crate::a11y_tree::{self, A11yTree};
use crate::confirm::Ask;
use crate::form::testing::{offline_client, run_jobs_until};
use crate::remote::Remote;
use crate::theme::Theme;

/// A stand-in shaped like a token, never a real one.
const SECRET: &str = "yapp_mcp_test-not-a-real-token";

fn token(name: &str, workspace: WorkspaceId) -> AiTokenDto {
    AiTokenDto {
        id: AccessTokenId::new(),
        workspace_id: workspace,
        name: name.into(),
        scopes: vec![AiScope::ChannelsRead, AiScope::MessagesRead],
        private_channels: false,
        created_at: datetime!(2026-12-21 09:00:00 UTC),
        expires_at: datetime!(2027-01-20 09:00:00 UTC),
        last_used_at: Some(datetime!(2026-12-21 14:05:00 UTC)),
    }
}

fn made(name: &str, workspace: WorkspaceId) -> NewAiToken {
    NewAiToken::new(
        token(name, workspace),
        SECRET.into(),
        "https://chat.example",
    )
}

/// How many labels or values on the page hold anything of a token.
fn leaks(tree: &A11yTree) -> usize {
    tree.nodes
        .iter()
        .flat_map(|n| [&n.label, &n.value])
        .flatten()
        .filter(|text| text.contains("yapp_mcp_"))
        .count()
}

fn has_label(tree: &A11yTree, label: &str) -> bool {
    tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
}

/// The names of the page's Revoke buttons, in order.
fn revoke_buttons(tree: &A11yTree) -> Vec<String> {
    tree.with_role("Button")
        .into_iter()
        .filter_map(|n| n.label.clone())
        .filter(|label| label.starts_with("Revoke"))
        .collect()
}

// ---- Settings › You › AI tools ----------------------------------------------------------

struct Mine<'a> {
    view: Entity<AiToolsPage>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
    /// What the page asked the panel to confirm.
    asked: Rc<RefCell<Vec<Ask>>>,
}

/// The page, as it is before its list arrives.
fn mine(cx: &mut TestAppContext) -> Mine<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let handle = crate::job::Jobs::on(rt.handle());
    let (view, cx) = cx.add_window_view(move |_, cx| {
        let mut p = AiToolsPage::new(handle, client, Theme::load(false), cx);
        p.tz = TimeZone::UTC;
        p.can_make = true;
        p
    });
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &AiToolsEvent, _| match event {
            AiToolsEvent::Confirm(c) => seen.borrow_mut().push(c.ask.clone()),
        })
        .detach()
    });
    Mine {
        view,
        cx,
        rt,
        _dir: dir,
        asked,
    }
}

impl Mine<'_> {
    /// The list as the server answered: `tokens`, and `allowed` workspaces.
    fn loaded(&mut self, allowed: Vec<WorkspaceId>, tokens: Vec<AiTokenDto>) {
        self.view.update(self.cx, |p, cx| {
            p.loaded(
                Remote::Loaded(AiTokensResponse {
                    tokens,
                    workspaces: allowed,
                }),
                cx,
            )
        });
        self.cx.run_until_parked();
    }

    /// A workspace allows AI tools, and the form is open.
    fn form_open(&mut self) -> WorkspaceId {
        let ws = WorkspaceId::new();
        self.loaded(vec![ws], Vec::new());
        self.view.update(self.cx, |p, cx| p.open_form(cx));
        self.cx.run_until_parked();
        ws
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    fn read<R>(&mut self, f: impl FnOnce(&AiToolsPage) -> R) -> R {
        self.view.read_with(self.cx, |p, _| f(p))
    }

    fn visit(&mut self) -> u64 {
        self.read(|p| p.visit)
    }

    /// The answer to Make token, asked on `visit`.
    fn answered(&mut self, visit: u64, made: Result<NewAiToken, ClientError>) {
        self.view.update(self.cx, |p, cx| {
            p.token_answered(visit, "Friends".into(), made, cx)
        });
        self.cx.run_until_parked();
    }

    fn type_in(&mut self, field: Field, text: &str) {
        self.view.update(self.cx, |p, cx| {
            let input = match field {
                Field::Name => p.name.clone(),
                Field::Password => p.password.clone(),
                Field::Code => p.code.clone(),
            };
            input.update(cx, |i, cx| i.set_text(text.to_owned(), cx));
        });
    }

    /// Enter in the name field.
    fn press_enter_in_name(&mut self) {
        let view = self.view.clone();
        self.cx.update(|window, cx| {
            let name = view.read(cx).name.focus_handle(cx);
            window.focus(&name, cx);
        });
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
    }

    fn alert(&mut self) -> Option<String> {
        self.tree()
            .with_role("Alert")
            .first()
            .and_then(|n| n.label.clone())
    }
}

#[derive(Clone, Copy)]
enum Field {
    Name,
    Password,
    Code,
}

#[gpui::test]
fn the_page_says_what_ai_tools_read_and_loads(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.tree();
    m.cx.executor().advance_clock(crate::ui::waiting::SLOW);
    m.cx.run_until_parked();
    let tree = m.tree();
    assert!(INTRO.contains("direct messages are never shared"));
    assert_eq!(tree.labelled(INTRO).role, "Note");
    assert_eq!(tree.labelled("Loading your tokens…").role, "Status");
}

#[gpui::test]
fn a_list_that_doesnt_load_says_why_with_try_again_in_a_tab_shown(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.view.update(m.cx, |p, cx| {
        p.list_answered(Err(ClientError::Network("refused".into())), cx)
    });
    let tree = m.tree();
    assert_eq!(tree.labelled("Can't reach the server.").role, "Alert");
    assert_eq!(tree.labelled("Try again").role, "Button");
    assert!(
        m.read(|p| p.offered()),
        "the tab shows, so Try again is in reach"
    );

    // Without `mcp.v1`, a failure alone says nothing is in use: no tab.
    m.view.update(m.cx, |p, _| p.can_make = false);
    assert!(!m.read(|p| p.offered()));
}

#[gpui::test]
fn a_server_without_the_routes_never_shows_the_tab(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.view.update(m.cx, |p, cx| {
        p.list_answered(Err(ClientError::ServerOutdated), cx)
    });
    assert!(!m.read(|p| p.offered()));
}

#[gpui::test]
fn without_ai_tools_on_the_server_your_tokens_can_still_be_revoked(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.view.update(m.cx, |p, _| p.can_make = false);
    let ws = WorkspaceId::new();
    m.loaded(Vec::new(), vec![token("Claude", ws)]);
    assert!(m.read(|p| p.offered()), "a token held shows the tab");
    let tree = m.tree();
    assert_eq!(tree.labelled(NO_MAKING).role, "Note");
    assert!(!has_label(&tree, "Make a token"));
    for action in ["Revoke Claude", "Revoke all"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    // Nothing is sent from a form that isn't offered.
    m.view.update(m.cx, |p, cx| {
        p.form_open = true;
        p.create(cx);
    });
    assert!(!m.read(|p| p.busy));
}

#[gpui::test]
fn with_no_workspace_allowing_them_it_says_where_to_turn_them_on(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.loaded(Vec::new(), Vec::new());
    let tree = m.tree();
    assert_eq!(tree.labelled(NONE_ALLOWED).role, "Note");
    assert!(!has_label(&tree, "Make a token"));
    assert!(!m.read(|p| p.offered()), "the tab stays hidden");
}

#[gpui::test]
fn with_a_workspace_allowing_them_the_tab_shows_and_the_list_is_empty(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.loaded(vec![WorkspaceId::new()], Vec::new());
    let tree = m.tree();
    assert_eq!(tree.labelled("Make a token").role, "Button");
    assert_eq!(tree.labelled("No AI tokens").role, "Note");
    assert!(!has_label(&tree, "Revoke all"));
    assert!(m.read(|p| p.offered()));

    // It stays while Settings is open, even once nothing allows them any more.
    m.loaded(Vec::new(), Vec::new());
    assert!(m.read(|p| p.offered()));
}

#[gpui::test]
fn the_form_asks_for_a_name_what_it_reads_how_long_and_the_password(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    let tree = m.tree();
    assert_eq!(tree.labelled("New token").role, "Group");
    assert_eq!(tree.labelled("Name").role, "TextInput");
    assert_eq!(tree.labelled("Password").role, "PasswordInput");
    assert!(!has_label(&tree, "Two-step code"), "only when it's on");
    for (choice, on) in [
        ("Messages: search and read them", "True"),
        ("Members: who's in the workspace", "False"),
        ("Private channels I'm in", "False"),
    ] {
        let row = tree.labelled(choice);
        assert_eq!(row.role, "CheckBox", "{choice}");
        assert_eq!(row.toggled.as_deref(), Some(on), "{choice}");
    }
    let ends = tree
        .with_role("RadioGroup")
        .into_iter()
        .find(|n| n.label.as_deref() == Some("Ends after"))
        .expect("the expiry choice");
    let options: Vec<_> = tree
        .children_of(ends)
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert_eq!(options, ["7 days", "30 days", "90 days"]);
    assert_eq!(m.read(|p| p.expires_in_days), 30, "30 days unless chosen");
    for action in ["Make token", "Cancel"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }

    m.view.update(m.cx, |p, _| p.needs_code = true);
    m.cx.run_until_parked();
    assert_eq!(m.tree().labelled("Two-step code").role, "TextInput");
}

#[gpui::test]
fn enter_says_what_is_missing_before_anything_is_sent(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    m.press_enter_in_name();
    assert_eq!(m.alert().as_deref(), Some("Give the token a name."));

    m.type_in(Field::Name, "Claude on my laptop");
    m.press_enter_in_name();
    assert_eq!(m.alert().as_deref(), Some("Enter your password."));

    m.type_in(Field::Password, "a password");
    m.view.update(m.cx, |p, _| p.needs_code = true);
    m.type_in(Field::Code, "12");
    m.press_enter_in_name();
    assert_eq!(m.alert().as_deref(), Some(NOT_A_CODE));
    assert!(!m.read(|p| p.busy), "nothing was sent");
}

#[gpui::test]
fn make_token_runs_its_job_and_says_why_it_failed(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    m.type_in(Field::Name, "Claude");
    m.type_in(Field::Password, "a password");
    m.press_enter_in_name();
    assert!(m.read(|p| p.busy), "sent");
    // This client has never met a server with AI tools: refused before sending.
    let rt = &m.rt;
    let view = m.view.clone();
    assert!(run_jobs_until(rt, m.cx, |cx| view.read_with(cx, |p, _| !p.busy)));
    assert_eq!(
        m.alert().as_deref(),
        Some(SWITCHED_OFF_OR_OLD),
        "a stale mcp.v1 says AI tools may be off, not only an old server"
    );
    assert!(m.read(|p| p.shown.is_none()));
}

#[gpui::test]
fn a_lost_answer_clears_the_password_and_checks_the_list(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    m.type_in(Field::Password, "a password");
    let (visit, before) = (m.visit(), m.read(|p| p.reloads));
    m.answered(visit, Err(ClientError::Network("timed out".into())));
    let view = m.view.clone();
    assert!(m.cx.update(|_, cx| view.read(cx).password.read(cx).text().is_empty()));
    assert_eq!(
        m.alert().as_deref(),
        Some(
            "Can't reach the server. It may have been made anyway: \
             check Your tokens below."
        )
    );
    assert!(m.read(|p| p.reloads) > before, "the list is fetched again");

    // A plain no clears the password too, and fetches nothing.
    m.type_in(Field::Password, "a password");
    let before = m.read(|p| p.reloads);
    m.answered(visit, Err(ClientError::Refused("Not now.".into())));
    assert!(m.cx.update(|_, cx| view.read(cx).password.read(cx).text().is_empty()));
    assert_eq!(m.alert().as_deref(), Some("Not now."));
    assert_eq!(m.read(|p| p.reloads), before);
}

#[gpui::test]
fn a_failed_revoke_keeps_the_token_on_screen(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = m.form_open();
    let visit = m.visit();
    m.answered(visit, Ok(made("Claude", ws)));
    let shown_id = m
        .read(|p| p.shown.as_ref().map(|s| s.new.token.id))
        .unwrap();

    m.view.update(m.cx, |p, cx| {
        p.revoke_answered(None, visit, Err("Can't reach the server.".into()), cx)
    });
    assert!(
        m.read(|p| p.shown.is_some()),
        "a failed Revoke all keeps it"
    );
    m.view.update(m.cx, |p, cx| {
        p.revoke_answered(Some(AccessTokenId::new()), visit, Ok(()), cx)
    });
    assert!(m.read(|p| p.shown.is_some()), "revoking another keeps it");
    m.view.update(m.cx, |p, cx| {
        p.revoke_answered(Some(shown_id), visit, Ok(()), cx)
    });
    assert!(m.read(|p| p.shown.is_none()), "revoking it forgets it");

    m.answered(visit, Ok(made("Again", ws)));
    assert!(m.read(|p| p.shown.is_some()));
    m.view
        .update(m.cx, |p, cx| p.revoke_answered(None, visit, Ok(()), cx));
    assert!(m.read(|p| p.shown.is_none()), "so does Revoke all");
}

#[gpui::test]
fn a_wrong_password_is_said_and_cleared(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    m.type_in(Field::Password, "not it");
    let visit = m.visit();
    m.answered(visit, Err(ClientError::WrongPassword));
    assert_eq!(m.alert().as_deref(), Some("That password is wrong."));
    let view = m.view.clone();
    assert!(m.cx.update(|_, cx| view.read(cx).password.read(cx).text().is_empty()));
    assert!(m.read(|p| p.form_open), "the rest stays to try again");
}

#[gpui::test]
fn a_code_asked_for_brings_the_code_field(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    let visit = m.visit();
    m.answered(visit, Err(ClientError::TwoFactorRequired));
    let tree = m.tree();
    assert_eq!(tree.labelled("Two-step code").role, "TextInput");
    assert_eq!(
        tree.with_role("Alert")[0].label.as_deref(),
        Some("Enter the 6-digit code from your authenticator app.")
    );
}

#[gpui::test]
fn the_token_is_offered_to_copy_once_and_never_drawn(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = m.form_open();
    m.type_in(Field::Password, "a password");
    let visit = m.visit();
    m.answered(visit, Ok(made("Claude", ws)));

    let tree = m.tree();
    assert_eq!(tree.labelled("“Claude” for Friends").role, "Group");
    let notes = tree.with_role("Note").into_iter();
    let copy_now = |n: &&a11y_tree::A11yNode| {
        let words = n.label.as_deref();
        words.is_some_and(|w| w.starts_with("Copy it now: it's shown only once."))
    };
    assert_eq!(notes.filter(copy_now).count(), 1);
    for action in [
        "Copy HTTP config",
        "Copy stdio config",
        "Copy token",
        "Done",
    ] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    assert_eq!(leaks(&tree), 0, "no token on the page");
    assert!(!has_label(&tree, "New token"), "the form closed");
    let view = m.view.clone();
    assert!(
        m.cx.update(|_, cx| view.read(cx).password.read(cx).text().is_empty()),
        "and forgot the password"
    );

    m.view
        .update(m.cx, |p, cx| p.copy(Copyable::HttpConfig, cx));
    let copied =
        m.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
            .unwrap_or_default();
    assert!(copied.contains("https://chat.example/v1/mcp"));
    assert!(
        copied.contains(&format!("Bearer {SECRET}")),
        "the config holds it"
    );
    assert_eq!(m.alert(), None);

    m.view.update(m.cx, |p, cx| p.forget_shown(cx));
    m.cx.run_until_parked();
    let tree = m.tree();
    assert!(!has_label(&tree, "“Claude” for Friends"), "Done forgets it");
    assert!(m.read(|p| p.shown.is_none()));
}

#[gpui::test]
fn leaving_forgets_the_token_and_what_was_typed(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = m.form_open();
    m.type_in(Field::Name, "Second");
    m.type_in(Field::Password, "a password");
    let visit = m.visit();
    m.answered(visit, Ok(made("First", ws)));
    m.view.update(m.cx, |p, cx| p.open_form(cx));
    m.type_in(Field::Password, "typed again");

    m.view.update(m.cx, |p, cx| p.left(cx));
    m.cx.run_until_parked();
    assert!(m.read(|p| p.shown.is_none() && !p.form_open));
    let view = m.view.clone();
    assert!(m.cx.update(|_, cx| view.read(cx).password.read(cx).text().is_empty()));
    assert!(!has_label(&m.tree(), "“First” for Friends"));
}

#[gpui::test]
fn a_token_that_comes_back_after_you_left_is_never_shown(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = m.form_open();
    let asked_on = m.visit();
    m.view.update(m.cx, |p, cx| p.left(cx));

    m.answered(asked_on, Ok(made("Late", ws)));
    assert!(m.read(|p| p.shown.is_none()), "not on this visit");
    let tree = m.tree();
    assert_eq!(leaks(&tree), 0);
    assert_eq!(
        tree.with_role("Alert")[0].label.as_deref(),
        Some(
            "Your token “Late” was made after you left this page, so it isn't shown. Revoke \
             it below and make another."
        )
    );
    // A late failure says nothing on a later visit.
    m.view.update(m.cx, |p, cx| p.left(cx));
    m.answered(asked_on, Err(ClientError::WrongPassword));
    assert_eq!(m.alert(), None);
}

#[gpui::test]
fn each_token_shows_what_it_reads_and_last_use_and_revoking_asks_first(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = WorkspaceId::new();
    let used = token("Claude", ws);
    let mut never = token("Cursor", ws);
    never.last_used_at = None;
    m.loaded(vec![ws], vec![used.clone(), never]);

    let tree = m.tree();
    tree.labelled("Claude, reads a workspace, last used 21 Dec, 14:05");
    tree.labelled("Cursor, reads a workspace, last used Never");
    assert_eq!(tree.with_role("ListItem").len(), 2);
    assert_eq!(tree.labelled("Revoke all").role, "Button");

    m.view.update(m.cx, |p, cx| p.ask_to_revoke(&used, cx));
    m.view.update(m.cx, |p, cx| p.ask_to_revoke_all(cx));
    let asked: Vec<_> = m.asked.borrow().iter().map(|a| a.title.clone()).collect();
    assert_eq!(asked, ["Revoke “Claude”?", "Revoke all your AI tokens?"]);
}

#[gpui::test]
fn each_revoke_button_is_announced_with_its_tokens_name(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    let ws = WorkspaceId::new();
    m.loaded(
        vec![ws],
        vec![token("My assistant", ws), token("Cursor", ws)],
    );
    assert_eq!(
        revoke_buttons(&m.tree()),
        ["Revoke My assistant", "Revoke Cursor", "Revoke all"]
    );
}

// ---- The workspace's own AI tools page ---------------------------------------------------

struct Admin<'a> {
    view: Entity<WorkspaceAiToolsPage>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
    asked: Rc<RefCell<Vec<Ask>>>,
}

fn admin(cx: &mut TestAppContext) -> Admin<'_> {
    let (rt, client, dir) = offline_client();
    let handle = crate::job::Jobs::on(rt.handle());
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut p = WorkspaceAiToolsPage::new(
            handle,
            client,
            Theme::load(false),
            (WorkspaceId::new(), "Friends".into()),
        );
        p.tz = TimeZone::UTC;
        p.can_switch_on = true;
        p
    });
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &view,
            move |_, event: &WorkspaceAiToolsEvent, _| match event {
                WorkspaceAiToolsEvent::Confirm(c) => seen.borrow_mut().push(c.ask.clone()),
            },
        )
        .detach()
    });
    Admin {
        view,
        cx,
        rt,
        _dir: dir,
        asked,
    }
}

impl Admin<'_> {
    fn show(&mut self, tools: Remote<AiToolsResponse>) {
        self.view.update(self.cx, |p, cx| {
            p.tools = tools;
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }
}

fn member_token(name: &str) -> MemberAiTokenDto {
    MemberAiTokenDto {
        user: UserDto {
            id: UserId::new(),
            username: "bob".into(),
            display_name: "Bob".into(),
            avatar: None,
            bot: false,
        },
        token: token(name, WorkspaceId::new()),
    }
}

#[gpui::test]
fn the_admin_page_loads_and_says_why_it_couldnt(cx: &mut TestAppContext) {
    let mut a = admin(cx);
    a.tree();
    a.cx.executor().advance_clock(crate::ui::waiting::SLOW);
    a.cx.run_until_parked();
    let tree = a.tree();
    assert_eq!(tree.labelled(WHAT_IT_ALLOWS).role, "Note");
    assert!(WHAT_IT_ALLOWS.contains("Direct messages are never included"));
    assert_eq!(tree.labelled("Loading AI tools…").role, "Status");

    a.show(Remote::Failed("Can't reach the server.".into()));
    let tree = a.tree();
    assert_eq!(tree.labelled("Can't reach the server.").role, "Alert");
    assert_eq!(tree.labelled("Try again").role, "Button");
}

#[gpui::test]
fn switched_off_it_shows_the_switch_alone(cx: &mut TestAppContext) {
    let mut a = admin(cx);
    a.show(Remote::Loaded(AiToolsResponse {
        enabled: false,
        tokens: Vec::new(),
    }));
    let tree = a.tree();
    let switch = tree.labelled("Let members' AI tools read Friends");
    assert_eq!(switch.role, "CheckBox");
    assert_eq!(switch.toggled.as_deref(), Some("False"));
    assert!(!has_label(&tree, "Members' tokens"));
    assert!(!has_label(&tree, "No member has made a token yet"));
}

#[gpui::test]
fn turning_on_from_an_old_server_says_it_cant(cx: &mut TestAppContext) {
    let mut a = admin(cx);
    a.show(Remote::Loaded(AiToolsResponse {
        enabled: false,
        tokens: Vec::new(),
    }));
    a.view.update(a.cx, |p, cx| p.flip(cx));
    let (rt, view) = (&a.rt, a.view.clone());
    assert!(run_jobs_until(rt, a.cx, |cx| {
        view.read_with(cx, |p, _| p.notice.is_some())
    }));
    let tree = a.tree();
    assert_eq!(
        tree.with_role("Alert")[0].label.as_deref(),
        Some(SWITCHED_OFF_OR_OLD)
    );
    assert!(a.asked.borrow().is_empty(), "turning on isn't asked");
}

#[gpui::test]
fn without_ai_tools_on_the_server_an_admin_can_still_switch_off_and_revoke(
    cx: &mut TestAppContext,
) {
    let mut a = admin(cx);
    a.view.update(a.cx, |p, _| p.can_switch_on = false);
    let answer = |enabled, tokens| Ok(AiToolsResponse { enabled, tokens });
    a.view.update(a.cx, |p, cx| {
        p.tools_answered(answer(false, Vec::new()), None, cx)
    });
    assert!(
        !a.view.read_with(a.cx, |p, _| p.offered()),
        "never on: no tab"
    );

    let bobs = member_token("Claude");
    a.view.update(a.cx, |p, cx| {
        p.tools_answered(answer(true, vec![bobs.clone()]), None, cx)
    });
    assert!(
        a.view.read_with(a.cx, |p, _| p.offered()),
        "on: the tab shows"
    );
    let tree = a.tree();
    assert_eq!(tree.labelled(NO_SWITCHING_ON).role, "Note");
    assert_eq!(
        tree.labelled("Let members' AI tools read Friends")
            .toggled
            .as_deref(),
        Some("True"),
        "on, it can still be turned off"
    );
    assert_eq!(tree.labelled("Revoke Bob's token “Claude”").role, "Button");
    a.view.update(a.cx, |p, cx| p.flip(cx));
    assert_eq!(a.asked.borrow().len(), 1, "turning off asks first");

    a.view.update(a.cx, |p, cx| {
        p.tools_answered(answer(false, Vec::new()), Some("Off.".into()), cx)
    });
    let tree = a.tree();
    assert!(
        !has_label(&tree, "Let members' AI tools read Friends"),
        "off, there's nothing to press"
    );
    assert_eq!(tree.labelled(NO_SWITCHING_ON).role, "Note");
    assert!(a.view.read_with(a.cx, |p, _| p.offered()), "the tab stays");
    a.view.update(a.cx, |p, cx| p.flip(cx));
    assert!(
        !a.view.read_with(a.cx, |p, _| p.busy),
        "and turning on isn't tried"
    );
}

#[gpui::test]
fn a_server_without_the_routes_never_shows_the_workspace_tab(cx: &mut TestAppContext) {
    let a = admin(cx);
    a.view.update(a.cx, |p, cx| {
        p.tools_answered(Err(ClientError::ServerOutdated), None, cx)
    });
    assert!(!a.view.read_with(a.cx, |p, _| p.offered()));
}

#[gpui::test]
fn switched_on_it_lists_members_tokens_without_them_and_asks_before_ending_any(
    cx: &mut TestAppContext,
) {
    let mut a = admin(cx);
    a.show(Remote::Loaded(AiToolsResponse {
        enabled: true,
        tokens: Vec::new(),
    }));
    let tree = a.tree();
    assert_eq!(
        tree.labelled("Let members' AI tools read Friends")
            .toggled
            .as_deref(),
        Some("True")
    );
    assert_eq!(tree.labelled("No member has made a token yet").role, "Note");

    let bobs = member_token("Claude");
    a.show(Remote::Loaded(AiToolsResponse {
        enabled: true,
        tokens: vec![bobs.clone()],
    }));
    let tree = a.tree();
    tree.labelled("Bob's token “Claude”, last used 21 Dec, 14:05");
    assert_eq!(tree.labelled("Revoke Bob's token “Claude”").role, "Button");
    assert_eq!(leaks(&tree), 0);

    a.view.update(a.cx, |p, cx| p.ask_to_revoke(&bobs, cx));
    a.view.update(a.cx, |p, cx| p.flip(cx));
    let asked: Vec<_> = a.asked.borrow().iter().map(|a| a.title.clone()).collect();
    assert_eq!(
        asked,
        [
            "Revoke Bob's token “Claude”?",
            "Turn AI tools off in Friends?"
        ]
    );
}

#[gpui::test]
fn each_members_revoke_button_is_announced_with_whose_token_it_is(cx: &mut TestAppContext) {
    let mut a = admin(cx);
    let bobs = member_token("Claude");
    let mut anns = member_token("Claude");
    anns.user.display_name = "Ann".into();
    a.show(Remote::Loaded(AiToolsResponse {
        enabled: true,
        tokens: vec![bobs, anns],
    }));
    assert_eq!(
        revoke_buttons(&a.tree()),
        ["Revoke Bob's token “Claude”", "Revoke Ann's token “Claude”"]
    );
}

// ---- rules ---------------------------------------------------------------------------

#[test]
fn only_owners_and_admins_manage_a_workspaces_ai_tools() {
    use WorkspaceRole::*;
    let manages = |role| workspace::manages(Some(Standing::before_roles(role)));
    for role in [Owner, Admin] {
        assert!(manages(role), "{role:?}");
    }
    for role in [Moderator, Member] {
        assert!(!manages(role), "{role:?}");
    }
    assert!(!workspace::manages(None), "no workspace open");
}

#[test]
fn a_token_says_what_it_reads_in_a_line() {
    let ws = WorkspaceId::new();
    let mut t = token("AI", ws);
    assert_eq!(
        what_it_reads(&t),
        "Channels and messages, public channels only"
    );
    t.scopes = vec![AiScope::ChannelsRead];
    t.private_channels = true;
    assert_eq!(
        what_it_reads(&t),
        "Channels, public channels and your private ones"
    );
    t.scopes = AiScope::ALL.to_vec();
    assert_eq!(
        what_it_reads(&t),
        "Channels, messages and members, public channels and your private ones"
    );
}

#[test]
fn a_new_token_needs_a_workspace_a_short_name_and_the_password() {
    let ws = WorkspaceId::new();
    let form = |name: &'static str, password: &'static str, code: Option<&'static str>| TokenForm {
        workspace: Some(ws),
        name,
        messages: true,
        members: false,
        private_channels: true,
        expires_in_days: 90,
        password,
        code,
    };
    let req = new_token(&form("  Claude  ", "pw", None)).unwrap();
    assert_eq!(req.name, "Claude");
    assert_eq!(req.workspace_id, ws);
    assert_eq!(req.scopes, [AiScope::MessagesRead]);
    assert!(req.private_channels);
    assert_eq!(req.expires_in_days, 90);
    assert_eq!(req.code, None);
    let with_code = new_token(&form("Claude", "pw", Some("123 456"))).unwrap();
    assert_eq!(with_code.code.as_deref(), Some("123456"));

    let why = |f: TokenForm<'_>| new_token(&f).unwrap_err();
    assert_eq!(why(form("   ", "pw", None)), "Give the token a name.");
    let long: &'static str = Box::leak("x".repeat(41).into_boxed_str());
    assert_eq!(
        why(form(long, "pw", None)),
        "Keep the name to 40 characters."
    );
    assert_eq!(why(form("Claude", "", None)), "Enter your password.");
    assert_eq!(why(form("Claude", "pw", Some("12"))), NOT_A_CODE);
    assert_eq!(
        why(TokenForm {
            workspace: None,
            ..form("Claude", "pw", None)
        }),
        "Pick the workspace it reads."
    );
}

#[gpui::test]
fn cancel_takes_the_forms_complaint_with_it(cx: &mut TestAppContext) {
    let mut m = mine(cx);
    m.form_open();
    m.press_enter_in_name();
    assert_eq!(m.alert().as_deref(), Some("Give the token a name."));

    m.view.update(m.cx, |p, cx| p.cancel_form(cx));
    m.cx.run_until_parked();
    assert!(!m.read(|p| p.form_open));
    assert_eq!(m.alert(), None, "no complaint about a form that's gone");
}
