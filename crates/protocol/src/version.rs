use std::ops::RangeInclusive;

/// The protocol version this build speaks by preference.
pub const PROTOCOL_VERSION: u32 = 1;
/// Protocol versions this build can speak.
pub const SUPPORTED_PROTOCOLS: RangeInclusive<u32> = 1..=1;
/// Presence frames: `presence.snapshot`, `presence.updated`, `presence.set`.
pub const PRESENCE: &str = "presence.v1";

/// Voice frames (M2a): `voice.snapshot`, `voice.joined`, `voice.left`, `voice.seat`.
pub const VOICE: &str = "voice.v1";

/// Typing frames: `typing.started`.
pub const TYPING: &str = "typing.v1";
/// `directory.changed`: told to refetch the channel list when access grows, instead of
/// having the connection closed.
pub const DIRECTORY: &str = "directory.v1";

/// Ringing for calls in conversations (M2a slice 8, ADR-0013): `call.rings`,
/// `call.ringing`, `call.ring_ended`, `call.declined` (added later; apps that don't know
/// it ignore it, as any unknown frame).
pub const CALLS: &str = "calls.v1";
/// Ringing one person of a call again: `POST /v1/channels/{id}/call/ring/{user_id}` and the
/// `call.rung` frame ([`crate::calls`]). An app offers it only on a server with it; an older
/// app is rung as by any call, and ignores the frame.
pub const CALLS_AGAIN: &str = "calls.again.v1";

/// Screen sharing (M2b): `sources` in media passes, `sharing` in voice states, and
/// `PUT`/`DELETE /v1/voice/share` (see [`crate::share`]). Older apps ignore the fields.
pub const SHARE: &str = "share.v1";

/// Threads (ADR-0015): `thread.reply`, `thread.reply_updated` and `thread.updated`. A
/// reply in a thread only (no channel seq) reaches only connections, and HTTP requests,
/// that ask for this; older apps never see one.
pub const THREADS: &str = "threads.v1";

/// A reply in a thread also sent to the channel: `also_in_channel` on
/// `PostMessageRequest` (ADR-0015, threads slice 5). A server without it refuses the
/// field, so an app offers it only when the server has this.
pub const THREADS_ALSO: &str = "threads.also.v1";

/// Following threads and per-thread read marks (ADR-0015, threads slice 6): the
/// `thread.state` frame, `GET /v1/account/threads`, and `PUT`/`DELETE .../follow` and
/// `PUT .../read` under a thread. A server without it has none of these endpoints.
pub const THREADS_FOLLOW: &str = "threads.follow.v1";

/// Onboarding (beta slice 4): workspace sign-up links, landing channels. An app that
/// names it may send `creates_accounts` and `landing_channel_id` when making a workspace
/// invite, and is sent `landing_channel_id` (in `LoginResponse`, `JoinWorkspaceResponse`
/// and `InviteDto`) and `sign_up_allowed` in `WorkspaceDto`; when signing up, is made and
/// sent recovery codes, and `GET /v1/account` says how many are left.
pub const ONBOARDING: &str = "onboarding.v1";

/// Forum channels (docs/plans/2026-12-17-forum.md): `medium: "forum"`, `forum_post` on
/// a post's root, `POST`/`GET /v1/channels/{id}/posts`. Needs [`THREADS`] and
/// [`THREADS_FOLLOW`]: a post is a thread. Without it, search, pins and saved leave out
/// forum messages, and an app reads a forum's medium as unknown and hides it.
pub const FORUM: &str = "forum.v1";

/// Moderation (beta slices 5a and 5b, docs/plans/2026-12-17-beta-slice5.md): reports
/// and the `reports.changed` frame, the audit log's filters. The `moderator` role needs
/// no gate: older apps read it as `Role::Unknown`, a member.
pub const MODERATION: &str = "moderation.v1";

/// Forwarding (beta slice 9): `POST /v1/channels/{id}/forwards`, and `forwarded` on the
/// copies. A server without it has no such endpoint.
pub const FORWARD: &str = "forward.v1";

/// Remind me (beta slice 9): `PUT`/`DELETE /v1/channels/{id}/messages/{message_id}/reminder`,
/// `GET /v1/reminders` and the `reminders.changed` frame. A server without it has none
/// of these.
pub const REMINDERS: &str = "reminders.v1";
/// Muting for a while (right-click menus, slice 1): `PUT /v1/channels/{id}/mute` takes a
/// [`crate::http::MuteRequest`] saying for how long, and a channel's or conversation's
/// `muted_until` says when such a mute ends. A server without it ignores a body and mutes
/// until unmuted, so an app offers only on and off there.
pub const MUTE_TIMED: &str = "mute.timed.v1";

/// Mark unread (right-click menus, slice 2): `PUT /v1/channels/{id}/unread` moves your
/// read mark back to just before a message ([`crate::http::MarkUnreadRequest`]), and
/// `read.updated` says `exact` when a mark moved back, so your other devices follow it.
/// An app offers Mark unread only on a server with it.
pub const READ_UNREAD: &str = "read.unread.v1";

