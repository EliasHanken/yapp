//! What the app behind an HTTP request speaks, from its `Yapp-Features` header. HTTP
//! has no `hello`, so a request without the header gets what an app from before those
//! features gets (ADR-0015).

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use yapp_protocol::version::{
    ACCOUNT, AGENTS_STOP, AGENTS_WAYS, CALLS_DIRECT, CAMERA, CHANNEL_ACCESS, CHANNEL_BANS,
    DM_REQUESTS, DOCS_TREE, DOING, EVENTS, FEATURES_HEADER, FORUM, FRIENDS, GAMES, GAMES_CARD,
    GAMES_NAMES, GAMES_PROGRAM, GAMES_SCORE, GAMES_TABLE, GAMES_TOGETHER, INBOX, KEYS, LINES_LIVE,
    MODERATION, ONBOARDING, PASSKEYS, PROFILE_EXTRAS, ROLES, ROOMS, SECTIONS, SHARE_SECOND,
    SOUNDBOARD, TERMINAL, THREADS, TWO_FACTOR, VOICE_ASIDE, VOICE_ASK, VOICE_COMPANY, VOICE_HOST,
    VOICE_LISTEN, VOICE_PING, VOICE_REACT, VOICE_RECLAIM, WELCOME, WELCOME_TO_DO, header_names,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientFeatures {
    /// `threads.v1`: it may be sent replies that are only in a thread.
    pub threads: bool,
    /// `onboarding.v1`: it sends and is sent sign-up links and landing channels.
    pub onboarding: bool,
    /// `forum.v1`: it shows forums, so it may be sent their messages in search, pins
    /// and saved.
    pub forum: bool,
    /// `moderation.v1`: it is told of slow mode, lockdowns and time-outs (beta slice 5b).
    pub moderation: bool,
    /// `account.v1`: it may ask for its account to be deleted, and is told when signing
    /// in cancelled that.
    pub account: bool,

    /// `welcome.v1`: it shows welcome pages, so it is told where rules wait (beta
    /// slice 6).
    pub welcome: bool,
    /// `two_factor.v1`: it sends two-step codes, and is told a recovery code turned
    /// two-step sign-in off.
    pub two_factor: bool,
    /// `profile_extras.v1`: it is sent status sentences, local time, here since and
    /// colours on profiles.
    pub profile_extras: bool,
    /// `dm_requests.v1`: it shows message requests and who can message you.
    pub dm_requests: bool,
    /// `voice.ping.v1`: it reports its round trip in calls (`PUT /v1/voice/ping`).
    pub voice_pings: bool,
    /// `friends.v1`: it shows friends and friend requests.
    pub friends: bool,
    /// `doing.v1`: it says what its person is doing, for their friends.
    pub doing: bool,
    /// `calls.direct.v1`: it can take a one-to-one call off the relay, so it may be
    /// offered that and may send the other device signals.
    pub direct_calls: bool,
    /// `camera.v1`: it may say its camera is on (`PUT`/`DELETE /v1/voice/camera`).
    pub camera: bool,
    /// `inbox.v1`: it shows Activity.
    pub inbox: bool,
    /// `voice.host.v1`: it shows who may move people, and may move, disconnect and mute
    /// them.
    pub voice_host: bool,
    /// `rooms.v1`: it makes and runs temporary rooms.
    pub rooms: bool,
    /// `channel.bans.v1`: it keeps people out of channels, and says where someone keeps
    /// you out.
    pub channel_bans: bool,
    /// `soundboard.v1`: it lists and plays a workspace's sounds.
    pub soundboard: bool,
    /// `voice.react.v1`: it throws reactions in a call, and shows others'.
    pub thrown: bool,
    /// `games.v1`: it lists the server's games and plays them in a window of their own.
    pub games: bool,
    /// `games.together.v1`: it shows who plays in a channel, and may sit down there.
    pub games_together: bool,
    /// `games.table.v1`: it sits at a table, and is told of the others'.
    pub games_table: bool,
    /// `games.program.v1`: it asks whether a game's program may know somebody.
    pub games_program: bool,
    /// `games.names.v1`: it says before a yes that the program's panel may name somebody.
    pub games_names: bool,
    /// `games.card.v1`: it shows the game on a message, and may send and press one.
    pub games_card: bool,
    /// `games.score.v1`: it says how it goes for its person at a game, and shows it of others.
    pub games_score: bool,
    /// `lines.live.v1`: it follows the live lines of panels.
    pub live_lines: bool,
    /// `terminal.v1`: it may share a terminal in a call, and watch one.
    pub terminals: bool,
    /// `voice.aside.v1`: it may talk aside to people in a call, and be talked to.
    pub asides: bool,
    /// `voice.ask.v1`: it may say that its person speaks to a bot in a call.
    pub ask: bool,
    /// `voice.company.v1`: it says whose screen share it watches in a call.
    pub company: bool,
    /// `voice.listen.v1`: it may share only sound in a call, and listen to it.
    pub listening: bool,
    /// `share.second.v1`: it may share a second screen in a call, and watch one.
    pub second_share: bool,
    /// `passkeys.v1`: it can add passkeys and sign in with one.
    pub passkeys: bool,
    /// `keys.v1`: it lists what somebody made that works without signing in.
    pub keys: bool,
    /// `roles.v1`: it knows custom roles, and goes by where someone stands.
    pub roles: bool,
    /// `events.v1`: it shows events in channels, and what became of them in Activity.
    pub events: bool,
    /// `sections.v1`: it shows channels in sections, and may arrange them.
    pub sections: bool,
    /// `channel.access.v1`: it is told what roles have to do with a channel, and may change it.
    pub channel_access: bool,
    /// `welcome.v2`: it shows the welcome page to someone new, once.
    pub welcome_to_do: bool,
    /// `voice.reclaim.v1`: it takes its seat in a call back after a restart.
    pub voice_reclaim: bool,
    /// `docs.tree.v1`: it shows docs in a tree, so it is sent folders.
    pub docs_tree: bool,
    /// `agents.ways.v1`: an agent's program that goes by what its owner chose with an order.
    pub agents_ways: bool,
    /// `agents.stop.v1`: an agent's program that stops when it's told to with what it reads.
    pub agents_stop: bool,
}

impl ClientFeatures {
    pub fn from_headers(headers: &HeaderMap) -> ClientFeatures {
        let named = |feature| {
            headers
                .get_all(FEATURES_HEADER)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .any(|v| header_names(v, feature))
        };
        ClientFeatures {
            threads: named(THREADS),
            onboarding: named(ONBOARDING),
            forum: named(FORUM),
            moderation: named(MODERATION),
            account: named(ACCOUNT),
            welcome: named(WELCOME),
            two_factor: named(TWO_FACTOR),
            profile_extras: named(PROFILE_EXTRAS),
            dm_requests: named(DM_REQUESTS),
            voice_pings: named(VOICE_PING),
            friends: named(FRIENDS),
            doing: named(DOING),
            direct_calls: named(CALLS_DIRECT),
            camera: named(CAMERA),
            inbox: named(INBOX),
            voice_host: named(VOICE_HOST),
            rooms: named(ROOMS),
            channel_bans: named(CHANNEL_BANS),
            soundboard: named(SOUNDBOARD),
            thrown: named(VOICE_REACT),
            games: named(GAMES),
            games_together: named(GAMES_TOGETHER),
            games_table: named(GAMES_TABLE),
            games_program: named(GAMES_PROGRAM),
            games_names: named(GAMES_NAMES),
            games_card: named(GAMES_CARD),
            games_score: named(GAMES_SCORE),
            docs_tree: named(DOCS_TREE),
            agents_ways: named(AGENTS_WAYS),
            agents_stop: named(AGENTS_STOP),
            live_lines: named(LINES_LIVE),
            terminals: named(TERMINAL),
            asides: named(VOICE_ASIDE),
            ask: named(VOICE_ASK),
            company: named(VOICE_COMPANY),
            listening: named(VOICE_LISTEN),
            second_share: named(SHARE_SECOND),
            passkeys: named(PASSKEYS),
            keys: named(KEYS),
            roles: named(ROLES),
            events: named(EVENTS),
            sections: named(SECTIONS),
            channel_access: named(CHANNEL_ACCESS),
            welcome_to_do: named(WELCOME_TO_DO),
            voice_reclaim: named(VOICE_RECLAIM),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientFeatures {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(ClientFeatures::from_headers(&parts.headers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_header_naming_threads_asks_for_them() {
        let mut headers = HeaderMap::new();
        assert!(!ClientFeatures::from_headers(&headers).threads);
        headers.insert(FEATURES_HEADER, "presence.v1".parse().unwrap());
        assert!(!ClientFeatures::from_headers(&headers).threads);
        headers.append(FEATURES_HEADER, "x.v1, threads.v1".parse().unwrap());
        assert!(ClientFeatures::from_headers(&headers).threads);
    }
}
