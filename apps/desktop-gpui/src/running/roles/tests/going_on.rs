//! What the page does while the server takes its time, against one on this computer that
//! answers a change only when it's told to.

use std::sync::{Arc, Mutex};

use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use yapp_protocol::http::ListMembersResponse;
use yapp_protocol::roles::{
    CreateRoleRequest, EditRoleRequest, ListRolesResponse, RolesWentResponse,
};

use super::*;
use crate::form::testing::{Asked, run_jobs_until, serve};

/// What the server has, and was asked to change.
#[derive(Default)]
struct Place {
    roles: Vec<RoleDto>,
    people: Vec<MemberDto>,
    changes: Vec<String>,
    refuses: bool,
}

impl Place {
    /// Do what was `asked`, by the ids in its path.
    fn change(&mut self, asked: &Asked) -> (u16, String) {
        if asked.method == "POST" {
            let wanted: CreateRoleRequest = serde_json::from_str(&asked.body).unwrap();
            let made = a_role(wanted.name.as_str(), &wanted.switches);
            self.roles.push(made.clone());
            return (201, serde_json::to_string(&made).unwrap());
        }
        let path: Vec<&str> = asked.path.split('/').collect();
        let id: RoleId = path[path.len() - 1].parse().unwrap();
        if let ["members", user, "roles", _] = path[4..] {
            let person = |m: &&mut MemberDto| m.user.id.to_string() == user;
            let person = self.people.iter_mut().find(person).unwrap();
            person.roles.retain(|r| *r != id);
            if asked.method == "PUT" {
                person.roles.push(id);
            }
            let went = RolesWentResponse::default();
            return (200, serde_json::to_string(&went).unwrap());
        }
        if asked.method == "DELETE" {
            self.roles.retain(|r| r.id != id);
            return (204, String::new());
        }
        let edit: EditRoleRequest = serde_json::from_str(&asked.body).unwrap();
        let role = self.roles.iter_mut().find(|r| r.id == id).unwrap();
        role.version += 1;
        role.icon = edit.icon.unwrap_or(role.icon);
        role.switches = edit.switches.or(role.switches.take());
        (204, String::new())
    }
}

struct GoingOn<'a> {
    page: Shown<'a>,
    host: RoleId,
    place: Arc<Mutex<Place>>,
    /// One permit lets one change get its answer.
    go: Arc<Semaphore>,
}

/// The page as [`shown`] has it, with the role Host too, for an admin.
fn going_on(cx: &mut TestAppContext) -> GoingOn<'_> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut page = shown_at(cx, admin(), &origin);
    let host = a_role("Host", &[]);
    let id = host.id;
    page.update(|p, cx| {
        let (mut roles, people) = (p.roles().to_vec(), p.people().to_vec());
        roles.push(host);
        p.arrived(roles, people, cx);
    });
    let place = page.page.read_with(page.cx, |p, _| Place {
        roles: p.roles().to_vec(),
        people: p.people().to_vec(),
        ..Place::default()
    });
    let (place, go) = (Arc::new(Mutex::new(place)), Arc::new(Semaphore::new(0)));
    let (at, gate) = (place.clone(), go.clone());
    let answer = move |asked: Asked| {
        let (at, gate) = (at.clone(), gate.clone());
        async move {
            if asked.method == "GET" {
                let place = at.lock().unwrap();
                let (roles, members) = (place.roles.clone(), place.people.clone());
                return match asked.path.ends_with("/roles") {
                    true => (200, serde_json::to_string(&ListRolesResponse { roles })),
                    false => (200, serde_json::to_string(&ListMembersResponse { members })),
                };
            }
            (at.lock().unwrap().changes).push(asked.method.clone());
            gate.acquire().await.unwrap().forget();
            let mut place = at.lock().unwrap();
            let (status, said) = match place.refuses {
                true => (500, "{}".to_owned()),
                false => place.change(&asked),
            };
            (status, Ok(said))
        }
    };
    let answer = move |asked: Asked| {
        let said = answer(asked);
        async move {
            let (status, body) = said.await;
            (status, body.unwrap())
        }
    };
    let _in = page._rt.enter();
    let listener = TcpListener::from_std(listener).unwrap();
    drop(_in);
    page._rt.spawn(serve(listener, answer));
    GoingOn {
        page,
        host: id,
        place,
        go,
    }
}

