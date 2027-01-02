# Listen together

**Status: approved by the founder** (2026-12-26), with all the picks below. All six slices are built. For 0.0.9 ([#765](https://github.com/EliasHanken/yapp/issues/765)).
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
⌘K. In YAPP's own share picker, on Windows and Linux without Wayland, it's the third tab too: "Screens", "Windows", "Only sound".

```
YAPP's own list, a dialog of its own
┌ Share only sound ─────────────────────┐
│ (•) Spotify                           │
│ ( ) Chrome                            │
│ Not here? Start playing in it first.  │
│ Look again                            │
│ Everything it plays goes to Lounge,   │
│ from all its windows and tabs.        │
│ Others see its name: "Spotify".       │
│              [Cancel] [Share sound]   │
└───────────────────────────────────────┘
```
On the Mac only what plays now is listed, and the first time ever the Mac asks whether YAPP may record its sound.
- **It looks as it opens and when you press Look again,** never by itself. What you picked stays picked if it still plays. If not,
  nothing is picked, and it says so: it's never swapped for another.
- **It goes to the call it names and to no other.** The list closes when you're moved or join another call, and a sound asked for
  one call is refused in the next.
- **What opened it shares nothing:** the second of two clicks and a key still held do nothing in it. A double-click on a row
  shares only if both clicks were on that row.
- **On Windows what's paused is listed too,** below what plays, as Windows says which programs have a sound open. There the
  list also says that programs it starts are heard too (section 4).
- **Safari isn't in the list, nor a player that isn't an app** (section 4), so on a Mac the dialog says that it can't be shared, and
  nothing more: whether the sound of its window comes along isn't known.
- **Where none can be shared** (Linux, a Mac before 14.4, Windows before 10 version 2004) the row is there, says "Not from this
  computer", and opens why, and that you can still listen. On a server from before, it says that the server needs an update.
- **It takes the right to share and to speak.** Without them there is no row.

### In the call
It has no picture, so **no tile of its own**. It's a line over the top of the sharer's tile, and the ♪ joins the label's signs, where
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
          Others see that you listen
          ♪ Ada's Spotify       (volume)  [Stop]
          You and Bo are listening
At the top of YAPP, the one line for all you share
 Ada      Sharing the sound of Spotify    Bo and Mira are listening   (i) [Stop sharing]
```
- **Before you press Listen** you read that the others see it, as with Watch: under the button in the side bar and on a tile
  with room, in the button's hint, and beside the tile while the keys are on it; a screen reader says it with the button. On
  a tile without the room, Listen opens their menu, which says it. From ⇧⌘L, the message that you listen says it.
- **Who listens** is said as who watches is (`watchers.rs`), also that it isn't known for all, or not yet.
- **The side bar has two lines at most,** what you hear first, and "1 more…" opens the list.
- **An app up to 0.0.8 can't say that it listens,** and with your screen open it plays this sound unasked. So if someone in the
  call has one, you read before you start that they may hear it, and in your line and its menu after. In the line that comes
  before the names of who listens, which give way first. While it isn't known who is in the call, the dialog says that. It says
  "The others choose whether to listen" only where that's so of everyone.
- **Over a tile it's one line,** so that it covers no face, and a face without a camera moves down by as much. A tile at least
  240 high has a second line: that the others see it, or who listens.
- **Why the others may hear nothing** (section 4) is in the same line, in orange, and its menu has the way to System Settings.

- **You're asked, it never plays by itself** (question 1). As it starts, the line in the side bar appears and is read aloud
  once: "Ada shares the sound of Spotify. Listen, button." No sound, no notification.
- **Listen lasts until that sharing ends.** A short break in the connection brings it back; the next time is a new press.
- **Your own sign is the call stage's one sign** for all you share, wherever you are in YAPP, with a Stop for each in its menu.
- **A small tile** keeps only the ♪, and its menu has Listen. **Someone you blocked** has no Listen.

### Stopping
The sharer: **Stop sharing** on the tile, in the line at the top and in the menus, or ⌘. (stop everything). It also ends by itself:

| What | Then |
|---|---|
| The program quits | Ends, and says so. The same when a browser updates itself and its parts start anew |
| The music is only paused | Goes on, silent. Nobody has to press Listen again |
| You leave, are moved, or take the call on another device; the connection is lost for good | Ends, and never starts again by itself. A short break, or our server restarting, doesn't end it |
| You lock, the computer sleeps, another user signs in | Ends, as every share does (question 5) |
| You close the window | Ends, and you read why when you're back: nothing in sight would say that it goes on. A screen share goes on, as before |
| You minimize the window, or hide the app (Cmd+H, Hide Others) | Goes on; accepted. The line at the top is out of sight until you bring the window back |
| The server no longer lets you listen, as after a block | "Ada's Spotify can't be listened to now." Not why, and not that it ended |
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

**By keyboard alone:** ⌘K "Share only sound", arrows and Enter in the list.
**⇧⌘L** (Ctrl+Shift+L) listens or stops; with several sharing it opens a list. It never starts sharing. Tab
reaches the side bar's line; Menu or ⇧F10 opens its menu, where ← and → move the slider. A screen reader says "Ada, sharing
the sound of Spotify, you're listening", and one sentence when it ends.

### Several at once
- **Two people sharing music:** both may. You hear **one at a time**: Listen on Bo's stops Ada's for you.
- **Music and a screen share you watch:** both play. Two sharers, two sliders: a game with a friend's music is fine.
- **One person has one sound.** Ada can show her screen and share Spotify; the screen then goes without its own sound, and
  its switch says "Your sound is Spotify's now, and this takes its place." Two sound tracks each would work, but nobody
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
- **The room's 6 dB, as built:** it goes by the same voice, heard in the track that someone talks aside to you in, and not by
  the sign that the key is down: holding it without a word changes nothing. That track is never turned down. It's there with
  the switch off too, which is about what's shared. Whoever let go and speaks to the room at once begins at 6 dB down.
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
- **Measured in slice 2**, the same way: the room is all the way down 0.20 s after the first sound said aside, and all the way
  back 2.1 s after the last. Through a real LiveKit, with tones, it's at half while they talk, and the word is played sample for
  sample as it came. **Still to do:** a real aside in a real call.
- **Weak spots:** a bot that plays music as its voice counts as somebody talking. With two sharers, singing from one's
  loudspeakers can hold the other's share down, if you hear only that one (86 to 89 % of the time in a made-up test). And a
  share's sound that comes 100 ms after the microphone's, with pauses in the music, dips it. Both belong in the try with
  real loudspeakers.
- The share-sound plan decided "nothing turned down automatically". This replaces that.

## 4. What can be picked, and what the systems ask

| | Which programs | Asks for | Needs |
|---|---|---|---|
| **Mac** | Programs with a sound on, in a list of our own (decided below) | "System Audio Recording", once | macOS 14.4 |
| **Windows** | Programs that have opened a sound ([audio sessions][sessions]), those playing first | Nothing | Windows 10 version 2004 to try, 11 to promise |
| **Linux** | None: listening works, sharing doesn't yet | | PipeWire, slice 6 of the share-sound plan |

**Mac: Core Audio taps, not the system's picker (#712). Decided by the founder on 26 December 2026,** after two trials that
day on macOS 27.0.1, each by one person with one player; nothing was kept or sent. Trial 4 on 27 December did the same with our own
capture (`scripts/program-sound-trial.sh`).

| | The system's picker (ScreenCaptureKit), trial 1 | [Core Audio taps][taps], trials 2 and 4 |
|---|---|---|
| From | macOS 15.2: before, nothing says which app was picked | macOS 14.2 by [the header and the sample][taps]. We promise 14.4, which [a much used example][audiocap] names |
| A player without an open window | Not in the list; its window had to be opened | Listed and heard: a program is chosen, not a window |
| Permission | None asked | Asked, in our words (`NSAudioCaptureUsageDescription`), the first time. It has [a list of its own in the settings][settings], sound without the screen |
| Refused | | Not tried. Documented: no error, only silence, and [no public way to ask][audiocap] |
| What the sharer sees | A sign on the player's window too. It looked as if the screen was shared | No sign was seen, and it didn't look like sharing the screen. Apple describes a [purple dot][dots]. So our own line has to say it |
| Still heard by the sharer | Yes | Yes |
| Mac muted | **Silent for the others** (-90 dB, -7 dB before and after) | **Not the same each time.** Trial 2: silent (-90 dB, -23 dB before and after). Trial 4, on the MacBook's own speakers: silent for the person, and as loud as before in the capture (-45 dB). So others can go on hearing it. Why trial 2 was silent isn't known; its tap and device were made differently |
| Volume turned down | Not tried | Trial 4: no difference for the others (-42 dB as usual, -44 dB turned down, -45 dB after) |
| Another program plays | Not tried | Trial 4: nothing of it is heard, with the player paused |
| Window closed, music on | -90 dB, but the player may have been quit at that step: **not known** | Goes on, as loud (-23 dB) |
| Player quit | The stream didn't end by itself | Silent, and the Mac's sound no longer knows the program: so we can tell. Trial 4: the capture ended by itself, and heard nothing of the player once it was started again |

**Why taps:** they need no open window and don't look like sharing the screen.

**Muting the Mac is no way to stop.** While it's muted others can go on hearing the program, on its own speakers too. Stop is
what ends it, and the line at the top says so while it's muted: that others can still hear it, or, if nothing comes, that they hear
nothing now. The Mac's volume changes nothing for the others. The player's own does (Spotify at about 2/5 gave -42 dB, which is
faint, against -23 dB in trial 2), and the dialog says so.
The sound of a screen or window share stays as it is, with the picker.

**Which program, without looking at all that runs:** only when you open the list, the Mac is asked which programs have a
sound on now (`kAudioProcessPropertyIsRunningOutput`). You see their names, they stay on your computer, and only the one you
pick is told to anyone. While you share one, the processes that have to do with sound are looked at twice a second, only to
tell which are that program's own: a browser starts new ones as it plays.
- **A browser plays from a helper,** which lies inside its app's bundle: it's shown by the app's name, and all the app's
  processes are shared together.
- **Safari isn't in the list.** Its pages are played by a part of macOS that any app may use, and only a private call says for
  whom. The same goes for other apps that show web pages that way, and for programs without an app, as in a terminal.
- **YAPP never is,** nor another copy of it. A copy is known by its bundle ID, so an app that has none isn't in the list
  either: it could be a YAPP built by hand. That leaves out some players started without a bundle.
- **Only the processes it was made of are in a tap.** From macOS 26 a tap goes on by bundle ID by itself: when a process of it
  ends, it takes in the next that starts with the same ID, whatever program that is. We turn that off, and share nothing where
  that isn't possible. New processes of the program are found by where they lie.

**What the sharer is told**, besides that it's on (`OnlySound::On`, `unheard`):
- **The Mac's sound is off** (`Unheard::OutputOff`): muted or all the way down, and nothing came for a
  second. It says too that only Stop ends it.
- **You don't hear it, the others do** (`Unheard::OnlyByYou`): muted or all the way down, and sound still came a second after
  that. "Your Mac is muted, but others can still hear it."
- **Nothing comes** (`Unheard::NothingComes`): the program has a sound on and so has the Mac, and in five seconds nothing was
  heard, nor ever since you began. Most likely YAPP isn't allowed: "allow it in System Settings". It's a guess, as a program can
  play silence, so it's worded as one. Once anything was heard it's not said any more.

**While it runs** (`capture/mac_programs/`) it's taken up again by itself when the Mac plays on another device or at another
rate, and when the device gives nothing any more, as may happen after sleep. A pause doesn't end it, quitting the program does.

**A locked Mac:** the app ends your screen share when the screen locks, the Mac or its screen sleeps, or another user signs in
(`share_put_away` in the app), and sharing only sound with it (question 5), also while it's only starting: the part here that
captures can't tell a lock. You read why when you're back. The screen stays on by itself meanwhile, as for a screen share.

**What changes in the app:** nothing for those who listen, nor for the server. Whoever shares gets one list in YAPP on Mac and
Windows alike, instead of the Mac's own.

**Windows.** `capture/win_sound/` takes a program instead of a window. New is the list. A browser plays from a helper
program, so we go up to the topmost with the same file name. The rules of `programs.rs` hold: not YAPP, not what
YAPP was started from, never the desktop. All asked again as it starts.

Tried on 27 December 2026 on one Windows 11 PC, through this code, with a quiet player made for it. Not yet with a browser, a
real player, or in a call heard by ear.
- **Of another program that played at the same time nothing was heard.** What the picked one started was, under another file name
  too, unless the one in between had closed. Two processes of one program gave one row, and both were heard.
- **A YAPP started from it ends it,** and the program isn't in the list any more. Quitting the program ends it too.
- **The program's volume in Windows' mixer changes what others hear,** the output's volume (80 %) didn't. Muting wasn't tried.
- **On a Bluetooth headset, that PC's usual output, only silence came,** though the player's own meter in Windows showed sound; on
  a screen's output the same player came as loud as it played. Why isn't known. After five seconds of it the app says that nothing
  comes, and to try another output. The sound of a shared window is taken the same way, so it's likely the same there.

**Protected music** may come out silent, and we don't work around that.

## 5. Protocol, server and media

Two features, both in `crates/protocol/src/company.rs`, a golden file for each type: `voice.company.v1` says who watches a
screen (#717), `voice.listen.v1` adds only sound and who listens (#713). The server's part is built.

| Piece | What |
|---|---|
| `voice.company` (a frame) | All there is to say about one call: who watches whose share, who shares only sound (`from`, `since`) and who listens to it, and whose app can't say what it watches. `from` is the program's name, 1 to 60 characters, cleaned as display names are; may be missing |
| `PUT`, `DELETE /v1/voice/watching` | `{ channel_id, user_id }`: you watch that share, or stopped; said before the picture is received. Whose it is stands in the body, as with listening, so in no log of addresses. `up_to` (1440 or 2160) if you show it so large that you can use more than 1080 lines, said anew when that changes. The frame has the most of all who watch a share, for the one who shares it and nobody else, and its app sends no more (#1064) |
| `PUT`, `DELETE /v1/voice/only-sound` | `{ channel_id, from }`, and `{ channel_id }` to stop. From the device with the seat, as shares. Needs the right to share **and** to speak, and shares' rate limit. (`/v1/voice/sound` is the soundboard's) |
| `PUT`, `DELETE /v1/voice/listening` | `{ channel_id, user_id }`, in the same room, not with a block between you; `{ channel_id }` to stop |
| `ReclaimVoiceRequest.only_sound` | So it survives our server's restart. Who watches and listens says so again |
| `ShareDto.sound` (slice 6) | `true` while a screen share has sound: the ♪ the share-sound plan left open |

- **Each request says which call it's for.** You can be moved while it's on its way. Then it begins nothing (`not_found`) and
  ends nothing in the next call, so nobody there reads what you play or whom you watch.
- **To the devices in the call only.** The first plan had this in the voice states, which whoever can read the channel gets:
  they would have seen what program you play, and to whom you listen, without being in the call.
- **In memory only,** beside the seats, and gone with them. No table, no program's name in a log, nothing in the export.
- **Media server: nothing new.** It's the `ScreenShareAudio` track passes already allow, stereo at 128 kbit/s at most. The
  track is named `only-sound`, so an app can tell it from a screen's while the voice state is still on its way.
- **It's received only when** our server says that person shares sound, the track has that name, and you pressed Listen.
  So a changed app that skips telling our server reaches nobody with an app from 0.0.9 on. Ours tells it first, and sends
  nothing on a no.
- **That is our app's rule, not the media server's.** An older app, below, or a changed one can receive the sound without
  being listed as listening. The sharer is told of the older ones, before and while they share: they're in `voice.company`'s `silent`
  (`ClientHandle::cant_say_they_watch`). Accepted (T136): what you share is open to everyone in the call.
- **In the app:** the buttons are in `desktop-gpui`'s `only_sound.rs` and `listen_together.rs`; under them `client-core`'s
  `call/only_sound.rs` and `call/listening.rs`; in `media-livekit`,
  `OwnSound::share_program` and `ShareSounds::listen`. Where the sound comes from is `ScreenSource::program_sound`, and what there
  is `ScreenSource::programs`: a tone on the drawn test screens, taps on the Mac, process loopback on Windows (section 4), and
  "not on this system yet" on Linux.

- **An app from 0.0.4 to 0.0.8 on a new server** sees and hears nothing, and has no Listen. One from 0.0.6 that watches
  Ada's screen while her music is on hears the music with it, and isn't listed as listening. Up to 0.0.3 it plays unasked, as any share's sound.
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
| 0 | Trials on the Mac, section 4. Both are done, and taps are decided | half a day |
| **1** | **Any screen share's sound gets quieter while people talk**, with its switches. No server needed; useful the day it ships | 1 day |
| 2 | The room gets quieter while someone talks aside to you, with the same part. Built | half a day |
| 3 | Server and protocol: who shares only sound and who listens, rules, threat model. Nobody sees it yet. Built | 1 day |
| 4 | Sharing only sound on the Mac, Listen everywhere (Linux too), the sign, keys, menus. Built | 2 days |
| 5 | Sharing only sound on Windows: the list of programs, the picker's tab. Built | 1–2 days |
| 6 | "Bo and Mira listen", and the ♪ on a screen share before you watch it (`ShareDto.sound`). Built | half a day |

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
shares; ⇧⌘L only listens.

**Decided after the trials** (founder, 2026-12-26): the Mac's sound comes from Core Audio taps, not from the system's picker,
and it's neither sure nor promised that the others hear nothing while the sharer's Mac is muted (section 4).

[smtc]: https://learn.microsoft.com/en-us/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmanager
[sessions]: https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionmanager2
[taps]: https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
[audiocap]: https://github.com/insidegui/AudioCap
[settings]: https://support.apple.com/guide/mac-help/control-access-screen-system-audio-recording-mchld6aa7d23/mac
[dots]: https://support.apple.com/en-gb/guide/mac-help/mchl50f94f8f/mac
[spotify]: https://www.spotify.com/us/legal/user-guidelines/
[youtube]: https://www.youtube.com/static?template=terms
[apple]: https://www.apple.com/legal/internet-services/itunes/us/terms.html
