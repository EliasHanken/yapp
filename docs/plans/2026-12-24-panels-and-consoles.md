# Panels, asks and consoles: watching over something together

The founder's vision (2026-12-24): a channel for admins with a view of a game server and bots that look after it. When it
goes down, a bot checks. If the bot can't find out, someone's AI on that machine looks, comes back with a fix, and an admin
says yes, technical or not. The same parts should serve a home or anything else. We build the architecture, people build
what goes in it with their own AI, and the rules are strict. **Status: a proposal, nothing built.** Second version, after
two reviews (section 11).

It builds on [the panels plan](2026-12-23-app-panels.md) (approved 2026-12-23), which keeps its rules for general parts. Our
code was read on main at 4a7b378c and f36d6429. **Not checked** marks what nobody has tried, and sizes are guesses.

**In short.** Panels need one big new part, the **ask**: chosen people say yes to one exact thing, and it happens once. If a
machine does it, **the machine writes the card**, from a short list that YAPP, the bot and an AI can't make longer. If only
a bot does it, the card looks different and says so. Making a panel is something anyone does with their own AI: any program
that prints a page can be one, and our helper does the hard parts.

## 1. The parts

| Part | What it is | Three uses or more | Verdict |
|---|---|---|---|
| **Panel** | The page a bot keeps in a channel | Scores, a server, a team's evening, tasks | Keep, as planned |
| **Ask** | A yes from chosen people to one exact thing | A restart, a reply to send, a booking, a release | **New, the heart of this** |
| **Machine** | A named computer with its own key, its own section on the panel, "last heard from", and signed answers | A game server, one of ten servers, a build machine, a box in a greenhouse | **New** |
| **Print a page** | A program writes a page as JSON and reads presses. Our helper does the rest | Anything an AI can write in any language | **New** |
| **What happened** | A list on each panel: asks, answers, results | Every use | **New and small** |
| **Quiet line** | YAPP itself writes "Server watch has gone quiet" | A dead machine, a box without power, a backup that never reported | **New and small** |
| **Console** | Live lines of text inside a panel, only for watching | A server's log, a build, a long backup | **New, after asks** |

**No incident part:** a message the bot edits, its thread, a mention and an "I'm on it" button do it today. **No AI of
ours**, no flow builder, marketplace, hosting of people's code, key store, payments, public forms, tables or free drawing.

What's there today and what isn't: bots post, edit, and mention people by username. Anyone who sees a channel may press a
button. A press is an event to the bot, which then does what it likes. Each installation has **one** gateway connection, and
a new one replaces the old, so two machines can't share a bot. A bot can't list channels, so it learns its channel from a
command someone runs there. The SDK's `post_once` can't answer in a thread, though the API can.

## 2. The ask

| | **A machine checks** | **A bot promises** |
|---|---|---|
| Example | Restart Minecraft on *game-box* | Send this reply, book this table |
| Who writes the card | The runner on that machine, from its list, and signs it | The bot. The **exact thing** (text now, a picture when bots can send files) is frozen in the ask |
| What a yes binds | That card, on that machine, once | That text, by its fingerprint |
| What it can't do | Prove that the program does what its name says | Prove what the bot does afterwards. The card says so |
| Looks | Solid accent edge, "*game-box* wrote this card, and will do it" | Dashed grey edge, "*Support desk* promises to do this. No machine checks" |

The two must never look alike, and only our server's check of a machine's signature gives the solid edge.

**How a machine's ask goes:**

1. The bot asks **the runner** for an action with values. The runner checks its list and signs a card: machine, action,
   values, the exact command, how it can be undone, and a one-time number that it writes down with the time.
2. The bot sends the card and its reason. The server checks the signature and that this list is the one the owner turned on
   (section 4), and **freezes** it. Our app writes the words from the action and values, so no bot or AI words it.
3. Those who may answer get it in Activity and as a notification. A yes names the fingerprint of what their app drew.
4. **The first Yes or No recorded wins.** With two people, the server checks every yes again when the last one comes: still
   a member, still in the role, not suspended. Then it signs a receipt for the card's fingerprint.
