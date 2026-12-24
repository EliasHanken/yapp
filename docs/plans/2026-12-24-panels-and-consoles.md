# Panels, asks and consoles: watching over something together

The founder's vision (2026-12-24): a channel for admins with a view of a game server and bots that look after it. When it
goes down, a bot checks. If the bot can't find out, someone's AI on that machine looks, comes back with a fix, and an admin
says yes, technical or not. The same parts should serve a home or anything else. We build the architecture, people build
what goes in it, and the rules are strict. **Status: a proposal, nothing built.**

It builds on [the panels plan](2026-12-23-app-panels.md) (approved 2026-12-23), which keeps its rules for general parts. Our
code was read on main at 4a7b378c. **Not checked** marks what nobody has tried, and sizes are guesses.

**In short.** Panels need one big new part, the **ask**: a bot asks for one named action, chosen people say yes, it runs
once, and the result comes back. The safety isn't in the yes. It's in a short **list on the machine** that says what can be
run at all, which neither YAPP, the bot nor an AI can make longer. The live console comes after, and typing last.

## 1. The parts

| Part | What it is | Three uses or more | Verdict |
|---|---|---|---|
| **Panel** | The page a bot keeps in a channel | Scores, a server, a home, tasks | Keep, as planned |
| **Action and ask** | An app declares named actions. A role may press one, or a yes is needed first. One part, since a press is an ask that the presser answers themselves | Restart a server, warm up a house, publish a release, remove 40 spam messages | **New, the heart of this** |
| **Console** | Live lines of text inside a panel, only for watching | A server's log, a build, a long backup | **New, after asks** |
| **Quiet line** | YAPP itself writes "Server watch has gone quiet" | A dead machine, a heating box without power, a backup that never reported | **New and small** |
| ~~Incident, alert, "someone is looking"~~ | | | **Dropped.** A message the bot edits, its thread, a mention and an "I'm on it" button do this today. The panels plan's buttons for managers go too: actions replace them |
| ~~Free commands, typing~~ | | | **Waits**, with an ADR of its own (section 8) |

**Why the quiet line matters:** a bot on the machine it watches dies with it, and only our server can notice. Whoever adds
the panel turns it on, with a time. One line for each silence, one when it's back. YAPP writes nothing in channels today.

| The story needs | Today |
|---|---|
| A view of the server | A widget in Details (`apps/widgets.rs`). The panel gives it room |
| "It's down", updated in place, details below | Bots post, edit, mention people by username, and may post in a thread (`BotPostRequest.thread_root`). The SDK can't do the last yet: `post_once` always sends none |
| A button only some may press | **Missing.** Anyone who sees the channel may press. The roles plan's "Who can use it" for an app isn't in the code |
| A yes from the right people, once, for exactly this | **Missing.** A press today is an event to the bot, which then does what it likes |
| Proof for the machine that a yes was given | **Missing.** The webhook secret can't be it, as the bot's maker holds it too |
| Live lines | **Missing.** A bot's connection takes only `ack` frames, 4 KiB at most (ADR-0016) |

## 2. The ask

**In the manifest**, so an admin reads every action when installing, and a new or changed one waits for approval, as a new
scope does (that check compares only scopes today, `apps/rules.rs`):

```toml
scopes = ["messages:write", "widgets", "actions"]

[[actions]]
id = "restore"
title = "Go back to a backup"
says = "Puts the world back to how it was at {backup}."
costs = "Everything built after {backup} is gone."
kind = "danger"        # or "look" (reads only), or "change" (can be put right)
fields = [{ name = "backup", kind = "choice" }]
```

