# Two shared screens at once

**Status: seen by Elias on 2026-12-27, for 0.0.11** ([#737](https://github.com/EliasHanken/yapp/issues/737)).
Code read at 5b7e759. Built in slices. What it costs was measured against a real LiveKit 1.14 on one
Linux computer, with small made-up pictures. Two real captures at once are **not tried** on Windows or macOS, and have to be
on both before it's released.

## What people get

Ada shares her editor and, beside it, a browser. Bo gets two tiles, "Ada's screen" and "Ada's second screen", and opens the one
he wants. Each has its own Stop on Ada's side.

## Decided here

| Question | Pick | Why |
|---|---|---|
| How many | **Two** for each person | Covers "this and that". Each more is one more capture and encoder on the sharer's computer |
| Which has the sound | **The first**, always | One person has one sound track today, and the sound of a whole screen already holds everything the computer plays. The menu of the second says so |
| Upload | The first as today: at most 6 Mbit/s and 60 frames. The second: at most **3 Mbit/s and 30 frames** | Two that move cost at most 9 Mbit/s, not 12. Resolution stays, so text is as sharp |
| Nobody watches one | It costs no upload | As today: the media server asks only for what is watched (dynacast). Measured: 0 kbit/s for both while nobody watches; 80 for the second and still 0 for the first with only the second open; 0 again once it's closed |
| Stopping the first | The second goes on, and stays the second | Moving it would take it down for those who watch it |
| Starting again | A new share takes the free place | |

## How it goes over the wire

Our wire (`share.second.v1`, optional fields only, ADR-0007):

- `VoiceStateDto.second_share`, beside `sharing` and written the same way.
- `PUT` and `DELETE /v1/voice/second-share`, as `/v1/voice/share`.
- `second` in the request that says whose share you watch, and `second_shares` in `voice.company`, so everybody sees who
  watches which.
- `second_share` when a seat is taken back after the server restarted.
- `second_screen` among the sources a pass allows. It needs the same right as a share: no new role setting.

On the media server the second is a video track called `screen-2` with **no source** (LiveKit's `UNKNOWN`), not a second
`SCREEN_SHARE`. The reason is older apps: they look for *every* `SCREEN_SHARE` track of the person they watch, so two would both
be downloaded and take turns in one picture, and stopping either would freeze it. A track without a source they never ask for
(`as_it_says` in `share/watch.rs`).

What that costs:

- LiveKit puts screen shares before cameras when a watcher's line is too slow for everything. The second is treated as a camera.
- The server took out whoever sent a track without a source. Now a *picture* without one is a second screen, for those who may
  share. *Sound* without one is still nobody's.

## Older apps and servers

| | |
|---|---|
| Older app watches | It sees the first, as before, and nothing of the second. If only the second is left, it sees no share |
| Older server | It doesn't name the feature, so "Share another" isn't offered |

## In the app

- **Share another...** is in your own share's menu, in the menus of the Share button and of the sign that you're sharing, and
  in the search. The big Share
  button stays Stop while you share one, also when only the second is left. Another then takes the first's place.
- Each has its own tile with its own Stop and Hide. Hidden is kept on the device for the first; a second begins as that. The sign lists both, with a Stop for each and Stop for all.
- Watching one doesn't fetch the other. Order, size, pop out and enlarge work for each.
- The second is called "Ada's second screen" or "Ada's second window", also for the screen reader.

## Switch what you share

Issue #976, step 1. A share that's on can show another screen or window without ending.

- **Switch** is in the line that says what you share, on your own tile and in its menu, in the menus of the Share button and of
  the line, in the search, and on ⇧⌘O (Ctrl+Shift+O). Each of the two shares has its own; with both on, the line and the key ask which.
- The track stays, so nobody has to watch again. The old one is shown until the first picture of the new one is there, and nothing
  of the old one is sent after that. If the new one can't be shown, or you cancel, the old one goes on.
- Whether the new one takes over is decided once: given up, it's never shown, and seen by everyone, it counts, however late. If
  what was shown ends by itself meanwhile (a lock, a closed window), the share is over and the new one doesn't come.
  If its capture only fails, it falls silent and the new one decides: the share is over only if that doesn't come either.
- **Stop** ends picture and sound at once, also while another is on its way.
- Sound is off after a switch until you ask for it: it would be another program's.
- Whether YAPP is in the picture is decided anew with each switch, and the line says so.
- What a share is called comes from what's shared now, in one place: the line, its menu, the tile and the picker's mark name the
  same thing at any time, also before the switch's answer is here. A screen is never called a window. With two, the menus name them,
  or say "the first share" and "the second share" where the names don't tell them apart.
- In the app's own picker nothing is picked at first, and what's shared now can't be picked. It opens
  on the tab of what's shared now, and has no tab for only sound then.
- Later: a bitrate cap that follows the size of what's shown (`RtpSender::set_parameters`). Our copy of LiveKit has all but a
  way to the sender: `transceiver()` is closed there.
- A share's bitrate cap no longer depends on the first window's size, as a screen may take its place. A small window may use
  more than before.

## Slices

1. Protocol and server. The app doesn't name the feature yet.
2. The call can fetch a second share: a share is named by person and place, not by person.
3. The call can send a second share, and the app names the feature.
4. The app shows both of one person, each in its own tile.
5. The app starts and stops the second.

## Not in it

More than two, choosing which has the sound, and one shared by two people together.
