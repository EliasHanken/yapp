//! Bots that play sound in a workspace's voice rooms (`bots.voice.v1`,
//! docs/plans/2026-12-30-bots-that-speak.md, T189). A bot plays in a room while all of this
//! holds ([`Look`]), asked as it comes in, whenever something about it changed, and every so
//! often:
//!
//! - its approved scopes have `voice:speak`, and its app runs with the token it came with;
//! - someone who manages apps allowed it in this room ([`rooms`]);
//! - it may join and speak there itself, by the rules people have ([`authz::media_rights`]), and
//!   isn't as new as those a lockdown holds back ([`kept_from`]).
//!
//! It can't hear the room. Its pass says so ([`MediaBackend::admit_speaker`]), it never goes the
//! way of people's passes and rights, and the media server's rooms are checked for it
//! ([`crate::media::reconcile`]). Where it is, the hub knows ([`crate::hub`]): it has a place, and
//! no seat.
//!
//! [`MediaBackend::admit_speaker`]: crate::media::MediaBackend::admit_speaker

pub mod http;
mod line;
pub mod rooms;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, ChannelUse, ProgramName, UserId};
use yapp_protocol::bot_voice::{
    BotVoiceRoomDto, BotVoiceRooms, CantPlay, HereResponse, MAX_HERE, PlaceEnded, PlaceRequest,
    PlaceResponse, SpeakPass,
};

use crate::app::AppState;
use crate::apps::api::{count, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::apps::live::installation_live;
use crate::authz;
use crate::error::AppError;
use crate::hub::{NoPlace, Speaker};
use crate::media::{Credential, GRANT_TTL, Occupant, SpeakerPass};
use crate::peace::Gate;
use crate::word_filter;

pub(super) use line::Line;

/// How long a bot stays in a room where nobody is, by default.
pub const ALONE_FOR: Duration = Duration::from_secs(60);
/// How often rooms are looked at for bots left alone.
const LOOK_EVERY: Duration = Duration::from_secs(1);

const NO_MEDIA: AppError = AppError::Unavailable("this server has no voice service");
const NO_ANSWER: AppError = AppError::Unavailable("the voice service isn't answering");

impl From<NoPlace> for AppError {
    fn from(refused: NoPlace) -> Self {
        match refused {
            NoPlace::SentOut => AppError::Forbidden,
            NoPlace::NobodyThere => AppError::RoomEmpty,
            NoPlace::RoomFull => AppError::BotsFull,
            NoPlace::TooManyRooms => AppError::TooManyRooms,
        }
    }
}

/// What holds for a bot in a room now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    /// Its app runs with this token, and has the scope.
    runs: bool,
    /// It's a voice room of its workspace that it can read.
    sees: bool,
    /// Someone allowed it there.
    allowed: bool,
    /// What keeps it from joining and speaking there.
    kept: Option<CantPlay>,
    /// Everybody in the workspace sees the room, whatever the bot may.
    everyone: bool,
}

impl Look {
    fn plays(self) -> bool {
        self.runs && self.sees && self.allowed && self.kept.is_none()
    }

    fn ensure(self) -> Result<(), AppError> {
        match self {
            Look { sees: false, .. } => Err(AppError::NotFound),
            look if look.plays() => Ok(()),
            _ => Err(AppError::Forbidden),
        }
    }
}

/// What keeps a bot from joining a room and speaking there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kept {
    /// The first of all there is.
    why: Option<CantPlay>,
    /// It isn't in the room, which is private, whatever else there is.
    private: bool,
    /// A lockdown holds it back, whatever else there is.
    lockdown: bool,
}

impl Kept {
    /// What someone is told who may not see who is kept out or banned. Its roles and a ban are both
    /// left unsaid: with only one of them, that would say which.
    fn without_bans(self) -> Option<CantPlay> {
        match self {
            Kept { private: true, .. } => Some(CantPlay::Private),
            Kept { lockdown: true, .. } => Some(CantPlay::Lockdown),
            _ => None,
        }
    }
}

#[derive(FromRow)]
struct LookRow {
    runs: bool,
    room: bool,
    allowed: bool,
    everyone: bool,
}