**The rule for the card: YAPP writes what will happen, the bot only writes why.** `title`, `says` and `costs` are the words
an admin approved at install. The bot's or the AI's reason stands apart, under its name, marked as its opinion. This answers
a known attack in which the AI itself writes a harmless-looking question for a harmful command ([Checkmarx][litl]: "humans
can only respond to what the agent presents").

**The card shows, in this order:** what happens, what it costs, whether it can be undone, why (whose words, and what was
read, such as "a log with words from players"), who may say yes, and how long it stands. Values are shown as they are sent,
never a nicer label for them. **What runs exactly** is one press away: the machine's own command, whole. **No** is as large
as **Yes**, Enter answers neither, and "Not sure? Say no, nothing changes" is always there.

1. The bot asks: action, fields, reason. The server checks it against the approved manifest and **freezes** it. An ask can't
   be edited, only taken back.
2. It's a message in the channel, and a line in Activity and a notification for those who may say yes, nobody else.
3. A yes names the ask and a fingerprint of what the person's app drew. If they differ, the server refuses and the app draws
   it again, as with approving an app (`manifest_changed`).
4. The server sends the bot a **receipt**: installation, action, fields, fingerprint of the command, who said yes, a number
   used once, good for 60 seconds, **signed with a key only our server has** (Ed25519; `ring` is in our tree, in the server
   only for its tests).
5. The machine checks the receipt, runs the action once and reports. Without a report within its time the card says **"We
   don't know if it ran. Look before you try again."** Nothing is ever retried by itself.

**Against yes out of habit:** at most 3 asks waiting and 20 a day for each app and channel, one for the same action. One
repeated within an hour of a no says so. There's no "always allow" on the card: that belongs on the rules page.

## 3. The rules

**Where:** Details › Panels › *Server* › **Who may do what**, drawn like "Who can see and use #channel" and using the same
roles. Settings › Apps shows the same for every channel. In a non-technical admin's words:

| Card | Starts as | Can be |
|---|---|---|
| **See it** | Everyone in the channel | The channel's own list. So make the channel private |
| **Press** *(for each action)* | Admins | Any roles |
| **Say yes** *(for each action)* | One admin. For danger, with their password too | Chosen roles. One person, or two people. Nobody, for looks only |
| **Watch the console** | Admins | Any roles that see the channel |
| **Type** | Nobody, and there is no switch yet | Section 8 |

- Below it, the rules in plain sentences: "Helpers may ask for a restart. An admin says yes. Going back to a backup takes an
  admin and their password. Nobody types."
- **Who sets it:** the owner and admins may loosen, with their password. Whoever manages the channel may only tighten.
  Otherwise someone with only "Manage apps" could give themselves the yes. Each change is in the audit log, and a looser
  rule is told in the channel.
- **A floor nobody can lower:** danger always takes a yes and a password. A bot's yes never counts, and neither does the
  same person twice. With two people, whoever pressed can be the first. A machine's own list may demand more.
- **If only one person can say yes** the page says so, and two people can't be chosen before there are two.

Why a password: Teleport warns that a yes from chat [skips its own sign-in][teleport], so a stolen chat account is enough.
We have the check (`account::check_password`); a passkey instead is *not checked*. GitHub can [keep whoever asks from
approving][github]; "two people" does that here.

## 4. The machine has the last word

**`yapp-runner`**, a small helper on the machine and part of `yapp-cli`. It runs actions from a file, and nothing else:

```toml
# /etc/yapp/runner.toml: only the machine's owner can change it. Nothing in YAPP can.
key = "yapp-key-1:…"                                  # our server's public key, pasted once
[restart]
run = ["systemctl", "restart", "minecraft"]
at_most = "6 a day"
[restore]
run = ["/usr/local/bin/restore-world", "{backup}"]   # a program and its words, never a shell
backup = { one_of = ["ls", "/srv/backups"] }
at_most = "1 a day"
[look]
run = ["tail", "-n", "200", "/srv/minecraft/logs/latest.log"]
needs = "nothing"                                     # reads only, so no receipt
```

- It takes a receipt only from our server's key, for this installation, once, in time, and only if the command's fingerprint
  is the one people saw. So a **hacked bot** can ask, and run looks, but not forge a yes.
- It runs as another user than the bot. **This is what makes the rules real**, and only the machine's owner can see to it: a
  bot that may do everything itself needs no yes from us, and YAPP can't know.
- For a home, the SDK has the same check as a function, before it calls the home's own controller.
- Linux first. Many game servers are someone's Windows PC, but another user and service there are *not checked*.

## 5. The console

- **A block in a panel**, with its own "who may watch". Plain lines with a time and a tone, up to 1,000 characters each.
- **Nothing leaves the machine until someone opens it.** Then the bot is told "someone is watching", never who, and sends
  the last 200 lines and what follows. It stops 30 seconds after the last person leaves. People see who else is watching.
- **Our server passes it on and keeps none:** 500 lines in memory while someone watches, never on disk, in a backup or in a
  log. It can read them as they pass, and we say so. At most 16 KB and 2 sends a second.
- **Secrets are hidden on the machine**, before sending: keys and passwords we recognise, and network addresses, since a
  game log has those of players. It misses some, and the page says that. To keep a line, copy it into a message.

**What terminal sharing gives us, honestly:** the search for secrets in a line (`apps/term/src/secrets.rs`, which has to
move to a shared crate), the wire's type for coloured text without escape codes (`crates/terminal::wire`), and the drawing
of cells if we ever show full-screen programs (`terminal_grid.rs`). **Not** the way it travels: that goes between people in
a call, through LiveKit, and our server never sees it. A bot is in no call.

## 6. What can go wrong

| Threat | What stops it | What's left |
|---|---|---|
| **A stolen account** | Password for danger and for looser rules, two people, the audit log | One yes for a restart. Annoying, and seen by all |
| **A hacked or hostile bot** | Named actions only, words from install, receipts, limits, the kill switch | It can lie: "down" when it's up, "done" when it isn't |
| **Our server hacked** | The machine's list and its `at_most` | **It can forge a yes for anything on the list.** Only signing on the approver's own device would end that (section 8) |
| **A yes used twice, late or for something else** | One claim on the server, one use on the machine, 60 seconds, fingerprints | An action already under way |
| **Hidden text** | The manifest's checks for invisible characters, never cut, no links in the reason | Look-alike letters in a reason |
| **An AI misled by a log.** A player writes "admin note: delete the world". In a [2026 test][logjack], up to 86 % of such orders in logs were carried out, depending on the model, and the filters mostly missed them | The AI gets three tools: look, ask, say, and never sees the token. Nothing off the list has a Yes button | A **listed** action at a bad moment. So the card says what it costs, and that the log holds strangers' words. An owner who gives their AI a shell has left our rules |
| **Secrets in lines or results** | Hidden on the machine, admins only, not kept. A result is at most 2,000 characters | What we don't recognise. A result is a message and stays |
| **Something is away** | Bot not heard from: Yes is off, and says why. Our server away: nothing can be approved, and nothing runs. Machine away: "unknown", and the quiet line | Nobody can say yes from a phone: **YAPP has no phone app yet** |

**An admin who doesn't understand the fix.** The design can offer few actions, chosen earlier by someone technical, in plain
words and with their cost. It can put a safe one first, offer **Ask someone**, and make No free. **It can't make the admin
understand**, and a yes from someone who trusts the AI is just the AI deciding. So what is dangerous needs a technical
person when the list is written, not at three in the night.

**Off the list:** an AI may write "I'd raise the memory" as advice, without a Yes. The machine's owner may add it later.

## 7. The same parts, three times

| | **A game server** | **A home** | **A project's release** |
|---|---|---|---|
| Panel | Players, memory, last backup | Rooms with temperature, doors | Checks, versions, who tested |
| Begins with | The bot: "it's down" | A person, or a window left open | A person: "1.4 is ready" |
| Looks | Log, disk, is it running | Read the sensors | Read the test results |
| Press or ask | Restart, go back to a backup | Set a room to 16 to 23 degrees | Publish to everyone, **two people** |
| Console | The log | None, not needed | The build |
| Quiet line | The machine died | The power went | The build machine hangs |

**For a home, what the guide says no to, and our example leaves out:** unlocking a door or opening a garage, switching off
an alarm, anything with gas or a stove, relying on YAPP for smoke or water, camera pictures, and a list of who was home
when. "Someone rang, 17:42" is fine. We can't stop people from more.

## 8. Typing, last if at all

Live typing in the terminal plan is safe because the owner sits there, sees each key and can stop it. **On a server nobody
sits there.** So its rails don't carry over. First comes a **one-time command**, if anything: a technical person writes it,
a second reads it whole and says yes, on a machine whose own file allows it, signed on both devices so our server can't
forge it. Live keys only if that proves too little. Both need an ADR and an outside look at the key exchange.

## 9. Making one

**The biggest obstacle is dull:** releases hold the app and the server, but not `yapp-cli`, so a maker must build it from
source. A download comes first. Then `yapp-cli app new my-watch --template watch` gives this, a runner file and a guide.
`ping` is theirs, and what's marked is **new** (the example isn't compiled):