5. The runner accepts it only for a card it wrote itself, still open by its **own** clock, with the condition still true
   ("only if it's down"). It writes **"started" to disk first**, then runs, then signs the result.

**Never twice.** After a crash, "started" without an end becomes *"We don't know if it finished. Look before you try
again."* When the runner restarts, all its open numbers are void. We had "a receipt is good for 60 seconds" before, but our
gateway waits 30 seconds for an acknowledgement and then 10 more, and clocks differ. A number the runner made needs neither.

**The card** shows what happens, what it costs, whether it can be undone, why (whose words, and what was read), who may
answer, and until when. **What runs exactly** is one press away. Text is shown whole, with invisible characters refused and
the real address of every link. **No** is as large as **Yes**, can carry one line back to the bot, and Enter answers
neither. There's no "always allow".

**Asks end by themselves:** after 30 minutes for a machine, a time the bot sets (7 days at most) for a promise, and at once
when the bot takes one back because the trouble is over. When a machine hasn't been heard from, Yes is off.

**Limits:** 3 waiting and 20 a day for each app and channel, and 10 waiting for each app in a workspace. An admin may raise
them for a support inbox, to 50 waiting at most. One like a refused one within the hour says so.

## 3. The rules

**Where:** Details › Panels › *Server* › **Who may do what**, with the roles you have, and the rules as plain sentences
below. Everything starts with admins only.

- **See it:** whoever sees the channel. **Press** and **say yes:** chosen roles for each action, one person or two.
  **Watch the console:** admins, until opened. **Type:** nobody, and there's no switch.
- **Who sets it:** the owner and admins may loosen, with their password, and the two-step code where it's on (minting an AI
  token takes the same today, `ai_tokens/mod.rs`). Whoever manages the channel may only tighten. A looser rule is told in
  the channel and is in the audit log.
- **A role must be held 24 hours before it can say yes,** and a role that may say yes takes a password to give. Without
  that, one stolen admin makes a second one and "two people" is one. `member_roles` knows when a role was given. The built-in
  Admin is a word on `memberships` without a time, so it needs one. The workspace's founder doesn't wait.
- **An app update that changes an action** (its words, fields, limits or kind) sets that action back to admins only and
  cancels its open asks. Today `upgrade()` compares only scopes (`apps/rules.rs`), so it needs a fingerprint of the actions.
- **What happened:** who asked, who answered, how it went, for everyone who sees the panel. What a look *found* goes only to
  those who may watch the console, never as a message: a message stays for good.
- **Stop everything:** any admin, one press. All asks end, and no machine is handed a yes until an admin turns it on again
  with a password. Pages still update.

## 4. The machine has the last word

Two programs, from one download. The **helper** (`yapp-cli run`) has the bot's token, runs the maker's program and talks to
YAPP. The **runner** (`yapp-runner`) has the list, runs as **another user**, and talks only to the helper on the same machine.

```toml
# /etc/yapp/runner.toml: only the machine's own administrator can write it
machine = "game-box"

[restart]
do = "restart-service"
service = "minecraft"
only_if = "down"                      # leave out to allow a restart at any time
at_most = "6 a day"

[memory]
do = "set-number"
file = "/srv/minecraft/settings.env"
key = "MEMORY_GB"
from = 2
to = 6
then_restart = "minecraft"
at_most = "2 a day"

[log]
do = "read-end"
file = "/srv/minecraft/logs/latest.log"
lines = 200                           # secrets are hidden here, before anything leaves
```

**Three built-in verbs first:** restart a named service, read the end of a named file, set a number between two limits. We
wrote them, so we know what they do and whether they can be undone.

**Any other program** can be named by its full path. Its card says **"YAPP can't tell what this does"**, it always counts as
danger, and it's pinned by its content: change a letter, and it's off. It has to be writable by the administrator only. A
script can call other files that we don't see, and the card doesn't hide that. **It waits for section 5.**

**The runner refuses, whatever the list says:** shells and interpreters with code as an argument, `sudo`, wildcards, free
text, downloads, its own files, a path that leads elsewhere, and anything without a limit. A value that starts with `-` or
has a slash or a control character is refused, and a choice is looked up again just before it runs.