/// [`Look`] at each of `speakers`, in their order.
async fn look_at_each(
    conn: &mut PgConnection,
    speakers: &[Speaker],
) -> Result<Vec<Look>, AppError> {
    // An agent never plays, whatever its app says.
    const SQL: &str = concat!(
        "SELECT coalesce(",
        installation_live!(),
        " AND NOT a.agent AND $5 = ANY(v.scopes) \
           AND EXISTS (SELECT 1 FROM bot_tokens t \
             WHERE t.installation_id = i.id AND t.token_hash = s.token), false) AS runs, \
         coalesce(c.medium = 'voice' AND c.workspace_id = i.workspace_id \
           AND i.bot_id = s.bot, false) AS room, \
         EXISTS (SELECT 1 FROM bot_voice_rooms r \
           WHERE r.installation_id = s.installation AND r.channel_id = s.room) AS allowed, \
         coalesce(",
        authz::open_to_all_predicate!(),
        ", false) AS everyone \
         FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::bytea[]) WITH ORDINALITY \
           AS s (installation, bot, room, token, n) \
         LEFT JOIN app_installations i ON i.id = s.installation \
         LEFT JOIN apps a ON a.id = i.app_id LEFT JOIN app_versions v ON v.id = i.version_id \
         LEFT JOIN channels c ON c.id = s.room ORDER BY s.n"
    );
    let ids = |of: fn(&Speaker) -> Uuid| speakers.iter().map(of).collect::<Vec<_>>();
    let tokens: Vec<&[u8]> = speakers.iter().map(|s| s.token.as_bytes()).collect();
    let rows: Vec<LookRow> = sqlx::query_as(SQL)
        .bind(ids(|s| s.installation.as_uuid()))
        .bind(ids(|s| s.bot.as_uuid()))
        .bind(ids(|s| s.room.as_uuid()))
        .bind(tokens)
        .bind(Scope::VoiceSpeak.as_str())
        .fetch_all(&mut *conn)
        .await?;
    let who: Vec<_> = speakers.iter().map(|s| (s.bot, s.room)).collect();
    let kept = kept_from(conn, &who).await?;
    let each = rows.into_iter().zip(kept);
    Ok(each
        .map(|(row, kept)| Look {
            runs: row.runs,
            sees: row.room && !matches!(kept.why, Some(CantPlay::Private | CantPlay::KeptOut)),
            allowed: row.allowed,
            kept: kept.why,
            everyone: row.everyone,
        })
        .collect())
}

/// What keeps each of these bots from joining that room and speaking there, in their order.
async fn kept_from(
    conn: &mut PgConnection,
    who: &[(UserId, ChannelId)],
) -> Result<Vec<Kept>, AppError> {
    const KEPT_OUT: &str = concat!(
        "SELECT coalesce(",
        authz::belongs_predicate!("s.bot"),
        ", false), ",
        authz::kept_out_predicate!("s.bot"),
        // By its token they'd still learn who is there, and say something.
        " OR EXISTS (SELECT 1 FROM bot_keepers k JOIN workspace_bans b ON b.user_id = k.user_id \
           WHERE k.bot_id = s.bot AND b.workspace_id = c.workspace_id) \
         FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS s (bot, room, n) \
         LEFT JOIN channels c ON c.id = s.room ORDER BY s.n"
    );
    let ids = who
        .iter()
        .map(|(bot, room)| (bot.as_uuid(), room.as_uuid()));
    let (bots, rooms): (Vec<_>, Vec<_>) = ids.unzip();
    let kept_out: Vec<(bool, bool)> = sqlx::query_as(KEPT_OUT)
        .bind(bots)
        .bind(rooms)
        .fetch_all(&mut *conn)
        .await?;
    let uses = authz::uses_of_each(&mut *conn, who).await?;
    let gates = Gate::of_each(&mut *conn, who).await?;
    let rights = authz::media_rights_of_each(conn, who).await?;
    let each = kept_out.into_iter().zip(uses).zip(gates).zip(rights);
    Ok(each
        .map(|((((belongs, kept_out), uses), gate), rights)| Kept {
            why: match uses {
                _ if kept_out => Some(CantPlay::KeptOut),
                None => Some(CantPlay::Private),
                Some(uses) if !(uses.has(ChannelUse::Join) && uses.has(ChannelUse::Speak)) => {
                    Some(CantPlay::Role)
                }
                _ if gate.locked_down() => Some(CantPlay::Lockdown),
                // Muted or blocked, which a bot can't be: what people's calls go by has the last
                // word.
                _ if !(rights.join && rights.speak) => Some(CantPlay::KeptOut),
                _ => None,
            },
            private: !belongs,
            lockdown: gate.locked_down(),
        })
        .collect())
}

async fn look_at(state: &AppState, speaker: &Speaker) -> Result<Look, AppError> {
    let mut conn = state.pool.acquire().await?;
    let looks = look_at_each(&mut conn, std::slice::from_ref(speaker)).await?;
    looks.into_iter().next().ok_or(AppError::NotFound)
}

