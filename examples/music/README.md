# Music

A bot that plays music in a voice room: songs from a folder on your computer, and radio stations
you chose. Whoever is in the room picks what plays. Everybody presses **Listen** for themselves,
with a volume of their own.

**It never listens.** It has no way to hear the room.

| In the voice room's chat | |
|---|---|
| `/play paper lanterns` | a song by its name |
| `/play something calm` | everything with "calm" in its name, artist or folder |
| `/play Harbour FM` | a station |
| `/play` | goes on after a pause |
| `/pause`, `/skip` | also as buttons on the card |
| `/stop` | ends it, forgets what's next and leaves |
| `/queue` | what plays and what's next |
| `/songs` | what there is |

One person has at most 20 songs waiting. When nobody has listened for five minutes, or nobody is
there, the bot forgets the queue and leaves, until somebody writes `/play` again.

The panel **Music** shows the same on a page beside a chat, with folders and stations to press. It
shows a room only if you name it as `room` in `music.toml`, and only while everybody in the
community can see that room: never a private one, or one that somebody is kept out of. That needs
a server newer than 0.0.15: with an older one the page shows no room.

| File | What's in it |
|---|---|
| `music.toml` | Your folder and stations. |
| `src/library.rs` | Finds the songs, by name and by loose words. |
| `src/sound/` | Reads MP3 and WAV, and brings them to the room's rate. |
| `src/radio/` | Stations, with what they may not do to your network. |
| `src/jukebox.rs` | What plays in each room, and what's next. |
| `src/asking.rs` | Who is in the room, without asking too often. |
| `src/page.rs` | The card and the page. |

## Run it

Put MP3 or WAV files in `songs`, in folders if you like: `songs/Calm/Ada - Low tide.mp3`.

```sh
cd examples/music
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

An admin then turns on the voice rooms it may play in: Details, Apps, Music, Voice rooms. Join
one of them and write `/play` in its chat.

**Play what you may play for others.** Owning a song isn't always the right to play it to a room,
and passing on a station may need a licence. The bot takes nothing out of Spotify, YouTube and the
like: their rules forbid it.

## What's not in it yet

Ogg and FLAC files, AAC stations, covers, and votes to skip.

- `room` in `music.toml` is a name. If that room goes and another one that everybody sees gets its
  name, the page shows that one.
- A mistake in a line of `music.toml` with an address in it is told by the line's number alone.
- Songs are found when the bot starts. A folder in it that's exchanged for a link afterwards is
  followed.
- Which computers a station can't lead to, and which it still could: `src/radio/public.rs`.

## Make it yours

Tell your AI what to change, here in this folder: "let three people vote to skip", "play a jingle at
eight", "only admins may skip". Unlike the other examples it runs only from this repository for
now, as the voice kit needs the WebRTC that's built here: make a copy of the whole repository and
change it in there.
