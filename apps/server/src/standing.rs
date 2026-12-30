//! Where someone stands in a workspace now: what their roles let them do there and how
//! high they stand ([`yapp_domain::Standing`]), and whether they're timed out. Every check
//! of a workspace [`Power`] comes here, so none can forget the time-out (T66):
//! [`ensure_may`] for doing something, [`ensure_may_view`] for looking at what only those
//! with the power see. Nothing else reads a role, except where a query has to: those use
//! [`holds!`] and [`is_staff!`], which the tests here hold to the same answers.
//!
//! Acting in a channel (posting, reacting, voting, speaking) is [`crate::peace::Gate`]'s.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{Level, Power, Role, Switches, UserId, WorkspaceId};

use crate::error::AppError;
use crate::moderation::{BanLock, lock_bans};
use crate::peace::Gate;

/// SQL predicate: the person of the `memberships` row `$m` holds the `workspace_roles` row
/// `$r` of the same workspace, by their own role or because it was given to them.
macro_rules! holds_role {
    ($m:literal, $r:literal) => {
        concat!(
            "(",
            $m,
            ".role = ANY(",
            $r,
            ".held_by) OR EXISTS (SELECT 1 FROM member_roles mr ",
            "WHERE mr.role_id = ",
            $r,
            ".id AND mr.user_id = ",
            $m,
            ".user_id))"
        )
    };
}
pub(crate) use holds_role;

/// SQL: what decides the [`yapp_domain::Standing`] of the person of the `memberships` row
/// `$m`, as the columns of a [`StandingRow`]. A `LATERAL` join, called `held`: select
/// [`standing_columns!`] with it.
macro_rules! join_standing {
    ($m:literal) => {
        concat!(
            " LEFT JOIN LATERAL (SELECT \
               array_agg(turned.switch) FILTER (WHERE wr.builtin = 'everyone') AS everyone, \
               array_agg(turned.switch) FILTER (WHERE wr.builtin IS DISTINCT FROM 'everyone') \
                 AS given, \
               (SELECT u.kind = 'bot' FROM users u WHERE u.id = ",
            $m,
            ".user_id) AS bot \
             FROM workspace_roles wr CROSS JOIN LATERAL unnest(wr.switches) AS turned(switch) \
             WHERE wr.workspace_id = ",
            $m,
            ".workspace_id AND ",
            $crate::standing::holds_role!($m, "wr"),
            ") held ON true "
        )
    };
}
pub(crate) use join_standing;

/// SQL: the columns of a [`StandingRow`], from the row `$m` and [`join_standing!`].
macro_rules! standing_columns {
    ($m:literal) => {
        concat!(
            $m,
            ".role AS standing_role, held.given AS standing_given, \
             held.everyone AS standing_everyone, held.bot AS standing_bot "
        )
    };
}
pub(crate) use standing_columns;

/// SQL predicate over the `memberships` row `$m`: they have the switch stored as `$switch`
/// (a quoted literal), as [`yapp_domain::Standing::may`] has it. An app's bot has none.
macro_rules! holds {
    ($m:literal, $switch:literal) => {
        concat!(
            "(",
            $m,
            ".role IN ('owner', 'admin') OR (EXISTS (SELECT 1 FROM workspace_roles wr ",
            "WHERE wr.workspace_id = ",
            $m,
            ".workspace_id AND ",
            $switch,
            " = ANY(wr.switches) AND ",
            $crate::standing::holds_role!($m, "wr"),
            ") AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = ",
            $m,
            ".user_id AND u.kind = 'bot')))"
        )
    };
}
pub(crate) use holds;

/// SQL predicate over the `memberships` row `$m`: they're staff or above, as
/// [`yapp_domain::Standing::level`] has it.
macro_rules! is_staff {
    ($m:literal) => {
        concat!(
            "(",
            $m,
            ".role <> 'member' OR (EXISTS (SELECT 1 FROM workspace_roles wr ",
            "WHERE wr.workspace_id = ",
            $m,
            ".workspace_id AND wr.staff AND ",
            $crate::standing::holds_role!($m, "wr"),
            ") AND NOT EXISTS (SELECT 1 FROM users u WHERE u.id = ",
            $m,
            ".user_id AND u.kind = 'bot')))"
        )
    };
}
pub(crate) use is_staff;