impl GoingOn<'_> {
    /// Let `many` changes have their answer, and wait until the page has it.
    fn answer(&mut self, many: usize) {
        self.go.add_permits(many);
        let page = self.page.page.clone();
        let idle = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| is_idle(p));
        assert!(run_jobs_until(&self.page._rt, self.page.cx, idle));
    }

    /// Wait until the server was asked for `many` changes in all.
    fn asked_for(&mut self, many: usize) -> bool {
        let place = self.place.clone();
        let asked = |_: &mut VisualTestContext| place.lock().unwrap().changes.len() == many;
        run_jobs_until(&self.page._rt, self.page.cx, asked)
    }

    fn refuses(&self, refuses: bool) {
        self.place.lock().unwrap().refuses = refuses;
    }

    /// What the page says of what went well, and of what didn't.
    fn says(&mut self) -> (Vec<String>, Vec<String>) {
        let tree = self.page.tree();
        (labels(&tree, "Status"), labels(&tree, "Alert"))
    }

    fn person(&mut self, name: &str) -> MemberDto {
        let page = self.page.page.clone();
        page.read_with(self.page.cx, |p, _| {
            let mut people = p.people().iter();
            people.find(|m| m.user.username == name).unwrap().clone()
        })
    }

    fn give(&mut self, role: RoleId, to: &MemberDto) {
        self.page.update(|p, cx| p.give(role, to, true, cx));
    }
}

fn is_idle(page: &RolesPage) -> bool {
    page.doing.is_empty()
}

#[gpui::test]
fn what_came_of_a_save_is_said_on_its_own_role(cx: &mut TestAppContext) {
    let mut going = going_on(cx);
    let (helper, host) = (Open::Role(going.page.helper), Open::Role(going.host));
    going.page.open(helper);
    going.page.update(|p, cx| {
        p.flip(Switch::MovePeople, cx);
        p.save(cx);
    });
    going.page.open(host);
    going.refuses(true);
    going.answer(1);
    assert_eq!(going.says(), (vec![], vec![]), "Host's page");
    going.page.update(|p, cx| p.close_role(cx));
    let (_, wrong) = going.says();
    assert!(wrong[0].starts_with("Helper: "), "on the list: {wrong:?}");
    // Something that goes well elsewhere doesn't cover it.
    let (id, tom) = (going.host, going.person("tom"));
    going.refuses(false);
    going.page.open(host);
    going.give(id, &tom);
    going.answer(1);
    assert_eq!(going.says(), (vec!["Tom has Host now.".into()], vec![]));
    going.page.open(helper);
    let (_, wrong) = going.says();
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    let left = |going: &GoingOn| (going.page.page).read_with(going.page.cx, |p, _| p.drafts.len());
    assert_eq!(left(&going), 1, "still to save");

    going.refuses(false);
    going.page.update(|p, cx| p.save(cx));
    going.page.open(host);
    going.answer(1);
    assert_eq!(going.says(), (vec![], vec![]));
    assert_eq!(left(&going), 0);
    going.page.open(helper);
    assert_eq!(going.says().0, ["Saved. It counts from now on."]);
}

#[gpui::test]
fn deleting_a_role_leaves_the_one_you_opened_since(cx: &mut TestAppContext) {
    let mut going = going_on(cx);
    let (helper, host) = (going.page.helper, Open::Role(going.host));
    going.page.open(Open::Role(helper));
    going
        .page
        .update(|p, cx| p.delete(helper, "Helper".into(), cx));
    going.page.open(host);
    going.answer(1);
    assert_eq!(going.page.is_open(), Some(host));
    assert_eq!(going.says(), (vec![], vec![]));
    going.page.update(|p, cx| p.close_role(cx));
    assert_eq!(going.says().0, ["Helper is deleted."]);
    let gone = |p: &RolesPage| p.roles().iter().all(|r| r.id != helper);
    assert!((going.page.page).read_with(going.page.cx, |p, _| gone(p)));
}