/// Your account's data and end (beta slice 7, docs/plans/2026-12-18-beta-slice7.md):
/// `POST /v1/account/delete`, `deletion_cancelled` in `LoginResponse`, the
/// `/v1/account/export` routes and the `account.export` frame. A server without it has
/// no such endpoints, and an app without it isn't answered there or sent the frame.
pub const ACCOUNT: &str = "account.v1";

/// Crash reports (beta slice 8, docs/plans/2026-12-18-beta-slice8.md):
/// `POST /v1/crash-reports`. An app sends a report only to a server that lists it.
pub const CRASH_REPORTS: &str = "crash_reports.v1";

/// "How was the call?" ([`crate::call_answers`]): `POST /v1/call-answers`. An app asks only
/// on a server that lists it.
pub const CALL_ANSWERS: &str = "call_answers.v1";

/// Templates and the welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md):
/// `template` in `CreateWorkspaceRequest`, `GET`/`PUT /v1/workspaces/{id}/welcome`,
/// `POST …/welcome/accept`, and `rules_pending` in `WorkspaceDto`. A server without it
/// refuses `template` and has none of these routes.
pub const WELCOME: &str = "welcome.v1";

/// Two-step sign-in (docs/plans/2026-12-19-two-factor.md): `code` in `LoginRequest`,
/// the `two_factor_required` and `invalid_two_factor` errors, `two_factor_turned_off` in
/// `LoginResponse`, and the `/v1/account/two-factor` routes. A server without it has no
/// such routes; an account with it on can't sign in from an app without it.
pub const TWO_FACTOR: &str = "two_factor.v1";

/// A profile's extras ([`crate::profile`]): a status sentence, local time, here since and a personal colour, on profiles and in
/// `PATCH /v1/account/profile`; the sentence also in presence entries and `presence.set`.
/// A server sends none of it to an app without it; an app sends it only to a server
/// that lists it.
pub const PROFILE_EXTRAS: &str = "profile_extras.v1";
/// Incoming webhooks (docs/plans/2026-12-19-webhooks.md): `GET`/`POST
/// /v1/workspaces/{id}/webhooks`, `POST /v1/webhooks/{id}/regenerate`, `DELETE
/// /v1/webhooks/{id}` ([`crate::webhooks`]). A server without it has none of these.
pub const WEBHOOKS: &str = "webhooks.v1";

/// DM safety (docs/plans/2026-12-20-dm-safety.md): who can message you and message
/// requests ([`crate::dm_requests`]): `GET`/`PUT /v1/account/dm-settings`, `GET
/// /v1/dms/requests`, `POST /v1/dms/{id}/accept` and `/ignore`, and the
/// `dm_requests.changed` frame. A server without it has none of these; an app without it
/// is answered as on an unknown route, and never sees a conversation that waits on you.
pub const DM_REQUESTS: &str = "dm_requests.v1";

/// Personal AI tokens and the read-only MCP server (ADR-0020, docs/plans/2026-12-20-connect.md
/// part 3): the `/v1/account/ai-tokens` and `/v1/workspaces/{id}/ai-tools` routes
/// ([`crate::ai_tokens`]), and `POST /v1/mcp`. Listed only by a server its operator
/// started with `--mcp`; without it, making a token or turning a workspace's AI tools
/// on answers `503`.
pub const MCP: &str = "mcp.v1";
/// YAPP's official bots ([`crate::official`]): `GET /v1/apps/official`, and `official` on
/// the member-readable app list, which is what an Official badge goes by. Not listed by a
/// server started with `--no-official-bots`.
pub const OFFICIAL_APPS: &str = "official_apps.v1";
/// Voice pings (fast voice slice 2a, docs/plans/2026-12-20-fast-voice.md, see
/// [`crate::ping`]): `PUT /v1/voice/ping` and the `voice.pings` frame, which reaches only
/// the devices holding seats in that call, and only connections that name this. A server
/// without it has no such route; an app reports only to a server that lists it.
pub const VOICE_PING: &str = "voice.ping.v1";
/// The Developer page's server side (docs/plans/2026-12-20-connect.md, slice 2): an
/// app's delivery log (`GET /v1/apps/{id}/log`), where it's installed
/// (`GET /v1/apps/{id}/installations`), test events
/// (`POST /v1/installations/{id}/test-event`, the `app.ping` event) and webhook-secret
/// rotation (`POST /v1/apps/{id}/webhook-secret`,
/// `DELETE /v1/apps/{id}/webhook-secret/previous`). A server without it has none of these.
pub const APPS_DEV: &str = "apps.dev.v1";
/// Friends (docs/plans/2026-12-20-friends.md): friend requests by exact username and the
/// friends list ([`crate::friends`]): `GET /v1/friends`, `POST /v1/friends/requests`,
/// `POST /v1/friends/requests/{user_id}/accept` and `/decline`, `DELETE
/// /v1/friends/requests/{request_id}`, `DELETE /v1/friends/{id}`, `GET`/`PUT
/// /v1/account/friend-settings`, and the `friends.changed` frame. A server without it has
/// none of these; an app without it is answered as on an unknown route.
pub const FRIENDS: &str = "friends.v1";
/// Direct one-to-one calls (fast voice slice 6, docs/plans/2026-12-20-fast-voice.md, see
/// [`crate::direct_calls`]): `GET`/`PUT /v1/account/direct-settings`, `direct` in the
/// answer to joining a call, `POST /v1/calls/{conversation}/signal`, and the `call.direct`
/// and `call.signal` frames, which reach only the device holding the other seat in that
/// call. A server without it has none of these; an app without it is answered as on an
/// unknown route, is never offered a direct call, and is never sent a signal.
pub const CALLS_DIRECT: &str = "calls.direct.v1";
/// Camera in calls (docs/plans/2026-12-21-camera.md): `camera` in media passes'
/// `sources`, `camera` in voice states ([`crate::http::VoiceStateDto::camera`]), and
/// `PUT`/`DELETE /v1/voice/camera`, which a server holds to a number of cameras per
/// room (`cameras_full`). Older apps ignore the field. A server without it has no such
/// routes; an app without it is answered as on an unknown route.
pub const CAMERA: &str = "camera.v1";
/// Activity (docs/plans/2026-12-22-activity-inbox.md, see [`crate::inbox`]): the messages
/// that need you, kept by the server: `GET /v1/inbox`, `PUT /v1/inbox/done` and the
/// `inbox.changed` frame. A server without it has none of these; an app without it is
/// answered as on an unknown route, and never sent the frame.
pub const INBOX: &str = "inbox.v1";
/// Temporary voice rooms (docs/plans/2026-12-22-temporary-rooms.md, see
/// [`crate::rooms`]): `POST /v1/workspaces/{id}/rooms`, `PUT /v1/rooms/{channel}/name`,
/// `DELETE /v1/rooms/{channel}`, `GET`/`PUT /v1/workspaces/{id}/room-settings`, `room` on
/// channels, `may_start_rooms` and `everyone_starts_rooms` on workspaces. A server without
/// it has none of these; an app without it is answered as on an unknown route, and shows a
/// room as the voice channel it is.
pub const ROOMS: &str = "rooms.v1";

