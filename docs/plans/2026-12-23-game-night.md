# "Game night": a bot with small games

The second official bot, after "Who's in?" ([plan](2026-12-22-official-bots.md)). **Status:
built.** `crates/official-bots/src/game_night`.

## What people do and see

An admin adds **Game night** under Run … in the workspace's menu, on Apps. It may post messages and add its
commands, nothing more: it reads no messages.

**`/duel`**: four in a row, one against one.

```
Ada is up for a duel: four in a row. Who takes it?          [ Play ]  [ Cancel ]

Bo 🔵 against Ada 🔶. Ada played 3. Bo's turn.
⚪⚪⚪⚪⚪
⚪⚪⚪⚪⚪
⚪⚪⚪⚪⚪
⚪⚪🔶⚪⚪
⚪⚪🔵⚪⚪
⚪🔵🔶🔵⚪
1️⃣2️⃣3️⃣4️⃣5️⃣
  Turn 🔵  (B) Bo      Move by  Today 21:04, in 3 minutes
[ 1 ] [ 2 ] [ 3 ] [ 4 ] [ 5 ]                         and after it: [ Rematch ]
```

**`/quiz`**: five questions for everyone in the channel. A right answer is 100 points and a quick one
up to 50 more. Your first answer counts.

```
Question 2 of 5: Which planet is the hottest?
  You have 20 seconds.      Answered  (A) Ada  (C) Cy
[ Mercury ] [ Venus ] [ Jupiter ] [ Mars ]

It's Venus. Mercury is closer to the Sun, but the thick air of Venus keeps the heat in.
  ✓ Venus  (A) Ada      ✗ Mercury  (C) Cy      Ahead with 270  (A) Ada
```

**`/scores`**: who's ahead in this channel this month, and who won last month.

**Scores**, a [panel](2026-12-23-app-panels.md) that whoever manages a channel can add beside its chat: the same, kept up to
date, with the games just played and the last puzzle of up to three daily games. "Another duel" or "Another quiz" starts
what was played last, "Start a quiz" the first, in the chat, and takes you there. That needs the right to use commands
there, as `/duel` does; someone without it is told so. "The rules" tells only you. It keeps nothing the bot didn't keep before: a game
is "just played" while it's still open on its message, ten minutes. Its scope `widgets` is new in 1.2.0, so an admin
says yes once. Until then the bot goes on as before.

**`/daily`**: scores of daily puzzles played elsewhere, in any app or on any site. Finish a puzzle, copy its result, send
`/daily` and paste it as it is. What the channel sees is one card a puzzle, which changes with each result. `/daily` with
nothing after it shows the last puzzle, this week and this month, for the three games played last.

```
Somegame 1234: 3 people so far, best 3/6.
  3/6, 4 points           (A) Ada
  4/6, 3 points, changed  (B) Bo
  X/6, no points          (C) Cy
  Won last week with 22 points  (A) Ada
```

| Pasted | What happens |
|---|---|
| `Somegame 1,234 3/6*`, also with a point, a space or nothing between the thousands, with `#`, and with marks after the score | It counts: 4 points for 3 of 6, 1 for 6 of 6. The squares aren't kept |
| `Somegame 1,234 X/6` | A miss: on the card, without points |
| Other lines before or after | Left out |
| Two results, or none | A private line says what to do, with an example |
| The same puzzle again | Within 10 minutes it replaces the first, and the card says "changed". Later the first stays |
| Yesterday's | It counts. Older doesn't |
| A number far from everyone else's | It doesn't count, until more than half of those who pasted in the last 7 days have it |
| A game whose card a moderator deleted | It's hidden in that channel for 7 days, and a private line says until when. Earlier results stay |

