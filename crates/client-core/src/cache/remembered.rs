//! What was last seen of things the app asks the server for when they're opened (#835):
//! people's profiles, who is in a workspace with which roles, who reads a channel. A screen
//! draws it at once, also right after a start, while the newest is on its way.
//!
//! It says what was, never what someone may do: levels and what roles turn on are left out,
//! and nothing secret belongs here. Rows go with their workspace, channel or account (by the
//! triggers in [`TABLE`]), and the ones seen longest ago make room for new ones.

use std::time::Instant;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, Role, RoleId, UserId, WorkspaceId};
use yapp_protocol::http::{MemberDto, ProfileDto, UserDto};
use yapp_protocol::roles::RoleDto;

use super::Cache;
use super::codec::{blob, uuid_at};
use super::people::user;
use super::writer::wipe;
use crate::error::{ClientError, Result};

/// The table and what empties it, for a cache from before it too.
pub(super) const TABLE: &str = include_str!("remembered.sql");

/// Workspaces with more people than this are asked for each time.
const LARGEST_WORKSPACE: usize = 1000;

/// What a row is about.
#[derive(Clone, Copy)]
enum Kind {
    /// Your own profile, which outlives any workspace.
    Me,
    Profile,
    /// The workspaces you share with someone.
    InCommon,
    /// Someone in a workspace.
    Member,
    /// The rows of a workspace's members are all of them.
    Everyone,
    Roles,
    /// Who reads a channel.
    Readers,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Me => "me",
            Kind::Profile => "profile",
            Kind::InCommon => "in_common",
            Kind::Member => "member",
            Kind::Everyone => "everyone",
            Kind::Roles => "roles",
            Kind::Readers => "readers",
        }
    }

    /// How many are kept.
    fn most(self) -> i64 {
        match self {
            Kind::Me => 1,
            Kind::Profile | Kind::InCommon => 500,
            Kind::Member => 5000,
            Kind::Everyone | Kind::Roles | Kind::Readers => 100,
        }
    }
}

/// No workspace or channel, or nobody.
const NONE: Vec<u8> = Vec::new();

/// Someone in a workspace, as remembered: who they are is in `users`.
#[derive(Serialize, Deserialize)]
struct Held {
    role: Role,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    roles: Vec<RoleId>,
}

/// People of a workspace as they were last seen, to be drawn and nothing else: what anyone
/// may do is asked each time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RememberedPeople {
    pub members: Vec<MemberDto>,
    /// The workspace's roles, without what they turn on.
    pub roles: Vec<RoleDto>,
}

impl Cache {
    /// `who`'s profile as last seen, with the name and picture they have by now.
    pub fn remembered_profile(&self, who: UserId, me: UserId) -> Result<Option<ProfileDto>> {
        self.inner.reads.with(|conn| {
            let (kind, id) = whose(who, me);
            let found: Option<ProfileDto> = read(conn, kind, NONE, id)?;
            Ok(match found {
                Some(mut profile) => {
                    if let Some(now) = user(conn, who)? {
                        profile.user = now;
                    }
                    Some(profile)
                }
                None => None,
            })
        })
    }

    /// Remember `profile`, asked for at `asked`, unless they changed since. Their status
    /// comes with their presence, so it isn't kept.
    pub(crate) async fn remember_profile(
        &self,
        profile: &ProfileDto,
        me: UserId,
        asked: Instant,
    ) -> Result<()> {
        let who = profile.user.id;
        let (kind, id) = whose(who, me);
        let said = text(&ProfileDto {
            status_text: None,
            ..profile.clone()
        })?;
        let (changed, order) = (self.inner.people_changed.clone(), self.inner.order.clone());
        self.remember(move |tx| {
            let forgotten = matches!(kind, Kind::Profile) && order.went_since(asked);
            let row = (kind.name(), NONE, id.clone());
            if forgotten || changed.since(who, asked) || !order.takes(row, asked) {
                return Ok(());
            }
            write(tx, kind, NONE, id, &said)
        })
        .await
    }

    /// Forget `people`: you blocked them, or they can't be seen any more.
    pub(crate) fn queue_forget_people(&self, people: Vec<UserId>) -> Result<()> {
        self.inner.writer.queue(move |conn| {
            for who in people {
                forget_person(conn, who)?;
            }
            Ok(())
        })
    }

    /// The workspaces you shared with `who` when last asked, of those you're in.
    pub fn remembered_in_common(&self, who: UserId) -> Result<Option<Vec<WorkspaceId>>> {
        (self.inner.reads).with(|conn| read(conn, Kind::InCommon, NONE, blob(who.as_uuid())))
    }

    pub(crate) async fn remember_in_common(
        &self,
        who: UserId,
        workspaces: &[WorkspaceId],
        asked: Instant,
    ) -> Result<()> {
        let said = text(workspaces)?;
        let order = self.inner.order.clone();
        self.remember(move |tx| {
            let row = (Kind::InCommon.name(), NONE, blob(who.as_uuid()));
            match !order.went_since(asked) && order.takes(row, asked) {
                true => write(tx, Kind::InCommon, NONE, blob(who.as_uuid()), &said),
                false => Ok(()),
            }
        })
        .await
    }

