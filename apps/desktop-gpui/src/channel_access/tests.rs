//! The page as assistive technology and the keyboard get it, and against a server on this
//! computer: what it offers, what Save sends, and what it does when someone else was first.

use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext, px};
use tokio::net::TcpListener;
use yapp_domain::Role;
use yapp_protocol::channel_access::{LimitedTo, SetChannelAccessRequest};
use yapp_protocol::http::ListMembersResponse;
use yapp_protocol::roles::ListRolesResponse;

use super::*;
use crate::a11y_tree::{self, A11yTree};
use crate::equal_ids_tests::others_with_the_same_ids;
use crate::form::testing::{Asked, run_jobs_until, serve};
use crate::role_look::tests::{a_member, a_role, built_ins};

/// What the server says when a change would take the channel from someone above you.
const SHUTS_OUT: &str = "Ada would lose this channel, and you can't take it from someone \
    above you: add them by name, or list a role they have";

/// What the server has, and was asked for.
struct Place {
    access: ChannelAccessResponse,
    roles: Vec<RoleDto>,
    people: Vec<MemberDto>,
    changes: Vec<(String, String)>,
    /// Someone above you, who has to stay.
    stays: Option<UserId>,
}

impl Place {
    fn answer(&mut self, asked: &Asked) -> (u16, String) {
        let json = |s: Result<String, _>| s.unwrap_or_else(|e: serde_json::Error| e.to_string());
        if asked.method == "GET" {
            let (roles, members) = (self.roles.clone(), self.people.clone());
            let last = asked.path.rsplit('/').next().unwrap();
            return (
                200,
                match last {
                    "access" => json(serde_json::to_string(&self.access)),
                    "roles" => json(serde_json::to_string(&ListRolesResponse { roles })),
                    _ => json(serde_json::to_string(&ListMembersResponse { members })),
                },
            );
        }
        (self.changes).push((asked.method.clone(), asked.path.clone()));
        if !asked.path.ends_with("/access") {
            return (204, String::new());
        }
        let set: SetChannelAccessRequest = serde_json::from_str(&asked.body).unwrap();
        if set.from != self.access.version {
            let said = r#"{"error":{"code":"conflict","message":"it was changed meanwhile"}}"#;
            return (409, said.to_owned());
        }
        if self
            .stays
            .is_some_and(|who| !set.everyone && !set.add.contains(&who))
        {
            let said = format!(r#"{{"error":{{"code":"conflict","message":"{SHUTS_OUT}"}}}}"#);
            return (409, said);
        }
        self.access.version += 1;
        (self.access.everyone, self.access.roles) = (set.everyone, set.roles);
        self.access.limits = set.limits;
        self.access.may_open = !set.everyone;
        (200, json(serde_json::to_string(&self.access)))
    }
}

struct Shown<'a> {
    page: Entity<AccessPage>,
    cx: &'a mut VisualTestContext,
    place: Arc<Mutex<Place>>,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// The page of a channel everyone sees, where Kim is a Host and Per has no role.
fn shown(cx: &mut TestAppContext, medium: ChannelMedium) -> Shown<'_> {
    cx.update(crate::keys::bind_keys);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host = a_role("Host", &[]);
    let mut roles = built_ins();
    let people = vec![
        a_member("Kim", Role::Member, &[host.id]),
        a_member("Per", Role::Member, &[]),
    ];
    roles.push(host);
    let place = Arc::new(Mutex::new(Place {
        access: ChannelAccessResponse {
            version: 1,
            everyone: true,
            roles: Vec::new(),
            people: Vec::new(),
            limits: Vec::new(),
            may_open: false,
        },
        roles,
        people,
        changes: Vec::new(),
        stays: None,
    }));
    let at = place.clone();
    let answer = move |asked: Asked| {
        let said = at.lock().unwrap().answer(&asked);
        async move { said }
    };
    let within = rt.enter();
    let listener = TcpListener::from_std(listener).unwrap();
    drop(within);
    rt.spawn(serve(listener, answer));
    let (cache, me) = (dir.path().join("c.sqlite3"), UserId::new());
    let client = ClientHandle::open_offline_at(&cache, me, origin.parse().unwrap()).unwrap();
    client.pretend_roles();
    client.pretend_channel_access();
    let handle = crate::job::Jobs::on(rt.handle());
    let target = AccessTarget {
        workspace: WorkspaceId::new(),
        channel: ChannelId::new(),
        name: "general".into(),
        medium,
    };
    let (page, cx) = cx.add_window_view(|_, cx| {
        let mut page = AccessPage::new(handle, client, Theme::load(false), target, cx);
        page.reload(cx);
        page
    });
    let mut shown = Shown {
        page,
        cx,
        place,
        rt,
        _dir: dir,
    };
    shown.until(|p| p.here.loaded().is_some());
    shown
}