/// What [`join_standing!`] reads about one person in one workspace. All `None` for someone
/// outside it, where the membership is an outer join.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub(crate) struct StandingRow {
    standing_role: Option<String>,
    standing_given: Option<Vec<String>>,
    standing_everyone: Option<Vec<String>>,
    standing_bot: Option<bool>,
}

impl StandingRow {
    /// Their standing: `None` outside the workspace, or with a role this build can't read.
    pub(crate) fn standing(&self) -> Option<yapp_domain::Standing> {
        let role = Role::parse(self.standing_role.as_deref()?)?;
        if self.standing_bot == Some(true) {
            return Some(yapp_domain::Standing::bot());
        }
        let on = |names: &Option<Vec<String>>| {
            Switches::from_names(names.as_deref().unwrap_or_default())
        };
        Some(yapp_domain::Standing::new(
            role,
            on(&self.standing_given),
            on(&self.standing_everyone),
        ))
    }
}

/// A member's standing in one workspace, now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Standing {
    who: yapp_domain::Standing,
    /// What holds them back in the workspace's channels, whichever it is.
    gate: Gate,
}

impl Standing {
    /// `user`'s standing in `workspace`: `NotFound` outside it, where it doesn't exist.
    pub(crate) async fn of(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<Standing, AppError> {
        let gate = Gate::in_workspace(db, user, workspace).await?;
        let gate = gate.ok_or(AppError::NotFound)?;
        Ok(Standing {
            who: gate.standing.ok_or(AppError::NotFound)?,
            gate,
        })
    }

    /// What they may do there and how high they stand, timed out or not.
    pub(crate) fn who(&self) -> &yapp_domain::Standing {
        &self.who
    }

    pub(crate) fn level(&self) -> Level {
        self.who.level()
    }

    /// `TimedOut` while they are timed out.
    pub(crate) fn may_act(&self) -> Result<(), AppError> {
        match self.gate.timed_out_until {
            Some(until) => Err(AppError::TimedOut(until)),
            None => Ok(()),
        }
    }

    /// They may do what everyone there may, now: as [`Self::may`] with what they weren't given.
    pub(crate) fn may_act_as_anyone(&self) -> Result<(), AppError> {
        self.gate.may_act()
    }

    /// They may use `power` now: `Forbidden` without it, `TimedOut` while timed out. What
    /// they may do only because everyone may is acting there like anyone: not for someone
    /// who joined just before a lockdown, or hasn't agreed to the rules.
    pub(crate) fn may(&self, power: Power) -> Result<(), AppError> {
        self.holds(power)?;
        match self.who.may_as_anyone(power) {
            true => self.gate.may_act(),
            false => self.may_act(),
        }
    }

    /// [`Self::may`] on someone standing at `target` (`None`: not a member).
    pub(crate) fn may_on(&self, power: Power, target: Option<Level>) -> Result<(), AppError> {
        if !self.who.may_on(power, target) {
            return Err(AppError::Forbidden);
        }
        self.may(power)
    }

    /// They have `power`, timed out or not.
    fn holds(&self, power: Power) -> Result<(), AppError> {
        match self.who.may(power) {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }
}

/// Where `user` stands in `workspace`, timed out or not, if they are a member.
pub(crate) async fn look_up(
    db: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<Option<yapp_domain::Standing>, AppError> {
    let row: Option<StandingRow> = sqlx::query_as(concat!(
        "SELECT ",
        standing_columns!("m"),
        "FROM memberships m",
        join_standing!("m"),
        "WHERE m.workspace_id = $1 AND m.user_id = $2"
    ))
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(db)
    .await?;
    Ok(row.and_then(|r| r.standing()))
}

/// How high `user` stands in `workspace`, if they are a member.
pub(crate) async fn level_of(
    db: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<Option<Level>, AppError> {
    Ok(look_up(db, user, workspace).await?.map(|s| s.level()))
}

/// Someone given a role, but for whoever asks.
pub(crate) struct Given {
    pub level: Level,
    /// Whoever asks gave it to them.
    pub yours: bool,
}

/// Those in `workspace` who were given the custom `role`, `asking` aside.
pub(crate) async fn others_given(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    role: Uuid,
    asking: UserId,
) -> Result<Vec<Given>, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        yours: bool,
        #[sqlx(flatten)]
        row: StandingRow,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT COALESCE(g.given_by = $3, false) AS yours, ",
        standing_columns!("m"),
        "FROM member_roles g JOIN memberships m \
         ON m.workspace_id = g.workspace_id AND m.user_id = g.user_id",
        join_standing!("m"),
        "WHERE g.workspace_id = $1 AND g.role_id = $2 AND g.user_id <> $3"
    ))
    .bind(workspace.as_uuid())
    .bind(role)
    .bind(asking.as_uuid())
    .fetch_all(db)
    .await?;
    let given = |r: Row| Given {
        level: r.row.standing().map_or(Level::Unknown, |s| s.level()),
        yours: r.yours,
    };
    Ok(rows.into_iter().map(given).collect())
}

/// Everyone in `workspace`, and their standing, timed out or not.
pub(crate) async fn everyone_in(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<HashMap<UserId, yapp_domain::Standing>, AppError> {
    those_in(db, workspace, None).await
}

/// [`everyone_in`], or only those `of` it.
pub(crate) async fn those_in(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    of: Option<&[UserId]>,
) -> Result<HashMap<UserId, yapp_domain::Standing>, AppError> {
    let rows: Vec<PersonRow> = sqlx::query_as(concat!(
        "SELECT m.user_id AS id, ",
        standing_columns!("m"),
        "FROM memberships m",
        join_standing!("m"),
        "WHERE m.workspace_id = $1 AND ($2::uuid[] IS NULL OR m.user_id = ANY($2))"
    ))
    .bind(workspace.as_uuid())
    .bind(of.map(ids))
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| Some((UserId::from_uuid(r.id), r.row.standing()?)))
        .collect())
}