/// Hosting voice ([`crate::voice_host`]): moving people between a workspace's voice
/// rooms, disconnecting them and muting them for everyone. The routes there, the
/// `voice.moved`, `voice.disconnected` and `voice.rights` frames, `muted_by_staff` in
/// voice states and `everyone_moves` in `WorkspaceDto`. An app that names it promises
/// three things: it says who moved you before it opens a microphone in the new room; it
/// can be in a call without a microphone; and it publishes the microphone again when
/// `voice.rights` says it may. A server without it has no such routes; an app without it
/// is answered as on an unknown route, and nobody is moved on one. Ours keeps the first in
/// `crates/client-core/src/voice/arrival.rs`: change that only with its tests.
pub const VOICE_HOST: &str = "voice.host.v1";
/// Terminals shared in calls ([`crate::terminal`]): the routes under `/v1/voice/terminal`,
/// `terminal` in voice states, and the `terminal.watchers` and `terminal.unwatched`
/// frames. An app that names it promises to send a terminal only to those the server
/// lists, and to clear one it watches when the server says it's over. Older apps ignore
/// the field, and are never sent what's on a terminal. A server without it has no such
/// routes; an app without it is answered as on an unknown route.
pub const TERMINAL: &str = "terminal.v1";
/// Whose terminal you watch, and whom you take off yours, stand in the request's body and not
/// in its address, which a proxy may log ([`crate::terminal`]): `PUT` and `DELETE
/// /v1/voice/terminal/watching` and `DELETE /v1/voice/terminal/watchers`. Goes with
/// [`TERMINAL`], whose older routes stay for the apps that know only them. An app uses the
/// new ones where the server names this, and the old ones otherwise.
pub const TERMINAL_WATCHING: &str = "terminal.watching.v1";

/// Cards in messages (docs/plans/2026-12-22-official-bots.md): the `card` component
/// ([`crate::interactions::CardDto`]), and the `time`, `people` and `channel` nodes in
/// cards and widgets. An older app skips all of them and shows the message's text and
/// buttons. A server without it refuses them, so a bot asks first
/// ([`crate::apps::BotSelfDto::features`]).
pub const MESSAGE_CARDS: &str = "message_cards.v1";

/// Charts and rows in those cards, as panels have them ([`crate::widgets::WidgetNode`]), and
/// before each the words that stand in for it in an older app. An older server refuses a card with
/// them, so a bot looks for this in `features` of `GET /v1/bot/me` first.
pub const MESSAGE_CARDS_2: &str = "message_cards.v2";

/// Events in channels ([`crate::channel_events`]): the routes under
/// `/v1/channels/{id}/events`, `GET /v1/events`, `/v1/workspaces/{id}/event-settings`,
/// `event` on messages, `may_make_events` and `everyone_makes_events` on workspaces, the
/// `event.changed` and `events.changed` frames, and three kinds of Activity. A server
/// without it has none of these; an app without it is answered as on an unknown route, and
/// shows an event's message as its text.
pub const EVENTS: &str = "events.v1";

/// Link cards ([`crate::link_cards`]): `link_cards` on `MessageDto`, the
/// `link_card.changed` frame, and `link_cards_off` on `WorkspaceDto`. Listed only while
/// the server makes them (an operator may run it with `--no-link-cards`); an app hides
/// the cards it holds from a server that doesn't. Older apps ignore all of it and show the
/// links.
pub const LINK_CARDS: &str = "link_cards.v1";