    /// `who` in `workspace` as last seen, and its roles.
    pub fn remembered_member(
        &self,
        workspace: WorkspaceId,
        who: UserId,
    ) -> Result<Option<(MemberDto, Vec<RoleDto>)>> {
        self.inner.reads.with(|conn| {
            let place = blob(workspace.as_uuid());
            let held: Option<Held> = read(conn, Kind::Member, place.clone(), blob(who.as_uuid()))?;
            let (Some(held), Some(user)) = (held, user(conn, who)?) else {
                return Ok(None);
            };
            let roles = read(conn, Kind::Roles, place, NONE)?.unwrap_or_default();
            Ok(Some((member(user, held), roles)))
        })
    }

    /// Everyone in `workspace` as last seen, in the server's order, and its roles; `None`
    /// if they were never all here.
    pub fn remembered_people(&self, workspace: WorkspaceId) -> Result<Option<RememberedPeople>> {
        self.inner.reads.with(|conn| {
            let place = blob(workspace.as_uuid());
            let order: Option<Vec<UserId>> = read(conn, Kind::Everyone, place.clone(), NONE)?;
            let Some(order) = order else {
                return Ok(None);
            };
            let mut members = Vec::with_capacity(order.len());
            for who in order {
                let held = read(conn, Kind::Member, place.clone(), blob(who.as_uuid()))?;
                if let (Some(held), Some(user)) = (held, user(conn, who)?) {
                    members.push(member(user, held));
                }
            }
            let roles = read(conn, Kind::Roles, place, NONE)?.unwrap_or_default();
            Ok(Some(RememberedPeople { members, roles }))
        })
    }

    /// Everyone in `workspace` is `members`. Of whoever was there and isn't any more,
    /// nothing is remembered.
    pub(crate) async fn remember_everyone(
        &self,
        workspace: WorkspaceId,
        members: &[MemberDto],
        asked: Instant,
    ) -> Result<()> {
        let place = blob(workspace.as_uuid());
        let few = members.len() <= LARGEST_WORKSPACE;
        let order: Vec<UserId> = members.iter().map(|m| m.user.id).collect();
        let (said, order_said) = (held(members)?, text(&order)?);
        let answers = self.inner.order.clone();
        self.remember(move |tx| {
            let row = |id: &[u8]| (Kind::Member.name(), place.clone(), id.to_vec());
            if !answers.takes(row(&NONE), asked) {
                return Ok(());
            }
            // Of whoever was asked about since, that answer says.
            let since = |id: &[u8]| answers.has_newer(&row(id), asked);
            for gone in members_of(tx, &place)?
                .iter()
                .filter(|u| !order.contains(u))
            {
                if !since(&blob(gone.as_uuid())) {
                    leaves(tx, &place, *gone)?;
                }
            }
            tx.execute(
                "DELETE FROM remembered WHERE place = ?1 AND kind = 'everyone'",
                [&place],
            )?;
            if !few {
                tx.execute(
                    "DELETE FROM remembered WHERE place = ?1 AND kind = 'member'",
                    [&place],
                )?;
            }
            if !few || !workspace_exists(tx, &place)? {
                return Ok(());
            }
            write(tx, Kind::Everyone, place.clone(), NONE, &order_said)?;
            let said = said.into_iter().filter(|(id, _)| !since(id)).collect();
            write_members(tx, &place, said)
        })
        .await
    }

    /// Of `people` in `workspace`, asked about at `asked`, `found` are there and the others
    /// aren't.
    pub(crate) async fn remember_members(
        &self,
        workspace: WorkspaceId,
        people: &[UserId],
        found: &[MemberDto],
        asked: Instant,
    ) -> Result<()> {
        let place = blob(workspace.as_uuid());
        let gone: Vec<UserId> = (people.iter().copied())
            .filter(|u| found.iter().all(|m| m.user.id != *u))
            .collect();
        let said = held(found)?;
        let answers = self.inner.order.clone();
        self.remember(move |tx| {
            let row = |id: Vec<u8>| (Kind::Member.name(), place.clone(), id);
            let newer = answers.has_newer(&row(NONE), asked);
            let takes = |id: Vec<u8>| !newer && answers.takes(row(id), asked);
            for who in gone {
                if takes(blob(who.as_uuid())) {
                    leaves(tx, &place, who)?;
                }
            }
            let said = said
                .into_iter()
                .filter(|(id, _)| takes(id.clone()))
                .collect();
            match workspace_exists(tx, &place)? {
                true => write_members(tx, &place, said),
                false => Ok(()),
            }
        })
        .await
    }

