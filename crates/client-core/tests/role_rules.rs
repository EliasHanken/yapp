//! What the app offers about roles (`yapp_client_core::role_rules`) is what the server
//! allows: people with whatever roles come up try things, and each time the app's answer,
//! from what the server told that person, is compared with the server's.

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, PW, http, server_config};
use yapp_client_core::role_rules::{may_change, may_give, may_make, may_take, may_turn, turns_on};
use yapp_domain::{Power, Standing, Switch, Switches, UserId};
use yapp_protocol::http::{ListMembersResponse, ListWorkspacesResponse, LoginResponse, MemberDto};
use yapp_protocol::roles::{BuiltInRole, ListRolesResponse, RoleDto};
use yapp_protocol::version::{FEATURES, FEATURES_HEADER};
use yapp_server::app::Config;
use yapp_server::testing::{add_member, insert_user};

/// As many tries as show every rule both ways, with room to spare.
const TRIES: usize = 1500;
/// Fewer roles than a workspace or a person may have: those limits aren't what's compared.
const MOST_ROLES: usize = 8;

/// Numbers that look random and are the same every run (xorshift).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn one<'a, T>(&mut self, of: &'a [T]) -> Option<&'a T> {
        (!of.is_empty()).then(|| &of[self.below(of.len())])
    }

    /// A few switches, managing roles among them more often than not.
    fn switches(&mut self) -> Switches {
        let some = Switch::ALL.into_iter().filter(|_| self.below(5) == 0);
        let some: Switches = some.collect();
        match self.below(5) {
            0 | 1 => some,
            _ => some.and(Switches::of(&[Switch::ManageRoles])),
        }
    }
}

struct Person {
    id: UserId,
    token: String,
}

/// What someone's app knows.
struct View {
    me: UserId,
    standing: Standing,
    roles: Vec<RoleDto>,
    people: Vec<MemberDto>,
}

struct Workspace {
    env: Env,
    http: reqwest::Client,
}

