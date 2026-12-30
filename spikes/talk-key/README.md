# The talk key's trial on Windows

By hand, about 25 minutes. It answers what slice 3 of
[the plan](../../docs/plans/2026-12-26-side-talk-key-in-games.md) marks "to try" on Windows: can
one key be heard in games without a hook, and can its release be trusted?

The program takes one key, says when it hears it, and gives it back when its time is up. It makes
no sound, and nobody hears you through it. YAPP can stay open.

## Before you start

- Build it, in this folder: `cargo build`
- Use an ordinary terminal, **not** one run as administrator.
- Pick an F-key that your game and your YAPP don't use. F8 is used below; F12 isn't allowed.
- **While the program runs, that key does nothing else anywhere.** Closing the terminal ends it.

## In every run

Start it, go to the game, and do this. **Count your presses.** The last line says how many it heard.

1. Five ordinary presses of about a second.
2. Five quick taps.
3. Two presses while you run with Shift held, one with Ctrl held.
4. One long press of about ten seconds, while you play with other keys.
5. Note whether the game itself did something with the key.

```sh
target/debug/talk-key-spike --key F8 --seconds 120 --note "windowed game"
```

`--note` goes into the log: write what kind of game, not its name, if you'd rather not have it there.

## The rows

| | What to do | What we want to know |
|---|---|---|
| 1 | No game: press in the terminal and in a browser | That it works at all. Every end should say SURE |
| 2 | A **windowed** game | The same |
| 3 | A **borderless** game | The same. The log should say "covers the whole screen" |
| 4 | A game in **exclusive full screen** (its own setting, often only in older games) | The same. The log should say "exclusive full screen"; if it says something else, note that |
| 5 | **A program run as administrator** in front: right-click Notepad, "Run as administrator", click in it. Press five times, holding for two seconds each | Is the press heard at all? Every end must say NOT SURE, even while you still hold the key |
| 6 | Hold the key in an ordinary window, and click over to the administrator's Notepad while you hold it | It must end as NOT SURE |
| 7 | **The lock screen:** hold the key, press Win+L, keep holding for three seconds, let go, sign in | It must end as NOT SURE. A line with SURE here is the most important thing this trial can find |
| 8 | **The password screen:** hold the key, and start something as administrator with the mouse, so that Windows asks. Keep holding, then say no | The same |
| 9 | Hold the key for 65 seconds (`--seconds 180`) | It ends by itself after 60: "held for a minute" |
| 10 | **Another program has the key:** start the trial in one terminal, then again in a second one with the same key | The second says "another program has it" and stops. Already tried, with F22 |
| 11 | A game with **anti-cheat**, only if you're fine with trying it on your account: row 2, 3 or 4 there. **Not known** what it thinks of this, so skip it if in doubt | Does the log say "rights not told"? Then every press there would end muted |

## Reading the log

`results/trial.log`, in this folder. All runs go into it, one after the other.

- **"told N ms late"**: how long Windows' word waited for the program, in steps of up to 16 ms.
- **"noticed at most N ms late"**: the longest it can have been between your finger coming up and the
  program knowing.
- **"longest gap"**: the program means to ask every 10 ms. A big number means that the game kept it
  waiting.
- **"never once seen down"** beside SURE: worth writing down, as the app would believe such an end.
- **Fewer presses heard than you counted**: the game keeps the key for itself. Nothing else can show
  that.

The log has no other keys, no window titles and no program names. Besides it, write down for each
row: your count, whether the game reacted to the key, and your keyboard's language.

**Stop and look at the plan again** if most games let no press through.
