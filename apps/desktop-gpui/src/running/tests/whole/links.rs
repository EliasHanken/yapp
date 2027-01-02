//! Making a link: who it's for is chosen before it's copied, and whoever may not make one for
//! someone new reads whom to ask (#864).

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::*;
use crate::reach_tests::press;

const NEW: &str = "Someone new to YAPP";
const HAS: &str = "People who already have an account here";
const LINK: &str = "Copy link for someone new";
const JOIN_LINK: &str = "Copy link for people with an account";

/// What a server says of you and the workspace.
struct Says {
    /// Of its list of links; an older server says nothing.
    owner_may: Option<bool>,
    /// You administer it.
    administers: bool,
    /// You may, as the owner.
    as_owner: bool,
}

/// The page Invites over such a server, and what it was asked to make.
fn links(cx: &mut TestAppContext, me: Role, says: Says) -> (Page<'_>, Arc<Mutex<Vec<Asked>>>) {
    links_from(cx, me, says, RunPage::Invites)
}

fn links_from(
    cx: &mut TestAppContext,
    me: Role,
    says: Says,
    first: RunPage,
) -> (Page<'_>, Arc<Mutex<Vec<Asked>>>) {
    links_while(cx, me, says, first, Arc::default())
}

/// [`links_from`], while the server can't answer what `down` names.
fn links_while<'a>(
    cx: &'a mut TestAppContext,
    me: Role,
    says: Says,
    first: RunPage,
    down: Arc<Mutex<Option<&'static str>>>,
) -> (Page<'a>, Arc<Mutex<Vec<Asked>>>) {
    let made = Arc::new(Mutex::new(Vec::new()));
    let (heard, id) = (made.clone(), WorkspaceId::new());
    let mut mona = member(Role::Owner);
    mona.user.display_name = "Mona".into();
    let mut there = standing::tests::listed(id, me);
    there.workspaces[0].sign_up_allowed = says.as_owner;
    let served = crate::form::testing::client_served(move |asked: Asked| {
        let what = asked.path.rsplit('/').next().unwrap_or_default();
        if asked.method == "GET" && *down.lock().unwrap() == Some(what) {
            return std::future::ready((500, "{}".to_owned()));
        }
        let answer = match (asked.method.as_str(), what) {
            ("POST", "invites") => {
                let body: Value = serde_json::from_str(&asked.body).unwrap();
                let answer = json!({ "code": "yapp_i_abc", "invite": {
                    "id": yapp_domain::InviteId::new(),
                    "workspace_id": null, "workspace_name": null, "uses": 0,
                    "max_uses": body["max_uses"], "creates_accounts": true,
                    "created_at": "2026-12-31T10:00:00Z", "expires_at": "2027-01-07T10:00:00Z",
                }});
                heard.lock().unwrap().push(asked);
                answer
            }
            (_, "invites") => match says.owner_may {
                Some(may) => json!({ "invites": [], "owner_makes_accounts": may }),
                None => json!({ "invites": [] }),
            },
            (_, "members") => json!({ "members": [mona] }),
            (_, "workspaces") => {
                let mut there = there.clone();
                there.workspaces[0].id = id;
                serde_json::to_value(there).unwrap()
            }
            (_, "account") => json!({ "user": mona.user, "instance_admin": says.administers }),
            _ => return std::future::ready((500, "{}".to_owned())),
        };
        std::future::ready((200, answer.to_string()))
    });
    let page = page_in(cx, served, id, Standing::built_in(me), first, true);
    (page, made)
}

impl Page<'_> {
    fn asked_who_may(&mut self) {
        assert!(
            self.until(|p, _| p.invite_form.new_people().is_some() && p.members.loaded().is_some())
        );
        self.cx.run_until_parked();
    }

    /// The choices in their order, each with whether it's chosen and can be.
    fn choices(&mut self) -> Vec<(String, bool, bool)> {
        let tree = a11y_tree::tree(self.cx);
        let all = tree.with_role("RadioButton").into_iter();
        all.map(|n| {
            let chosen = n.toggled.as_deref() == Some("True");
            (n.label.clone().unwrap_or_default(), chosen, !n.disabled)
        })
        .collect()
    }

    fn about(&mut self, choice: &str) -> String {
        let tree = a11y_tree::tree(self.cx);
        let about = tree.labelled(choice).description.clone();
        about.expect("what it does")
    }

    /// Go with Tab to what's called `label`, and press it.
    fn tab_and_press(&mut self, label: &str) {
        for _ in 0..40 {
            self.cx.simulate_keystrokes("tab");
            self.cx.run_until_parked();
            if self.focused().and_then(|n| n.label).as_deref() == Some(label) {
                press(self.cx, "enter");
                self.cx.run_until_parked();
                return;
            }
        }
        panic!("Tab never reached {label}");
    }

    /// The one link that was made, once its note is there.
    fn the_link(&mut self, made: &Mutex<Vec<Asked>>) -> (String, Value) {
        assert!(self.until(|p, _| p.invite_note.is_some()));
        let made = made.lock().unwrap();
        assert_eq!(made.len(), 1);
        (
            made[0].path.clone(),
            serde_json::from_str(&made[0].body).unwrap(),
        )
    }

    fn copied(&mut self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|c| c.text())
    }
}