/// A channel's repository on GitHub ([`crate::link_cards`]): `repository` on `ChannelDto`,
/// `PUT /v1/channels/{id}/repository` to choose it, and `GET …/repository/{number}` for what
/// a `#123` there leads to. Older apps show the number as text.
pub const CHANNEL_REPOSITORY: &str = "channel.repository.v1";

/// Voice messages (docs/plans/2026-12-22-voice-messages.md, see
/// [`crate::voice_messages`]): `voice` when uploading a message's file, and
/// [`crate::http::AttachmentDto::voice`]. A server without it would keep the recording as
/// a plain file, so an app offers recording only on one that lists it; an app without it
/// ignores the field and shows a file to save.
pub const VOICE_MESSAGES: &str = "voice_messages.v1";

/// Videos that play in a message ([`crate::videos`]):
/// [`crate::http::AttachmentDto::video`]. Nothing is asked differently: a server without it
/// says nothing of a video, and an app without it ignores the field; both show a file.
pub const VIDEOS: &str = "videos.v1";

/// Keeping someone out of one channel ([`crate::channel_bans`]): the routes under
/// `/v1/channels/{id}/bans`, and `kept_out` on `WorkspaceDto`, which says where someone
/// keeps you out. A server without it has no such routes; an app without it is answered
/// as on an unknown route, and only sees that the channel is gone.
pub const CHANNEL_BANS: &str = "channel.bans.v1";
/// The latest files and links of a channel
/// ([`crate::http::FilesAndLinksResponse`]). An app hides them from a server without it.
pub const FILES_AND_LINKS: &str = "files_and_links.v1";

/// A workspace's tone ([`crate::http::WorkspaceDto::tone`]) and its route
/// ([`crate::http::SetToneRequest`]). An app offers the choice only on a server with it.
pub const TONE: &str = "tone.v1";

/// Waves between friends: `POST /v1/friends/{user_id}/wave` and the `friend.waved` frame
/// ([`crate::friends`]). An app offers them only on a server with it; an older app ignores
/// the frame.
pub const WAVES: &str = "waves.v1";
/// The soundboard (docs/plans/2026-12-22-soundboard.md, see [`crate::soundboard`]): a
/// workspace's sounds, `POST /v1/voice/sound`, `soundboard` on `WorkspaceDto`, and the
/// `voice.sound` and `sounds.changed` frames, which reach only connections that name this.
/// A server without it has no such routes; an app without it is answered as on an unknown
/// route, and hears nothing.
pub const SOUNDBOARD: &str = "soundboard.v1";
/// Games (docs/plans/2026-12-24-web-games.md, see [`crate::games`]): `GET /v1/games` and the
/// packages. An app without it is answered as on an unknown route.
pub const GAMES: &str = "games.v1";
/// Playing together in a channel (docs/plans/2026-12-25-play-together.md, see
/// [`crate::game_seats`]): `PUT` and `DELETE /v1/games/seat`, `games_off` on `WorkspaceDto`,
/// and the `game.snapshot`, `game.joined` and `game.left` frames, which reach only
/// connections that name this.
pub const GAMES_TOGETHER: &str = "games.together.v1";

/// Tables of games ([`crate::game_tables`]): `GET /v1/games/table`, and `table` in
/// [`crate::game_seats`]. An app that doesn't name it, and one at an older server, plays and is
/// seen playing as before, and its games talk to nobody.
pub const GAMES_TABLE: &str = "games.table.v1";

/// Games' own programs ([`crate::game_program`]): `GET /v1/bot/games` for the program, and for
/// people, being known to it by a number: `GET /v1/games/players` and
/// `/v1/workspaces/{id}/apps/{app}/player`, and `program` in [`crate::games::GameDto`]. An app
/// that names it keeps what such a game stores apart for each community, and nothing for a guest.
/// One without it is answered as on an unknown route, isn't offered games that have a program,
/// and gets no seat at one: their programs would know its guests again.
pub const GAMES_PROGRAM: &str = "games.program.v1";

/// Before a yes to a game's program ([`GAMES_PROGRAM`]) the app says that a panel of it may show
/// somebody's name, which the server fills in for their number. Whoever said yes in an app
/// without this is named on none.
pub const GAMES_NAMES: &str = "games.names.v1";

/// Asking people in a channel to a game ([`crate::play_cards`]): the routes there, `play` on
/// messages, and the `play_card.changed` frame. A server without it has no such routes; an app
/// without it is answered as on an unknown route, and shows such a message as its text.
pub const GAMES_CARD: &str = "games.card.v1";

/// How it goes for somebody at a game, as the game says it ([`crate::game_seats`]):
/// `PUT /v1/games/seat/score`, and `score` in a seat. Only connections that name it hear each
/// time that changes. Any other app gets `score` too, when it's told of the seat, and passes
/// over it. A server without it has no such route.
pub const GAMES_SCORE: &str = "games.score.v1";