Why it works so, and its weak spots: [Games in YAPP](2026-12-23-games.md#a-scores-for-daily-puzzles-built).

## Goals, and what it leaves out

- Fun for two to six friends in one channel, without filling it: a game stays on one message.
- It mentions nobody, ever. Whoever wants to play presses a button.
- Every game ends by itself.

**Left out:** naming who you challenge (someone you blocked could make the bot ping you), a question
of the day, topics, playing against the bot, tournaments.

**A failure if** the answer can be read before the time is up, a restart loses a game, one person
keeps others from playing, or the scores tell what happens in a private channel.

## Decided here

| What | Why | Weak spot |
|---|---|---|
| Five columns, six high | A message holds five buttons. Tic-tac-toe needs nine, and always ends in a draw between people who know it | In a simulation about one in four or five games was a draw; on seven columns it was one in fifteen or less |
| Scores by channel, not by workspace | A bot isn't told whether a channel is private, so a list for the workspace would show who plays in private ones | Two channels are two lists. A workspace's list needs the bot API to say that a channel is open to everyone |
| Whoever takes a duel begins; a rematch turns it round | They're at the keyboard for sure | |
| A rematch needs both | Nobody is put in a game they didn't ask for | One press more |
| Running out of time loses only once each made two moves | Nobody wins by asking someone who walked away | |
| Time counts from when the message shows it, and starts over after a restart | Our slowness is never the player's | After a restart people have seen the question before |
| 148 questions of our own | No other company's words, and only facts that are well known and stay true | The first 128 were not looked up one by one: a wrong one is fixed when someone finds it. A group that plays 29 quizzes meets them again |

## How it works

- **The right answer stays with the bot.** The places are shuffled, a button names only its place, and
  while a question is open the message says who answered, not what. It's in the bot's own storage, never
  in a message or a log. (The questions are in this repository, as everything is.)
- **A press names its move or question**, so one meant for the board before does nothing.
- **Kept, then shown.** Each game has a task that keeps it in the bot's storage before it changes the
  message. After a restart a duel goes on with a new three minutes, and a quiz asks its question again
  with the points from before. A game left for more than ten minutes ends as it stood.
- **Scores count once a game**: the last 32 games counted are kept with them. Scores older than last
  month are deleted.
- **Daily results** are kept a game and channel: points by week and month, and the last three puzzles one by one. A
  result is kept first and shown then; if the card can't change at once, it does soon. 50 people a game, 8 games a
  channel and 48 a workspace, of which one person starts at most 4 and 12. When it's full, a game only one person ever
  played makes room after 3 days, and one that several played after 31, so a made-up one never pushes out one people play. Once a day
  and at the start the bot deletes what's older than last month, and games with nothing left. Who can't read the
  channel is left out of cards and lists, and nothing is deleted for it.
- **Limits.** 2 duels and a quiz at once in a channel, 6 games in a workspace, and one of a kind open a
  person. A person starts 8 at once and then one every 2 minutes; everyone together 60 and then one every
  17 minutes. Daily results: a person pastes 10 and then one an hour, also those that don't count; everyone
  together 60 that count and then one every 6 minutes. Together that
  keeps within the bot's 5,000 writes a day. Of its 30 writes a minute, moves and
  questions go first; who joined or answered, and private answers, only while there's plenty.
- **A deleted message or channel** ends the game at its next change, without scores.

## Walking through it

As in the [official bots' plan](2026-12-22-official-bots.md#walking-through-it), with two more accounts:

1. Add **Game night** and read what it may do.
2. `/duel`. Press Play yourself: you're told someone else has to. The second account presses Play and
   begins. Play a game; the third presses a column and is told it's not theirs. Rematch: press it with
   both.
3. `/quiz`: join with all three, answer right, wrong and not at all. Look at the message while it's open:
   it says who answered, not what.
4. `/scores`, and once more at once: you're told they're further up.
5. Stop the bots' process in the middle of a duel and start it again: the buttons work.
6. Delete the message of a duel: you can start another right away.
   For `/daily`: paste a result with its squares, then one from the second account: the same card changes. Paste
   something else and read the private line. Send `/daily` alone. Delete the card and paste again: a private line
   says until when the game is off here.
7. With VoiceOver, move through a duel and a question. Narrow the window. Look at the board in light
   and dark, and on Windows, where the emoji differ.