fn is(label: &str, chosen: bool, can_be: bool) -> (String, bool, bool) {
    (label.to_owned(), chosen, can_be)
}

#[gpui::test]
fn an_owner_who_may_makes_a_link_for_someone_new_without_choosing(cx: &mut TestAppContext) {
    let says = Says {
        owner_may: Some(true),
        administers: false,
        as_owner: true,
    };
    let (mut p, made) = links(cx, Role::Owner, says);
    p.asked_who_may();
    assert_eq!(p.choices(), [is(NEW, true, true), is(HAS, false, true)]);
    let tree = a11y_tree::tree(p.cx);
    assert!(tree.has("Note", "For up to 25 people, for 7 days."));
    assert!(tree.has("RadioGroup", "Who is the link for?"));
    p.tab_and_press(LINK);
    let (path, body) = p.the_link(&made);
    assert!(
        path.ends_with(&format!("/workspaces/{}/invites", p.workspace)),
        "{path}"
    );
    assert_eq!(
        (&body["creates_accounts"], &body["max_uses"]),
        (&json!(true), &json!(25))
    );
    assert!(
        p.copied()
            .is_some_and(|link| link.ends_with("/i/yapp_i_abc"))
    );
}

#[gpui::test]
fn the_other_kind_is_chosen_and_copied_by_keyboard(cx: &mut TestAppContext) {
    let says = Says {
        owner_may: Some(true),
        administers: false,
        as_owner: true,
    };
    let (mut p, made) = links(cx, Role::Owner, says);
    p.asked_who_may();
    p.tab_and_press(HAS);
    assert_eq!(p.choices(), [is(NEW, false, true), is(HAS, true, true)]);
    p.tab_and_press(JOIN_LINK);
    let (_, body) = p.the_link(&made);
    assert_ne!(body["creates_accounts"], json!(true));
    // It's still the one chosen for the next link.
    p.all_answered();
    assert_eq!(p.choices(), [is(NEW, false, true), is(HAS, true, true)]);
    // What was copied isn't said beside a button for the other kind.
    p.tab_and_press(NEW);
    assert!(p.view.read_with(p.cx, |p, _| p.invite_note.is_none()));
}

#[gpui::test]
fn whoever_runs_the_server_makes_one_for_one_person_here_too(cx: &mut TestAppContext) {
    let says = Says {
        owner_may: Some(false),
        administers: true,
        as_owner: false,
    };
    let (mut p, made) = links(cx, Role::Admin, says);
    p.asked_who_may();
    assert_eq!(p.choices(), [is(NEW, true, true), is(HAS, false, true)]);
    let one = "For 1 person, for 7 days. Make another for the next friend.";
    let tree = a11y_tree::tree(p.cx);
    assert!(tree.has("Note", one));
    p.tab_and_press(LINK);
    let (path, body) = p.the_link(&made);
    assert_eq!(path, "/v1/invites");
    let into = json!(p.workspace);
    assert_eq!(
        (&body["workspace_id"], &body["max_uses"]),
        (&into, &json!(1))
    );
}