/// Passkeys (docs/plans/2026-12-22-passkeys.md, see [`crate::passkeys`]): signing in with
/// one through a page of the server's in the person's browser, `keep_passkeys` in
/// `ChangePasswordRequest`, `passkeys_removed` in `LoginResponse` and the
/// `passkeys.changed` frame. Listed only by a server its operator gave a domain for them
/// (`--passkey-domain`); any other, and an app without it, is answered as on an unknown
/// route. An app that isn't signed in asks `GET /v1/sign-in`.
pub const PASSKEYS: &str = "passkeys.v1";

/// Custom roles ([`crate::roles`]): the routes there, `standing` in `WorkspaceDto`, and
/// `roles` and `level` in `MemberDto`. A server without it has none of these, and the four
/// built-in roles do what [`yapp_domain::Role::may`] says. An app without it is answered as
/// on an unknown route, and goes by the built-in role: it may offer something that's then
/// refused, or not offer something a custom role allows.
pub const ROLES: &str = "roles.v1";

/// Channels in sections ([`crate::sections`]): `sections` in `WorkspaceDto`, the
/// `/v1/workspaces/{id}/sections` and `/v1/sections/…` routes and
/// `PUT /v1/channels/{id}/place`. A server without it has none of these; an app without it
/// is sent no sections and shows one flat list.
pub const SECTIONS: &str = "sections.v1";

/// Who can see and use a channel, by role ([`crate::channel_access`]): `access` in
/// `ChannelDto` and `/v1/channels/{id}/access`. A server without it has no such route, and
/// there a private channel is its people's and whoever sees a channel may do all of it. An
/// app without it is told nothing: it's refused what it may not do.
pub const CHANNEL_ACCESS: &str = "channel.access.v1";

/// How a workspace looks ([`crate::look`]): `look` in `WorkspaceDto`, the routes under
/// `/v1/workspaces/{id}/look`, `/v1/look-pictures/{id}`, `PUT /v1/workspaces/{id}/name`,
/// and reports of a look ([`crate::reports::ReportedLook`]). A server without it has none
/// of these, and an app makes every icon up; an app without it ignores the field.
pub const LOOK: &str = "look.v1";

/// A warmer welcome ([`crate::welcome`]): what to do in each suggested channel, whether you
/// have, and `welcome_waits` in `WorkspaceDto` with `POST /v1/workspaces/{id}/welcome/seen`.
/// A server without it has none of these; an app without it shows the channels alone, and
/// saving the page from it keeps what's written about them.
pub const WELCOME_TO_DO: &str = "welcome.v2";

/// Keeping a call through a restart of the server (ADR-0013), which forgets who sits
/// where while the media server lets the call go on. `run` in `ready` names the server's
/// run, so an app back online sees that it restarted, and with its call still up asks for
/// its seat again: `PUT /v1/channels/{id}/voice/reclaim` ([`crate::http::ReclaimVoiceRequest`],
/// answered as a join, without a pass). It gives the seat back only within a moment after
/// the server's start, to someone the media server has in that room, who may be there.
/// Not in that room yet is `503`: the app asks again while its call goes on. Anything else
/// is not found, for good. It never starts a call or rings anyone. A server without
/// it sends no `run`, and takes everyone out when it starts; an app without it is
/// answered as on an unknown route, and is out when it hears it has no seat.
pub const VOICE_RECLAIM: &str = "voice.reclaim.v1";
/// Side talk ([`crate::aside`]): in a call, talking to a few people in it without the
/// others hearing. An app that names it plays someone's second microphone track only while
/// their voice state says that it's meant for its own person, and can be chosen. Others
/// can't, and see no more than a ring without a sound.
pub const VOICE_ASIDE: &str = "voice.aside.v1";
/// Asking a bot aloud in a call ([`crate::ask`]): `PUT` and `DELETE /v1/voice/ask`, and `asking`
/// in a voice state. A server without it has no such routes: an app asks all the same, as the
/// words go as a message, and the others don't see that somebody does. An app without it is
/// answered as on an unknown route.
pub const VOICE_ASK: &str = "voice.ask.v1";

/// Panels ([`crate::panels`]): pages bots keep in channels, their routes and the
/// `panels.changed` and `panel.changed` frames, which reach only connections that name this.
/// A bot finds it in `features` of `GET /v1/bot/me`.
pub const PANELS: &str = "panels.v1";

/// A bot that needs longer says so ([`crate::interactions::BotAnswerRequest::later`]), and
/// has two minutes to answer a command or a press instead of three seconds. The
/// `interaction.waiting` frame reaches only connections that name this. A bot finds it in
/// `features` of `GET /v1/bot/me`; a server without it refuses `later`, and the bot can
/// still answer in time.
pub const ANSWER_LATER: &str = "answer.later.v1";

/// What became of your use of an app ([`crate::interactions::InteractionOutcome`]): `GET
/// /v1/channels/{id}/interactions/{interaction_id}`. An app that was offline when the bot
/// answered asks there, and gets an answer that was only for its person too, for a few minutes.
/// A server without it has no such route, and there an answer sent meanwhile is lost; an app
/// without it never asks.
pub const ANSWER_KEPT: &str = "answer.kept.v1";

