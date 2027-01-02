# Bots that answer

Part of [#1079](https://github.com/EliasHanken/yapp/issues/1079). Somebody has a question that people ask often, such as
whose turn it is to water the plants. They give a bot a name, let their AI write one small program, and people write
`/plants who needs water?`. The program runs on their own computer, as with [panels](2026-12-23-app-panels.md).

**Built:** the helper that runs the program and the example ([`examples/bots`](../../examples/bots)), the server part
below, and the pages in the app after it.

## What the server does (`apps.answer.v1`)

**One command, from its name.** "Plants" is `/plants`. Whoever makes it may write another one, and has to if the name has no
letters for one ("Бегуны"). It gets the scope `commands` alone: what people write after its command, and nothing else that's
said. A box adds `messages:write`, for answers that everyone sees.

**Its maker's alone at first.** While it's being tried,

- only its maker is offered the command and can use it. Anyone else, owners and admins too, gets the answer they'd get for a
  command that isn't there;
- it's in no list of people or apps but its maker's, and other bots aren't told of it;
- what it answers reaches only its maker, and it can't post, edit or react by itself;
- only its maker links a computer to it or gets a new token for it.

Whoever manages apps does see that it's there, by its name, in the list of installed apps and in the audit log, so that they
can end it. They don't see its command. Whoever runs the server can read the manifest of every app, the command too.

**Then its maker lets everyone use it.** Nobody else can, and not while it's switched off. The audit log says it once. There's no way back to trying; it can be
switched off or removed.

**It answers while its maker may have it here.** That they may still make and manage apps in that community is asked every
time the commands are listed and every time one is used, before and after it's open, and again at whatever the bot answers,
posts or edits. A use that still waits for the bot isn't sent any more.

**Its answers call nobody but whoever asked.** An answer often repeats what somebody typed. In one that everyone sees, the
other names lose their `@`. That's about answers to its command: what it posts by itself, if it may, mentions people as
any bot's messages do.

**One person can't use it up.** The server lets a bot say 30 things a minute and 5,000 a day, to everybody together. The
helper answers each person 12 times a minute and 300 times a day, and everybody 20 times a minute. Who writes more is told
once a minute, and otherwise gets no words. Who was told only that two of theirs are waiting is told once more if they reach
the 12. Once the bot's day is used up, each person is told so once, 50 people at most. A program that takes longer than 30
seconds is stopped.

## Routes

- `POST /v1/channels/{id}/bots/make`: `name`, `command` if it isn't the name, `writes`, and your password as `proof`.
  Takes the right to channels and to apps. Gives the command, and a code that links a computer.
- `GET /v1/installations/{id}/bot`: for its maker, the command, whether it's being tried, and when its program was last there.
- `POST /v1/installations/{id}/open`: for its maker.

## The pages in the app

"Make your own" under Apps offers a panel or a bot that answers, the latter only if the server has `apps.answer.v1`. While
the bot is named it says what people will write, and if that's YAPP's own word, another bot's or long. Another bot's is
known only if you may use it. Then its page has the text for the AI, the line that starts it, whether it's running, **Try it**,
**Let everyone use it** (asked once), a new code for another computer, and **Uninstall**. It's opened again from the bot's
card. While it's switched off, no longer its maker's to manage or the server is away, it says so instead of who can use it.

It's said to be running if the server heard of it in the last two and a half minutes, so one that stops is noticed only
then. **Try it** never touches what's in the message box already.

## Started from the page

Nobody needs a terminal for their own bot or panel. On its page they choose its folder and press **Start**. The page says
how it goes, and has **Stop**, **What it says** and **Start it when YAPP starts** (off at first). The line for a terminal is
one press away, for another computer.

- **YAPP starts its helper,** `yapp-panel app-run`, without a shell. What to start and the code go into its input as a line
  of JSON, since anyone on the computer can read what a program was started with. It answers with a line of JSON for each
  thing (`crates/helper-program`, `talk.rs`).
- **One question before the first start of a folder.** `app-look` reads the folder and starts nothing. The question names
  the program and the folder, and on a Mac that it can use what YAPP was allowed. A yes is kept in
  `started-here.json` in the app's data folder, for that account, bot, folder and `run`. The helper gets that `run` and starts nothing if the folder says something else by then. A change in the
  program itself doesn't ask again: whoever's AI wrote it mends it all the time.
- **The folder comes from the system's dialog,** or from an earlier yes. No link, message or server names one.
- **A folder that wasn't linked in this place on this computer gets a new code by itself.** Where
  the server asks for a password before one is made, they type it then. If another computer keeps the
  bot going, the question says that it ends there, also after an earlier yes. Back on the first one, the next Start is
  refused once: the folder's link is over. The one after that gets a new code. A folder that keeps another bot going
  isn't taken from it.
- **It runs while YAPP is open.** The helper ends when its input closes, which happens however YAPP ends, and gives the
  program three seconds. On Windows a job object ends both, at once. Signing out stops all, and forgets the yeses.
- **What a program leaves behind ends with it** on macOS and Linux, and on Windows with the helper. To start something that
  goes on, such as a game server, use the line for a terminal.
- **If the helper breaks** it's started again after 2, 10, 30 and 120 seconds, and then no more. What it says itself, such as
  that the app was removed, isn't tried again.
- **What it says** is the last 200 lines, in memory only, with hidden characters written out. It's sent nowhere.

Not built: going on without YAPP. The system can start `yapp-panel run <folder>` at login (a LaunchAgent, a systemd user unit,
a Run key), but it has to be seen and stopped somewhere.

## Limits to know

- If the helper itself is killed on macOS or Linux, the program that it had just started isn't stopped with it.

- When its page is opened again, **Try it** goes to the open channel behind it or, where that isn't known, the first open one.
  It may not be the one it was made in: the server doesn't say which that was. Where all are private, the page says what to
  write instead.

- Two bots may have the same command: people pick by the bot's name.
- A second bot of one name gets a username with a number, which hints that there's another.
- In another community its app is installed as any app is, and isn't tried there first. It answers there only if its maker
  may manage apps there too.