#[gpui::test]
fn who_may_not_reads_whom_to_ask(cx: &mut TestAppContext) {
    let owner = "You can't make these links here. Ask Mona, who owns Gamers, for one.";
    let server = "You can't make these links here. Ask whoever runs this server for one.";
    for (me, owner_may, ask) in [
        (Role::Admin, Some(true), owner),
        (Role::Admin, Some(false), server),
        // It doesn't say, and this is true there.
        (Role::Admin, None, server),
        (Role::Owner, Some(false), server),
    ] {
        let says = Says {
            owner_may,
            administers: false,
            as_owner: false,
        };
        let (mut p, made) = links(cx, me, says);
        p.asked_who_may();
        let case = format!("{me:?}, {owner_may:?}");
        assert_eq!(
            p.choices(),
            [is(HAS, true, true), is(NEW, false, false)],
            "{case}"
        );
        assert_eq!(p.about(NEW), ask, "{case}");
        // The keys get there, to read it, and choose nothing.
        p.tab_and_press(NEW);
        assert_eq!(p.choices()[0], is(HAS, true, true), "{case}");
        p.tab_and_press(JOIN_LINK);
        let (_, body) = p.the_link(&made);
        assert_ne!(body["creates_accounts"], json!(true), "{case}");
    }
}

/// Only the page Invites asks what you may, also when you come to it from another.
#[gpui::test]
fn coming_from_another_page_its_asked_then(cx: &mut TestAppContext) {
    let says = Says {
        owner_may: Some(false),
        administers: true,
        as_owner: false,
    };
    let (mut p, _) = links_from(cx, Role::Admin, says, RunPage::People);
    p.all_answered();
    assert!(p.until(|p, _| p.invite_form.owner_may().is_some()));
    assert_eq!(
        p.view.read_with(p.cx, |p, _| p.invite_form.new_people()),
        None
    );
    p.view
        .update(p.cx, |p, cx| p.select_tab(RunPage::Invites, cx));
    p.asked_who_may();
    assert_eq!(p.choices(), [is(NEW, true, true), is(HAS, false, true)]);
}

/// "Try again in a moment", it says: coming back to the page does.
#[gpui::test]
fn what_couldnt_be_asked_is_asked_again_as_the_page_is_opened(cx: &mut TestAppContext) {
    use invite_form::NewPeople::{AsServer, AskServer};
    // Who you are on the server, and the list of links, which says what the owner may.
    for (lost, administers, said) in [("account", true, AsServer), ("invites", false, AskServer)] {
        let says = Says {
            owner_may: Some(false),
            administers,
            as_owner: false,
        };
        let down = Arc::new(Mutex::new(Some(lost)));
        let (mut p, _) = links_while(cx, Role::Admin, says, RunPage::Invites, down.clone());
        p.asked_who_may();
        assert!(p.about(NEW).starts_with("The server didn't say"), "{lost}");
        *down.lock().unwrap() = None;
        for page in [RunPage::People, RunPage::Invites] {
            p.view.update(p.cx, |p, cx| p.select_tab(page, cx));
        }
        let now = p.until(|p, _| p.invite_form.new_people() == Some(said));
        assert!(now, "{lost}");
    }
}

/// Nothing is chosen for you while it's asked, so nothing changes under your hand.
#[gpui::test]
fn the_button_waits_until_its_known_what_you_may(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Invites);
    p.view.update(p.cx, |p, cx| {
        p._tasks.clear();
        p.invite_form = invite_form::InviteForm::new(Level::Owner);
        cx.notify();
    });
    let mut p = p;
    assert_eq!(p.choices(), [is(NEW, false, false), is(HAS, false, true)]);
    assert!(a11y_tree::tree(p.cx).labelled("Copy invite link").disabled);
    p.view.update(p.cx, |p, cx| {
        p.invite_form
            .set_new_people(invite_form::NewPeople::NotSaid);
        cx.notify();
    });
    assert_eq!(p.choices(), [is(HAS, true, true), is(NEW, false, false)]);
    assert!(p.about(NEW).starts_with("The server didn't say"));
}

#[gpui::test]
fn what_revokes_a_link_says_which(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Invites);
    let ends = time::OffsetDateTime::now_utc() + time::Duration::hours(73);
    let link = |creates_accounts, uses| yapp_protocol::http::InviteDto {
        id: yapp_domain::InviteId::new(),
        workspace_id: Some(p.workspace),
        workspace_name: None,
        max_uses: 5,
        uses,
        creates_accounts,
        created_at: ends,
        expires_at: ends,
        created_by: None,
        landing_channel_id: None,
    };
    let links = vec![link(true, 0), link(false, 2)];
    p.view.update(p.cx, |page, cx| {
        page._tasks.clear();
        page.invites = Some(Remote::Loaded(links));
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    for name in [
        "Revoke the link for someone new, 0/5 used · expires in 3 days",
        "Revoke the link for people with an account, 2/5 used · expires in 3 days",
    ] {
        assert!(
            tree.has("Button", name),
            "{name}: {:#?}",
            tree.with_role("Button")
        );
    }
}