/// Lines on panels ([`crate::lines`]). A bot finds it in `features` of `GET /v1/bot/me`: a
/// server without it refuses a page that has them.
pub const LINES: &str = "lines.v1";

/// Lines that come live on panels ([`crate::live_lines`]): the `panel.lines` and
/// `panel.watching` frames reach only connections that name this, and only apps that name it may
/// ask for such lines. A bot finds it in `features` of `GET /v1/bot/me`: a server without it
/// refuses a page with a live sheet.
pub const LINES_LIVE: &str = "lines.live.v1";

/// Charts on panels ([`crate::chart`]). An older server refuses a page with one, so a bot
/// looks for this in `features` of `GET /v1/bot/me` first.
pub const PANEL_CHARTS: &str = "chart.v1";

/// What a panel's page may have since: small text ([`crate::widgets::WidgetNode::Text`]) and the
/// pictures `code` and `box` on a row ([`crate::panels::RowIcon::is_second`]). An older server
/// refuses a page with them, so a bot looks for this in `features` of `GET /v1/bot/me` first; an
/// older app shows the text like the rest, and no picture.
pub const PANELS_2: &str = "panels.v2";

/// The server makes an app for someone who has no manifest, and a code links the computer that
/// runs it ([`crate::making`]).
pub const APPS_MAKE: &str = "apps.make.v1";

/// The server makes a bot that answers its own command ([`crate::making::MakeBotRequest`]), which
/// only its maker has until they let everyone use it. A server without it has no such routes. An
/// app without it sees such a bot as any other, once everyone may use it.
pub const APPS_ANSWER: &str = "apps.answer.v1";

/// Who watches a shared screen in a call ([`crate::company`]): `PUT` and `DELETE
/// /v1/voice/watching`, and the `voice.company` frame, which reaches only the
/// devices in the call that name this. An app that names it says so before it receives
/// someone's share, and tells its person first that the others see it. A server without it
/// has no such routes; an app without it is answered as on an unknown route, and the others
/// see that it doesn't say.
pub const VOICE_COMPANY: &str = "voice.company.v1";
/// Sharing only sound in a call, and listening to it ([`crate::company`]): `PUT` and `DELETE
/// /v1/voice/only-sound` and `/v1/voice/listening`, `sounds` in the `voice.company` frame and
/// `only_sound` when a seat is taken back. An app that names it plays such a sound only while
/// the server says that its person shares one, and only to whoever asked to listen. A server
/// without it has no such routes; an app without it is answered as on an unknown route.
pub const VOICE_LISTEN: &str = "voice.listen.v1";
/// Throwing a reaction at a spot on a tile in a call ([`crate::thrown`]): `POST
/// /v1/voice/reaction`, and the `voice.reaction` frame, which reaches only the devices in the
/// call that name this. A server without it has no such route, and an app offers it only where
/// it's named.
pub const VOICE_REACT: &str = "voice.react.v1";

/// A second window or screen shared beside the first ([`crate::share::ShareSlot`]): `PUT` and
/// `DELETE /v1/voice/second-share`, `second_share` in a voice state, `second` in a
/// [`crate::company::WatchRequest`], and `second_screen` among a pass's sources. An app without
/// it goes on seeing the first; a server without it has no such routes.
pub const SHARE_SECOND: &str = "share.second.v1";

/// Whether sound goes along with a share, before anyone opens it: `sound` in a
/// [`crate::share::StartShareRequest`] and in a [`crate::share::ShareDto`]. An app that knows it
/// says nothing of sound to a server without it, which would never say it back.
pub const SHARE_SOUND: &str = "share.sound.v1";

/// A workspace's docs ([`crate::docs`]): their routes under `/v1/workspaces/{id}/docs` and
/// `/v1/docs/{id}`. A server without it has none of them, and an app offers no Docs there.
pub const DOCS: &str = "docs.v1";

/// Docs in a tree ([`crate::docs`], docs/plans/2026-12-27-docs.md): folders, pages in pages, and
/// `PUT /v1/docs/{id}/place`. An app without it is sent every page and no folders, and can't
/// delete a page that holds others; to a server without it nothing says what's in what.
pub const DOCS_TREE: &str = "docs.tree.v1";

/// Who sees and who changes a doc ([`crate::docs`], docs/plans/2026-12-27-docs.md):
/// `GET`/`PUT /v1/docs/{id}/access`, and `closed` and `may_change` on a doc. An app without it
/// is sent only the docs its person sees all the same, and is refused what they can't change.
pub const DOCS_ACCESS: &str = "docs.access.v1";