fn speaker(bot: &BotPrincipal, room: ChannelId) -> Speaker {
    Speaker {
        bot: bot.user.id,
        installation: bot.installation,
        token: bot.token.clone(),
        room,
    }
}

/// `bot` comes into `room` to play, or says what it plays now. It gets a pass as
/// it comes in, and whenever it `wants_pass`.
async fn come_in(
    state: &AppState,
    bot: &BotPrincipal,
    room: ChannelId,
    req: PlaceRequest,
    wants_pass: bool,
) -> Result<PlaceResponse, AppError> {
    require(bot, Scope::VoiceSpeak)?;
    let media = state.media.as_ref().ok_or(NO_MEDIA)?;
    let playing = req.playing.as_deref().map(ProgramName::parse).transpose();
    let playing = playing.map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let me = speaker(bot, room);
    look_at(state, &me).await?.ensure()?;
    let playing = match playing {
        Some(name) => {
            let mut conn = state.pool.acquire().await?;
            let stopped = word_filter::stops(&mut conn, room, name.as_str()).await?;
            (!stopped).then_some(name)
        }
        None => None,
    };
    let placed = state.hub.take_place(&me, playing)?;
    // What was read before may have changed until it had a place to lose.
    if let Err(refused) = look_at(state, &me).await.and_then(Look::ensure) {
        (state.hub).end_places(|who| (*who == me).then_some(PlaceEnded::NotAllowed));
        return Err(refused);
    }
    let who = Occupant::of(me.bot, room);
    // Whoever came in for an earlier place, or could still, is out before this one begins.
    if placed.new
        && let Err(e) = media.evict(&who).await
    {
        tracing::warn!(error = %e, %room, bot = %me.bot, "making room for a bot failed");
        state.hub.leave_place(me.bot, room);
        return Err(NO_ANSWER);
    }
    let pass = match placed.new || wants_pass {
        true => {
            let not_before = media.passes_from(&who).await;
            // Sent out meanwhile: what ended its place voids no pass made after it.
            if !state.hub.await_speaker(&me) {
                return Err(AppError::Forbidden);
            }
            let Credential { url, token } = media.admit_speaker(&SpeakerPass {
                bot: me.bot,
                room,
                not_before,
                expires_at: not_before + GRANT_TTL,
            });
            Some(SpeakPass { url, token })
        }
        false => None,
    };
    let since = placed.since;
    Ok(PlaceResponse { since, pass })
}

/// `bot` leaves `room`. Not counted: a bot that asked for too much can still go.
fn leave(state: &AppState, bot: &BotPrincipal, room: ChannelId) -> Result<(), AppError> {
    require(bot, Scope::VoiceSpeak)?;
    state.hub.leave_place(bot.user.id, room);
    Ok(())
}

/// Which of `people` are in `room` now, for a bot that may play there: so it can take a command
/// only from those who are. Only of who has to do with it ([`who_used`], or listens to it there):
/// of the others it isn't told, so that it can't find out by trying who sits in a room.
async fn here(
    state: &AppState,
    bot: &BotPrincipal,
    room: ChannelId,
    people: &[UserId],
) -> Result<HereResponse, AppError> {
    count(state, bot, Use::Here)?;
    require(bot, Scope::VoiceSpeak)?;
    if people.len() > MAX_HERE {
        return Err(AppError::InvalidRequest(format!(
            "at most {MAX_HERE} people"
        )));
    }
    look_at(state, &speaker(bot, room)).await?.ensure()?;
    let used = who_used(state, bot, people).await?;
    let here = state.hub.who_is_in(room, bot.user.id, people);
    let here = here.into_iter();
    let ids = here.filter(|(user, listens)| *listens || used.contains(user));
    Ok(HereResponse {
        ids: ids.map(|(user, _)| user).collect(),
    })
}

/// Those of `people` who used `bot`, by a command or a button, in the last minute, or still wait
/// for its answer.
async fn who_used(
    state: &AppState,
    bot: &BotPrincipal,
    people: &[UserId],
) -> Result<HashSet<UserId>, AppError> {
    let people: Vec<Uuid> = people.iter().map(|user| user.as_uuid()).collect();
    let used: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM app_interactions WHERE installation_id = $1 \
         AND user_id = ANY($2) AND expires_at > now() - interval '1 minute'",
    )
    .bind(bot.installation.as_uuid())
    .bind(people)
    .fetch_all(&state.pool)
    .await?;
    Ok(used.into_iter().map(UserId::from_uuid).collect())
}