impl Shown<'_> {
    fn until(&mut self, done: impl Fn(&AccessPage) -> bool) {
        let page = self.page.clone();
        let done = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| done(p));
        assert!(run_jobs_until(&self.rt, self.cx, done));
    }

    fn update(&mut self, change: impl FnOnce(&mut AccessPage, &mut gpui::Context<AccessPage>)) {
        self.page.update(self.cx, change);
        self.cx.run_until_parked();
    }

    fn tree(&mut self) -> A11yTree {
        self.cx.run_until_parked();
        a11y_tree::tree(self.cx)
    }

    fn role(&self, name: &str) -> RoleId {
        let place = self.place.lock().unwrap();
        place.roles.iter().find(|r| r.name == name).unwrap().id
    }

    fn person(&self, name: &str) -> UserId {
        let place = self.place.lock().unwrap();
        let mut people = place.people.iter();
        people
            .find(|m| m.user.display_name == name)
            .unwrap()
            .user
            .id
    }
}

fn labels(tree: &A11yTree, role: &str) -> Vec<String> {
    let nodes = tree.with_role(role).into_iter();
    nodes.filter_map(|n| n.label.clone()).collect()
}

#[gpui::test]
fn a_text_channel_asks_who_sees_it_posts_and_uses_commands(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    let tree = page.tree();
    let groups = labels(&tree, "Group");
    let cards = ["Who can see it", "Who can post", "Who can use app commands"];
    assert_eq!(groups, cards, "and nothing about voice");
    assert!(tree.with_role("CheckBox").is_empty(), "no role to pick yet");
    assert!(!tree.has("Button", "Save"), "nothing to save");
}

#[gpui::test]
fn a_voice_rooms_own_cards_unfold(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Voice);
    let fold = "In the voice room. Everyone who sees it";
    let tree = page.tree();
    assert!(tree.has("Button", fold) && !tree.has("Group", "Who can speak"));
    page.update(|p, cx| {
        p.voice_unfolded = true;
        cx.notify();
    });
    let tree = page.tree();
    for card in ["Who can join", "Who can speak", "Who can share"] {
        assert!(tree.has("Group", card), "{card}");
    }
}

