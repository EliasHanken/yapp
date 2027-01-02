# Sound in a screen share

[Clips](2026-12-22-clips.md) and [game share](2026-12-22-game-share.md) both wait for this. Our code
was read on main at b81efc00. **To verify** marks what nobody has tried, **estimate** what was only
calculated. What has been built since is under [As built](#as-built).

**The short answer: build it, the Mac first, in about four days.** Game share guessed one day; that
was too low, because the listening side needs work too. The server nearly allows it as it is. One fact
changes what we promise: **macOS gives the sound of a whole app, never of one window.** Share one
browser window, and a video or a call in another window of that browser is heard as well.

## What you do and see

1. Ada shares a window. Its app's sound goes along, and the bar names the app. One click turns it off.
2. Ada shares a whole screen. Sound is **off**, and a click turns it on for everything but YAPP.
3. Bo sees a ♪ on Ada's share, and hears it only after opening it. The slider is Bo's own: it changes
   nothing for others, and is remembered for Ada's shares on Bo's computer.
4. Ada never hears anything new. Nobody hears the call twice.

```
Ada   You're sharing Hades              [ ♪ Sound of Hades: on ]   [ Stop ]
      You're sharing Screen 1           [ ♪ Sound: off ]           [ Stop ]
        └ on: "Everything this computer plays is shared, except YAPP."
Bo    Ada's screen ♪                    [ ♪ ▂▃▅▁▁  70 % ]  [ Enlarge ]  [ Close ]
```

**Goals:** a game or film sounds as it does for the sharer; voices stay clear; nobody shares sound
without seeing it.
**Left out:** sound without a picture, choosing several apps, turning the game down by itself when
someone speaks, surround.
**A failure if** anyone hears their own voice come back, if sound is shared that the bar doesn't show,
or if voices break up because a game is loud.

## What each system can do

| | One app's sound | Everything but YAPP | Our build today | Needs |
|---|---|---|---|---|
| **macOS** | Yes, [always the whole app][w155] | Yes: [`excludesCurrentProcessAudio`][excl], macOS 13 | Our own ScreenCaptureKit code, picture only (`capture/mac.rs`) | Switches on the stream we already have. No new crate |
| **Windows** | Yes: [a program and those it started][loop] | Yes: the same call, turned round | LiveKit's capturer, picture only (`capture/desktop.rs`) | Build 20348 or later, in practice Windows 11 (**to verify**). More features of the `windows` crate we have |
| **Linux** | Not from the sharing portal: [its page][portal] has no word on sound | Not simply | X11 or the portal, picture only | PipeWire directly: a new crate, so a yes from the founder |

- Older Windows, and any system where this fails, shares **without** sound and says so.
- **Linux's easy way is ruled out:** recording what the speakers play would include the call, and
  everyone would hear themselves. An [OBS add-on][obs] shows that one app can be recorded through
  PipeWire (0.3.62 or later), so it's possible, but it's a job of its own.
- A program that plays nothing gives [silence on Windows][sample], not an error. We expect the same on
  macOS (**to verify**).

## Your own call never goes back in

This is the rule that can't break. Three layers:

1. **The system leaves YAPP out.** Everything YAPP plays, voices, cues and other people's shares, comes
   from one program (LiveKit's playout and `cpal`), so leaving out our program leaves out all of it.
   Then two people can share with sound and watch each other without a loop.
2. **Sharing YAPP's own window has no sound.** The switch is off and can't be turned on.
3. **If YAPP can't be left out, there's no sound at all.** Never "everything" as a fallback.

**To verify on a Mac:** that the switch also works with a filter from the system's picker, which is what
we use, and that sound needs no extra permission there. **On Windows:** a browser opened by a link in
YAPP may count as started by YAPP, and would then be silent.

**What this doesn't solve:** a *second* call app is just another app. On a whole screen it's shared with
the rest, which is why that starts off.

**Loudspeakers.** If Ada plays the game out loud, the microphone hears it, as it does today; now Bo
would hear it twice. Our echo canceller only knows what YAPP plays, so it can't remove a game. The bar
says "Use headphones, or others may hear this twice" the first time. Giving the canceller the shared
sound as well could fix it properly: later, and only if tests show the need.
For Bo there's no problem: the share plays through YAPP, so Bo's echo canceller knows it.

## Ways to build it

| Way | Verdict |
|---|---|
| **A track of its own** (`ScreenShareAudio`), next to the picture | **Picked.** Own volume, own quality, off when nobody opens it. LiveKit's SDK describes exactly this (`platform_audio`, "Combining with NativeAudioSource") |
| Mix it into the microphone | No volume of its own, and noise suppression would eat the music |
| A virtual sound card to install | Works for every app, but it's a driver on people's machines |

## How it works

- **Capture, macOS:** `setCapturesAudio`, 48 kHz, two channels, our own sound excluded, and a second
  output on the same `SCStream`. `did_output` ignores everything but pictures today.
- **Capture, Windows:** a WASAPI client with the program's id, found from the shared window; for a
  screen, our own id, left out.
- **Sending:** a stereo `NativeAudioSource` with echo cancellation, noise suppression and automatic gain
  **off**; Opus at 128 kbit/s (LiveKit's `MUSIC_HIGH_QUALITY_STEREO`), without the doubled packets and
  pauses in silence that voices use. The same `stream` name as the picture, so the receiver can keep
  them together (**to verify**).
- **Listening:** `Watchers::published` and `hear_everyone` take in *all* audio as soon as it's sent. That
  must change first: a share's sound is received only while its picture is open, you aren't deafened,
  and its volume isn't zero.
- **Volume:** a `PlayoutProcessor` on that track, the hook "Everyone equally loud" uses. It runs before
  the mix, so the echo canceller still sees what's really played. 0–100 %, 70 % to begin with, kept on
  the device.
- **Everyone equally loud** leaves it alone already: `is_voice` is true for microphones only. A game's
  quiet and loud parts stay as made.
- **Speaking rings:** LiveKit looks at [microphone tracks](2026-12-22-side-talk.md) only, so a game
  shouldn't light Ada's ring (**to verify** with a test).
- **Protocol, `share.sound.v1`:** `sound: true` or `false` in `ShareDto` and `StartShareRequest`; turning
  it on or off is the same request again, and `since` stays. With an older server the app sends none.
- **Who may:** whoever may share **and** speak. `media/mod.rs` asks only for `share_screen` today, so
  someone muted for everyone could still be heard through a share. One line in `SOURCES` closes that.
- **Older apps** would play the sound without opening the share, at full volume. So listening ships
  **one release before** sending.

### As built

Sending is on in every build from 0.0.8, on macOS and Windows. Listening has been in every release
since 0.0.6; 0.0.4 and 0.0.5 leave a share's sound alone, and only apps up to 0.0.3 would play it unasked.

- **Off until you turn it on, for every share**, a window's too: question 1 below is still the
  founder's, and off is the answer that can't share too much meanwhile. The switch is in the bar that
  says you're sharing. Where YAPP has a picker of its own (Windows), it's there too, off each time.
- **In stereo, at 128 kbit/s at most**, without echo cancelling, noise suppression, gain or pauses, and
  "Everyone equally loud" leaves it alone. LiveKit's SDK (0.13) can't announce a track as stereo, so our
  copy of it reads the server's answer as asking for two channels, for this track only
  (`third_party/README.md`). Apps already out offer to receive two, so they should hear it so.
- **Its volume for you** is a slider in the sharer's menu while you watch: a right-click or the Menu key
  on the share, and a button where it's enlarged. It begins at 70 %.
- **It ends when nobody is there:** locking, sleep and switching user end the whole share, the sound with
  it. When only YAPP's window is closed, both go on.
- **It ends with the picture,** also when a reconnect can't bring that back.
- **What goes along is said before it's on,** under the bar's line and with the switch.
- **Your own mute and deafen leave it alone:** they're about your voice and your ears. A mute for
  everyone stops it until that ends.
- **The ♪ for whoever watches** (`share.sound.v1`) stands after the name on the share's tile, before you
  open it and after, with "With sound" in words. It's there only while the sound is in the call: not while
  it starts, nor while a mute for everyone holds it back. The second of two shares never has one. Without
  the ♪ a share may still have sound, if the sharer's app or the server is from before this.
- **Not built:** Linux, which says so.

**macOS**

- **A second `SCStream` for the sound**, with the filter the picture has, instead of switches on the
  picture's: it's started when you turn it on and stopped when you turn it off, so nothing is captured
  before, and no trouble with it touches the picture. The system may count it as another capture
  (**to verify**).
- **A game's window is a program of its own**, so its sound goes along with a whole screen, and the words
  there say so. The call plays in YAPP's own program and stays out.
- **A window's sound needs macOS 15.2.** Before that macOS doesn't say which window was picked, so nothing
  notices it close, and its app would be heard on. A whole screen has its sound from 14.4.

**Windows**

- **The picture stays LiveKit's capturer**; the sound is our own WASAPI client (`capture/win_sound/`),
  started when you turn it on.
- **A program YAPP was started from has no sound to share.** Windows gives a program's sound with that of
  everything it started. Share the terminal or the launcher you opened YAPP from, and the call would
  come along. What we came from is looked at as YAPP starts, while one in between (an installer) is
  still there. The desktop (Explorer) starts nearly everything, so it never has any. The bar says
  "This window's sound can't be shared" where the switch would be. Weak spot: opened by the browser
  that downloaded it, YAPP can't share that browser's sound until YAPP is started again.
- **A whole screen leaves out what YAPP started too.** A browser that wasn't running and was opened by a
  link in YAPP may be silent in it (**to verify**), and the words there say so. Sharing the browser's window has its sound.
- **An app from the Store** draws inside a window of Windows' own; the app itself is looked up.
- **The name in the bar is the file's**, "Chrome" for `chrome.exe`. The proper name is inside the file;
  look again if a game's file name says nothing.
- **Before Windows 10 version 2004 there is no such capture**: the picker and Settings say so. From then
  on it's tried, though Microsoft promises it only from build 20348; where it doesn't start, the bar says
  that Windows 11 can, and the share goes on without.
- **Not heard on a real PC yet.** Tests on GitHub's Windows show what it asks Windows for, that it answers
  and that it ends; they have no sound card.

## What it costs

| | Each second | An hour, each watcher |
|---|---|---|
| Picture today, at most | 6 Mbit/s | 2.7 GB |
| **Sound**, with packet headers | about 150 kbit/s | about 67 MB |

All estimates. Ada uploads it once: 2.5 % on top of the picture. Friends with 300 watching-hours a month
use 20 GB of the server's 20 TB. Nothing is stored. On a bad line voices come first, then this, then
the picture; the order is a rule to test in `share_impaired.rs`, not something we have today.

## Privacy, abuse and the other states

- **More than you meant to share** is the real risk. So: the bar names the *app*, not the window; a
  whole screen starts silent; the choice isn't remembered from a whole screen to the next one.
- **Clips** keep sound only when one window is shared. Because that means the whole app, the clip's
  question must name the app too.
- **Too loud, or on purpose:** Bo's volume, closing the share, or deafen. A host's mute takes the
  share's sound as well as the microphone, and the picture stays.
- **Blocked people and private rooms:** as for sharing now.
- **Accessibility:** ♪ always has words beside it for screen readers ("with sound"); the slider works
  with the arrow keys; sound never carries information that isn't also visible in YAPP.
- **Reconnecting:** a share never starts again by itself, so neither does its sound.
- **Protected films** may be silent or black. That's the system's doing, and we don't work around it.

## Testing without real sound

`TestPattern`, the pretend screen, gets a tone of its own (left and right differ), and `Headless` hears
what a watcher would. So these run anywhere, with no microphone, speakers or capture:

| Test | Passes if |
|---|---|
| Not opened, closed again, deafened | No tone, and no bytes received |
| Muted for everyone while sharing | The sound stops, the picture goes on |
| Volume at 50 % | The tone is half as strong, and voices are unchanged |
| Everyone equally loud on | The tone is as sent |
| A share with sound, nobody talking | Nobody has a speaking ring |
| 5 % of packets lost | Voices are no worse than without the sound |
| Sound buffers made in memory, from the Mac's format to ours | Right length, order and channels |

What no test here can show: that macOS really leaves YAPP out. That's a **ten-minute check by the
founder** with a call, a game and headphones, before slice 3 merges. The rule "no loop" isn't called
done until then. **Close every other copy of YAPP on that Mac first,** a released one beside the dev copy
too: macOS leaves out only the copy that shares, so another's call would go along with a whole screen,
and round again. Whoever listens does so on another computer.

## Slices

| # | What | Size |
|---|---|---|
| 1 | Listening: received only when opened, own volume, deafen. **Ships a release early** | 1 day |
| 2 | Sending the pretend screen's tone, `share.sound.v1`, mute, the tests above | 1 day |
| 3 | macOS capture, YAPP left out; the founder's check | 1 day |
| 4 | The bar, ♪, the hint, Settings › Sharing ("Not yet" goes away) | 1 day |
| 5 | Windows 11, one app and whole screen; needs the PC from game share's question 3 | 1–2 days |
| 6 | Linux: a trial with PipeWire, then go or no-go | 1 day |

Slices 1–4 give clips and game share what they wait for.

## Questions for the founder

1. **Should sound be on by itself when you share one window?** (a) On for a window, off for a whole
   screen. (b) Always off until you click. (c) Ask every time. *Pick: (a).* People who share a game
   expect it. It costs that a browser's other windows are heard too, until you notice the bar. (b) is
   safer, and every second share would start with "I can't hear it".
2. **Do we want Linux now?** (a) After Windows, and only then add the `pipewire` crate (its licence and
   size to be checked first). (b) Now. (c) Never. *Pick: (a).* It costs Linux friends a silent share for
   now; they can still watch and hear others' shares.

**Decided here:** stereo at 128 kbit/s; 70 % to begin with; no sound rather than too much sound; no
driver to install; nothing turned down automatically (since 26 December it gets quieter while people
talk: [Listen together](2026-12-26-listen-together.md), section 3).

[w155]: https://developer.apple.com/videos/play/wwdc2022/10155/
[excl]: https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/excludescurrentprocessaudio
[loop]: https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ne-audioclientactivationparams-process_loopback_mode
[sample]: https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/
[portal]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html
[obs]: https://github.com/dimtpap/obs-pipewire-audio-capture