/// `people` as a query takes them.
pub(crate) fn ids(people: &[UserId]) -> Vec<Uuid> {
    people.iter().map(|p| p.as_uuid()).collect()
}

/// Every member of `workspace` who has `power`, timed out or not, and their standing.
pub(crate) async fn holders(
    pool: &PgPool,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Vec<(UserId, yapp_domain::Standing)>, AppError> {
    let everyone = everyone_in(&mut *pool.acquire().await?, workspace).await?;
    Ok(everyone
        .into_iter()
        .filter(|(_, who)| who.may(power))
        .collect())
}

/// The workspaces where `user` has `power`, timed out or not, and their standing there.
pub(crate) async fn held_by(
    pool: &PgPool,
    user: UserId,
    power: Power,
) -> Result<Vec<(WorkspaceId, yapp_domain::Standing)>, AppError> {
    let rows: Vec<PersonRow> = sqlx::query_as(concat!(
        "SELECT m.workspace_id AS id, ",
        standing_columns!("m"),
        "FROM memberships m",
        join_standing!("m"),
        "WHERE m.user_id = $1"
    ))
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| Some((WorkspaceId::from_uuid(r.id), r.row.standing()?)))
        .filter(|(_, who)| who.may(power))
        .collect())
}

/// A standing, and whose or where it is.
#[derive(sqlx::FromRow)]
struct PersonRow {
    id: Uuid,
    #[sqlx(flatten)]
    row: StandingRow,
}

/// `actor` may use `power` in `workspace` now, and their standing there: `NotFound` to
/// outsiders, `Forbidden` to members without it, `TimedOut` while they're timed out.
pub(crate) async fn ensure_may(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Standing, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.may(power)?;
    Ok(standing)
}

