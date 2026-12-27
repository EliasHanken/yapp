# Listen together

**Status: approved by the founder** (2026-12-26), with all the picks below. Slice 1 is built (section 3). For 0.0.9 ([#765](https://github.com/EliasHanken/yapp/issues/765)).
Code read on `feat/share-sound-on` at 7aee767c, which this builds on. **To verify** marks what nobody has tried;
sizes are guesses.

**The short answer:** in a call you share the sound of one program, without a picture. Whoever wants to presses
**Listen**. Each has a volume of their own, and it gets quieter while somebody talks. Most of it exists since
[sound in a screen share](2026-12-22-share-sound.md): the capture, the stereo track, the volume. New are a way to start it
without a picture, a sign in the call, and the quieting, which works for a screen share's sound too and comes first.

**YAPP never streams, stores or fetches music.** It passes on what your computer plays, as it does for a screen share.
**A failure if** someone hears music they didn't ask for, if sound is sent that the sharer isn't shown, if anyone hears
their own voice come back, or if you have to say "turn it down" to be heard.
**Left out:** the whole computer's sound without a picture, a common queue, play and pause for others, the song's name,
keeping everyone to the same beat.

## 1. What you see and press

### Starting it
**Share only sound…** is in the call's More menu, in the menu of the share button (right-click, Menu key or ⇧F10) and in
⌘K. On Windows it's also a third tab in YAPP's own share picker.

```
Windows, YAPP's list                            Mac: the system's own picker, for one app
┌ Share ────────────────────────────────┐       Then, before anything is sent:
│ Screens   Windows   [Only sound]      │       ┌ Share the sound of Music? ────────────┐
│  ♪ Spotify        playing now         │       │ Everything it plays goes to Lounge.   │
│  ♪ Chrome         playing now         │       │ Others see its name: "Music".         │
│    Vlc                                │       │ Use headphones, or others may hear    │
│ Everything it plays goes to Lounge,   │       │ it twice.                             │
│ from all its windows and tabs.        │       │              [Cancel]  [Share sound]  │
│ Others see its name: "Spotify".       │       └───────────────────────────────────────┘
│ Not here? Start playing in it first.  │
│                      [Share sound]    │
└───────────────────────────────────────┘
```

### In the call
It has no picture, so **no tile of its own**. It's a line on the sharer's tile, and the ♪ joins the label's signs, where
[the call stage](2026-12-25-call-stage.md) has "sharing".

```
Not listening           Listening               The sharer's own tile
┌───────────────┐       ┌───────────────┐       ┌───────────────┐
│      Ada      │       │      Ada      │       │      You      │
│ ♪ Spotify     │       │ ♪ Spotify 70 %│       │ ♪ Spotify     │
│   [Listen]    │       │ [Stop listen.]│       │ [Stop sharing]│
│ Ada ♪         │       │ Ada ♪         │       │ You ♪         │
└───────────────┘       └───────────────┘       └───────────────┘

Side bar, on the call's card, wherever you are in YAPP
 others   ♪ Ada shares Spotify            [Listen]
          ♪ Ada's Spotify  ▂▃▅▁ 70 %      [Stop listening]
 Ada      Sharing the sound of Spotify    [Stop sharing]
          in Lounge, Bo and Mira listen
```

- **You're asked, it never plays by itself** (question 1). As it starts, the line in the side bar appears and is read aloud
  once: "Ada shares the sound of Spotify. Listen, button." No sound, no notification.
- **Listen lasts until that sharing ends.** A short break in the connection brings it back; the next time is a new press.
- **Your own sign is the call stage's one sign** for all you share. Until its slice 3 is merged, it's today's bar on top.
- **Under 96 x 54** a tile keeps only the ♪; pressing it, or its menu, has Listen. **Someone you blocked** has no Listen.

### Stopping
The sharer: **Stop sharing** on the tile, in the side bar and in the menu, or ⌘. (stop everything). It also ends by itself:

| What | Then |
|---|---|
| The program quits | Ends, and says "Spotify closed" |
| The music is only paused | Goes on, silent. Nobody has to press Listen again |
| You leave, are moved, or take the call on another device; the connection is lost for good | Ends, and never starts again by itself. A short break, or our server restarting, doesn't end it |
| You lock, the computer sleeps, another user signs in | Ends, as every share does (question 5) |
| A mute for everyone | Silent until it ends, as a share's sound. Your own mute and deafen don't touch it |

### Volume, right-click and keys
The slider is `share_volume.rs`'s, 0 to 100 %, 70 % at first, remembered per sharer on this device, for what they share
with or without a picture. Weak spot: turn Ada's game down, and her music is down too.

| Row in the sharer's menu, on tile and line | Someone's | Yours |
|---|---|---|
| Listen / Stop listening (⇧⌘L) | yes | |
| Volume of the sound (slider) | while listening | |
| Quieter while people talk (check) | while listening | |
| Share another program's sound… | | yes |
| Stop sharing the sound (red, last) | | yes |

**By keyboard alone:** ⌘K "Share only sound", arrows and Enter in the list (**to verify** for the Mac's own picker).
**⇧⌘L** (Ctrl+Shift+L, free today) listens or stops; with several sharing it opens a list. It never starts sharing. Tab
reaches the side bar's line; Menu or ⇧F10 opens its menu, where ← and → move the slider. A screen reader says "Ada, sharing
the sound of Spotify, you're listening", and one sentence when it ends.

### Several at once
- **Two people sharing music:** both may. You hear **one at a time**: Listen on Bo's stops Ada's for you.
- **Music and a screen share you watch:** both play. Two sharers, two sliders: a game with a friend's music is fine.
- **One person has one sound.** Ada can show her screen and share Spotify; the screen then goes without its own sound, and
  its switch says "Your sound is Spotify's. Use this window's instead?" Two sound tracks each would work, but nobody
  could tell which slider is which.

## 2. What can be said about what's playing

**The program's name, and nothing more** (question 3). It's the one you picked, shown to you first with who will see it.

- **No window titles.** A browser's title is the page you're on. The Mac's picker gives us the app only, and the list on
  Windows is made of programs, so no title is read even on your own computer.
- **No song title.** Windows can tell programs what plays ([media sessions][smtc]), but for a browser that would name
  whatever video is open. On a Mac we know of no public way.
- **People tell each other in the chat.** A line you type yourself ("Friday mix") can come if it's missed.

## 3. Quieter while people talk

**On each listener's own computer.** Nothing is asked of the sharer or the server, and no one else's sound changes.

| | Pick | Why, and its weak spot |
|---|---|---|
| Who counts as talking | Anyone you hear, by listening to their voice as it's played (`even/speech.rs`) | It's in step with the voice and needs a pitch, so typing doesn't count. LiveKit's own list comes every 100 ms and loses steady voices. Weak spot: humming counts |
| Not counted | People you muted, YAPP's own sounds, yourself | Your own voice doesn't need room in your ears |
| How much | 12 dB down: a quarter of your volume | Still there, and out of the way |
| Down | Begins after 0.1 s of voice, takes 0.15 s | A cough doesn't pull it down. The very first syllable is over the music |
| Back | Waits 1.5 s after the last word, then takes 1.5 s | It doesn't pump between words or sentences. 1 s was too short: it came up 3 dB in a pause of 1.4 s |
| Switch | "Quieter while people talk", in the menu and in Settings › Voice; one for sound only, one for screen shares, on this device | Both on at first (question 2) |

**One part for everything that steps back** (`crates/media-livekit/src/quieter.rs`), so [side talk](2026-12-22-side-talk.md)'s
"the room gets quieter" isn't built twice. What someone shares steps back 12 dB when anyone you hear talks, aside to you or
to the room; the room's voices step back 6 dB, as side talk decided, when someone talks aside to you.

- It works in the playout, just after your own volume (`share::sound::Playing`, `even::Own`): before the mix, so the
  echo canceller knows what is played, and it's the same in a direct one-to-one call.
- The voice detector runs only with "Everyone equally loud" on today; now for this too, while a share is heard. It changes
  no voice.
- **The sharer's own music doesn't get quieter for them:** their player plays it, not YAPP. The hint about headphones
  stays, and we don't touch the player's volume, as that could change what everyone hears.
- **The trap:** Ada plays through loudspeakers, her microphone hears the singer, and the music turns itself down for
  everyone. It does happen (slice 1, a voice track with music 20 dB fainter than the share), so the sharer's voice counts
  only while it's at most 14 dB fainter than what they share. Nobody else's is held to that.
- **Measured in slice 1**, on recorded talk and made-up sounds, without a sound card (`quieter/tests.rs`): it begins to go
  down 0.13 s after the first sound and is all the way down after 0.28 s; it begins to come back 1.4 s after the last sound
  and is back after 2.9 s, by at most 2 of 10,000 from one sample to the next. A voice at -40 dBFS counts as one at -22 does.
  The sharer's voice at -24 dBFS counts over music at -14, and one at -28 doesn't: then the music stays as loud. **Still to
  do:** real music and real talk, with loudspeakers beside a microphone.
- **Weak spots:** a bot that plays music as its voice counts as somebody talking. With two sharers, singing from one's
  loudspeakers can hold the other's share down, if you hear only that one (86 to 89 % of the time in a made-up test). And a
  share's sound that comes 100 ms after the microphone's, with pauses in the music, dips it. Both belong in the try with
  real loudspeakers.
- The share-sound plan decided "nothing turned down automatically". This replaces that.

## 4. What can be picked, and what the systems ask

| | Which programs | Asks for | Needs |
|---|---|---|---|
| **Mac** | Any app the system's picker shows, the whole app | Nothing new expected: the picker is the consent (**to verify** on an account without the grant) | macOS 15.2, as for a window's sound: before that nothing says which app was picked, or that it closed |
| **Windows** | Programs that have opened a sound ([audio sessions][sessions]), those playing first | Nothing | Windows 10 version 2004 to try, 11 to promise |
| **Linux** | None: listening works, sharing doesn't yet | | PipeWire, slice 6 of the share-sound plan |

**Mac.** `capture/mac.rs` asks the system's picker for a window or a display today; now for one app. The same second stream
as `capture/mac_sound.rs` takes only the sound, YAPP always left out; its 2 x 2 picture is thrown away as now.
To verify first, in half a day: (1) Is a player with no window open in the picker at all? (2) The system will probably
show its screen-sharing sign, though no picture is sent: does it frighten? (3) Is the sound taken before the computer's
volume, so that Ada can mute her speakers and others still hear?

If the picker fails on the first, the other way is Apple's [Core Audio taps][taps] (macOS 14.4, **to verify**): a list of our own and
no sign of a shared screen, but a new permission with its own prompt, and new code. Not both.

**Windows.** `capture/win_sound/` takes a program instead of a window. New is the list. A browser plays from a helper
program, so we go up to the topmost with the same file name. The rules of `programs.rs` hold: not YAPP, not what
YAPP was started from, never the desktop. All asked again as it starts.

**Protected music** may come out silent, and we don't work around that.

## 5. Protocol, server and media

Two features, both in `crates/protocol/src/company.rs`, a golden file for each type: `voice.company.v1` says who watches a
screen (#717), `voice.listen.v1` adds only sound and who listens (#713). The server's part is built.

| Piece | What |
|---|---|
| `voice.company` (a frame) | All there is to say about one call: who watches whose share, who shares only sound (`from`, `since`) and who listens to it, and whose app can't say what it watches. `from` is the program's name, 1 to 60 characters, cleaned as display names are; may be missing |
| `PUT`, `DELETE /v1/voice/watching` | `{ user_id }`: you watch that share, or stopped; said before the picture is received. Whose it is stands in the body, as with listening, so in no log of addresses |
| `PUT`, `DELETE /v1/voice/only-sound` | From the device with the seat, as shares. Needs the right to share **and** to speak, and shares' rate limit. (`/v1/voice/sound` is the soundboard's) |
| `PUT`, `DELETE /v1/voice/listening` | `{ user_id }`, in the same room, not with a block between you |
| `ReclaimVoiceRequest.only_sound` | So it survives our server's restart. Who watches and listens says so again |
| `ShareDto.sound` (slice 6) | `true` while a screen share has sound: the ♪ the share-sound plan left open |

- **To the devices in the call only.** The first plan had this in the voice states, which whoever can read the channel gets:
  they would have seen what program you play, and to whom you listen, without being in the call.
- **In memory only,** beside the seats, and gone with them. No table, no program's name in a log, nothing in the export.
- **Media server: nothing new.** It's the `ScreenShareAudio` track passes already allow, stereo at 128 kbit/s at most. The
  track is named `only-sound`, so an app can tell it from a screen's while the voice state is still on its way.
- **It's received only when** our server says that person shares sound, the track has that name, and you pressed Listen.
  So a changed app that skips telling our server reaches nobody. Ours tells it first, and sends nothing on a no.
- **In the app:** `client-core`'s `call/share.rs` gets a second thing you can have on, with the same life. In
  `media-livekit`, `OwnSound` can be offered a source without a share, and `ShareSounds` gets "listening" beside "open".

- **An app from 0.0.4 to 0.0.8 on a new server** sees and hears nothing, and has no Listen. One from 0.0.6 that watches
  Ada's screen while her music is on hears the music with it. Up to 0.0.3 it plays unasked, as any share's sound.
- **A new app on an old server** has no Share only sound…; ⌘K says "This server needs an update". The quieting works there.

**Cost, worked out:** about 150 kbit/s, 67 MB an hour, for each listener, and the same once for the sharer. Ten listeners
for three hours: 2 GB from the server. Who doesn't listen receives nothing.
**Not at the same instant:** all hear it a fraction of a second after the sharer, not all alike. Not for singing together.

## 6. Privacy and the threat model

- **More than you meant to share:** a browser's other tabs, a messenger's pings, another call. So one program, its name said
  before and while it's on, Stop always in sight, and never remembered for the next time.
- **What others learn about you:** that you listen, and to whom (question 4). Pressing nothing tells nobody.
- **Loud or nasty sound:** only who pressed Listen hears it, at their volume. A moderator's mute for everyone stops it.
  The media server could hear it, as it could the call: there's no end-to-end encryption yet.

Threat model rows it touches:
- **T22**, media passes and shares: sound without a picture, when it ends, and that apps play it only on our server's word.
- **T84**, hosting voice: a mute for everyone silences it, a move ends it. **T16**, blocks: no Listen between the two.
- **T99**, side talk: the quieter room. It shows nobody anything new.
- **A new row**, next free number: a program that gives away more than thought, a name that poses as something else, sound
  sent without our server being told, who sees that you listen.

**Music services have terms of their own.** Read on 26 December 2026; this isn't legal advice:
- [Spotify][spotify]'s guidelines don't permit "redistributing", "broadcasting, or making available to the public".
- [YouTube][youtube]'s terms are for personal, non-commercial use, and rule out streaming its music publicly.
- [Apple][apple]'s allow use "only for personal, noncommercial purposes", and not to "share, or distribute" the content.

**What isn't known:** whether a private call among friends counts as any of these, whether an open community's room does,
what rights holders or each country's law say, and whether a service would act against its user or against whoever runs a
server. We found no text that says it's fine. So YAPP names no service in its own words or pictures (here they're examples), doesn't promise that
any works, and the picker is for "a program's sound", not "your Spotify". Before YAPP is advertised with
this, someone who knows the law should look.

## 7. Slices

| # | What people get | Size |
|---|---|---|
| 0 | Trial on the Mac: the three questions in section 4. Picker, or taps | half a day |
| **1** | **Any screen share's sound gets quieter while people talk**, with its switches. No server needed; useful the day it ships | 1 day |
| 2 | The room gets quieter while someone talks aside to you, with the same part | half a day |
| 3 | Server and protocol: who shares only sound and who listens, rules, threat model. Nobody sees it yet. Built | 1 day |
| 4 | Sharing only sound on the Mac, Listen everywhere (Linux too), the sign, keys, menus | 2 days |
| 5 | Sharing only sound on Windows: the list of programs, the picker's tab | 1–2 days |
| 6 | "Bo and Mira listen", and the ♪ on screen shares | half a day |

Order: 0.0.8's share sound first. Slice 4 is best after the call stage's slice 3 (one sign, menus on tiles), and can go
into today's bar if that waits. If 0.0.9 gets full, 6 goes first, then 5.

**Tests without real sound** (`TestPattern`'s tone, `Headless` ears, made-up voices), each seen failing first:
- **Quieting:** a voice over a share: the tone is 12 dB lower within 0.3 s, back 3 s after, the voice untouched. Gaps under
  1 s don't pump. A click, typing, someone you muted, the switch off, faint music in the sharer's microphone: no change.
  The same with Everyone equally loud on and off. An aside to you: tone 12 dB, room 6 dB, the whisper untouched.
- **Listening:** nobody pressed: not one packet arrives. A track our server doesn't know of isn't played. Listen on Bo's
  while hearing Ada's: Ada's stops.
- **Ending:** muted for everyone, moved, locked, program gone: as in section 1, on the server too.
- **Protocol:** names with hidden characters, too long, empty; old app and old server, from golden files.

**Needs real computers, and ears:** the Mac trial; that YAPP's own sound stays out with an app picked (two computers,
headphones, every other YAPP closed); a Windows 11 PC with a browser and a player; loudspeakers beside a microphone; and
the quieting's numbers, tried by the founder and a friend with real music and real talk before slice 1 is called done.

## 8. What the founder decided (2026-12-26: every pick)

1. **Does music play by itself for everyone in the call?** (a) No, each presses Listen. (b) Yes, with a way out.
   (c) A setting: "Listen by itself in this room". *Pick: (a)*, as with Watch: no surprise in your ears, and no data for who
   doesn't want it. Weak spot: Ada starts a song and at first nobody hears it. (c) can come later.
2. **Is the quieting on from the start?** (a) For music and for screen shares. (b) Only for music. (c) Off. *Pick: (a)*:
   it's what makes both bearable in a call. Weak spot: in a film watched together, every comment dips the film; one
   press in its menu ends that for screen shares.
3. **Do the others see which program it is?** (a) Yes, its name. (b) Only "Ada shares sound". *Pick: (a)*: you know what you
   say yes to. Weak spot: a program's name can be private too; you see what they'll see before you share.
4. **Does everyone see who listens?** (a) Yes, by name. (b) Only the sharer. (c) Nobody. *Pick: (a)*: without it it's a radio,
   not together. Weak spot: some feel watched, or that they ought to listen.
5. **Does the music stop when the sharer locks their computer?** (a) Yes, as every share. (b) It goes on, as there's no
   picture to leak. *Pick: (a)*: one rule for all you send, and nothing goes out from a computer nobody sits at. Weak spot:
   get a coffee, lock the screen, and the music is gone for all. So the screen must stay on by itself while you share only
   sound too, as `awake.rs` does for a screen share on Mac and Windows; that costs a laptop's battery.

**Decided here:** no tile; one sound per person; one music at a time in your ears; the volume shared with their screen
shares; ⇧⌘L only listens; the Mac's picker before taps.

[smtc]: https://learn.microsoft.com/en-us/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmanager
[sessions]: https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionmanager2
[taps]: https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
[spotify]: https://www.spotify.com/us/legal/user-guidelines/
[youtube]: https://www.youtube.com/static?template=terms
[apple]: https://www.apple.com/legal/internet-services/itunes/us/terms.html
