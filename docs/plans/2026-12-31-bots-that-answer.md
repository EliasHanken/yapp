# Bots that answer

Part of [#1079](https://github.com/EliasHanken/yapp/issues/1079). Somebody has a question that people ask often, such as
whose turn it is to water the plants. They give a bot a name, let their AI write one small program, and people write
`/plants who needs water?`. The program runs on their own computer, as with [panels](2026-12-23-app-panels.md).

**Built:** the helper that runs the program and the example ([`examples/bots`](../../examples/bots)), and the server part
below. **Not yet:** the pages in the app. Until they're there, the app has no way to make one.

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
once a minute, and otherwise gets no words. A program that takes longer than 30 seconds is stopped.

## Routes

- `POST /v1/channels/{id}/bots/make`: `name`, `command` if it isn't the name, `writes`. Takes the right to channels and to
  apps. Gives the command, and a code that links a computer.
- `GET /v1/installations/{id}/bot`: for its maker, the command, whether it's being tried, and when its program was last there.
- `POST /v1/installations/{id}/open`: for its maker.

## Limits to know

- Two bots may have the same command: people pick by the bot's name.
- A second bot of one name gets a username with a number, which hints that there's another.
- In another community its app is installed as any app is, and isn't tried there first. It answers there only if its maker
  may manage apps there too.
