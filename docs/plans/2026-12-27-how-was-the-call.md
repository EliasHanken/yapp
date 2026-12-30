# "How was the call?", 2026-12-27

**Status: agreed and built.** The founder said yes to all five picks at the end on 2026-12-27, in
[#728](https://github.com/EliasHanken/yapp/issues/728).

**In short.** After a call you left, YAPP may ask how it was. One press answers, and you never have to.
The server adds one to a count. It doesn't keep who answered, and only whoever runs the server reads
the counts.

## What you see

```
How was the call?
This server counts it with the date, YAPP 0.0.10     Good   Bad sound   Don't ask again
and Windows, not who said it.
```

It's a notice like the one after a move, under the channel's header. It takes no keys from what you write,
can be reached with Tab, and goes after 20 seconds, not counting while YAPP is behind another app. It goes
for good when you open something over it, such as Settings or a picture. A press sends the answer and says
"Thanks. Your answer was counted." An answer that can't be sent isn't kept to try again, and says so.

**Settings › Voice › Calls › Ask how a call was** turns it off and on. "Don't ask again" is the same
switch.

## When it asks

All of these, or not at all. A call that isn't asked about now isn't asked about later.

| Rule | Why |
|---|---|
| At most once in 7 days on this device, answered or not | Often enough to notice bad sound, rare enough not to be a chore |
| You were connected with someone else there for 5 minutes or more | A shorter one was hardly a call |
| You left it, or YAPP left as you were alone | If you were taken out, or the server restarted, that is what you're told about |
| Leaving while it was reconnecting counts too | Those who gave up on a bad connection have the most to tell |
| No dialog, invite, picture or other notice is open | Never in the way |
| The server takes answers (`call_answers.v1`) | Nothing else to do with one |

The switch and the time it last asked are in a file on the device (`call-question.json`), not with the
account: an account's own settings go as it signs out, and off must stay off. A file that can't be read
counts as off.

## What is kept, and where

`POST /v1/call-answers` takes `answer` (`good`, or `poor` for "Bad sound"), `app_version` (three numbers)
and `os` (`macos`, `windows` or `linux`). Anything else is refused. The two answers are equally long: a
proxy's log has the address, the time and the length of a request, and would otherwise say who answered
what. Our own Caddyfile leaves these requests out of its log. It follows ADR-0007 as an added feature, so no
protocol version changes.

The table is a count for each day, answer, version and system. There is no row for an answer, no time of
day, and no person, session, address, channel or length. Counts go after 90 days, as crash reports do. An
account may answer twice a day, so that one can't outvote the rest, held in memory; going over it is listed
among the rate-limit hits that instance admins see, with the account's name.

The operator reads them on the server:

```
$ yapp-server admin call-answers --since 30d
12 answers: 9 good, 3 bad sound
    YAPP 0.0.10 on windows: 2 good, 3 bad sound
    YAPP 0.0.10 on macos: 7 good, 0 bad sound
```

**Weak spot:** on a server with a handful of people, the only one who uses Linux can be guessed. That is why
nothing else is kept with an answer, why it says the version and the system before you press, and why
Settings says that people may be guessed.

## The founder's picks

| # | Question | Agreed | If it changes later |
|---|---|---|---|
| 1 | Who can read the answers? | Only whoever runs the server, in a command there | Instance admins in the app needs a route and a page. Workspace owners too would need the workspace kept with each answer, which makes people easier to guess |
| 2 | How often may it ask? | Once in 7 days, after 5 minutes or more | Two constants (`BETWEEN`, `A_REAL_CALL`) |
| 3 | On or off to begin with? | On: it only asks, and sends nothing without a press | Off means few will ever find it. One default in `kept.rs` |
| 4 | Which answers? | "Good" and "Bad sound" | A third ("Bad picture", "It dropped") is a new value; an older server refuses it |
| 5 | Should the connection's figures go along (delay, lost packets)? | No | It would help to find the cause, but says more about the person's network, and the notice must then say so |
