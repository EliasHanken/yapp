//! Custom roles over HTTP (`roles.v1`), for the tests that hand them out. Included with
//! `#[path]`, next to `support/voice.rs`, whose `ask` it uses.
#![allow(dead_code)]

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use yapp_domain::{RoleId, Switch, UserId, WorkspaceId};
use yapp_protocol::http::{ListMembersResponse, ListWorkspacesResponse, MemberDto, WorkspaceDto};
use yapp_protocol::roles::{BuiltInRole, ListRolesResponse, RoleDto};

use super::support::Ctx;

impl Ctx {
    /// Make a role called `name` in `ws_a`, as `token`.
    pub async fn new_role(&self, token: &str, name: &str, switches: &[Switch]) -> Response {
        let path = format!("/v1/workspaces/{}/roles", self.s.ws_a);
        let body = json!({ "name": name, "switches": switches });
        self.ask(token, Method::POST, &path, &body).await
    }

    /// [`Self::new_role`], made.
    pub async fn role(&self, token: &str, name: &str, switches: &[Switch]) -> RoleId {
        let r = self.new_role(token, name, switches).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{name}");
        r.json::<RoleDto>().await.unwrap().id
    }

    pub async fn edit_role(&self, token: &str, role: RoleId, change: Value) -> StatusCode {
        let path = format!("/v1/workspaces/{}/roles/{role}", self.s.ws_a);
        self.ask(token, Method::PATCH, &path, &change)
            .await
            .status()
    }

    pub async fn delete_role(&self, token: &str, role: RoleId) -> StatusCode {
        let path = format!("/v1/workspaces/{}/roles/{role}", self.s.ws_a);
        let r = self.ask(token, Method::DELETE, &path, &json!({})).await;
        r.status()
    }

    pub async fn give(&self, token: &str, user: UserId, role: RoleId) -> StatusCode {
        self.hand(token, Method::PUT, user, role).await
    }

    pub async fn take(&self, token: &str, user: UserId, role: RoleId) -> StatusCode {
        self.hand(token, Method::DELETE, user, role).await
    }

    async fn hand(&self, token: &str, how: Method, user: UserId, role: RoleId) -> StatusCode {
        let ws = self.s.ws_a;
        let path = format!("/v1/workspaces/{ws}/members/{user}/roles/{role}");
        self.ask(token, how, &path, &json!({})).await.status()
    }

    /// `ws_a`'s roles as `token`'s app sees them.
    pub async fn roles(&self, token: &str) -> Vec<RoleDto> {
        let path = format!("/v1/workspaces/{}/roles", self.s.ws_a);
        let r = self.ask(token, Method::GET, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ListRolesResponse>().await.unwrap().roles
    }

    pub async fn built_in(&self, token: &str, which: BuiltInRole) -> RoleId {
        let roles = self.roles(token).await;
        let role = roles.iter().find(|r| r.built_in == Some(which));
        role.expect("every workspace has it").id
    }

    /// `ws_a`'s members as `token`'s app sees them, asked with `query`.
    pub async fn members(&self, token: &str, query: &str) -> Vec<MemberDto> {
        let path = format!("/v1/workspaces/{}/members{query}", self.s.ws_a);
        let r = self.ask(token, Method::GET, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ListMembersResponse>().await.unwrap().members
    }

    /// `user` among `ws_a`'s members, as `token`'s app sees them.
    pub async fn member(&self, token: &str, user: UserId) -> MemberDto {
        let members = self.members(token, "").await;
        let found = members.into_iter().find(|m| m.user.id == user);
        found.expect("a member")
    }

    /// `ws` in `token`'s own list.
    pub async fn my_workspace(&self, token: &str, ws: WorkspaceId) -> WorkspaceDto {
        let r = self
            .ask(token, Method::GET, "/v1/workspaces", &json!({}))
            .await;
        let mine = r.json::<ListWorkspacesResponse>().await.unwrap().workspaces;
        mine.into_iter().find(|w| w.id == ws).expect("theirs")
    }
}