/// [`ensure_may`], and the only one changing something in `workspace` until `tx` ends: what
/// they may do is read once it's their turn, so what was taken from them meanwhile is gone.
/// The workspace is locked before anything in it, everywhere, or two would wait for each
/// other.
pub(crate) async fn take_turn(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Standing, AppError> {
    // First without waiting: only those who may change something hold others up.
    ensure_may(&mut *tx, actor, workspace, power).await?;
    lock_bans(&mut *tx, workspace, BanLock::Change).await?;
    ensure_may(tx, actor, workspace, power).await
}

/// Whether `actor`, who stands at `standing` in `workspace`, may undo what `maker` made
/// there: their own, or that of someone below them (or of nobody there any more).
pub(crate) async fn may_undo(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    (actor, standing): (UserId, &Standing),
    maker: Option<UserId>,
) -> Result<bool, AppError> {
    if maker == Some(actor) {
        return Ok(true);
    }
    let level = match maker {
        Some(maker) => level_of(db, maker, workspace).await?,
        None => None,
    };
    Ok(standing.level().outranks(level))
}

/// `actor` may remove an emoji or a sticker `maker` added to `workspace`: as [`may_undo`]
/// has it, since adding them may be everyone's; whoever manages the workspace, any.
pub(crate) async fn ensure_may_tidy(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    (actor, standing): (UserId, &Standing),
    maker: Option<UserId>,
) -> Result<(), AppError> {
    let any = standing.may(Power::ManageSettings).is_ok();
    match any || may_undo(db, workspace, (actor, standing), maker).await? {
        true => Ok(()),
        false => Err(AppError::Forbidden),
    }
}

/// `actor` may see what `power` manages in `workspace`, which a time-out leaves them:
/// for reads only. Anything that changes something asks [`ensure_may`].
pub(crate) async fn ensure_may_view(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Standing, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.holds(power)?;
    Ok(standing)
}

#[cfg(test)]
mod tests {
    use time::{Duration, OffsetDateTime};
    use yapp_domain::Switch;

    use super::*;

    fn standing(who: yapp_domain::Standing, timed_out: bool) -> Standing {
        Standing {
            who,
            gate: Gate {
                standing: Some(who),
                timed_out_until: timed_out.then_some(OffsetDateTime::UNIX_EPOCH),
                ..Gate::default()
            },
        }
    }

    fn built_in(role: Role, timed_out: bool) -> Standing {
        standing(yapp_domain::Standing::built_in(role), timed_out)
    }

    #[test]
    fn a_time_out_leaves_the_role_but_nothing_to_do_with_it() {
        let power = Power::RemoveMember;
        for role in [Role::Moderator, Role::Admin] {
            let (free, held) = (built_in(role, false), built_in(role, true));
            assert!(free.may(power).is_ok() && free.may_on(power, Some(Level::Member)).is_ok());
            assert!(matches!(held.may(power), Err(AppError::TimedOut(_))));
            assert!(matches!(
                held.may_on(power, Some(Level::Member)),
                Err(AppError::TimedOut(_))
            ));
            assert!(held.holds(power).is_ok(), "they still see what it manages");
        }
    }

    #[test]
    fn without_the_power_the_time_out_isnt_the_reason() {
        for timed_out in [false, true] {
            let member = built_in(Role::Member, timed_out);
            assert!(matches!(
                member.may(Power::ManageChannels),
                Err(AppError::Forbidden)
            ));
            let moderator = built_in(Role::Moderator, timed_out);
            assert!(matches!(
                moderator.may_on(Power::BanMember, Some(Level::Admin)),
                Err(AppError::Forbidden)
            ));
        }
    }

    #[test]
    fn what_everyone_may_do_isnt_for_someone_who_came_just_before_a_lockdown() {
        let invite = Switches::of(&[Switch::InvitePeople]);
        let at = OffsetDateTime::UNIX_EPOCH + Duration::days(1);
        let newcomer = |given| {
            let who = yapp_domain::Standing::new(Role::Member, given, invite);
            Standing {
                gate: Gate {
                    lockdown_since: Some(at),
                    joined_at: Some(at - Duration::minutes(5)),
                    ..standing(who, false).gate
                },
                who,
            }
        };
        let as_anyone = newcomer(Switches::NONE).may(Power::ManageInvites);
        assert!(matches!(as_anyone, Err(AppError::Forbidden)));
        assert!(
            newcomer(invite).may(Power::ManageInvites).is_ok(),
            "given it"
        );
    }

    /// A row of random numbers that's the same every run (xorshift).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        /// Some of the switches a role can have, and now and then a newer server's.
        fn switches(&mut self, everyday: bool) -> Vec<&'static str> {
            let mut on: Vec<_> = (Switch::ALL.into_iter())
                .filter(|s| !(everyday && s.makes_staff()) && self.below(6) == 0)
                .map(Switch::as_str)
                .collect();
            if !everyday && self.below(6) == 0 {
                on.push("fly");
            }
            on
        }
    }

    /// Whom the queries' own predicates pick, by switch, and as staff.
    async fn by_sql(pool: &PgPool, workspace: WorkspaceId) -> Vec<(&'static str, Vec<Uuid>)> {
        macro_rules! pick {
            ($($switch:literal),*) => {
                [
                    $(($switch, concat!(
                        "SELECT m.user_id FROM memberships m WHERE m.workspace_id = $1 AND ",
                        holds!("m", $switch), " ORDER BY m.user_id"
                    )),)*
                    ("staff", concat!(
                        "SELECT m.user_id FROM memberships m WHERE m.workspace_id = $1 AND ",
                        is_staff!("m"), " ORDER BY m.user_id"
                    )),
                ]
            };
        }
        let queries = pick!(
            "'invite_people'",
            "'move_people'",
            "'handle_reports'",
            "'manage_apps'",
            "'manage_roles'"
        );
        let mut picked = Vec::new();
        for (what, query) in queries {
            let ids = sqlx::query_scalar(query).bind(workspace.as_uuid());
            picked.push((what, ids.fetch_all(pool).await.unwrap()));
        }
        picked
    }

    /// Whatever roles people have, bots and switches from a newer server among them, a
    /// query that has to decide by itself decides as the domain does.
    #[sqlx::test(migrations = "./migrations")]
    async fn sql_and_the_domain_give_the_same_answer(pool: PgPool) {
        use crate::testing::{add_member, insert_user, insert_workspace};
        let mut people = Vec::new();
        for n in 0..12 {
            people.push(insert_user(&pool, &format!("p{n}"), "x").await);
        }
        sqlx::query("UPDATE users SET kind = 'bot' WHERE id = ANY($1)")
            .bind(people[..2].iter().map(|p| p.as_uuid()).collect::<Vec<_>>())
            .execute(&pool)
            .await
            .unwrap();
        let mut dice = Dice(0x5eed);
        for round in 0..25 {
            let ws = insert_workspace(&pool, "W").await;
            for (i, person) in people.iter().enumerate() {
                let role = match i {
                    0 | 1 => "member",
                    2 => "owner",
                    _ => ["admin", "moderator", "member", "member"][dice.below(4)],
                };
                add_member(&pool, ws, *person, role).await;
            }
            for builtin in ["everyone", "moderator"] {
                if dice.below(2) == 0 {
                    sqlx::query(
                        "UPDATE workspace_roles SET switches = $3 \
                         WHERE workspace_id = $1 AND builtin = $2",
                    )
                    .bind(ws.as_uuid())
                    .bind(builtin)
                    .bind(dice.switches(builtin == "everyone"))
                    .execute(&pool)
                    .await
                    .unwrap();
                }
            }
            for n in 0..dice.below(5) {
                let on = dice.switches(false);
                let role = Uuid::now_v7();
                sqlx::query(
                    "INSERT INTO workspace_roles (id, workspace_id, name, switches, staff) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(role)
                .bind(ws.as_uuid())
                .bind(format!("Role {n}"))
                .bind(&on)
                .bind(Switches::from_names(&on).make_staff())
                .execute(&pool)
                .await
                .unwrap();
                for person in &people {
                    if dice.below(3) == 0 {
                        sqlx::query(
                            "INSERT INTO member_roles (workspace_id, user_id, role_id) \
                             VALUES ($1, $2, $3)",
                        )
                        .bind(ws.as_uuid())
                        .bind(person.as_uuid())
                        .bind(role)
                        .execute(&pool)
                        .await
                        .unwrap();
                    }
                }
            }
            let everyone = everyone_in(&mut pool.acquire().await.unwrap(), ws)
                .await
                .unwrap();
            assert_eq!(everyone.len(), people.len());
            for (what, picked) in by_sql(&pool, ws).await {
                let switch = Switch::parse(what.trim_matches('\''));
                let mut expected: Vec<Uuid> = (everyone.iter())
                    .filter(|(_, who)| match switch {
                        Some(switch) => who.switches().has(switch),
                        None => who.level().is_at_least(Level::Staff),
                    })
                    .map(|(id, _)| id.as_uuid())
                    .collect();
                expected.sort();
                assert_eq!(picked, expected, "round {round}: {what}");
            }
            for person in &people {
                let one = look_up(&mut pool.acquire().await.unwrap(), *person, ws).await;
                assert_eq!(one.unwrap(), everyone.get(person).copied());
            }
            for bot in &people[..2] {
                assert_eq!(everyone[bot], yapp_domain::Standing::bot());
            }
        }
    }
}
