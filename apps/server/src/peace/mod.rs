//! Keeping the peace (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md): slow mode,
//! time-outs and a raid lockdown, all enforced here, never by the apps.
//!
//! [`Gate`] is the one place for "may this person act in this channel now": read access
//! is checked first by the caller ([`crate::authz`]); the gate adds a time-out, a
//! lockdown's read-only hour, rules not yet agreed to (beta slice 6,
//! [`crate::welcome`]), and slow mode. Posting, thread replies, reactions, votes,
//! app commands and buttons, voice speaking and new conversations all ask it.

mod http;
mod lockdown;
mod timeouts;

pub use http::{lift_lockdown, lift_timeout, set_slow_mode, start_lockdown, time_out, timeouts};
pub use lockdown::{Suggested, current as lockdown_of, suggest_after_join};
pub use timeouts::{may_start_direct, timed_out_until};

use sqlx::PgConnection;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, Power, Standing, UserId, WorkspaceId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::peace::LOCKDOWN_SLOW_MODE_S;

use crate::error::AppError;
use crate::standing::{StandingRow, join_standing, standing_columns};

/// How long before a lockdown someone must have joined to keep posting during it.
const LOCKDOWN_READ_ONLY_HOUR: time::Duration = time::Duration::HOUR;

/// SQL: what a [`Gate`] reads of a workspace and the `memberships` row `m`, with
/// [`join_gate!`].
macro_rules! gate_columns {
    () => {
        concat!(
            "t.until, l.started_at, m.created_at, \
             CASE WHEN w.rules <> '' THEN w.rules_version ELSE 0 END AS rules_version, \
             coalesce(m.rules_accepted_version, 0) AS rules_accepted, ",
            standing_columns!("m")
        )
    };
}

/// SQL: the joins [`gate_columns!`] needs, for the person `$user` in `$workspace`.
macro_rules! join_gate {
    ($workspace:literal, $user:literal) => {
        concat!(
            " LEFT JOIN workspaces w ON w.id = ",
            $workspace,
            " LEFT JOIN member_timeouts t ON t.workspace_id = ",
            $workspace,
            " AND t.user_id = ",
            $user,
            " AND t.until > now() \
              LEFT JOIN workspace_lockdowns l ON l.workspace_id = ",
            $workspace,
            join_standing!("m")
        )
    };
}

/// What decides whether someone may act in a workspace channel now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gate {
    /// Where they stand there; `None` outside a workspace (a conversation) or for
    /// outsiders.
    pub standing: Option<Standing>,
    /// An app's bot: apps aren't timed out, slowed or locked down (uninstall them),
    /// except in voice rooms ([`Gate::locked_down`]).
    pub bot: bool,
    pub timed_out_until: Option<OffsetDateTime>,
    pub lockdown_since: Option<OffsetDateTime>,
    pub joined_at: Option<OffsetDateTime>,
    /// The channel's own slow mode, in seconds.
    pub slow_mode_s: u32,
    /// The workspace's rules' version: 0 while it has no rules (beta slice 6).
    pub rules_version: u32,
    /// The version they agreed to; 0 is none.
    pub rules_accepted: u32,
}

impl Gate {
    /// The gate for `user` in `channel`: an open one for a conversation, which has no
    /// workspace, and for a channel that doesn't exist (the caller checked access).
    pub async fn of(
        conn: &mut PgConnection,
        user: UserId,
        channel: ChannelId,
    ) -> Result<Gate, AppError> {
        let gates = Gate::of_each(conn, &[(user, channel)]).await?;
        Ok(gates.into_iter().next().unwrap_or_default())
    }

    /// [`Self::of`] for each of `who`, in their order, in one query.
    pub async fn of_each(
        conn: &mut PgConnection,
        who: &[(UserId, ChannelId)],
    ) -> Result<Vec<Gate>, AppError> {
        let (users, channels): (Vec<_>, Vec<_>) =
            (who.iter().map(|(u, c)| (u.as_uuid(), c.as_uuid()))).unzip();
        let rows: Vec<GateRow> = sqlx::query_as(concat!(
            "SELECT coalesce(c.id IS NOT NULL AND u.kind = 'bot', false) AS bot, \
             coalesce(c.slow_mode_s, 0) AS slow_mode_s, ",
            gate_columns!(),
            "FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS s(user_id, channel_id, n) \
             LEFT JOIN users u ON u.id = s.user_id \
             LEFT JOIN channels c ON c.id = s.channel_id AND c.workspace_id IS NOT NULL \
             LEFT JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = s.user_id",
            join_gate!("c.workspace_id", "s.user_id"),
            "ORDER BY s.n"
        ))
        .bind(users)
        .bind(channels)
        .fetch_all(conn)
        .await?;
        Ok(rows.into_iter().map(Gate::from).collect())
    }