/// It's made from scratch, and opens with its name to type over, unless you went back.
#[gpui::test]
fn a_new_role_opens_once_its_made_unless_you_went_back(cx: &mut TestAppContext) {
    let mut going = going_on(cx);
    for went_back in [false, true] {
        going.page.update(|p, cx| {
            p.show_starting(cx);
            let mut starts = starting::offered(p.standing);
            let from_scratch = starts.next().unwrap().request(p.roles());
            p.make(from_scratch, cx);
            if went_back {
                p.go_back(cx);
            }
        });
        going.answer(1);
        let open = going.page.page.read_with(going.page.cx, |p, _| {
            p.open_role().map(|r| (r.name.clone(), r.switches.clone()))
        });
        let made = ("New role".to_owned(), Some(Vec::new()));
        assert_eq!(open, (!went_back).then_some(made));
    }
    let names = |p: &RolesPage| p.roles().iter().any(|r| r.name == "New role 2");
    assert!(going.page.page.read_with(going.page.cx, |p, _| names(p)));
}

#[gpui::test]
fn a_second_press_while_the_first_is_under_way_counts(cx: &mut TestAppContext) {
    let mut going = going_on(cx);
    let (helper, tom, ada) = (going.page.helper, going.person("tom"), going.person("ada"));
    let host = going.host;
    going.page.open(Open::Role(host));
    going.give(host, &tom);
    going.give(host, &tom);
    going.give(host, &ada);
    going
        .page
        .update(|p, cx| p.delete(helper, "Helper".into(), cx));
    assert!(going.asked_for(3), "the same thing once, the rest each");
    going.answer(3);
    let roles = |name: &str, going: &mut GoingOn| going.person(name).roles;
    assert_eq!(roles("tom", &mut going), [host]);
    assert_eq!(roles("ada", &mut going), [host]);
    let mut changes = going.place.lock().unwrap().changes.clone();
    // Sent together, they may come in any order.
    changes.sort();
    assert_eq!(changes, ["DELETE", "PUT", "PUT"]);
}

/// Saving takes a moment, and the page stays usable meanwhile.
#[gpui::test]
fn what_you_change_while_its_saved_isnt_lost(cx: &mut TestAppContext) {
    let mut going = going_on(cx);
    let helper = going.page.helper;
    going.page.open(Open::Role(helper));
    going.page.update(|p, cx| {
        p.flip(Switch::MovePeople, cx);
        p.pick_icon(RoleIcon::Bell, cx);
        p.save(cx);
        // On its way: one taken back, and one more.
        p.flip(Switch::MovePeople, cx);
        p.flip(Switch::DeleteMessages, cx);
    });
    going.answer(1);
    going.page.page.read_with(going.page.cx, |p, _| {
        let role = p.open_role().unwrap();
        let saved = role_rules::turns_on(role);
        assert!(saved.has(Switch::MovePeople) && !saved.has(Switch::DeleteMessages));
        assert_eq!(role.icon, RoleIcon::Bell);
        let left = &p.drafts[&helper];
        assert_eq!(left.count(), 2);
        let wanted = left.over(role).switches;
        assert!(!wanted.has(Switch::MovePeople) && wanted.has(Switch::DeleteMessages));
    });
    let (said, _) = going.says();
    assert!(said[0].starts_with("Saved, but for"), "{said:?}");

    going.page.update(|p, cx| p.save(cx));
    going.answer(1);
    assert_eq!(going.says().0, ["Saved. It counts from now on."]);
    let left = |p: &RolesPage| p.drafts.len();
    assert_eq!(
        (going.page.page).read_with(going.page.cx, |p, _| left(p)),
        0
    );
}