#[gpui::test]
fn closing_it_says_who_loses_it_and_save_sends_it_whole(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    let (host, per) = (page.role("Host"), page.person("Per"));
    page.update(|p, cx| p.change(|d| d.set_everyone(false), cx));
    let tree = page.tree();
    assert!(tree.has("Status", "Closes it to 2 people who can see it now."));
    let roles = labels(&tree, "CheckBox");
    assert_eq!(roles, ["Admin", "Moderator", "Host"], "not Everyone");
    page.update(|p, cx| p.change(|d| d.flip(None, host), cx));
    let says = "Closes it to 1 person who can see it now.";
    assert!(page.tree().has("Status", says));
    page.update(|p, cx| p.add(per, cx));
    let tree = page.tree();
    assert!(!tree.has("Status", says) && tree.has("Button", "Take Per out"));
    assert!(tree.has("Button", "Save"));
    assert!(page.place.lock().unwrap().changes.is_empty(), "it waits");

    page.update(|p, cx| {
        p.change(|d| d.set_limited(ChannelUse::Post, true), cx);
        p.save(cx);
    });
    page.until(|p| !p.saving && p.draft.is_none());
    let place = page.place.lock().unwrap();
    assert!(!place.access.everyone);
    assert_eq!(place.access.roles, [host]);
    let nobody = LimitedTo {
        what: ChannelUse::Post,
        roles: Vec::new(),
    };
    assert_eq!(place.access.limits, [nobody]);
    drop(place);
    let tree = page.tree();
    assert!(!tree.has("Button", "Save"));
}

#[gpui::test]
fn a_role_lets_in_whoever_stands_above_it_too(_: &mut TestAppContext) {
    let roles = built_ins();
    let lets = |which, member: &MemberDto| {
        let role = roles.iter().find(|r| r.built_in == Some(which)).unwrap();
        lets_in(role, member)
    };
    let (owner, member) = (
        a_member("Ada", Role::Owner, &[]),
        a_member("Kim", Role::Member, &[]),
    );
    let mira = a_member("Mira", Role::Moderator, &[]);
    assert!(lets(BuiltInRole::Moderator, &owner) && lets(BuiltInRole::Admin, &owner));
    assert!(lets(BuiltInRole::Moderator, &mira) && !lets(BuiltInRole::Admin, &mira));
    assert!(!lets(BuiltInRole::Moderator, &member));
}

#[gpui::test]
fn admins_arent_offered_for_a_limit_they_pass_anyway(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    page.update(|p, cx| p.change(|d| d.set_limited(ChannelUse::Post, true), cx));
    let roles = labels(&page.tree(), "CheckBox");
    assert_eq!(roles, ["Moderator", "Host"]);
}

#[gpui::test]
fn a_private_channel_takes_people_at_once(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    page.place.lock().unwrap().access.everyone = false;
    page.place.lock().unwrap().access.version = 2;
    page.update(|p, cx| p.reload(cx));
    page.until(|p| p.here.loaded().is_some_and(|h| !h.access.everyone));
    let per = page.person("Per");
    page.update(|p, cx| p.add(per, cx));
    page.until(|p| p.moving.is_empty());
    let changes = page.place.lock().unwrap().changes.clone();
    let [(method, path)] = &changes[..] else {
        panic!("{changes:?}")
    };
    assert!(method == "PUT" && path.ends_with(&format!("/members/{per}")));
    assert!(page.page.read_with(page.cx, |p, _| p.draft.is_none()));
    assert!(!page.tree().has("Button", "Save"));
}

/// The server says who has to stay, and what's chosen is still there to do it.
#[gpui::test]
fn a_change_that_shuts_out_someone_above_you_says_so_and_stays_to_be_fixed(
    cx: &mut TestAppContext,
) {
    let mut page = shown(cx, ChannelMedium::Text);
    let ada = a_member("Ada", Role::Owner, &[]);
    let (who, host) = (ada.user.id, page.role("Host"));
    {
        let mut place = page.place.lock().unwrap();
        place.people.push(ada);
        place.stays = Some(who);
    }
    page.update(|p, cx| p.reload(cx));
    page.until(|p| p.here.loaded().is_some_and(|h| h.people.len() == 3));
    page.update(|p, cx| {
        p.change(|d| d.set_everyone(false), cx);
        p.change(|d| d.flip(None, host), cx);
        p.save(cx);
    });
    let asked = page.page.read_with(page.cx, |p, _| p.reloads);
    page.until(|p| !p.saving && p.reloads > asked);
    let said = format!("{SHUTS_OUT}.");
    let tree = page.tree();
    assert!(tree.has("Alert", &said), "{:?}", labels(&tree, "Alert"));
    assert!(tree.has("Button", "Save"), "what was chosen is kept");
    assert!(page.place.lock().unwrap().access.everyone);

    page.update(|p, cx| {
        p.add(who, cx);
        p.save(cx);
    });
    page.until(|p| !p.saving && p.draft.is_none());
    assert!(!page.place.lock().unwrap().access.everyone);
    assert!(!page.tree().has("Alert", &said));
}