    /// `workspace` has `roles`: how they look, not what they turn on.
    pub(crate) async fn remember_roles(
        &self,
        workspace: WorkspaceId,
        roles: &[RoleDto],
        asked: Instant,
    ) -> Result<()> {
        let looks: Vec<RoleDto> = (roles.iter().cloned())
            .map(|role| RoleDto {
                switches: None,
                opens_unseen: false,
                ..role
            })
            .collect();
        let (place, said) = (blob(workspace.as_uuid()), text(&looks)?);
        let order = self.inner.order.clone();
        self.remember(move |tx| {
            let newest = order.takes((Kind::Roles.name(), place.clone(), NONE), asked);
            match newest && workspace_exists(tx, &place)? {
                true => write(tx, Kind::Roles, place, NONE, &said),
                false => Ok(()),
            }
        })
        .await
    }

    /// Who could read `channel` when last asked, with the names they have by now.
    pub fn remembered_readers(&self, channel: ChannelId) -> Result<Option<Vec<UserDto>>> {
        self.inner.reads.with(|conn| {
            let ids: Option<Vec<UserId>> =
                read(conn, Kind::Readers, blob(channel.as_uuid()), NONE)?;
            let Some(ids) = ids else {
                return Ok(None);
            };
            let mut people = Vec::with_capacity(ids.len());
            for id in ids {
                people.extend(user(conn, id)?);
            }
            Ok(Some(people))
        })
    }

    pub(crate) async fn remember_readers(
        &self,
        channel: ChannelId,
        people: &[UserDto],
        asked: Instant,
    ) -> Result<()> {
        let place = blob(channel.as_uuid());
        let ids: Vec<UserId> = people.iter().map(|u| u.id).collect();
        let said = text(&ids)?;
        let few = people.len() <= LARGEST_WORKSPACE;
        let order = self.inner.order.clone();
        self.remember(move |tx| {
            // Lost while the answer was on its way, or a newer one is here.
            let there = super::channel_exists(tx, channel)?;
            if !there || !order.takes((Kind::Readers.name(), place.clone(), NONE), asked) {
                return Ok(());
            }
            match few {
                true => write(tx, Kind::Readers, place, NONE, &said),
                false => {
                    tx.execute(
                        "DELETE FROM remembered WHERE kind = 'readers' AND place = ?1",
                        [place],
                    )?;
                    Ok(())
                }
            }
        })
        .await
    }

    async fn remember(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                f(&tx)?;
                Ok(tx.commit()?)
            })
            .await
    }
}

fn whose(who: UserId, me: UserId) -> (Kind, Vec<u8>) {
    match who == me {
        true => (Kind::Me, NONE),
        false => (Kind::Profile, blob(who.as_uuid())),
    }
}

fn member(user: UserDto, held: Held) -> MemberDto {
    MemberDto {
        user,
        role: held.role,
        roles: held.roles,
        level: None,
        given_by_you: Vec::new(),
    }
}

fn held(members: &[MemberDto]) -> Result<Vec<(Vec<u8>, String)>> {
    (members.iter())
        .map(|m| {
            let held = Held {
                role: m.role,
                roles: m.roles.clone(),
            };
            Ok((blob(m.user.id.as_uuid()), text(&held)?))
        })
        .collect()
}

/// You're still in it: it may have gone while the answer was on its way.
fn workspace_exists(tx: &Transaction<'_>, place: &[u8]) -> Result<bool> {
    Ok((tx.prepare_cached("SELECT 1 FROM workspaces WHERE id = ?1")?).exists([place])?)
}

fn write_members(tx: &Transaction<'_>, place: &[u8], said: Vec<(Vec<u8>, String)>) -> Result<()> {
    for (id, said) in said {
        put(tx, Kind::Member, place, &id, &said)?;
    }
    trim(tx, Kind::Member)
}

fn members_of(tx: &Transaction<'_>, place: &[u8]) -> Result<Vec<UserId>> {
    let mut rows = tx.prepare("SELECT id FROM remembered WHERE kind = 'member' AND place = ?1")?;
    let ids = rows.query_map([place], |r| uuid_at(r, 0))?;
    Ok(ids
        .map(|id| id.map(UserId::from_uuid))
        .collect::<rusqlite::Result<_>>()?)
}

fn forget_person(conn: &Connection, who: UserId) -> Result<()> {
    let gone = conn.execute(
        "DELETE FROM remembered WHERE id = ?1 AND kind IN ('profile', 'in_common')",
        [blob(who.as_uuid())],
    )?;
    if gone > 0 {
        wipe();
    }
    Ok(())
}

/// `who` isn't in the workspace `place`. If they were, you may not see them any more; if
/// they never were, that says nothing of them.
fn leaves(tx: &Transaction<'_>, place: &[u8], who: UserId) -> Result<()> {
    let was = tx.execute(
        "DELETE FROM remembered WHERE kind = 'member' AND place = ?1 AND id = ?2",
        params![place, blob(who.as_uuid())],
    )?;
    match was {
        0 => Ok(()),
        _ => {
            wipe();
            forget_person(tx, who)
        }
    }
}

/// How much is remembered.
pub(super) fn count(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row("SELECT count(*) FROM remembered", [], |r| r.get(0))?)
}

fn text<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| ClientError::Corrupt(format!("remembering: {e}")))
}