/// Pictures in docs ([`crate::docs`], docs/plans/2026-12-27-docs.md): sending one, and
/// `yapp:<id>` in a text. An app without it shows that as the text it is.
pub const DOCS_PICTURES: &str = "docs.pictures.v1";
/// Typing together in a doc ([`crate::docs_live`], docs/plans/2026-12-27-docs.md): opening a page,
/// its edits and cursors, who has it open, and the frames `doc.*` and `docs.*`, which reach only
/// connections that name this. An app without it saves whole pages as before: the server makes an
/// edit of what differs.
pub const DOCS_LIVE: &str = "docs.live.v1";
/// Comments on docs, and mentions in both ([`crate::docs_comments`],
/// docs/plans/2026-12-27-docs.md). The frames `doc.comments` and `doc.mentions` go to connections
/// that name [`DOCS_LIVE`]; one that doesn't know them passes over them.
pub const DOCS_COMMENTS: &str = "docs.comments.v1";
/// Finding words in the text of docs ([`crate::docs_search`]). An app without it finds pages by
/// name only, in the list it has; so does any app on a server without it.
pub const DOCS_SEARCH: &str = "docs.search.v1";
/// Deleting an account can take the comments its person wrote in docs along
/// ([`crate::account::DeleteAccountRequest::delete_comments`]). To a server without it an app
/// doesn't send that, and says that they stay.
pub const ACCOUNT_COMMENTS: &str = "account.comments.v1";
/// What your friends are doing ([`crate::doing`], docs/plans/2026-12-30-playing.md): `PUT
/// /v1/account/doing` and the frame `friend.doing`, which reaches only connections that name
/// this. An app says nothing to a server without it; an app without it is answered as on an
/// unknown route.
pub const DOING: &str = "doing.v1";
/// Everything of docs. Listed only by a server its operator started with `--docs`.
pub const DOCS_FEATURES: &[&str] = &[
    DOCS,
    DOCS_TREE,
    DOCS_ACCESS,
    DOCS_PICTURES,
    DOCS_LIVE,
    DOCS_COMMENTS,
    DOCS_SEARCH,
    ACCOUNT_COMMENTS,
];

/// Agents ([`crate::agents`], docs/plans/2026-12-29-agents-server.md). Listed only by a server its
/// operator started with both `--docs` and `--mcp`; one without it has none of their routes.
pub const AGENTS: &str = "agents.v1";

/// Agents that change pages ([`crate::agents::ChangeDocRequest`]), where their owner lets them in to
/// write. Listed where [`AGENTS`] is, and for agents in `features` of `GET /v1/bot/me`.
pub const AGENTS_WRITE: &str = "agents.write.v1";

/// Agents that make pages inside those they may write in, and add pictures to them
/// ([`crate::agents::MakePageRequest`]). For agents alone, so it's in `features` of
/// `GET /v1/bot/me` and not among [`FEATURES`].
pub const AGENTS_PAGES: &str = "agents.pages.v1";

/// Agents are told how many people read a page or a channel that they see
/// ([`crate::agents::AgentReadersDto`]), so their owner can be asked first. For agents alone, as
/// [`AGENTS_PAGES`].
pub const AGENTS_READERS: &str = "agents.readers.v1";

/// Agents that make a tab for a job, where whoever manages the channel allows it
/// ([`crate::agent_tabs`]). Listed where [`AGENTS`] is, and for agents in `features` of
/// `GET /v1/bot/me`.
pub const AGENTS_TAB: &str = "agents.tab.v1";

/// Agents say what kind of work they do ([`crate::agent_doing`]), and the frame `agent.doing`, which
/// reaches only connections that name this. Listed where [`AGENTS`] is, and for agents in `features`
/// of `GET /v1/bot/me`.
pub const AGENTS_DOING: &str = "agents.doing.v1";

/// An agent may say what came of its job ([`JobPage::made`](crate::agent_tabs::JobPage::made)), which
/// helper does a step ([`JobStep::by`](crate::agent_tabs::JobStep::by)), how far it is
/// ([`JobStep::count`](crate::agent_tabs::JobStep::count)) and which one didn't work
/// ([`JobStep::failed`](crate::agent_tabs::JobStep::failed)). An older server refuses a page with any
/// of them. For agents alone, as [`AGENTS_PAGES`]. An app needs no feature for what it's told of it.
pub const AGENTS_TAB_2: &str = "agents.tab.v2";

/// What works without signing in asks for your password to be made, and is listed
/// ([`crate::keys`]). A server that has this answers an app that doesn't ask with words for people.
pub const KEYS: &str = "keys.v1";

/// Agents say what their owner may choose with an order ([`crate::agent_offer`]): the way it's done and
/// the model. Listed where [`AGENTS`] is, and for agents in `features` of `GET /v1/bot/me`. An agent
/// names it in [`FEATURES_HEADER`]: one that doesn't is told of no order with a choice.
pub const AGENTS_WAYS: &str = "agents.ways.v1";

/// Somebody stops all of their agents at once, and hears which of them have ([`crate::agent_stop`]).
/// Listed where [`AGENTS`] is, and for agents in `features` of `GET /v1/bot/me`. An agent names it in
/// [`FEATURES_HEADER`]: one that doesn't isn't told of such a Stop.
pub const AGENTS_STOP: &str = "agents.stop.v1";

/// Bots are told that a message is a forwarded copy
/// ([`BotMessageDto::forwarded`](crate::bot::BotMessageDto::forwarded)). For bots alone, so it's in
/// `features` of `GET /v1/bot/me` and not among [`FEATURES`].
pub const BOT_FORWARDED: &str = "bot.forwarded.v1";

/// Bots that play sound in a voice room ([`crate::bot_voice`],
/// docs/plans/2026-12-30-bots-that-speak.md): where an admin allows it, and `bot` on a sound in
/// the `voice.company` frame, which an app without it shows as a person's. Also in `features` of
/// `GET /v1/bot/me`. A server without it has none of the routes.
pub const BOTS_VOICE: &str = "bots.voice.v1";