#[gpui::test]
fn someone_else_was_first(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    page.place.lock().unwrap().access.version = 5;
    page.update(|p, cx| {
        p.change(|d| d.set_limited(ChannelUse::Post, true), cx);
        p.save(cx);
    });
    page.until(|p| p.here.loaded().is_some_and(|h| h.access.version == 5));
    page.page.read_with(page.cx, |p, _| {
        assert!(p.draft.is_none() && !p.saving);
        assert!(matches!(&p.notice, Some(Err(_))), "{:?}", p.notice);
    });
    assert!(page.place.lock().unwrap().access.limits.is_empty());
}

impl Shown<'_> {
    /// The page closed and opened again, as Edit channel makes it anew each time.
    fn opened_again(&mut self, was: Option<Entity<AccessPage>>) -> Entity<AccessPage> {
        drop(was);
        // What's dropped goes at the end of an update.
        self.cx.update(|_, _| {});
        let made = self.page.read_with(self.cx, |p, _| {
            (p.rt.clone(), p.client.clone(), p.theme, p.target.clone())
        });
        let (rt, client, theme, target) = made;
        let page = self.cx.new(|cx| {
            let mut page = AccessPage::new(rt, client, theme, target, cx);
            page.reload(cx);
            page
        });
        let here = page.clone();
        let done =
            |cx: &mut VisualTestContext| here.read_with(cx, |p, _| p.here.loaded().is_some());
        assert!(run_jobs_until(&self.rt, self.cx, done));
        page
    }
}

#[gpui::test]
fn what_isnt_saved_is_there_again_when_the_page_is(cx: &mut TestAppContext) {
    let mut shown = shown(cx, ChannelMedium::Voice);
    let host = shown.role("Host");
    let kept = |page: &Entity<AccessPage>, cx: &VisualTestContext| {
        page.read_with(cx, |p, _| p.draft.as_ref().map(|c| c.draft.clone()))
    };
    let page = shown.opened_again(None);
    assert!(kept(&page, shown.cx).is_none());
    page.update(shown.cx, |p, cx| {
        p.change(|d| d.set_everyone(false), cx);
        p.change(|d| d.flip(None, host), cx);
        p.change(|d| d.set_limited(ChannelUse::Speak, true), cx);
    });
    let chosen = kept(&page, shown.cx);
    assert!(chosen.is_some());
    let made = page.read_with(shown.cx, |p, _| (p.client.clone(), p.target.clone()));
    drop(page);
    // What's dropped goes at the end of an update.
    shown.cx.update(|_, _| {});
    for (other, _dir) in others_with_the_same_ids(&made.0) {
        let (rt, theme) = (crate::job::Jobs::on(shown.rt.handle()), Theme::load(false));
        let target = made.1.clone();
        let theirs = (shown.cx).new(|cx| AccessPage::new(rt, other, theme, target, cx));
        assert!(
            kept(&theirs, shown.cx).is_none(),
            "the same ids, not theirs"
        );
    }
    let page = shown.opened_again(None);
    assert_eq!(kept(&page, shown.cx), chosen);
    page.read_with(shown.cx, |p, _| {
        assert!(
            p.notice.is_none() && p.voice_unfolded,
            "it shows what's chosen"
        );
    });

    // Someone else changes it while the page is closed.
    drop(page);
    shown.place.lock().unwrap().access.version += 1;
    let page = shown.opened_again(None);
    assert!(kept(&page, shown.cx).is_none());
    assert!(page.read_with(shown.cx, |p, _| matches!(&p.notice, Some(Err(_)))));

    // Saved, though the page closed before it heard: nobody else did that.
    page.update(shown.cx, |p, cx| {
        p.change(|d| d.set_limited(ChannelUse::Speak, true), cx);
    });
    {
        let mut place = shown.place.lock().unwrap();
        place.access.version += 1;
        place.access.limits = vec![LimitedTo {
            what: ChannelUse::Speak,
            roles: Vec::new(),
        }];
    }
    let page = shown.opened_again(Some(page));
    assert!(kept(&page, shown.cx).is_none());
    assert!(page.read_with(shown.cx, |p, _| p.notice.is_none()));

    // Undone is undone.
    page.update(shown.cx, |p, cx| {
        p.change(|d| d.set_everyone(false), cx);
        p.undo(cx);
    });
    let page = shown.opened_again(Some(page));
    assert!(kept(&page, shown.cx).is_none());
}