/// What's remembered, if it is and this build can read it.
fn read<T: DeserializeOwned>(
    conn: &Connection,
    kind: Kind,
    place: Vec<u8>,
    id: Vec<u8>,
) -> Result<Option<T>> {
    let mut row = conn
        .prepare_cached("SELECT said FROM remembered WHERE kind = ?1 AND place = ?2 AND id = ?3")?;
    let said: Option<String> = row
        .query_row(params![kind.name(), place, id], |r| r.get(0))
        .optional()?;
    Ok(said.and_then(|s| serde_json::from_str(&s).ok()))
}

fn write(tx: &Transaction<'_>, kind: Kind, place: Vec<u8>, id: Vec<u8>, said: &str) -> Result<()> {
    put(tx, kind, &place, &id, said)?;
    trim(tx, kind)
}

fn put(tx: &Transaction<'_>, kind: Kind, place: &[u8], id: &[u8], said: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO remembered (kind, place, id, said, turn)
         VALUES (?1, ?2, ?3, ?4, (SELECT coalesce(max(turn), 0) + 1 FROM remembered))
         ON CONFLICT (kind, place, id) DO UPDATE SET said = excluded.said, turn = excluded.turn",
    )?
    .execute(params![kind.name(), place, id, said])?;
    Ok(())
}

/// The ones seen longest ago go when there are too many: members a workspace at a time, as
/// one that loses some isn't everyone any more.
fn trim(tx: &Transaction<'_>, kind: Kind) -> Result<()> {
    if let Kind::Member = kind {
        return trim_members(tx);
    }
    tx.execute(
        "DELETE FROM remembered WHERE kind = ?1 AND turn <=
             (SELECT turn FROM remembered WHERE kind = ?1 ORDER BY turn DESC LIMIT 1 OFFSET ?2)",
        params![kind.name(), kind.most()],
    )?;
    Ok(())
}

