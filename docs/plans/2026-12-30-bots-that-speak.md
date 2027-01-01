# Bots that play in a voice room

**Status: approved by the founder 2026-12-30. The protocol and the server are built (slices A and B).** For
[#740](https://github.com/EliasHanken/yapp/issues/740) and [#741](https://github.com/EliasHanken/yapp/issues/741).

A bot can play one stereo sound into a voice room that an admin allowed it in. With this right it can't hear the room.
Everybody presses Listen for themselves, with a volume of their own. The first bot that uses it plays music from a folder
or a radio station, on the computer of whoever adds it.

It's one part for all sounds: music and radio, jingles, game sounds, short notices, a bot's own voice.

**The main idea.** People can already share only the sound of a program, and others press Listen (`voice.listen.v1`). A
bot's sound is one more of those. So apps from 0.0.9 on show and play it without an update: silent until pressed, own
volume, quieter while people talk, one sound at a time, blocks respected. *Not checked:* it's read in the code, and nobody
has tried an older app yet.

## How it works

**A place, not a seat.** A bot in a room has a *place*. It isn't one of the 25 people, has no microphone or tile, and
doesn't keep a call or a temporary room open. The server keeps places in memory, beside the only-sound shares.

**A bot may join when all of this is true.** It's asked as the bot joins, whenever something about it changes, and again
every 15 seconds:

1. its app has the scope `voice:speak`, which an admin said yes to, and isn't an agent's;
2. someone who manages apps said yes for **this room**;
3. the bot itself may join and speak there, by the same rules as a person: private rooms, roles, being
   kept out of a room and lockdowns count;
4. the app is on, and its token is still the one it came with.

As it joins, somebody has to be in the room. Only voice rooms in a workspace: never calls between friends or in group chats.

**What the bot gets** is a pass for the media server, good for 60 seconds: this one room, publish from one source
(`screen_share_audio`), subscribe to nothing, no data, no change of its name. At its 15-second look the server takes out a
bot that has no place, has more than one track, has a track that isn't sound from that source, or may subscribe.

**A bot's pass for the call never lets it subscribe.** There is no switch for it, so none can be set by mistake. What tells
the media server about people's rights always lets them hear, so it's never used for a bot. LiveKit gives data that's sent
to everyone in a call to a bot too, whatever its pass says. So our apps never send that: a shared terminal's packets are
addressed to those who watch it.

**What the bot learns** from our API: whether somebody is in the room, whether anybody listens to it (yes or no), and whether
somebody who just used it, or who listens to it, is in the room, so that it can take a command only from those. Of others it
isn't told, however it asks. The media server tells everyone connected to a room more than that: who else is there, and when
they talk. So the app says so before anyone approves the scope.

| What happens | Then |
|---|---|
| The bot's computer goes away | Its place ends at the next look after the media server noticed |
| It comes back | It joins again by itself. Who listened presses Listen again, or their app does it for them |
| The last person leaves | The place ends after a minute, and the bot is told `empty` |
| Our server restarts | The bot is taken out and joins again: a gap of some seconds |
| A moderator sends it out, also up to a minute after it left | It can't come back to this room for 10 minutes, or until the server restarts |
| It does more than play its one sound | The same |
| The admin takes the yes back, or turns the app off | Out at once |
| Whoever holds its token, or made the app, is banned | Out at once. **Make a new token too:** the old one still does whatever else the app may |
| They leave, or are removed without a ban | It plays on. The admin's list says that whoever holds the token isn't here any more, to those who may see bans |

**Who can stop it.** You, for yourself: Stop listening. Whoever may take people out of a call sends it out, which is in the
audit log. An admin takes the yes back.

**Blocks.** Block the bot and you can't listen to it. Someone who blocked somebody else isn't touched: the sound is the
bot's, not of the person who chose the song.

**Limits.** At most 2 bots in a room, one bot in at most 4 rooms, and 20 times a minute of joining or changing what's said
to play. The media server can't cap a sender's bitrate by its pass, so the bot kit keeps to 128 kbit/s and the server can't
force it.

**Agents don't get it.** An agent's rights are messages and docs, and nothing else can be asked for one.

## Interfaces

The routes, frames and refusals are described where they're defined, in `crates/protocol/src/bot_voice.rs`. In short:

| Who | What |
|---|---|
| Bots, with `voice:speak` | `GET /v1/bot/voice`, `PUT` and `DELETE /v1/bot/voice/{channel}`, `POST /v1/bot/voice/{channel}/here` |
| Bots, on their connection | `voice.room` (may it play there, is anyone there, does anyone listen, does everybody see the room), `voice.ended` (why it's out) |
| Who manages apps | `GET /v1/installations/{id}/voice-rooms`, `PUT` and `DELETE /v1/installations/{id}/voice-rooms/{channel}` |
| Who may take people out | `DELETE /v1/channels/{id}/voice/{user}`, today's route, for a bot too |

A bot that can't come in now hears why by a code of its own: `room_empty`, `bots_full` or `too_many_rooms`. Each room
says whether everybody in the workspace sees it, so that a bot tells of no other one outside its own chat.

In the call, a sound in `voice.company` says `bot` when a bot plays it. The feature is `bots.voice.v1`, for apps and in
`features` of `GET /v1/bot/me`.

**In other languages** the pass works with any LiveKit SDK: connect with auto-subscribe off, and publish one stereo track
with the source `screen_share_audio`, named `only-sound`. The apps look for no other name.

A private room isn't named to anybody who can't see it: not to the bot, not on the admin's page and not in the audit log.
An admin who can't see a room can't allow it there either.

## For later

- A yes stays when the app loses the scope, and counts again once it has it back.
- An admin who can't see a private room can't take back the yes there. Turning the app off works.

## Slices

| | What |
|---|---|
| A | Types, scope, feature name, frames, golden files. **Built** |
| B | Places, the pass, the 15-second look, routes, the admin's yes, sending out, audit. **Built** |
| C | In the app: the line with its Bot badge, and Listen that's remembered for a bot and a room ([#742](https://github.com/EliasHanken/yapp/issues/742)) |
| D | In the app: the admin's list of voice rooms |
| E | A bot kit for sound ([#743](https://github.com/EliasHanken/yapp/issues/743)) |
| F | The music bot ([#744](https://github.com/EliasHanken/yapp/issues/744)) |
| G | An example with short sounds, and the guide ([#745](https://github.com/EliasHanken/yapp/issues/745)) |
