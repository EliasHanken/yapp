# Side talk's key while you're in a game

**Status: approved by the founder** (2026-12-26), with the look and the four picks at the end. Nothing is built. For 0.0.9 ([#766](https://github.com/EliasHanken/yapp/issues/766)).
Side talk was read on `feat/side-talk-ui` at c41693225, the rest on main at 9cff7e22a. What a system does comes from its
documentation (linked) or its headers. **To try** marks what isn't documented, or what nobody has tried.

**In short.** You play, hold one key, and only Bo hears you. YAPP asks the system for that one key and never sees another. A
short sound says when it's on and when it's off. If YAPP can't be sure that you let go, you end up **muted**, never
talking to the room by surprise.

## 1. What you see

Today the key works only in YAPP's window ([side talk](2026-12-22-side-talk.md)). In the chip's menu, and in Settings › Voice:

```
 Talk aside
   Key                                             [ F8 ]  Change
   Works while another program is in front         ( off )
     Only while you've chosen someone in a call. F8 then does nothing else, in any program.
     YAPP is told about F8 only, never about other keys.
                                                   [ Try it ]
```

**Off until you turn it on.** With a letter as the key it says "Pick an F-key first: a letter would stop working everywhere
else". **Try it** makes it possible to test in the game without anyone listening: "Go to your game and hold F8. You should
hear this ♪ when you press and this ♪ when you let go. Nobody hears you while you try." It ends after a minute.

While you play, YAPP isn't in front, so there are two signs:

```
 what you hear       press  ♪ up      "only Bo and Eve hear you"
                     let go ♪ down    "the room hears you again" (or: you're muted, if you were)
                     ended by itself  the mute sound: nobody hears you

 the popped-out tile (macOS today)      ┌──────────────────────┐
                                        │        (picture)     │
                                        │ Bo                   │
                                        │ ◖ Only Bo and Eve    │
                                        │   hear you           │
                                        └──────────────────────┘
```

- **The first sound comes when it's true:** the room is shut out and those you chose can hear. If nobody can be reached, or
  you're deafened, the mute sound comes instead.
- **No sound means YAPP didn't hear the key, and the room still hears you.** This is the one thing people must know, so
  Try it and the setting both say it. We can't notice it ourselves (section 5).
- They're two new quiet sounds in the family, in the group "Your voice". With sounds off the setting says: "Your sounds are
  off, so you won't hear whether it's on."
- Back in YAPP, a line says what happened if it ended by itself, and stays until you talk again.

## 2. What each system offers

What we need: the press **and** the release of one key, with any program in front, and nothing about other keys.

| System | Means | Hears | The person must allow it | Verdict |
|---|---|---|---|---|
| **macOS** | Carbon hot key (`RegisterEventHotKey`), as quick capture uses. The headers have a "released" event too (`kEventHotKeyReleased`) | One key, press and release | Nothing asked for by quick capture's today; release **to try** | **Picked** |
| | `CGEventSourceKeyState`: is this key down now? | The key we name | **To try** without a permission | As a second opinion |
| | Event tap; global monitor for keys | Every key | [Input Monitoring][tcc] to listen; Accessibility for the monitor, or to change keys | **No** |
| **Windows** | [`RegisterHotKey`][rhk] | One key, the press only | Nothing | **Picked**, for the press |
| | [`GetAsyncKeyState`][gaks]: is this key down now? | The key we name | Nothing | **Picked**, for the release: asked every 10 ms, only while held |
| | Keyboard hook (`WH_KEYBOARD_LL`); raw input in the background | Every key | Nothing, which makes it worse | **No** |
| **Linux, Wayland** | [GlobalShortcuts portal][gs]: "Activated" and "Deactivated" | One shortcut, press and release | The desktop's own window, where the person also picks the key | **Picked**, where the desktop has it: KDE and Hyprland do, GNOME by reports only since 48, Sway doesn't |
| **Linux, X11** | [`XGrabKey`][xgk] | One key, press and release. But **while it's held the whole keyboard is ours** | Nothing | Only as below |

**X11's catch:** from the press to the release every key comes to us and none to the game, so you'd stop walking, and YAPP
would see what you type. So we'd hand the keyboard back the moment the key is down, and ask for its state until it's up
(`XQueryKeymap`, which answers for all keys at once; we read one bit). That's weaker than on the others, so X11 comes last, and
only if it works in a trial.

**"YAPP never sees other keys" is kept by the system**, not by our good manners, on macOS, Windows and Wayland. Where a game
works only with a permission to see every key, side talk doesn't work in that game, and we say so.

**Shift and Ctrl while playing.** A hot key belongs to an exact combination: F8 isn't Shift+F8. People run with Shift held, so
YAPP asks for the key with each mix of Shift, Ctrl and Alt too, eight in all. Newer versions of macOS have [refused
some][seq] with only Shift or Option. If one is refused, the setting says "Doesn't work while you hold Shift".

## 3. In a game

| | macOS | Windows |
|---|---|---|
| **Does the game still get the key?** | We expect not: the system gives it to us instead. **To try** | Not as an ordinary key press. A game that reads the keyboard directly (raw input) [still does][sdl] |
| **Borderless or windowed** | Expected to work. **To try** | The same |
| **Exclusive full screen** | A game that takes the display for itself: **to try**. The tile isn't seen there, the sound is | **To try**. The same |
| **The game turns such keys off** | A program can ask macOS to pause other programs' hot keys (`PushSymbolicHotKeyMode`; whether that reaches ours: **to try**) | A game can [turn off registered keys][sdl] while it's in front. Then nothing is heard |
| **The game runs as administrator** | Doesn't apply | Whether the press arrives isn't documented: **to try**. The release **can't be read**: `GetAsyncKeyState` then answers "not down" ([documented][gaks]). Section 4 catches that |
| **Anti-cheat** | Not known | **Not known, for any of them.** We read no other program, put nothing in it, and use no hook. That's what we do, not a promise of what they think of it. The guide says exactly this |

YAPP never asks to run as administrator to get around it.

## 4. A release that's missed

Two mistakes are possible, and they aren't equal. **Taken as let go too early:** a word for Bo reaches the room, the one thing
side talk must never do. **Taken as held too long:** the room misses you and you don't know. So there are two ways to end:

- **Let go, and sure of it:** the system said so, and nothing speaks against it. The room hears you again after 0.3 s, as
  today, if your microphone was on.
- **Over, but not sure:** nobody hears you. You're **muted in the ordinary way**: the mute sound, the mark everyone knows, and
  your mute button ends it. YAPP says why: "Muted: YAPP couldn't tell whether you had let go of F8."

| What happens | How we know | Ends as |
|---|---|---|
| You let go | macOS: the release, or the state asked every 50 ms says "up" twice, **after it said "down" for this press**. Windows: "up", **and** the program in front has no more rights than YAPP, **and** the desktop is the one we're on. Wayland: Deactivated | Sure |
| "Up" on Windows, but an administrator's program or the system's password screen is in front | Those two checks fail | Not sure |
| "Up" at the very first question, within 30 ms of the press | No finger is that quick, so the answer is worth nothing in this program | Not sure |
| **Held for one minute** | Our own clock, on a thread of its own. The mute sound comes 5 s before too | Not sure |
| Screen locked, sleep, another user | `screen_lock` tells us today (`PutAway`) | Not sure |
| The system takes the key back, or the portal's session closes | It says so | Not sure |
| The call ends, you leave, the last chosen person goes, you turn the switch off | The app itself | As side talk does today |
| YAPP crashes | The call goes with it, and the system gives the key back | – |
| **YAPP isn't in front any more** | Today that lets go (`shell.rs`, `let_go_of_aside`) | **Doesn't end a key held through the system.** It still ends the mouse and Enter |

The room is shut out in the sound engine itself as the key goes down, before the rest of the app acts, as today
(`Call::shuts_the_room`). The minute runs even if YAPP's window hangs.

**One source, not two.** While the switch is on and someone is chosen, the system tells us about the key with YAPP in front as
well, and the window's own listening stands aside. So no press is counted twice, and none is lost as you change windows. It
also ends a known limit: an input method can't take the key first. With nobody chosen, or outside a call, the key belongs to
everyone again.

## 5. What we can't promise

- **A press YAPP never hears.** You believe you talk aside, and the room hears you. The sound is the only guard: wait for it.
  That's why the switch is off, Try it exists, and the text says "Try it in each game".
- **Another program with the same key.** Windows refuses it, and we say "Another program uses F8. Pick another." macOS may
  give it to both.
- **A made-up press.** Another program on your computer can press keys for you. It could reach your microphone anyway.

## 6. How it's built

`crates/global-keys` has the port, a pretend keyboard for tests, and macOS's hot keys for quick capture. It gets a second
question beside `register`:

```rust
/// Tell when `key` goes down and comes up, in whatever program, whatever else is held.
fn hold(&self, key: &HeldKey, told: Rc<dyn Fn(Edge)>) -> Result<Registered, RegisterError>;

enum Edge { Down, Up, Lost(Why) }        // Lost: over, and not sure
```

- **The rules of section 4 are one pure state machine** in that crate, fed with "pressed", "is it down?", "who's in front?" and
  the time. Each system only answers those.
- **The app:** `aside/key.rs` gets a fourth thing that can hold, beside key, mouse and Enter: `Holds.anywhere`. `let_go_of_aside`
  learns which of them a lost window ends.
- **Libraries:** none new. Carbon is declared by hand already, `windows` 0.62 is in the app, `ashpd` (the portal) is in the tree.
- The switch and the key stay on this device, and the server is told nothing new.

**Made for the next two, not built now:**

| | Down | Up | Lost |
|---|---|---|---|
| **Side talk** | Only the chosen hear you | The room again | Muted |
| **Push to talk** | The microphone opens | It closes | It closes: the easy case |
| **Mute** | Changes over | Nothing | Nothing |

Push to talk would take its key from every program for the whole call, not only while someone is chosen. That needs its own
word in Settings, so it isn't a free addition. One key does one thing: setting a key that has another job is refused.

**Which keys:** F1 to F24 without modifiers, less F12 on Windows ([kept for debuggers][rhk]). On a MacBook, F-keys may need
Fn, and what happens when Fn comes up first is **to try**.
**Mouse buttons: later.** `RegisterHotKey` is for keys, so on Windows we'd have to ask all the time whether a side button is
down, and on macOS watch all clicks. Many mice can send F13 from a side button by their own program, and the guide says so.
**Headset buttons: no.** Most say "pressed", not "held", and systems use them for music and calls.

## 7. Threats and tests

T99 (side talk) gets these lines: YAPP registers one key, only while the switch is on and someone is chosen; no hook, no
event tap, no permission that would show other keys; an end we aren't sure of mutes; no key is logged, nor the name of the
program in front (we ask only what rights it has, and only on Windows). Left: a press that's never heard.

**Tests, by themselves**, with the pretend keyboard and a pretend clock: each row of section 4; press, release and press
again faster than we ask; the window left and entered while held; the last person goes while held; two programs with one key;
the switch off takes nothing. A test that no Input Monitoring call and no hook is in our own code. The existing sound tests
(`side_talk.rs`) run once more with "Lost" at every moment of a press: nothing said aside in the room's track.
**No test registers a real key.**

**Needs a real computer:** everything marked **to try**; one windowed, one borderless and one full-screen game on each
system; Windows with a program started as administrator, and with the password screen coming up while held; Shift and Ctrl held;
a German and a Norwegian keyboard; a MacBook's own keyboard; whether the sound is heard over a game. **Several games with
anti-cheat, on an account whose owner agrees**, or we go on saying "not known".

## 8. Slices, one pull request each

| | What | After it | Size |
|---|---|---|---|
| **1** | A one-page trial on a Mac first, for the "to try" of macOS. Then the port, the state machine, macOS, the switch, both sounds, Try it | **It works in games on a Mac** | M |
| **2** | The line on the popped-out tile, and "Muted: YAPP couldn't tell" when you're back | You see it too | S |
| **3** | Windows, with the same trial first. The sound is the only sign until tiles pop out there | It works on Windows | M |
| **4** | Linux: the portal, then X11 if its trial holds | KDE, Hyprland, perhaps GNOME | M |
| **5** | Push to talk and mute, with their own words in Settings | Asked for since the first calls | M |

**Stop and look if** the trial shows that the release can't be read without a permission, or that most games people here play
never let the press through.

## 9. What the founder decided (2026-12-26: every pick)

| | My pick | Weak spot |
|---|---|---|
| **1. YAPP only ever asks for its one key, even if a game then doesn't work with it?** The other way is a permission to see every key | **Yes** | In some games the key will do nothing, and we can't list them beforehand |
| **2. When YAPP isn't sure that you let go: muted, or back to the room?** | **Muted** | You may talk to the room for a moment before you notice. The sound is there for that |
| **3. Only F-keys outside YAPP's window?** A letter would stop working in the game and in every program | **Yes** | F-keys are far from WASD, and a laptop may need Fn. Mouse buttons would be better, and come later |
| **4. A sound at each press and release?** | **Yes**, quiet, on with the switch | Someone who uses it a lot hears it a lot. Without it you'd have to guess |

**Decided here:** off at first, one minute at most, only while someone is chosen, macOS first.

[tcc]: https://developer.apple.com/forums/thread/735223
[seq]: https://developer.apple.com/forums/thread/763878
[rhk]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey
[gaks]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getasynckeystate
[sdl]: https://wiki.libsdl.org/SDL3/SDL_HINT_WINDOWS_RAW_KEYBOARD_EXCLUDE_HOTKEYS
[gs]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html
[xgk]: https://xorg.freedesktop.org/archive/current/doc/man/man3/XGrabKey.3.xhtml