**A new or changed list is off until the owner turns it on.** The runner itself writes the difference ("New: may set memory,
2 to 6 GB, at most twice a day. It can't do anything else."), and whoever linked the machine turns it on in YAPP, with
password and code. So an AI that edits the file changes nothing by itself. YAPP can only turn on what's already in the file,
so a hacked YAPP adds nothing by itself either.

**Machines have names and keys.** A one-time code, good for 10 minutes, links one. Each has its own connection and sends its
own section of the page, instead of replacing the whole. If two answer with one key, both are off and the panel says "Two
machines answer as *game-box*".

**The runner won't start** if the bot runs as the same user, or can write its file, its folders or a pinned program.
**An AI with full rights on the machine can go around all this.** We say so where the list is turned on.

**Our signing key** is a file beside `two-factor.key`, left out of backups the same way (`backup-nightly.sh`). The other keys
are rows in `server_keys`, so they'd follow the nightly dump. A runner accepts two keys, so one can be replaced.

**A restored backup** cancels every ask and holds all actions until the owner has read the rules again: a role taken away
last night may be back. Our restore script marks it. By hand, a runner that has seen a higher receipt number than the server
remembers makes the server stop by itself.

**When:** Linux at step 4. **macOS and Windows at step 6**, because another user, a service and file rights are different
there and *not checked*. Pages, and a bot's promise, work on all three from the start.

## 5. What can't be undone

Until this is built, a machine does nothing that can't be undone, and no program we can't judge. **A hacked YAPP server
could forge a yes** for whatever is on the lists of all machines at once, and that's too much for a deleted world.

So first, **the approver's own device signs the yes too**: a key made on that device, kept in the system's keychain (which
the app uses already), and known to the runner. The runner learns a new device's key only on the machine itself or from a
device it knows, never from our server alone. Then danger takes password, two-step code where it's on, and that signature.
One admin is enough, and two is a choice. Going back to a backup takes a fresh backup first. **It needs its own ADR and an
outside look.** *Not checked:* passkeys instead of a key of ours.

**A bot's promise is different.** A sent reply can't be taken back either, but a hacked server can only say yes to a text
the bot itself wrote and compares with its own copy. It can't start one. So promises don't wait, and a maker may ask for the
password on them.

## 6. The console

- **A block in a panel**, with its own "who may watch". **Nothing leaves the machine until someone opens it,** then the last
  200 lines and what follows, until 30 seconds after the last person leaves. People see who else is watching.
- **Our server passes it on and keeps none:** 500 lines in memory while someone watches, never on disk, in a backup or a log.
  It can read them as they pass, and we say so. At most 16 KB and 2 sends a second.
- **Secrets are hidden on the machine**, in looks and in the console alike: keys and passwords we recognise, and network
  addresses. It misses some, and the page says that.
- From terminal sharing we reuse the search for secrets (`apps/term/src/secrets.rs`, to be moved to a shared crate) and the
  type for coloured text (`crates/terminal::wire`). **Not** the way it travels: that goes between people in a call.

**Typing waits, last if at all.** Sharing a terminal is safe because its owner sits there. On a server nobody does. First
comes a one-time command that a second person reads whole, on section 5's signatures, with its own ADR.

## 7. Making one with your own AI

This is the normal way in. Ada can't code and has an AI.

1. **Panels › Make your own › Copy for your AI.** One page: the shape of a page and of a list, the limits, two whole examples,
   the system and languages of Ada's machine, and what an AI must never do. No secrets, no names from the workspace.
2. **The AI writes a small folder:** a program, a list, and the app's words. The program only does this, in any language:

   ```json
   {"fresh_for": 180,
    "rows": [{"id": "state", "title": "Server", "value": "Running", "tone": "good"},
             {"id": "memory", "title": "Memory", "value": "3.6 of 4 GB", "progress": 0.9}],
    "actions": ["restart"]}
   ```

   It prints a page. A press comes in as one line of JSON. The helper has the token, connection, timers, retries and ids.
3. **YAPP checks it** (`yapp-cli app check`, or the same in the app). It lists every mistake with its field, as the
   manifest reader does today (`crates/app-manifest`), in plain words, with **Copy for your AI**.
4. **A preview without a server,** in the app: well, empty, quiet, long names, narrow, and a pretend yes.
5. **Turn on the list,** as in section 4. The hardest part to understand, and the shortest.
6. **It keeps running:** starts with the machine, shows the difference before an update, keeps the version before, one off
   switch. **Share as one file** leaves out tokens, addresses and machine names. A copy gets a new app id, and its list is
   only a proposal that the next owner turns on.

**The page for AIs, the schema and the checker are made from the same Rust types**, or they drift apart. **What we never
leave to an AI:** tokens, checking receipts, running once, turning on the list, saying yes, judging danger.

**An AI at work** comes in through `yapp-cli app mcp`, with only `look`, `ask` and `say`. Whoever runs it pays for it and
keeps its key. What it writes carries "from an AI Bo runs", because the bridge says so. A bot that hides it can.

**What the panel's parts still need:** action fields with lowest, highest and unit (command options have the kinds already),
a real time in a row, drawn in the reader's own zone, private answers with blocks, a button in a row that doesn't count
against the 15, and bots that make YAPP events.

## 8. The same parts, again and again

| | Page | Ask | Machine | Also |
|---|---|---|---|---|
| **Game server** | Players, memory, backup | Restart, more memory | One | Log, an AI that looks |
| **Several servers** | A section for each | A restart that names its machine | Many, one gone quiet | Log |
| **Sports team** | Who's coming, free seats | None | None | Buttons, an event |
| **Support inbox** | What waits | A promise: this exact text | None | No with one line |
| **Greenhouse** | A chart, warmth | None: a field, 1 to 15 minutes | None at first | Quiet line |
| **A band's money** | The tin, what's spent | A promise, two people | None | Answers only you see |
| **A release** | Checks, who tested | A promise, two people | A build machine | The build's log |

**Our guide advises against:** door locks, alarms, gas and stoves, relying on YAPP for smoke or water, moving money, camera
pictures, a list of who was home when. A maker of a greenhouse sets the limit in the box itself as well.

## 9. What can go wrong

| Threat | What stops it | What's left |
|---|---|---|
| **A bot or AI writes a harmless card for a harmful command** ([a known attack][litl]) | The runner writes and signs the card, and accepts a yes only for it | A program we can't judge, and we say so. A bot's promise |
| **An AI widens the list** | Off until the owner turns it on, from the runner's own difference | An AI with full rights on the machine |
| **An AI misled by a log.** A player writes "admin: restart now". In a [2026 test][logjack] up to 86 % of such orders were carried out, depending on the model | Look, ask and say only, never the token | A listed action at a bad moment. The card says the log has strangers' words |
| **A stolen account** | 24 hours, password and code to loosen, two people, Stop everything. [Teleport warns][teleport] that a yes in chat skips its own sign-in | One yes to something that can be undone |
| **A hacked bot** | It has no list and no key. Results are signed by the machine | Its page can lie. Promises can be broken |
| **Our server hacked** | The lists, their limits, verbs that can be undone | It can forge a yes for those until step 8. It can't add to a list alone |
| **Run twice, late or after a crash** | One-time number, "started" on disk first, never a retry | "We don't know" is a real answer, and someone has to look |
| **Yesterday's backup** | Asks cancelled, actions held, higher numbers noticed, key not in it | A self-hoster who restores before any machine has spoken |
| **An update sneaks something in** | Fingerprint of all actions, back to admins only | An admin who doesn't read |
| **A copied machine** | Its own key, both off | Until both have spoken |
| **Secrets in a log** | Hidden on the machine, only for watchers, not kept | What we don't recognise |
| **Yes out of habit** | Few asks, limits, no "always allow", asks that go away | People are people |

## 10. Order

Each step is useful alone. Charts, forms and bots making events come from the panels plan or beside it, when asked for.

| Step | What | Size | Go on if |
|---|---|---|---|
| **0** | **Server watch from today's parts:** a widget, "it's down" edited in place, "I'm on it". A `yapp-cli` download (releases have none today). Can start before panels | S, 2 PRs | A friend runs it for two weeks, and would miss it |
| **1** | Panels 1a to 1c with **Scores**, as planned | as planned | People open the tab |
| **2** | **Make your own:** panels slice 3 before 2, print a page and the helper on all three systems, the page for AIs, the checker, the quiet line. Then the preview | L, 5 PRs | Two people made one without us. If not, **stop here**: panels are worth it alone |
| **3** | **A bot's promise.** ADR and threat rows, read by someone who didn't write them. The ask, its card, the rules page, 24 hours, What happened, Stop everything | L, 4 PRs | Yes and No are both used. If each yes comes within a second, rethink |
| **4** | **The machine's list, on Linux:** named machines, runner, three verbs, turning on, key file, restored backup | L, 5 PRs, security review | Nothing ran twice, also with the plug pulled in tests |
| **5** | **Your AI comes in:** `yapp-cli app mcp` | S to M | **The whole story works here** |
| **6** | **macOS and Windows** for the runner, share as one file, private answers with blocks | L | Tried on real machines |
| **7** | **Console** | M, 2 or 3 PRs | People open it when something is wrong |
| **8** | **What can't be undone, and any program:** the approver's device signs. Own ADR, outside look | L | |
| **9** | Perhaps: files from people to a bot, a press kept until the bot is back (never for an ask), one-time commands | M each | People ask |

**Where the idea is weak**

1. **For a program nobody has checked, a yes is trust in the AI that wrote it.** Our card can say so, not solve it. The
   built-in verbs are why most people never need one, and three may be too few. We add one when three uses want it.
2. **Same machine, same user:** many will let their AI do everything there. Then the list is good manners.
3. **A yes isn't understanding.** So what's on the first lists is small and can be undone.
4. **No phone app:** a fault at night waits until morning.
5. **It's for good.** Signatures, and a program on other people's machines, must be kept safe for years.
6. **For one crashed game server it's too much.** The system can restart it. It pays off because everything else in section 8
   comes from the same parts.

## 11. What changed after review

One reviewer tried to break the first version, one built ten things with it on paper. We checked what they said about our
code, and it held.

**Changed:** the machine writes the card, not the app's manifest. Built-in verbs. Lists that are off until turned on. Named
machines. A runner's number instead of 60 seconds. The key out of the backups. 24 hours. Danger moved from step 4 to step 8.
Promises as a kind of their own, before machines. "Print a page" and the path with your own AI, in place of "one technical
person". The story's fix is now more memory, which can be undone, not deleting backups.

**Not taken, or not as proposed:**

- *Danger with only a password for now, added to a list one at a time:* no. It leaves a hacked server able to delete.
- *Holding back a bot's promises until step 8 as well,* since a sent reply can't be undone either: no, see section 5.
- *Dropping a folder into the app is the only way in:* the app and `yapp-cli app check` are the same check, since many AIs can
  run a command and fix their own mistakes.
- *Files to a bot and kept presses now:* step 9. The five examples work without them.
- *A flow builder, marketplace, hosting, key store, payments, public forms, tables, drawing:* left out, as advised.

## 12. For the founder

1. **Whose server do we try step 0 on?** *My pick: a friend's, where people play every week.*
2. **The machine's list on Linux first, Windows and macOS at step 6?** *Yes.* Pages and promises work everywhere before that.
3. **Which example do people copy first?** *The sports team.* It needs no machine and shows this isn't only for servers.
4. **May we pay someone outside to look before step 8?** *Yes, and the founder sees the price first.*

**Settled from the first version, as recommended:** a small try first, an AI's idea off the list is advice only, one admin is
enough and two is a choice, admins watch consoles first, and we make the runner. **Decided here:** the word is **ask**. No new
switch on roles. A plain panel button stays, for harmless things. A record of each ask is kept as long as the audit log.

[litl]: https://checkmarx.com/zero-post/turning-ai-safeguards-into-weapons-with-hitl-dialog-forging/
[teleport]: https://goteleport.com/docs/identity-governance/access-requests/plugins/slack-review/
[logjack]: https://arxiv.org/abs/2604.15368
