//! Connections for the hub alone.

use yapp_domain::{Presence, UserId};

/// A connection of `user`'s that asked for presence and nothing else, for the hub alone.
pub fn registration(
    conn: yapp_server::hub::ConnId,
    user: UserId,
    tx: tokio::sync::mpsc::Sender<yapp_server::hub::EncodedFrame>,
    kill: yapp_server::hub::KillSwitch,
) -> yapp_server::hub::Registration {
    yapp_server::hub::Registration {
        conn,
        user,
        session: yapp_domain::SessionId::new(),
        channels: vec![],
        channels_as_of: std::time::Instant::now(),
        tx,
        kill,
        chosen: Presence::Online.into(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: true,
        wants_voice: false,
        wants_typing: false,
        wants_directory: false,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
    }
}