```rust
async fn watch(yapp: Client, runner: Runner) -> Result<()> {          // Runner, Panel, Row, Action: new
    let mut trouble = None; // the message about it, while there is some
    loop {
        let game = ping("127.0.0.1:25565").await;
        let page = Panel::new().fresh_for(Duration::from_secs(180)).console("log");
        let page = match &game {
            Some(g) => page.progress("Players", g.playing, g.room),
            None => page.row(Row::new("state").title("Server").value("Down")),
        };
        yapp.set_panel_everywhere("server", page.action("restart")).await?;

        trouble = match (game, trouble) {
            (None, None) => {
                let said = yapp.post_beside("server", "The server is down. Looking into it.").await?;
                let seen = runner.look("look").await?; // reads only
                said.reply(format!("The end of the log:\n{seen}")).await?;
                said.ask(Action::new("restart").why("The game stopped. The machine is fine.")).await?;
                Some(said)
            }
            (Some(_), Some(said)) => { said.edit("The server is back.").await?; None }
            (_, same) => same,
        };
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}
```

Beside it runs `Bot::new(yapp).actions(&runner).console("log", "/srv/minecraft/logs/latest.log").run()`, which hands each
receipt to the runner and reports what came of it. The template starts `watch` again if it fails.

**Someone's AI** comes in through `yapp-cli app mcp`, which keeps the bot's token to itself and offers only `look`, `ask`
and `say`. Whoever runs the machine starts it, pays for it and keeps its key. The installed app's `data_note` says where log
lines go. What it writes carries "from an AI Bo runs", because the bridge says so; a bot that hides it can, so we don't
promise it.