fn trim_members(tx: &Transaction<'_>) -> Result<()> {
    let mut places = tx.prepare_cached(
        "SELECT place, count(*) FROM remembered WHERE kind = 'member'
         GROUP BY place ORDER BY max(turn) DESC",
    )?;
    let places: Vec<(Vec<u8>, i64)> = places
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let most = Kind::Member.most();
    let mut kept = 0;
    for (place, people) in places {
        kept += people;
        // Of the first, so many can only have been asked about a few at a time.
        let stay = if kept == people { most } else { 0 };
        if kept > most {
            tx.execute(
                "DELETE FROM remembered WHERE kind = 'everyone' AND place = ?1",
                [&place],
            )?;
            tx.execute(
                "DELETE FROM remembered WHERE kind = 'member' AND place = ?1 AND turn NOT IN
                     (SELECT turn FROM remembered WHERE kind = 'member' AND place = ?1
                      ORDER BY turn DESC LIMIT ?2)",
                params![place, stay],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    fn a_member(user: &UserDto, roles: &[RoleId]) -> MemberDto {
        MemberDto {
            level: Some(yapp_domain::Level::Staff),
            given_by_you: roles.to_vec(),
            ..member(
                user.clone(),
                Held {
                    role: Role::Member,
                    roles: roles.to_vec(),
                },
            )
        }
    }

    fn a_role() -> RoleDto {
        RoleDto {
            id: RoleId::new(),
            built_in: None,
            name: "Host".into(),
            icon: yapp_domain::RoleIcon::Shield,
            colour: Some(yapp_domain::ProfileColour::Teal),
            mentionable: false,
            version: 1,
            switches: Some(vec![yapp_domain::Switch::ManageChannels]),
            opens_unseen: true,
        }
    }

    struct Here {
        cache: Cache,
        me: UserId,
        workspace: WorkspaceId,
        channel: ChannelId,
        dir: tempfile::TempDir,
    }

    impl Here {
        /// A workspace with one channel.
        async fn new() -> Here {
            let dir = tempfile::tempdir().unwrap();
            let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
            let here = Here {
                cache,
                me: UserId::new(),
                workspace: WorkspaceId::new(),
                channel: ChannelId::new(),
                dir,
            };
            here.list(true).await;
            here
        }

        /// The server lists the workspace, or doesn't any more.
        async fn list(&self, there: bool) {
            self.lists(if there {
                vec![self.channel]
            } else {
                Vec::new()
            })
            .await;
        }

        /// The server lists the workspace with `channels`; without any it isn't there.
        async fn lists(&self, channels: Vec<ChannelId>) {
            let one = |id: &ChannelId| {
                serde_json::json!({
                    "id": id, "workspace_id": self.workspace, "name": "general",
                    "kind": "public", "latest_seq": 0,
                })
            };
            let listed = serde_json::json!({
                "id": self.workspace, "name": "Home", "role": "member",
                "channels": channels.iter().map(one).collect::<Vec<_>>(),
            });
            let listed = serde_json::from_value(listed).unwrap();
            let listed = if channels.is_empty() {
                Vec::new()
            } else {
                vec![listed]
            };
            self.cache
                .upsert_directory(listed, Vec::new())
                .await
                .unwrap();
        }

        /// Messages in `channel`, all stored at once.
        async fn say(&self, channel: ChannelId, seqs: std::ops::RangeInclusive<u64>) {
            let ida = person("Ida");
            let said = seqs.map(|n| {
                let id = uuid::Uuid::now_v7();
                let said = serde_json::json!({
                    "id": id, "channel_id": channel, "seq": n, "author": ida,
                    "client_message_id": id, "body": format!("zebra {n}"),
                "created_at": "2026-01-01T00:00:00Z", "rev": n, "deleted": false,
                });
                serde_json::from_value(said).unwrap()
            });
            self.cache.apply_messages(said.collect()).await.unwrap();
        }

        /// All there is of `who`: their profile and a workspace in common.
        async fn saw(&self, who: &UserDto) {
            let asked = Instant::now();
            self.cache
                .learn_users(vec![who.clone()], asked)
                .await
                .unwrap();
            let profile = ProfileDto {
                bio: "Hi".into(),
                banner: Some(yapp_domain::ProfileImageId::new()),
                ..ProfileDto::default_for(who.clone())
            };
            (self.cache.remember_profile(&profile, self.me, asked).await).unwrap();
            (self
                .cache
                .remember_in_common(who.id, &[self.workspace], Instant::now())
                .await)
                .unwrap();
        }

        /// Whether the profile of `who`, and what you have in common, are remembered.
        fn knows(&self, who: UserId) -> (bool, bool) {
            (
                self.cache
                    .remembered_profile(who, self.me)
                    .unwrap()
                    .is_some(),
                self.cache.remembered_in_common(who).unwrap().is_some(),
            )
        }
    }

    const ALL: (bool, bool) = (true, true);
    const NOTHING: (bool, bool) = (false, false);

    #[tokio::test]
    async fn a_profile_is_there_after_a_restart_with_the_name_they_have_by_now() {
        let mut here = Here::new().await;
        let ida = person("Ida");
        here.saw(&ida).await;
        here.cache.close().await;
        here.cache = Cache::open(&here.dir.path().join("c.sqlite3")).unwrap();
        let renamed = UserDto {
            display_name: "Ida B.".into(),
            ..ida.clone()
        };
        here.cache.store_user(renamed.clone()).await.unwrap();
        let profile = here
            .cache
            .remembered_profile(ida.id, here.me)
            .unwrap()
            .unwrap();
        assert_eq!((profile.user, profile.bio.as_str()), (renamed, "Hi"));
    }

    #[tokio::test]
    async fn an_answer_asked_for_before_a_change_isnt_kept_over_it() {
        let here = Here::new().await;
        let ida = person("Ida");
        let asked = Instant::now();
        here.cache.store_user(ida.clone()).await.unwrap();
        let old = ProfileDto::default_for(ida.clone());
        (here.cache.remember_profile(&old, here.me, asked).await).unwrap();
        assert!(!here.knows(ida.id).0);
    }

    #[tokio::test]
    async fn whoever_you_may_not_see_any_more_is_forgotten() {
        let here = Here::new().await;
        let (ida, bo, me) = (
            person("Ida"),
            person("Bo"),
            UserDto {
                id: here.me,
                ..person("Me")
            },
        );
        let everyone = [a_member(&ida, &[]), a_member(&bo, &[]), a_member(&me, &[])];
        for who in [&ida, &bo, &me] {
            here.saw(who).await;
        }
        (here
            .cache
            .remember_everyone(here.workspace, &everyone, Instant::now())
            .await)
            .unwrap();

        // Blocked.
        here.cache.queue_forget_people(vec![bo.id]).unwrap();
        // Any write comes after it.
        (here
            .cache
            .remember_everyone(here.workspace, &everyone, Instant::now())
            .await)
            .unwrap();
        assert_eq!((here.knows(bo.id), here.knows(ida.id)), (NOTHING, ALL));

        // Not in the workspace any more.
        here.saw(&bo).await;
        (here
            .cache
            .remember_everyone(here.workspace, &everyone[1..], Instant::now())
            .await)
            .unwrap();
        assert_eq!((here.knows(bo.id), here.knows(ida.id)), (ALL, NOTHING));

        // The account was deleted: only then does a username change.
        let gone = UserDto {
            username: "deleted-1".into(),
            ..bo.clone()
        };
        here.cache.store_user(gone).await.unwrap();
        assert_eq!(here.knows(bo.id), NOTHING);

        // You left the workspace; your own profile stays yours.
        here.saw(&ida).await;
        here.list(false).await;
        assert_eq!(here.knows(ida.id), NOTHING);
        assert!(here.knows(me.id).0);
    }

    #[tokio::test]
    async fn people_and_roles_come_back_as_they_looked_and_not_what_they_may() {
        let here = Here::new().await;
        let (ida, bo, host) = (person("Ida"), person("Bo"), a_role());
        let everyone = vec![a_member(&ida, &[host.id]), a_member(&bo, &[])];
        let all = vec![ida.clone(), bo.clone()];
        here.cache
            .learn_users(all.clone(), Instant::now())
            .await
            .unwrap();
        (here
            .cache
            .remember_everyone(here.workspace, &everyone, Instant::now())
            .await)
            .unwrap();
        (here
            .cache
            .remember_roles(here.workspace, std::slice::from_ref(&host), Instant::now())
            .await)
            .unwrap();
        (here
            .cache
            .remember_readers(here.channel, &all, Instant::now())
            .await)
            .unwrap();

        let people = here
            .cache
            .remembered_people(here.workspace)
            .unwrap()
            .unwrap();
        let names: Vec<_> = people
            .members
            .iter()
            .map(|m| &m.user.display_name)
            .collect();
        assert_eq!(names, ["Ida", "Bo"], "in the server's order");
        assert_eq!(people.members[0].roles, [host.id]);
        assert_eq!(people.members[0].level, None);
        assert!(people.members[0].given_by_you.is_empty());
        let role = &people.roles[0];
        assert_eq!((role.colour, &role.switches), (host.colour, &None));
        assert!(!role.opens_unseen);
        let readers = here.cache.remembered_readers(here.channel).unwrap();
        assert_eq!(readers, Some(all));

        // A role taken away goes from what's remembered, and so does someone who left.
        let asked = [ida.id, bo.id];
        let found = [a_member(&ida, &[])];
        (here
            .cache
            .remember_members(here.workspace, &asked, &found, Instant::now())
            .await)
            .unwrap();
        let member = |who| here.cache.remembered_member(here.workspace, who).unwrap();
        assert!(member(ida.id).unwrap().0.roles.is_empty());
        assert_eq!(member(bo.id), None);

        here.list(false).await;
        assert_eq!(here.cache.remembered_people(here.workspace).unwrap(), None);
        assert_eq!(here.cache.remembered_readers(here.channel).unwrap(), None);
    }

    /// Only some were ever asked about: that's not everyone.
    #[tokio::test]
    async fn some_people_are_never_taken_for_everyone() {
        let here = Here::new().await;
        let ida = person("Ida");
        here.cache
            .learn_users(vec![ida.clone()], Instant::now())
            .await
            .unwrap();
        let found = [a_member(&ida, &[])];
        (here
            .cache
            .remember_members(here.workspace, &[ida.id], &found, Instant::now())
            .await)
            .unwrap();
        assert!(
            (here
                .cache
                .remembered_member(here.workspace, ida.id)
                .unwrap())
            .is_some()
        );
        assert_eq!(here.cache.remembered_people(here.workspace).unwrap(), None);
    }

    /// Whatever is asked for, no more is kept than there's room for, the latest of it.
    #[tokio::test]
    async fn the_ones_seen_longest_ago_make_room() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let cache = Cache::open(&path).unwrap();
        let me = UserId::new();
        let people: Vec<UserId> = (0..505).map(|_| UserId::new()).collect();
        for id in &people {
            let user = UserDto {
                id: *id,
                ..person("Someone")
            };
            let profile = ProfileDto::default_for(user);
            (cache.remember_profile(&profile, me, Instant::now()).await).unwrap();
        }
        let kept = |id: &UserId| cache.remembered_profile(*id, me).unwrap().is_some();
        assert_eq!(people.iter().filter(|id| kept(id)).count(), 500);
        assert!(!kept(&people[4]) && kept(&people[5]));
    }

    #[tokio::test]
    async fn an_answer_about_a_workspace_you_left_isnt_kept() {
        let here = Here::new().await;
        let (ida, left) = (person("Ida"), WorkspaceId::new());
        here.saw(&ida).await;
        let members = [a_member(&ida, &[])];
        here.cache
            .remember_everyone(left, &members, Instant::now())
            .await
            .unwrap();
        (here
            .cache
            .remember_members(left, &[ida.id], &members, Instant::now())
            .await)
            .unwrap();
        here.cache
            .remember_roles(left, &[a_role()], Instant::now())
            .await
            .unwrap();
        assert_eq!(here.cache.remembered_people(left).unwrap(), None);
        assert_eq!(here.cache.remembered_member(left, ida.id).unwrap(), None);
    }

    /// The store's files in `dir` that hold what's stored: the database and its log. Only
    /// `-shm` is left out: it says where in the log each page is and holds no text, and
    /// Windows refuses to read it while the store is open, as SQLite's locks are in it.
    fn stored_in(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let files = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path());
        let files: Vec<_> = files
            .filter(|f| f.file_name().unwrap() != "c.sqlite3-shm")
            .collect();
        assert!(files.contains(&dir.join("c.sqlite3")));
        assert!(files.contains(&dir.join("c.sqlite3-wal")));
        files
    }

    /// How often `what` is in the store's files, its log included.
    fn on_disk(dir: &std::path::Path, what: &str) -> usize {
        let count = |path| {
            let bytes = std::fs::read(path).unwrap();
            let found = bytes.windows(what.len());
            found.filter(|w| *w == what.as_bytes()).count()
        };
        stored_in(dir).into_iter().map(count).sum()
    }

    /// Wait for the store to have caught up with what it has to do.
    async fn gone_from_disk(dir: &std::path::Path, what: &str) -> bool {
        for _ in 0..200 {
            if on_disk(dir, what) == 0 {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn whats_forgotten_of_someone_is_off_the_disk_while_the_app_runs() {
        let here = Here::new().await;
        let ida = person("Ida");
        here.saw(&ida).await;
        let bio = "Paints blue boats. ".repeat(12);
        let profile = ProfileDto {
            bio: bio.trim().into(),
            ..ProfileDto::default_for(ida.clone())
        };
        (here
            .cache
            .remember_profile(&profile, here.me, Instant::now())
            .await)
            .unwrap();
        assert!(on_disk(here.dir.path(), "blue boats") > 0);
        here.cache.queue_forget_people(vec![ida.id]).unwrap();
        assert!(gone_from_disk(here.dir.path(), "blue boats").await);
    }

    #[tokio::test]
    async fn a_deleted_message_is_off_the_disk_while_the_app_runs() {
        let here = Here::new().await;
        let said = |body: &str, rev: u64, deleted: bool| {
            let said = serde_json::json!({
                "id": MESSAGE, "channel_id": here.channel, "seq": 1,
                "author": person("Ida"), "client_message_id": MESSAGE, "body": body,
                "created_at": "2026-01-01T00:00:00Z", "rev": rev, "deleted": deleted,
            });
            serde_json::from_value(said).unwrap()
        };
        const MESSAGE: &str = "01a2b87b-74eb-71a2-b99d-cf8e34a95f1f";
        let secret = "the zebra crossing at noon";
        (here
            .cache
            .apply_messages(vec![said(secret, 1, false)])
            .await)
            .unwrap();
        assert!(on_disk(here.dir.path(), "zebra") > 0);
        (here.cache.apply_messages(vec![said("", 2, true)]).await).unwrap();
        assert!(gone_from_disk(here.dir.path(), "zebra").await);
    }

    /// Removed or banned: the app may only hear of it by asking about them.
    #[tokio::test]
    async fn someone_no_longer_found_in_a_workspace_is_forgotten() {
        let here = Here::new().await;
        let (ida, bo) = (person("Ida"), person("Bo"));
        here.saw(&ida).await;
        here.saw(&bo).await;
        let found = [a_member(&ida, &[])];
        (here
            .cache
            .remember_members(here.workspace, &[ida.id], &found, Instant::now())
            .await)
            .unwrap();
        let asked = [ida.id, bo.id];
        (here
            .cache
            .remember_members(here.workspace, &asked, &[], Instant::now())
            .await)
            .unwrap();
        assert_eq!(here.knows(ida.id), NOTHING);
        // Bo never was in it, which says nothing of whether you see him elsewhere.
        assert_eq!(here.knows(bo.id), ALL);
    }

    #[tokio::test]
    async fn a_profile_asked_for_before_you_left_isnt_kept() {
        let here = Here::new().await;
        let (ida, asked) = (person("Ida"), Instant::now());
        here.saw(&ida).await;
        here.list(false).await;
        let profile = ProfileDto::default_for(ida.clone());
        (here.cache.remember_profile(&profile, here.me, asked).await).unwrap();
        (here
            .cache
            .remember_in_common(ida.id, &[here.workspace], asked)
            .await)
            .unwrap();
        assert_eq!(here.knows(ida.id), NOTHING);
    }

    #[tokio::test]
    async fn with_too_many_people_in_all_the_latest_workspaces_stay_whole() {
        let here = Here::new().await;
        let everywhere: Vec<WorkspaceId> = (0..6).map(|_| WorkspaceId::new()).collect();
        let listed = |id: &WorkspaceId| {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": "W", "role": "member", "channels": [],
            }))
            .unwrap()
        };
        let listed = everywhere.iter().map(listed).collect();
        (here.cache.upsert_directory(listed, Vec::new()).await).unwrap();
        for workspace in &everywhere {
            let people: Vec<UserDto> = (0..LARGEST_WORKSPACE).map(|_| person("P")).collect();
            let members: Vec<_> = people.iter().map(|p| a_member(p, &[])).collect();
            (here.cache.learn_users(people, Instant::now()).await).unwrap();
            (here
                .cache
                .remember_everyone(*workspace, &members, Instant::now())
                .await)
                .unwrap();
        }
        let here_whole = |w: &WorkspaceId| {
            let people = here.cache.remembered_people(*w).unwrap();
            people.is_some_and(|p| p.members.len() == LARGEST_WORKSPACE)
        };
        let whole: Vec<bool> = everywhere.iter().map(here_whole).collect();
        assert_eq!(whole, [false, true, true, true, true, true]);
    }

    /// A role taken away doesn't come back with an answer that was slower on its way.
    #[tokio::test]
    async fn a_late_answer_doesnt_undo_a_newer_one() {
        let here = Here::new().await;
        let (ida, host, before) = (person("Ida"), a_role(), Instant::now());
        here.saw(&ida).await;
        let (had, has) = ([a_member(&ida, &[host.id])], [a_member(&ida, &[])]);
        let now = Instant::now();
        let place = here.workspace;
        let holds = || {
            let one = here.cache.remembered_member(place, ida.id).unwrap();
            let all = here.cache.remembered_people(place).unwrap();
            let all = all.map(|all| all.members[0].roles.len());
            (one.map(|one| one.0.roles.len()), all)
        };
        (here.cache.remember_everyone(place, &has, now).await).unwrap();
        (here.cache.remember_everyone(place, &had, before).await).unwrap();
        (here
            .cache
            .remember_members(place, &[ida.id], &had, before)
            .await)
            .unwrap();
        assert_eq!(holds(), (Some(0), Some(0)));
        let later = Instant::now();
        (here
            .cache
            .remember_members(place, &[ida.id], &has, later)
            .await)
            .unwrap();
        (here.cache.remember_everyone(place, &had, now).await).unwrap();
        assert_eq!(holds(), (Some(0), Some(0)), "the later one knew about her");

        (here.cache.remember_roles(place, &[], later).await).unwrap();
        (here.cache.remember_roles(place, &[host], before).await).unwrap();
        let roles = here.cache.remembered_people(place).unwrap().unwrap().roles;
        assert!(roles.is_empty());
        let read = |at| here.cache.remember_readers(here.channel, &[], at);
        read(later).await.unwrap();
        let ida = [ida];
        (here
            .cache
            .remember_readers(here.channel, &ida, before)
            .await)
            .unwrap();
        let readers = here.cache.remembered_readers(here.channel).unwrap();
        assert_eq!(readers, Some(Vec::new()));
    }

    /// A channel with many messages goes all at once, and just as well.
    #[tokio::test]
    async fn a_channel_that_went_is_off_the_disk_with_all_its_messages() {
        let here = Here::new().await;
        here.say(here.channel, 1..=600).await;
        assert!(on_disk(here.dir.path(), "zebra") > 0);
        here.cache.remove_channel(here.channel).await.unwrap();
        assert!(gone_from_disk(here.dir.path(), "zebra").await);
        let words = |c: &Connection| {
            let index = "SELECT count(*) FROM messages_fts_docsize";
            Ok(c.query_row(index, [], |r| r.get::<_, i64>(0))?)
        };
        assert_eq!(here.cache.inner.reads.with(words).unwrap(), 0);
    }

    /// Leaving a workspace with many small channels writes the search index anew once, for
    /// all of them: overwriting each message's words held up everything else for seconds.
    #[tokio::test]
    async fn many_small_channels_go_at_once() {
        let here = Here::new().await;
        let small: Vec<ChannelId> = (0..20).map(|_| ChannelId::new()).collect();
        let all = small.iter().chain([&here.channel]).copied().collect();
        here.lists(all).await;
        for channel in &small {
            here.say(*channel, 1..=30).await;
        }
        // What stays is in parts of the index of its own, until that's written anew.
        for n in 1..=3 {
            here.say(here.channel, n..=n).await;
        }
        let parts = |c: &Connection| {
            let index = "SELECT count(DISTINCT id >> 37) FROM messages_fts_data WHERE id > 10";
            Ok(c.query_row(index, [], |r| r.get::<_, i64>(0))?)
        };
        assert!(here.cache.inner.reads.with(parts).unwrap() > 1);

        here.lists(vec![here.channel]).await;
        assert_eq!(here.cache.inner.reads.with(parts).unwrap(), 1);
        let words = |c: &Connection| {
            let index = "SELECT count(*) FROM messages_fts_docsize";
            Ok(c.query_row(index, [], |r| r.get::<_, i64>(0))?)
        };
        assert_eq!(here.cache.inner.reads.with(words).unwrap(), 3);
        // From here on each message's words are overwritten again.
        let each = |c: &Connection| {
            let set = "SELECT v FROM messages_fts_config WHERE k = 'secure-delete'";
            Ok(c.query_row(set, [], |r| r.get::<_, i64>(0))?)
        };
        assert_eq!(here.cache.inner.reads.with(each).unwrap(), 1);
    }

    /// Quitting doesn't wait for the log to be emptied: the next start does it.
    #[tokio::test]
    async fn what_a_log_still_held_is_gone_after_the_next_start() {
        let here = Here::new().await;
        here.cache.close().await;
        let raw = Connection::open(here.dir.path().join("c.sqlite3")).unwrap();
        raw.pragma_update(None, "secure_delete", "ON").unwrap();
        raw.execute("UPDATE channels SET draft = 'zebra'", [])
            .unwrap();
        raw.execute("UPDATE channels SET draft = ''", []).unwrap();
        // As it's left by an app that quit without closing the store.
        let next = tempfile::tempdir().unwrap();
        for file in stored_in(here.dir.path()) {
            std::fs::copy(&file, next.path().join(file.file_name().unwrap())).unwrap();
        }
        assert!(on_disk(next.path(), "zebra") > 0);
        let _cache = Cache::open(&next.path().join("c.sqlite3")).unwrap();
        assert!(gone_from_disk(next.path(), "zebra").await);
    }
}