/// Open to all, and closed with people and limits: the keys reach what can be pressed.
#[gpui::test]
fn the_page_can_be_walked(cx: &mut TestAppContext) {
    for medium in [ChannelMedium::Text, ChannelMedium::Voice] {
        let mut page = shown(cx, medium);
        let focus = page.page.read_with(page.cx, |p, cx| p.focus_handle(cx));
        page.cx.update(|window, cx| window.focus(&focus, cx));
        let wrong = crate::reach_tests::wrongs(page.cx);
        assert!(wrong.is_empty(), "{medium:?}: {wrong:#?}");
        let kim = page.person("Kim");
        page.update(|p, cx| {
            p.change(|d| d.set_everyone(false), cx);
            for what in ChannelUse::ALL {
                p.change(|d| d.set_limited(what, true), cx);
            }
            p.add(kim, cx);
        });
        let wrong = crate::reach_tests::wrongs(page.cx);
        assert!(wrong.is_empty(), "{medium:?}, closed: {wrong:#?}");
    }
}

#[gpui::test]
fn escape_drops_a_name_being_typed_and_then_closes(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    page.update(|p, cx| p.change(|d| d.set_everyone(false), cx));
    let closed = std::rc::Rc::new(std::cell::Cell::new(0));
    let (count, view) = (closed.clone(), page.page.clone());
    page.cx.update(|window, cx| {
        cx.subscribe(&view, move |_, event: &AccessEvent, _| {
            if matches!(event, AccessEvent::Close) {
                count.set(count.get() + 1);
            }
        })
        .detach();
        let field = view.read(cx).add.focus_handle(cx);
        window.focus(&field, cx);
    });
    page.cx.simulate_input("ki");
    page.cx.simulate_keystrokes("escape");
    let typed = |page: &mut Shown<'_>| {
        page.page
            .read_with(page.cx, |p, cx| p.add.read(cx).text().to_owned())
    };
    assert_eq!((typed(&mut page), closed.get()), (String::new(), 0));
    page.cx.simulate_keystrokes("escape");
    assert_eq!(closed.get(), 1);
}