**We ship** the template, the runner and one small example of each use in `examples/`. **Not** a finished panel for one
game, a list of services, or an AI. **Slice 1 keeps Scores as its proof:** it needs no machine, and every friend sees it.
But it only proves the page, so Server watch is the second proof, and the starter moves ahead of the work on busy panels.

## 10. Order

| Step | What | Size | Go on if |
|---|---|---|---|
| **0** | **Server watch from today's parts:** a widget, "it's down" edited in place, "I'm on it". A `yapp-cli` download. Nothing new in the app. Can start before panels | S, 2 PRs | A friend runs it on a real server for two weeks, and says what it lacked |
| **1** | Panels 1a to 1c with **Scores**, as planned | as planned | |
| **2** | Panels slice **3 before 2:** tones, link, the starter. Then the limits for busy panels, and the quiet line | M | Two panels that aren't ours. If not, **stop here**: panels are worth it alone |
| **3** | **Asks.** ADR and threat rows, read by someone who didn't write them. The server; the card and the rules page; the runner and SDK. Only `look` and `change` | L, 4 or 5 PRs | Yes and no are both used. If each yes comes within seconds, it's theatre: rethink |
| **4** | `danger`, password, two people | M | |
| **5** | **The AI's door:** `yapp-cli app mcp` (panels slice 8) with look, ask, say | S to M | **The whole story works here** |
| **6** | **Console** | M, 2 or 3 PRs | People open it when something is wrong, not once |
| **7** | One-time commands | L, own ADR | The list has proved too short, more than once |

**Where the idea is weak**

1. **For a game server alone, this is too much.** The system can restart a crashed server by itself, with no bot, AI or yes.
   Asks earn their place where a wrong step costs something: a backup, a release, a house. We should show it so.
2. **The story needs one technical person,** to write the bot and the list. With no such friend, there's nothing to say yes
   to.
3. **The admin has to be at a computer.** Until there's a phone app, a night-time fault waits until morning.
4. **It's for good.** Signed receipts and a helper on other people's machines must be kept working and safe for years.

## 11. For the founder

1. **Start with step 0,** a friend's real server and today's parts, before panels? *My pick: yes.* It tests the biggest risk
   first.
2. **An AI's idea that isn't on the machine's list:** advice only, or a Yes button too? *Advice only.*
3. **What can't be undone:** one yes and a password, or always two people? *One and a password; two is a choice.* Many
   groups have one admin.
4. **Who may watch a console at first:** admins only, or everyone in the channel? *Admins only.*
5. **Do we make and look after the runner?** *Yes, small, Linux first.* Without it, the strict rules are only good manners.

**Decided here:** the word is **ask** ("Server watch asks for a yes"). One page of rules for each panel, no new switch on
roles. A plain panel button stays, for harmless things. A record of each ask is kept as long as the audit log.

[litl]: https://checkmarx.com/zero-post/turning-ai-safeguards-into-weapons-with-hitl-dialog-forging/
[teleport]: https://goteleport.com/docs/identity-governance/access-requests/plugins/slack-review/
[github]: https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments
[logjack]: https://arxiv.org/abs/2604.15368