/// Bots that ask a person for a yes ([`crate::asks`]). For bots alone, so it's in `features` of
/// `GET /v1/bot/me` and not among [`FEATURES`]. A server without it there takes no new ask, and a
/// bot never does the thing without a yes.
pub const ASKS: &str = "asks.v1";

/// Optional capabilities this build supports. The effective set is the intersection.
pub const FEATURES: &[&str] = &[
    "resume.v1",
    PRESENCE,
    VOICE,
    TYPING,
    DIRECTORY,
    CALLS,
    SHARE,
    THREADS,
    THREADS_ALSO,
    THREADS_FOLLOW,
    ONBOARDING,
    FORUM,
    MODERATION,
    FORWARD,
    REMINDERS,
    MUTE_TIMED,
    READ_UNREAD,
    ACCOUNT,
    CRASH_REPORTS,
    CALL_ANSWERS,
    WELCOME,
    TWO_FACTOR,
    PROFILE_EXTRAS,
    WEBHOOKS,
    DM_REQUESTS,
    MCP,
    VOICE_PING,
    APPS_DEV,
    FRIENDS,
    CALLS_DIRECT,
    CAMERA,
    INBOX,
    VOICE_HOST,
    ROOMS,
    MESSAGE_CARDS,
    MESSAGE_CARDS_2,
    LINK_CARDS,
    CHANNEL_REPOSITORY,
    OFFICIAL_APPS,
    VOICE_MESSAGES,
    VIDEOS,
    CHANNEL_BANS,
    FILES_AND_LINKS,
    TONE,
    WAVES,
    TERMINAL,
    PASSKEYS,
    ROLES,
    EVENTS,
    SECTIONS,
    CHANNEL_ACCESS,
    LOOK,
    WELCOME_TO_DO,
    SOUNDBOARD,
    VOICE_RECLAIM,
    VOICE_ASIDE,
    GAMES,
    PANELS,
    ANSWER_LATER,
    ANSWER_KEPT,
    APPS_MAKE,
    GAMES_TOGETHER,
    LINES,
    LINES_LIVE,
    PANEL_CHARTS,
    PANELS_2,
    VOICE_COMPANY,
    VOICE_LISTEN,
    GAMES_TABLE,
    GAMES_PROGRAM,
    SHARE_SECOND,
    SHARE_SOUND,
    DOCS,
    DOCS_TREE,
    DOCS_ACCESS,
    DOCS_PICTURES,
    DOCS_LIVE,
    DOCS_COMMENTS,
    DOCS_SEARCH,
    CALLS_AGAIN,
    AGENTS,
    AGENTS_WRITE,
    TERMINAL_WATCHING,
    DOING,
    VOICE_REACT,
    GAMES_CARD,
    BOTS_VOICE,
    VOICE_ASK,
    APPS_ANSWER,
    AGENTS_TAB,
    AGENTS_DOING,
    KEYS,
    ACCOUNT_COMMENTS,
    GAMES_SCORE,
    AGENTS_WAYS,
    GAMES_NAMES,
    AGENTS_STOP,
];

/// Features of [`FEATURES`] that only the server has so far: the app can't do its part
/// yet, or isn't to do it, so it mustn't name them.
///
/// `calls.direct.v1` is here because it's switched off: the app can go direct, but nobody
/// has tried it between two real computers. This is its only switch in what we ship; to try it,
/// a debug build of the app names it too with `YAPP_TEST_DIRECT=on`. While it's here the app
/// asks for no direct connection, answers none and ignores whatever is said of one, and its
/// Settings don't mention it. Taken out, all of that is on.
///
/// `agents.stop.v1` is here until the app has its button.
pub const SERVER_ONLY_FEATURES: &[&str] = &[CALLS_DIRECT, AGENTS_STOP];

/// What an app built from this tree tells a server it speaks, in `hello` and in
/// `Yapp-Features`: [`FEATURES`] less [`SERVER_ONLY_FEATURES`], in the same order.
pub fn app_features() -> Vec<&'static str> {
    FEATURES
        .iter()
        .copied()
        .filter(|f| !SERVER_ONLY_FEATURES.contains(f))
        .collect()
}

/// The HTTP request header naming the features a client supports, comma-separated (HTTP
/// has no `hello`): `Yapp-Features: threads.v1`. A request without it gets what an app
/// from before the features gets.
pub const FEATURES_HEADER: &str = "yapp-features";

/// Whether a `Yapp-Features` header value names `feature`.
pub fn header_names(value: &str, feature: &str) -> bool {
    value.split(',').any(|f| f.trim() == feature)
}

/// The version to speak with a peer requesting `client`, if supported.
pub fn negotiate(client: u32) -> Option<u32> {
    SUPPORTED_PROTOCOLS.contains(&client).then_some(client)
}

/// Features both sides support, in our declaration order.
pub fn intersect_features(client: &[String]) -> Vec<String> {
    FEATURES
        .iter()
        .filter(|f| client.iter().any(|c| c == *f))
        .map(|f| (*f).to_owned())
        .collect()
}