/// The rooms `bot` was allowed in and can see.
async fn of_bot(state: &AppState, bot: &BotPrincipal) -> Result<BotVoiceRooms, AppError> {
    count(state, bot, Use::Read)?;
    require(bot, Scope::VoiceSpeak)?;
    let mut conn = state.pool.acquire().await?;
    let looks = rooms_of(&mut conn, bot).await?;
    let seen: HashMap<ChannelId, bool> = (looks.into_iter())
        .filter(|(_, look)| look.sees)
        .map(|(room, look)| (room, look.everyone))
        .collect();
    let ids: Vec<Uuid> = seen.keys().map(|room| room.as_uuid()).collect();
    let named: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM channels WHERE id = ANY($1) ORDER BY name, id")
            .bind(ids)
            .fetch_all(&mut *conn)
            .await?;
    let named = named
        .into_iter()
        .map(|(id, name)| (ChannelId::from_uuid(id), name));
    let (rooms, names): (Vec<_>, Vec<_>) = named.unzip();
    let now = state.hub.heard_in(bot.user.id, &rooms);
    let rooms = rooms.into_iter().zip(names).zip(now);
    let rooms = rooms.map(|((channel_id, name), (anyone, _))| BotVoiceRoomDto {
        channel_id,
        name,
        anyone,
        everyone: seen.get(&channel_id) == Some(&true),
    });
    Ok(BotVoiceRooms {
        rooms: rooms.collect(),
    })
}

/// Each room `bot` was allowed in, and what holds for it there.
async fn rooms_of(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<Vec<(ChannelId, Look)>, AppError> {
    let allowed: Vec<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM bot_voice_rooms WHERE installation_id = $1")
            .bind(bot.installation.as_uuid())
            .fetch_all(&mut *conn)
            .await?;
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let rooms = allowed.into_iter().map(ChannelId::from_uuid);
    let speakers: Vec<Speaker> = rooms.map(|room| speaker(bot, room)).collect();
    let looks = look_at_each(conn, &speakers).await?;
    let rooms = speakers.into_iter().map(|s| s.room);
    Ok(rooms.zip(looks).collect())
}

/// What bots may do may have changed: those that play are held to it before this returns, and
/// the others hear of their rooms.
pub async fn changed(state: &AppState) {
    if let Err(e) = hold(state).await {
        // The clock looks again soon.
        tracing::warn!(error = %e, "looking at what bots in voice rooms may do failed");
    }
    state.speaking_changed.send_replace(());
}

/// Who sees `room` changed: the bots that may play there hear whether everybody does.
pub async fn seen_by_others(state: &AppState, room: ChannelId) {
    let any = "SELECT EXISTS (SELECT 1 FROM bot_voice_rooms WHERE channel_id = $1)";
    let any: Result<bool, _> = sqlx::query_scalar(any)
        .bind(room.as_uuid())
        .fetch_one(&state.pool)
        .await;
    // Each connected bot looks at its rooms again: not for a room that none plays in.
    if any.unwrap_or(true) {
        state.speaking_changed.send_replace(());
    }
}

/// What `users` can read, or may do, changed: [`changed`] if one of them is a bot that plays.
/// The others hear of it at the next look: `users` may be a whole workspace, and that's asked for
/// every bot there is.
pub async fn recheck(state: &AppState, users: &[UserId]) {
    if (state.hub.speakers().iter()).any(|speaker| users.contains(&speaker.bot)) {
        changed(state).await;
    }
}

/// End the place of every bot that may not play where it does any more.
async fn hold(state: &AppState) -> Result<(), AppError> {
    let speakers = state.hub.speakers();
    if speakers.is_empty() {
        return Ok(());
    }
    let mut conn = state.pool.acquire().await?;
    let looks = look_at_each(&mut conn, &speakers).await?;
    drop(conn);
    let over: Vec<Speaker> = (speakers.into_iter().zip(looks))
        .filter(|(_, look)| !look.plays())
        .map(|(speaker, _)| speaker)
        .collect();
    let why = |who: &Speaker| over.contains(who).then_some(PlaceEnded::NotAllowed);
    state.hub.end_places(why);
    Ok(())
}

/// End the places of bots left alone, and look at all of it again every so often, for a change
/// nobody told us of.
pub fn spawn_clock(state: AppState) {
    tokio::spawn(async move {
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut read = Instant::now();
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = look.tick() => {}
            }
            state.hub.end_places_alone(state.config.bot_alone_for);
            if read.elapsed() >= state.config.voice_recheck {
                read = Instant::now();
                changed(&state).await;
            }
        }
    });
}