/// In the app, whose dialogs scroll whole when the window is low.
#[gpui::test]
fn save_is_reached_in_the_smallest_window(cx: &mut TestAppContext) {
    use crate::shell_fixture::{open, workspace};
    let mut o = open(
        cx,
        vec![workspace("Home", Role::Owner, &["general"])],
        vec![],
    );
    let (wide, high) = (px(crate::NARROWEST_WINDOW), px(400.0));
    o.cx.simulate_resize(gpui::size(wide, high));
    let page = o.shell(|s, window, cx| {
        let (rt, client, theme) = (s.rt.clone(), s.client.clone(), Theme::load(false));
        let target = AccessTarget {
            workspace: WorkspaceId::new(),
            channel: ChannelId::new(),
            name: "general".into(),
            medium: ChannelMedium::Text,
        };
        let page = cx.new(|cx| {
            let mut page = AccessPage::new(rt, client, theme, target, cx);
            page.arrived(Here {
                access: ChannelAccessResponse {
                    version: 1,
                    everyone: true,
                    roles: Vec::new(),
                    people: Vec::new(),
                    limits: Vec::new(),
                    may_open: false,
                },
                roles: built_ins(),
                people: vec![a_member("Kim", Role::Member, &[])],
            });
            page.change(|d| d.set_everyone(false), cx);
            page.change(|d| d.set_limited(ChannelUse::Post, true), cx);
            page
        });
        let sub = cx.subscribe(&page, |_, _, _: &AccessEvent, _| {});
        s.open_modal(
            crate::shell::ModalKind::ChannelEditor,
            page.clone(),
            sub,
            window,
            cx,
        );
        page
    });
    let on_save = |o: &mut crate::shell_fixture::Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        on.is_some_and(|n| n.label.as_deref() == Some("Save"))
    };
    let mut steps = 0;
    while !on_save(&mut o) {
        o.cx.simulate_keystrokes("tab");
        o.cx.run_until_parked();
        steps += 1;
        assert!(steps < 40, "Tab never gets there");
    }
    let scrolled = page.read_with(o.cx, |p, _| p.scroll.offset().y);
    assert!(scrolled < px(0.0), "the cards followed too: {scrolled:?}");
    let save = o.cx.debug_bounds("access-save").expect("there's a change");
    assert!(save.top() >= px(0.0) && save.bottom() <= high, "{save:?}");
    assert!(save.left() >= px(0.0) && save.right() <= wide, "{save:?}");

    // On from there the keys are at the top again, and so is what's seen.
    o.tab_to("Back to Edit channel");
    o.cx.run_until_parked();
    let back = o.cx.debug_bounds("access-back").expect("the way back");
    assert!(back.top() >= px(0.0) && back.bottom() <= high, "{back:?}");
}

/// What happened in a private channel isn't shown to everyone afterwards.
#[gpui::test]
fn everyone_cant_be_chosen_for_a_channel_that_stays_private(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    let everyone = "Everyone in the workspace";
    assert!(!page.tree().labelled(everyone).disabled);
    {
        let mut place = page.place.lock().unwrap();
        (place.access.everyone, place.access.version) = (false, 2);
    }
    page.update(|p, cx| p.reload(cx));
    page.until(|p| p.here.loaded().is_some_and(|h| !h.access.everyone));
    let tree = page.tree();
    assert!(tree.labelled(everyone).disabled);
    assert!(!tree.labelled("Only some").disabled);
}

#[gpui::test]
fn once_the_most_roles_are_chosen_the_others_cant_be(cx: &mut TestAppContext) {
    let mut page = shown(cx, ChannelMedium::Text);
    let most: Vec<_> = (0..yapp_domain::MAX_ROLES_PER_USE)
        .map(|n| a_role(&format!("Team {n}"), &[]))
        .collect();
    page.place.lock().unwrap().roles.extend(most.clone());
    page.update(|p, cx| p.reload(cx));
    page.until(|p| p.here.loaded().is_some_and(|h| h.roles.len() > most.len()));
    let choose = |page: &mut Shown<'_>, roles: &[RoleDto]| {
        page.update(|p, cx| {
            p.change(|d| d.set_everyone(false), cx);
            for role in roles {
                p.change(|d| d.flip(None, role.id), cx);
            }
        });
    };
    choose(&mut page, &most[1..]);
    assert!(!page.tree().labelled("Host").disabled, "room for one more");
    choose(&mut page, &most[..1]);
    let tree = page.tree();
    assert!(tree.labelled("Host").disabled);
    assert!(
        !tree.labelled("Team 0").disabled,
        "a chosen one can be taken off"
    );
}