impl Workspace {
    async fn ask(
        &self,
        by: &Person,
        method: Method,
        path: &str,
        body: &Value,
    ) -> reqwest::Response {
        let path = path.replace("{ws}", &self.env.s.ws_a.to_string());
        (self
            .http
            .request(method, format!("http://{}{path}", self.env.addr)))
        .bearer_auth(&by.token)
        .header(FEATURES_HEADER, FEATURES.join(","))
        .json(body)
        .send()
        .await
        .unwrap()
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, by: &Person, path: &str) -> T {
        let r = self.ask(by, Method::GET, path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.json().await.unwrap()
    }

    async fn login(&self, id: UserId, name: &str) -> Person {
        let nobody = Person {
            id,
            token: String::new(),
        };
        let body = json!({ "username": name, "password": PW });
        let r = self.ask(&nobody, Method::POST, "/v1/sessions", &body).await;
        let token = r.json::<LoginResponse>().await.unwrap().token;
        Person { id, token }
    }

    async fn view(&self, by: &Person) -> View {
        let mine: ListWorkspacesResponse = self.read(by, "/v1/workspaces").await;
        let ws = mine
            .workspaces
            .into_iter()
            .find(|w| w.id == self.env.s.ws_a);
        let roles: ListRolesResponse = self.read(by, "/v1/workspaces/{ws}/roles").await;
        let people: ListMembersResponse = self.read(by, "/v1/workspaces/{ws}/members").await;
        View {
            me: by.id,
            standing: ws.unwrap().my_standing(),
            roles: roles.roles,
            people: people.members,
        }
    }
}

/// Something to try: what it is, whether the app offers it, and how it's asked.
struct Try {
    what: &'static str,
    offered: bool,
    method: Method,
    path: String,
    body: Value,
}

/// Something `view`'s person could try, whether or not it's theirs to do.
fn something(view: &View, n: usize, dice: &mut Dice) -> Option<Try> {
    let me = (view.me, view.standing);
    let role = dice.one(&view.roles)?;
    let to = dice.one(&view.people)?;
    let may = may_change(me, role, &view.people);
    let path = format!("/v1/workspaces/{{ws}}/roles/{}", role.id);
    let theirs = format!(
        "/v1/workspaces/{{ws}}/members/{}/roles/{}",
        to.user.id, role.id
    );
    let own = role.built_in.is_none();
    let change = |what, offered, body| Try {
        what,
        offered,
        method: Method::PATCH,
        path: path.clone(),
        body,
    };
    let to_them = |what, offered, method| Try {
        what,
        offered,
        method,
        path: theirs.clone(),
        body: json!({}),
    };
    Some(match dice.below(9) {
        0 => {
            if view.roles.iter().filter(|r| r.built_in.is_none()).count() >= MOST_ROLES {
                return None;
            }
            let on = dice.switches();
            let on: Vec<Switch> = on.iter().filter(|_| dice.below(3) > 0).collect();
            Try {
                what: "make",
                offered: may_make(view.standing, Switches::of(&on)),
                method: Method::POST,
                path: "/v1/workspaces/{ws}/roles".into(),
                body: json!({ "name": format!("Role {n}"), "switches": on }),
            }
        }
        1 => change("name", may.name, json!({ "name": format!("Role {n}") })),
        2 => {
            let icon = if n.is_multiple_of(2) { "bell" } else { "eye" };
            if serde_json::to_value(role.icon).unwrap() == icon {
                return None;
            }
            change("look", may.look, json!({ "icon": icon }))
        }
        3 | 4 => {
            let switch = *dice.one(&Switch::ALL)?;
            let (one, on) = (Switches::of(&[switch]), turns_on(role));
            let then = match on.has(switch) {
                true => on.less(one),
                false => on.and(one),
            };
            let turns = may_turn(me, role, &view.people, switch).is_ok();
            let then: Vec<Switch> = then.iter().collect();
            let body = json!({ "from": role.version, "switches": then });
            change("turn", may.switches && turns, body)
        }
        5 if own => Try {
            what: "delete",
            offered: may.name && may.switches,
            method: Method::DELETE,
            path,
            body: json!({}),
        },
        6 | 7 if own && !to.roles.contains(&role.id) => {
            let may = may_give(view.me, view.standing, role, to);
            to_them("give", may, Method::PUT)
        }
        _ => {
            let held: Vec<_> = (view.people.iter())
                .flat_map(|m| view.roles.iter().map(move |r| (m, r)))
                .filter(|(m, r)| m.roles.contains(&r.id))
                .collect();
            let (from, role) = *dice.one(&held)?;
            Try {
                path: format!(
                    "/v1/workspaces/{{ws}}/members/{}/roles/{}",
                    from.user.id, role.id
                ),
                ..to_them(
                    "take",
                    may_take(view.me, view.standing, role, from),
                    Method::DELETE,
                )
            }
        }
    })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_offers_what_the_server_allows(pool: PgPool) {
    let config = Config {
        role_changes_per_user: (1_000_000, Duration::from_secs(60)),
        ..server_config()
    };
    let env = Env::with_config(pool.clone(), config).await;
    let (ws, hash) = (env.s.ws_a, yapp_server::auth::hash_password(PW).unwrap());
    let (alice, bob) = (env.s.alice, env.s.bob);
    let at = Workspace { env, http: http() };
    let mut people = vec![at.login(alice, "alice").await, at.login(bob, "bob").await];
    for (name, role) in [
        ("ada", "admin"),
        ("ben", "admin"),
        ("cleo", "moderator"),
        ("dan", "moderator"),
        ("eva", "member"),
        ("finn", "member"),
    ] {
        let id = insert_user(&pool, name, &hash).await;
        add_member(&pool, ws, id, role).await;
        people.push(at.login(id, name).await);
    }
    let mut dice = Dice(0xdd0_ba11);
    let mut seen: BTreeMap<(&str, bool), usize> = BTreeMap::new();
    for n in 0..TRIES {
        // Now and then the owner shakes it up, so that the others can do something.
        if n.is_multiple_of(5) {
            let mut on = dice.switches();
            let roles: ListRolesResponse = at.read(&people[0], "/v1/workspaces/{ws}/roles").await;
            let role = dice.one(&roles.roles).unwrap();
            if role.built_in == Some(BuiltInRole::Everyone) {
                on = on.iter().filter(|s| !s.makes_staff()).collect();
            }
            let path = format!("/v1/workspaces/{{ws}}/roles/{}", role.id);
            let on = json!({ "switches": on.iter().collect::<Vec<_>>() });
            at.ask(&people[0], Method::PATCH, &path, &on).await;
            let to = people[1 + dice.below(people.len() - 1)].id;
            let give = format!("/v1/workspaces/{{ws}}/members/{to}/roles/{}", role.id);
            at.ask(&people[0], Method::PUT, &give, &json!({})).await;
        }
        let who = &people[dice.below(people.len())];
        let view = at.view(who).await;
        let Some(t) = something(&view, n, &mut dice) else {
            continue;
        };
        let offered = view.standing.may(Power::ManageRoles) && t.offered;
        let answer = at
            .ask(who, t.method.clone(), &t.path, &t.body)
            .await
            .status();
        let refused = [StatusCode::FORBIDDEN, StatusCode::BAD_REQUEST].contains(&answer);
        assert!(refused || answer.is_success(), "{}: {answer}", t.what);
        assert_eq!(
            offered,
            answer.is_success(),
            "try {n}, to {}: {} {} {}, by {:?} of {:?} and {:?}",
            t.what,
            t.method,
            t.path,
            t.body,
            view.standing,
            view.roles,
            view.people,
        );
        // Only those who manage roles get to see these at all.
        if view.standing.may(Power::ManageRoles) {
            *seen.entry((t.what, offered)).or_default() += 1;
        }
    }
    for what in ["make", "name", "look", "turn", "delete", "give", "take"] {
        for offered in [true, false] {
            let times = seen.get(&(what, offered)).copied().unwrap_or(0);
            assert!(
                times >= 3,
                "{what} {offered} came up {times} times: {seen:?}"
            );
        }
    }
}