    /// The gate for `user` in any channel of `workspace`, slow mode aside: `None` outside
    /// it.
    pub(crate) async fn in_workspace(
        conn: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<Option<Gate>, AppError> {
        let row: Option<GateRow> = sqlx::query_as(concat!(
            "SELECT u.kind = 'bot' AS bot, 0 AS slow_mode_s, ",
            gate_columns!(),
            "FROM memberships m JOIN users u ON u.id = m.user_id",
            join_gate!("m.workspace_id", "m.user_id"),
            "WHERE m.workspace_id = $1 AND m.user_id = $2"
        ))
        .bind(workspace.as_uuid())
        .bind(user.as_uuid())
        .fetch_optional(conn)
        .await?;
        Ok(row.map(Gate::from))
    }

    /// Whether they may act at all: `TimedOut` while timed out; `Forbidden` for someone
    /// who joined in the hour before a lockdown, until it's lifted; `RulesNotAccepted`
    /// while the workspace has rules they haven't agreed to, unless they write them.
    pub fn may_act(&self) -> Result<(), AppError> {
        if self.bot {
            return Ok(());
        }
        if let Some(until) = self.timed_out_until {
            return Err(AppError::TimedOut(until));
        }
        if self.locked_down() {
            return Err(AppError::Forbidden);
        }
        if self.rules_pending() {
            return Err(AppError::RulesNotAccepted);
        }
        Ok(())
    }

    /// They joined in the hour before a lockdown, or since, and can't lift it. True of a bot too:
    /// [`Self::may_act`] lets it write all the same, but it isn't heard in a voice room
    /// ([`crate::apps::speaking`]).
    pub fn locked_down(&self) -> bool {
        let since = self
            .lockdown_since
            .map(|since| since - LOCKDOWN_READ_ONLY_HOUR);
        let joined = self.joined_at.zip(since);
        joined.is_some_and(|(joined, since)| joined > since) && !self.has(Power::Lockdown)
    }

    /// They have `power` in the channel's workspace.
    fn has(&self, power: Power) -> bool {
        self.standing.is_some_and(|s| s.may(power))
    }

    /// The workspace has rules they must still agree to: everyone but bots and those who
    /// write the rules (owners and admins).
    pub fn rules_pending(&self) -> bool {
        !self.bot && self.rules_accepted < self.rules_version && !self.has(Power::ManageSettings)
    }

    /// Seconds they must leave between posts here: the channel's slow mode, at least
    /// [`LOCKDOWN_SLOW_MODE_S`] during a lockdown; 0 for those who may set slow mode,
    /// and for bots.
    pub fn slow_mode(&self) -> u32 {
        if self.bot || self.has(Power::SetSlowMode) {
            return 0;
        }
        match self.lockdown_since {
            Some(_) => self.slow_mode_s.max(LOCKDOWN_SLOW_MODE_S),
            None => self.slow_mode_s,
        }
    }
}

#[derive(sqlx::FromRow)]
struct GateRow {
    #[sqlx(flatten)]
    standing: StandingRow,
    bot: bool,
    until: Option<OffsetDateTime>,
    started_at: Option<OffsetDateTime>,
    created_at: Option<OffsetDateTime>,
    slow_mode_s: i32,
    rules_version: i32,
    rules_accepted: i32,
}

impl From<GateRow> for Gate {
    fn from(row: GateRow) -> Gate {
        Gate {
            standing: row.standing.standing(),
            bot: row.bot,
            timed_out_until: row.until,
            lockdown_since: row.started_at,
            joined_at: row.created_at,
            slow_mode_s: u32::try_from(row.slow_mode_s).unwrap_or(0),
            rules_version: u32::try_from(row.rules_version).unwrap_or(0),
            rules_accepted: u32::try_from(row.rules_accepted).unwrap_or(0),
        }
    }
}

/// [`Gate::may_act`] for `user` in `channel`, for actions other than posting.
pub async fn ensure_may_act(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    Gate::of(conn, user, channel).await?.may_act()
}

/// Everything a post needs from the gate, in the posting transaction `tx` (which holds
/// the channel's row lock, so one person's posts are taken in turn): may they act, and
/// is it their turn under slow mode. Takes the turn; the transaction rolling back gives
/// it back.
pub async fn before_post(
    tx: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    let gate = Gate::of(&mut *tx, user, channel).await?;
    gate.may_act()?;
    let slow = gate.slow_mode();
    if slow == 0 {
        return Ok(());
    }
    let wait: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM posted_at + make_interval(secs => $3) - now())::float8 \
         FROM slow_mode_posts WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .bind(f64::from(slow))
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(wait) = wait.filter(|w| *w > 0.0) {
        return Err(AppError::RateLimited {
            // Whole seconds, rounded up, so a retry then is in time.
            retry_after_s: wait.ceil() as u64,
            limit: Some(RateLimitKind::SlowMode),
        });
    }
    sqlx::query(
        "INSERT INTO slow_mode_posts (channel_id, user_id, posted_at) VALUES ($1, $2, now()) \
         ON CONFLICT (channel_id, user_id) DO UPDATE SET posted_at = now()",
    )
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// How often old slow-mode turns and ended time-outs are swept.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Forget slow-mode turns older than the longest slow mode, and time-outs that ended.
pub async fn sweep(pool: &sqlx::PgPool) -> Result<u64, AppError> {
    let turns = sqlx::query(
        "DELETE FROM slow_mode_posts WHERE posted_at < now() - make_interval(secs => $1)",
    )
    .bind(f64::from(yapp_protocol::peace::SLOW_MODE_MAX_S))
    .execute(pool)
    .await?
    .rows_affected();
    let mut forgotten = turns;
    for ended in [
        "DELETE FROM member_timeouts WHERE until <= now()",
        "DELETE FROM voice_mutes WHERE until <= now()",
    ] {
        forgotten += sqlx::query(ended).execute(pool).await?.rows_affected();
    }
    Ok(forgotten)
}

/// Sweep now and then, until shutdown.
pub fn spawn_sweeper(state: crate::app::AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = sweep(&state.pool).await {
                tracing::warn!(error = %e, "sweeping slow mode and time-outs failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use yapp_domain::Role;

    use super::*;

    fn some(role: Role) -> Option<Standing> {
        Some(Standing::built_in(role))
    }

    fn at(minutes: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(minutes)
    }

    #[test]
    fn a_time_out_stops_everyone_but_bots() {
        let gate = Gate {
            standing: some(Role::Admin),
            timed_out_until: Some(at(10)),
            ..Gate::default()
        };
        assert!(matches!(gate.may_act(), Err(AppError::TimedOut(_))));
        let bot = Gate { bot: true, ..gate };
        assert!(bot.may_act().is_ok());
    }

    #[test]
    fn a_lockdown_makes_only_the_last_hours_joiners_read_only() {
        let locked = |joined, role| Gate {
            standing: some(role),
            lockdown_since: Some(at(120)),
            joined_at: Some(at(joined)),
            ..Gate::default()
        };
        assert!(matches!(
            locked(61, Role::Member).may_act(),
            Err(AppError::Forbidden)
        ));
        assert!(
            locked(59, Role::Member).may_act().is_ok(),
            "before the hour"
        );
        assert!(
            locked(130, Role::Moderator).may_act().is_ok(),
            "a new moderator keeps working"
        );
        let bot = Gate {
            bot: true,
            ..locked(61, Role::Member)
        };
        assert!(bot.may_act().is_ok() && bot.locked_down(), "it isn't heard");
    }

    #[test]
    fn rules_wait_for_everyone_but_those_who_write_them_and_bots() {
        let gate = |role, accepted| Gate {
            standing: some(role),
            rules_version: 2,
            rules_accepted: accepted,
            ..Gate::default()
        };
        for role in [Role::Member, Role::Moderator] {
            assert!(matches!(
                gate(role, 1).may_act(),
                Err(AppError::RulesNotAccepted)
            ));
            assert!(gate(role, 2).may_act().is_ok());
        }
        for role in [Role::Owner, Role::Admin] {
            assert!(gate(role, 0).may_act().is_ok(), "{role:?}");
        }
        let bot = Gate {
            bot: true,
            ..gate(Role::Member, 0)
        };
        assert!(bot.may_act().is_ok());
        let no_rules = Gate {
            rules_version: 0,
            ..gate(Role::Member, 0)
        };
        assert!(no_rules.may_act().is_ok());
    }

    #[test]
    fn a_time_out_is_said_before_the_rules() {
        let gate = Gate {
            standing: some(Role::Member),
            timed_out_until: Some(at(10)),
            rules_version: 1,
            ..Gate::default()
        };
        assert!(matches!(gate.may_act(), Err(AppError::TimedOut(_))));
    }

    #[test]
    fn slow_mode_is_at_least_30_s_in_a_lockdown_and_spares_moderators() {
        let gate = |slow, role, locked: bool| Gate {
            standing: some(role),
            slow_mode_s: slow,
            lockdown_since: locked.then(|| at(0)),
            ..Gate::default()
        };
        assert_eq!(gate(0, Role::Member, false).slow_mode(), 0);
        assert_eq!(gate(10, Role::Member, false).slow_mode(), 10);
        assert_eq!(gate(10, Role::Member, true).slow_mode(), 30);
        assert_eq!(gate(600, Role::Member, true).slow_mode(), 600);
        assert_eq!(gate(600, Role::Moderator, true).slow_mode(), 0);
        assert_eq!(gate(600, Role::Owner, false).slow_mode(), 0);
    }
}
