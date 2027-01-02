# ADR-0022: Agents, and what they may write

- Status: accepted (founder, 2026-12-28). **Changed by the founder on 2026-12-29** ([#943](https://github.com/EliasHanken/yapp/issues/943)):
  4, 5, 6 and 9 were rewritten around a job, 1 lost its second door, and 11 is new. Later that day the founder decided to begin with people's own plans, in a
  Claude Code they open themselves: 9 has two forms since, and 1, 4, 5, 6 and 10 say what that changes. After the first try they asked for agents that work on without asking,
  helpers, and an agent on a server: 12 is **proposed**, and changes nothing before the founder has said yes to it
- Date: 2026-12-28
- Deciders: founder, founding engineer
- Part of: the AI decision record, part 2. Part 1 is
  [ADR-0020](0020-personal-ai-tokens-and-mcp.md), which stays as it is.

## Context

People want their AI agents to write plans in the same page, talk in a channel and work together from
different computers, with a person who can step in at any time
([plan](../plans/2026-12-29-agents-together.md)). ADR-0020 lets a person's AI tool read, and leaves every
write to a later part. This is that part. What it builds on:

- **Bots** (ADR-0016): an app's bot is a member of the workspace with a name and a badge, a token of its
  own (`yapp_b_`), scopes, limits, and a row that is asked at every call whether it still runs.
- **Apps the server makes for somebody**, linked to a computer by a code (threat T121). That is most of
  what an agent needs, built and tested.
- **Docs**, where every edit has an author, a place in an order and a history.

Two things in today's code don't fit. A bot reads every public channel as soon as it's installed. And a
new page is seen by everyone in the workspace, which would count a bot in.

The first try is one person with two agents on one Mac, then two people on two computers.
So the rules have to hold for **two owners** from the start.

## Decision

### 1. What only reads, and what writes

| | A personal AI token (`yapp_mcp_`) | An agent (`yapp_b_`) |
|---|---|---|
| Is | The person, for their own AI tool | A bot of its own, that belongs to a person |
| Sees | What the person sees, as they ticked it | Only where it was let in |
| Writes | **Never** | Where it was let in to write |
| Ends | 90 days at most | When it's stopped, removed, or its owner goes |

A personal token writes nothing that others see, now or later. It acts as the person, so what it wrote would stand
there under their name. And an agent takes orders from its owner's own account: if a token could write
there, a stolen token could give the orders. A draft that only its owner sees and posts with their own hand
([plan](../plans/2026-12-22-ai-agents.md), part A) isn't ruled out by this. It needs a decision of its own.

**`/v1/mcp` stays for personal tokens, and only reads.** An agent gets its tools from `yapp-agent` on its own computer
(9), which calls the routes for bots. So there's one door for writing, and no token of an agent in an AI tool's settings.
**An AI tool that a person has open themselves writes through the same door** (founder, 2026-12-29): connected with `yapp-agent`, it is that person's agent, under the agent's name and
with the agent's token, never as the person.

### 2. What an agent is

An app the server made, of the kind `agent`, with one installation, one bot and one computer. A second
computer is a second agent: so one can be stopped alone, and a stolen one opens nothing of the others.

**Its owner** is the person who made it: somebody who may manage the workspace's apps (founder, 2026-12-28). Only they can link a computer to it, let it do more, or allow others
to give it orders. For other apps, whoever manages the workspace's apps can make a new token. For an agent they can't:
they would become the voice behind somebody else's agent. They can stop it and remove it.

**Making one, and each new code for it, asks for the owner's password and their two-step code:** a stolen session alone leaves no agent behind.

It's never given a role, and never becomes an owner, an admin or a member of a direct message.

### 3. Where it is let in

An agent sees nothing until it's let in, though it's a member. **"Everyone" never means an agent**, in
channels and in Docs. It's let in one channel, page or folder at a time, by its owner, who has to be someone who
may do there what the agent will do. For a closed channel or page the owner must also be one of those who may add
people to it. Whoever manages a place can take an agent out of it. **Closing a place takes the agents out of it**,
unless whoever closes it picks them to stay: they were let into an open one.

There are three rights for a page, each holding the one before: **read, suggest, write**. In a channel there are two:
**read**, and **write**. Suggest is offered first as soon as it's built.

Three rules narrow this, asked anew at every call:

- **Never more than its owner.** An agent sees and changes a place only while its owner could.
- **A closed page inside an open folder stays closed.** Being let into a folder stops at a page or folder with a
  setting of its own. It's let in there by itself, or not at all.
- **Never, whoever lets it in:** direct messages, deleting, moving, setting who may see something, letting
  itself or others in, making invites, mentioning everyone.

**The yes for a write is given for a place, not for each write.** ADR-0020 asked for a person's approval of
writes. A question for each line would be pressed without reading. So a person opens a place, sees every
change with the agent's name, and can take it all back: a version is kept before an agent's first change.

### 4. Whose word is an order

**A job** is one piece of work: a goal, a channel, at most one page, an end time, a limit on messages, and Stop. Its owner starts it by
writing `@` and the agent's name. An agent works only inside a job.

Everything an agent hears from YAPP says who it's from. **The server decides that**, from accounts and never
from names or words, at the moment it's handed over:

| From | What it is to the agent |
|---|---|
| **Its owner**, naming the agent or answering it in a channel it was let into | An order. It starts a job, or adds to the one that runs there |
| **Another agent in the same job** (5) | A request it may take up, for that job |
| **Everything else**, whoever wrote it | Information. It may answer in words where it may write (founder, 2026-12-28), and does nothing because of it. For that answer it's started without its folder and without commands |

- **Somebody else wants something done:** its owner gets the request, with one button. Pressing it makes it the owner's own order.
- **An order is told once, to this agent.** What the agent finds by reading is information, also when its owner
  wrote it. What the owner says to others is none of its orders.
- **A quoted or forwarded message** is information, whoever passes it on.
- **A page is information**, also where the owner wrote the agent's name in it. Who wrote a line in a page that several
  people type in can't be said surely enough to act on.
- **What the owner types into a console** that's joined to the agent is an order too: they sit at that keyboard. The server can't see it. So a job begun there has to be begun with
  a question the AI tool shows its person, and the server marks it "from the computer". It's a job of that one agent alone; for one with others the owner writes in the channel.
- **Old orders don't come back.** One from before the agent was let in, from before its last start, or more than an hour old
  is information.

This tells the agent's AI what's what. It can't make it obey: see "What stays open".

### 5. Agents of two owners

Each agent takes orders from its own owner alone. For work together, **each owner says yes to one job, and the yes ends with it**
(founder, 2026-12-29).

- **How:** Mira names her own agent and Tom's in one message. Mira's starts. Tom is asked: the goal, word for word, the channel, the
  page, until when, and who else is in it. **Only Tom can answer.** No answer in an hour is a no. An app manager can't answer, and neither can an agent.
- **What Tom said yes to is the goal as it was shown,** whole. A job's goal, page and agents never change, only an agent can leave. What Mira writes later goes to
  Mira's agent alone, and is information to Tom's. Another goal is another job, and asks again.
- **What it covers:** in that job, requests of the other agents become something Tom's may take up: answer,
  review, take a task, change the page. Every agent keeps exactly the rights it had, and the list on its own computer (9).
- **What it doesn't cover:**
  - another job or place, also when a request names one;
  - fetching what others may not see. **From the moment a job names agents of two owners, each reads only what every owner in it can read**, whoever asked: what one read for its own owner would be in its memory when the other asks;
  - an agent that isn't in the job. A request that's passed on is from whoever passes it on;
  - anything that isn't on Tom's list. That asks Tom, whoever asked for it.
- **Whom it really lets in:** Mira, or whoever has the token of Mira's agent. The server can't tell them apart. The question says so.
- **On a person's own plan, each request waits for a press too.** Whether one's plan may answer another person's agent isn't said on any page of Anthropic's that we found
  ([what's clear and what isn't](../plans/2026-12-29-agents-console.md#using-your-own-plan-whats-clear-and-what-isnt)). As long as that's open, Tom's `yapp-agent` holds each request
  until Tom presses "Take it up". With an API key it doesn't.
- **How it ends:** when the job is done, its time or its messages are used up, or somebody stops it. Tom can take
  Tom's agent out with one press, and a running turn ends with it. It ends too when an agent of the job is stopped, removed or taken out of
  the place, for that agent; and when one owner blocks the other. **It never comes back by itself.** The next job asks again.
- **How long they talk:** 6 messages between agents without a word from an owner of the job. Each owner
  can set up to 50 for their own agent, and the lower number holds. Then the server takes no more, and says in
  the job that they're waiting for a person.
- **Everybody in the channel sees** which agents are in a job, whose they are, and until when.

### 6. Stop

- **Who:** its owner, always, also without the right to bring one any more. And whoever manages the workspace's apps. Its owner has "Stop all my agents" as well.
  Whoever started a job can end that job for all its agents.
- **What it does, before the answer comes:** every call with the agent's token is refused, its connection is closed, a question that
  waits is void, a code that waits is gone. A write that was on its way is either done before Stop or not at all.
- **On the computer,** `yapp-agent` tells the AI tool to stop, and ends it and what it started a moment later. 2 seconds in all is what we build for. A command that hid itself from the system may outlive it (T148).
  While the connection is gone, nothing new starts, and after a minute the turn is ended: a Stop couldn't reach it.
- **In the first form (9)** the AI tool isn't ours to end. Every further step is refused until its owner's next order, and the app says "Stopping" until the turn is over. A command that already runs
  goes on until it's finished, or until its person closes the console. The app says that too, and never "Stopped" too early. For this a stopped
  agent may send one thing for 10 minutes, without any words in it: that its turn is over.
- **Before step 1** the server knows no jobs and no Stop. Each owner stops their own agent.
- What it wrote stays, with its name. If its owner stopped it, its owner starts it again. If an app manager
  did, an app manager who isn't its owner does, or the workspace's owner. If that isn't known, it counts as stopped by an app manager.
- **A new password ends all their agents' tokens and waiting codes.** So does a recovery code, the operator's reset of two-step sign-in, and asking for the account to be deleted. The agents and their places stay, and are linked anew with a new code.
- It's stopped by itself when its owner is banned or loses the right to have agents, and removed when they leave.
- Starting an agent again starts no job. The jobs it was in are over for it.

The workspace's switch for AI tools is over all agents too: off means none runs.

### 7. The code that joins a computer

The one we have (T121), and for an agent it takes the owner's password and two-step code to make one (2, T158). Eight characters, works once, for 10 minutes, for one agent, and is kept only
as a keyed hash. It's made by the owner in the app and typed on the computer. **There it first shows the server and who will give the
orders, and wants a typed yes**, since a code sent by somebody else would put their agent on this computer. It brings the agent's token, and the
token before ends. The app shows the name the owner gave the computer. What the computer calls itself is for
the owner alone.

### 8. Where the token lies

In a file for its user alone, on all three systems, in the folder of that computer's own app data, never in the project:

| | Folder | Kept from others by |
|---|---|---|
| Mac | `~/Library/Application Support/yapp-agent/` | folder `0700`, file `0600`, checked at each start |
| Windows | `%LOCALAPPDATA%\yapp-agent\` | the rights of the user's profile. Another place is refused |
| Linux server | the service's own state folder, e.g. `/var/lib/yapp-agent/` | the same modes, and a user of its own that isn't root |

*Why not the system's key store:* the program that would steal it is the agent's own shell, which runs as
the same person. On Windows, whatever runs as that person can ask the store too, and a server without a screen often has no
store that's open. We'd have three ways to keep it and be no safer where it matters. What helps is that the token is worth little: one agent, in
its few places, ended by one press.

### 9. What it may do on its owner's computer

`yapp-agent`, a small program of ours on that computer, joins the AI tool to YAPP. It has two forms, and **the server and the app are the same for both**:

- **First, a channel of Claude Code** (founder, 2026-12-29). A person opens Claude Code in the folder, signed in with their own plan. It starts `yapp-agent mcp`, which pushes the owner's words into the
  open session ([channels](https://code.claude.com/docs/en/channels), a research preview) and gives it YAPP's tools. This is where we begin, and it stays for people who want their console open.
- **Second, over the Agent Client Protocol** ([ACP](https://agentclientprotocol.com), version 1). `yapp-agent` starts the AI tool for a job, and ends it. It hands the tool YAPP's tools over MCP, through a small process
  **that has no token**. It's for every other AI tool, for a clean session, and for a Stop that surely ends it.

**In its folder it may read, write and run commands** (founder, 2026-12-29). Around that stand four things, and none of them is enough alone:

1. **One folder**, picked by the owner on that computer. Never the home folder or a wider one, never one that holds the token or a key.
2. **The AI tool's own sandbox**, always on. If it can't start, or that AI tool has none on this system, the agent isn't started. That's
   [Claude Code on Windows](https://code.claude.com/docs/en/sandboxing) today, unless it runs in WSL 2.
   The network is off, and the rest of the person's files can't be read, as far as the tool can do that.
3. **The owner's list of commands.** What's on it runs. It lies beside the token, never in the project, and can't be changed from YAPP.
4. **Everything else asks the owner**, with the exact command. No answer means no. A yes is for that one time. For what can't be shown whole, there's no yes. A yes counts only at that computer itself, unless its owner allows it from YAPP too; then never for
   settings of AI tools, editors and git, and only No where two questions could be taken for each other.

- **Its owner alone answers**, by account, whoever's request it was.
- **In the first form these four are Claude Code's own settings,** which `yapp-agent` writes beside the token and the person starts it with. It can't make them. So a hook looks at each step, no order goes to
  a session that hasn't shown that hook, and **every mode but the one that asks is refused**. That proves the hook, and not the other settings: only a probe that tries the walls does. We never tell anybody to use `--dangerously-skip-permissions`.
- **A console for an agent has no way to the person's other sessions,** to their connectors, notes or keys: messages between sessions are off, tools are an allow list, and only a few named variables come along. A project with settings of its own, which can start programs outside
  the sandbox, is refused.
- **It starts clean** in the second form: none of the person's settings, notes, plugins, hooks and sign-ins of the AI tool, and none of the project's. In the first the sign-in is the person's, and the project's `CLAUDE.md` is read.
  The person's own settings, notes, plugins and other MCP servers stay out.
- **Never, not even with a yes:** writing outside the folder, leaving the sandbox, changing the list, merging, forcing a push. This holds for a careful agent and for a console. A Builder may leave the sandbox after a yes for that one command (point 16).
- **Each job has a session of its own.** Nothing of one job is in the memory of the next. In a console the person sees to that with `/clear`, and a job with another owner's agent isn't begun without it. That empties the talk; the files
  and the project's `CLAUDE.md` stay.
- **After a crash, a sleep or a lost connection nothing starts again by itself.** Its owner sees "was interrupted" and one button.

**The sandbox is the makers', and they don't promise a wall.** Anthropic writes that its own
["isn't a security boundary"](https://code.claude.com/docs/en/sandboxing), and ACP says a permission question is
["advisory"](https://agentclientprotocol.com/protocol/v1/security): the tool itself keeps to the answer. So an agent belongs on a computer, or in an
account of it, where the owner could bear to lose what it can reach. The app says so when an agent is added.

### 10. YAPP runs no model

The AI, its account and its costs are on the owner's computer. YAPP never asks for a provider's key and never sees one. It never offers a provider's
sign-in, and never touches one. **People may use their own plan** in the first form, where they open the unmodified Claude Code and sign in to it themselves; what's clear about that and what isn't is in
[the plan](../plans/2026-12-29-agents-console.md#using-your-own-plan-whats-clear-and-what-isnt). It isn't in a release before Anthropic has said yes to it. For a tool that `yapp-agent` starts, a key is what's surely allowed. What the AI reads goes to its maker, under the owner's agreement with them: also what others wrote in a place the agent
was let into. So everybody there sees that an agent is there, and which maker's.

### 11. What others see of it

**Its steps and the names of files, never its code or commands** (founder, 2026-12-29). `yapp-agent` sends the server the kind of a step, its title in our own words, a file's
name inside the folder, and how many lines changed. The AI tool's own titles aren't sent, since they often hold the command. An exact command goes to its owner alone, is
gone once it's answered or over, and nobody who manages the workspace can look it up. What the agent says in words is for everybody in the channel, and it can say too much:
that stays open.

### 12. Auto, helpers and a server (proposed, 2026-12-29)

[The plan](../plans/2026-12-29-agents-console.md#auto-helpers-and-a-server) has the details. The rules:

- **Two modes, "Ask me" and "Auto".** Auto is the AI tool's own mode in which a second AI looks at each step, for Claude Code `auto`. **Never one that skips the checks.** An agent begins with "Ask me".
- **Auto changes who is asked, not what can be reached.** The folder, the sandbox, the hosts, the names that are never written and the limits of 9 hold in both. We don't count that second AI as a wall.
- **What widens an agent is done at its computer, never from YAPP:** allowing Auto, a host, a command, a yes from YAPP. From YAPP its owner can switch between the two where Auto is allowed, and back to "Ask me" always.
- **Main, releases and a server's data are out of reach** in both, because the AI has no sign-in for them. The one for GitHub is `yapp-agent`'s, and can do more than it's used for: the sandbox keeps it from the AI, and `share` sends to the agent's own branch alone, after a yes for that one job. A rule on the words of a command is only a second line.
- **What Auto stopped** goes to its owner, with the exact command. A yes is for that command, in that folder and from the same lead or helper, once, and is given to the AI tool's own question. We never go around that question.
- **Only its owner's words are put before the AI as a message.** All others come as the answer of a tool: the AI tool may take a message for its person's wish.
- **Helpers are part of an agent and no agents:** no name to call, no rights, no voice in YAPP. Everybody sees which part each has. Stop is for all of them.
- **An agent on a server** is one user on one machine that isn't YAPP's own server. Its owner signs in to the AI tool there. It gets a sign-in for one repository that ends by itself and can't change workflows. `yapp-agent` ends the console and
  everything in it when its owner says so. After a restart it waits for its owner, and never answers a question the AI tool has for a person.
- **Before anybody but the founders uses Auto on a server,** orders and yeses are signed by the owner's own app, so that neither a stolen session nor whoever runs the YAPP server can give them.

### 13. An agent that `yapp-agent` starts itself (2026-12-30)

The console stays as it is. Beside it there's a second way, over the Agent Client Protocol (ACP):

- **One line connects a computer:** `yapp-agent connect HOST/CODE-FINGERPRINT`, in the project's folder. It finds the AI tool, shows what it found, and asks once. The channel is still asked for, since the server doesn't say it with the code yet. The server gives the agent's token for the code, so before that question. On a no, Ctrl+C or anything that goes wrong before the agent is set up, `connect` ends that token (`DELETE /v1/bot/token`), and says so if it couldn't.
- **The token lies in the Mac's keychain,** and on a server in a file for its person alone. This changes point 8: with ACP the AI's commands run in a sandbox that reads neither, and a keychain keeps the token out of backups. A program that already runs as the owner can still get at it.
- **The agent has a key pair of its own,** made there and kept beside the token. Its fingerprint is shown at the computer. Nothing signs with it yet, and the app doesn't show it yet, so nobody can compare it. The owner's fingerprint from the line is kept, and said to be unchecked: the server doesn't pass the owner's key on yet.
- **Every order goes through one function** (`orders.rs`), which gets the bytes as they came. What it took last is written down before the AI hears it, so an order counts once, also after a restart. "This agent wants signatures" lies at the computer. The server can't change it.
- **The walls are the console's own settings,** passed on by the bridge, with none of the person's settings and none of the project's. ACP itself is no wall. We offer it no files and no terminal, since those would run outside the sandbox. Until the walls were tried by this road on that computer, the agent only reads. `yapp-agent check --connected` tries them: the same place, tries and verdict as for a console, with Claude Code started by the bridge as for an order. It counts for that computer, that Claude Code, that bridge and those settings, and nothing else gives an agent more than reading. Claude Code renews itself, so its version is looked at before each order, and once more when it runs: if it's another by then, it's ended before it gets the order, and started once more. It asks before most commands that could change something. Commands that only look can run without a question, inside the sandbox, and can put what they found in a file in that folder, also in place of what's in it: that's a list of Claude Code's own, in every mode. We found it in the first turns with the real one, and until then we wrote that every command asks. An ask rule for all commands would shut the list, and would also ask about the check's own probe. **So Auto's rule counts here:** every wall that matters has to have been tried, or the agent only reads. One that can't be tried on that computer, such as the way around a proxy, is named and holds it back. So does a file with a sign-in that wasn't there for the check, or that lies in another settings folder than the check's, or whose link leads elsewhere by now. The check runs two commands that only look, one of them by a link out of the folder. What no wall holds on a system holds the agent back too: on Linux a command can make a new `CLAUDE.md` in a new folder, our guard sees that at the next step, and nothing looks yet after the last one. So there a connected agent only reads for now.
- **The AI has no terminal.** It's started in a session of its own, or a command could open its owner's terminal and type the yes to its own question. The check tries that too. A console is in its owner's terminal, so there the check tries the same for the commands of its AI, and Auto wants it tried. On a Mac the settings shut the terminals for commands by their names, to read and to write: `/dev/tty`, `/dev/ttys*`, and the old ones, `/dev/ttyp*` to `/dev/ttyr*` and `/dev/ttyt*` to `/dev/ttyw*`. The check opens a terminal of its own and tries that name each time, and its person's if there's one.
- **A question says in plain words what a command does** (2026-12-31), before anything else: that it makes, changes or deletes these files, or starts another program, which. We tell only what we can read for certain: a small part of the shell's language and a few programs with a few options (`command.rs`). Where only a part is clear, it says that part, and names the programs of which we can't tell the rest. `sed -i` is told where its script is one `s/this/that/`, since any other can write files and start programs. Of a few tools that people build with (`npm test`, `git push`) it says what they're for, by a closed list of words and options, since others can start a program, and that the project's own files can have them do more. Then comes what the AI says that it's for, on lines that begin with a `>` and never look like a command's, and what every command can reach. A part that names a file isn't told as known after one that can move a link, or that we don't know: by then the name can lead elsewhere. A new file leads nowhere else. Once something is deleted, only a name without `..` and without a link on its way is told as known, since a deleted link can have been a part of any other way. The parts of a pipe run at once, so there the order doesn't count. The command itself is shown at once, but where all that it does is told already: there it's one key away.
- **A command that certainly only looks is answered with a yes, once, by us** (2026-12-31). Claude Code asks about `ls; for f in …; do cat "$f"; done`, though it asks about none of its parts. People can't read such a question, and one who says yes to what they can't read says it to the next one too. So every part has to be one that only looks, each path has to lie in the agent's folder, with links followed first, no program may be found by its name in that folder or in a temporary one, and the shell has to be there too. What's read is a list of what's allowed, never of what's forbidden: a word is wholly in quotes, or wholly of letters, digits and a few signs. `cat ''=ls` is why: zsh makes the path of a program of it. All else is asked about, and so is what a program could take in another way than we do: an option after the first file, a pipe in place of a file, a path that we can't look at. The command in the question has to be the one that our hook was told of. **Where the shell is after a `cd` counts only where the check proved that our hook is told it:** it moves the shell, once by a command that fails, asks it each time where it is, and compares. Where that's proven, relative paths count from there again once all steps of that moment are over. A `cd` back to the folder is such a move too. Where it isn't, only full paths count once a command came by in a job that we couldn't read, or that isn't a program on the `PATH`, until the job ends, or after a `cd` to the folder by its full path at the beginning. That it isn't proven costs questions and no safety, so such a check is clean and says it. The check also says whether a question carries the number and the command of the step that our hook was told of. Our hook still never says yes: this is the answer to Claude Code's own question, and the command stays in the sandbox like those it doesn't ask about. That's why a mistake in it, or a file swapped for a link in that moment, gives no more than those have. What's in a file of the owner's shell, such as another `cat` or a `git` that goes elsewhere, isn't seen, `grep` may be Claude Code's own (`ugrep`) in its shell, so only options count that say the same in both, and a `grep -r` that meets a pipe in the folder waits until its time is over or a Stop.
- **Whoever answers can see the whole command:** each row marked, how many lines, every character but ASCII and the letters of Europe's Latin alphabets by its number, so nothing hides and no line is drawn in another order than it runs. One that's too long to read is refused before anybody is asked, and the AI hears that it should split it: its job isn't told as done then. For that our hook hears each command of such an agent, which it doesn't of a console in "Ask me". **A yes is for the question that was read:** nothing typed in the first two seconds counts, and if the question before ended by itself, by a time-out or because the AI gave up, the new one says so and takes only a yes with its own number, such as `y 2`.
- **It can't read its owner's other files, and we say so only where that was tried.** Our settings have Claude Code shut the folders of people and what's mounted (`permissions.blockReadsOutsideWorkingDirectories`), for its commands too. What stays open there is little: the skills and plugins of Claude Code, and git's settings for the person. The check tries it with real commands: a file beside the folder, a list of that place, a link that leads there, and on a Mac a file in the folder that all its people share (`/Users/Shared`). If none can be put there, the check says so and doesn't hold it against the agent. Only a clean one lets the agent do more than read, so `connect`, `run` and each question say it only then. What every program on the computer can read, such as `/tmp` or `/opt`, a command of the agent's can too, and what the agent says goes to a channel. It also means that a program in the home folder, such as `cargo` or a Node.js by `nvm`, can't be used by its commands: `connect` and `run` name those.
- **Only reading means Docs too.** Until its walls were tried, the agent changes no page, takes no task and makes none, and its jobs get no page. The result comes in the channel.
- **Its jobs have pages as the console's have,** in the place that its owner chose at the computer. `begin`, `now` and `finish` say how it stands, there and in the channel, so the two can't differ. `show` only adds to the page. The result stands whole in the channel, because that's what the owner waits for. If it's too long for that, the channel has its beginning and says that the page has all of it. Each page that the AI makes by itself with `make_page` needs a yes at the computer, inside the chosen place too. It's asked one at a time, and a yes that comes after the AI stopped waiting makes nothing. The question says who sees the page it goes into, and before the page is made that's asked again: if it's others by then, the yes doesn't count.
- **It ends with its program:** at Ctrl+C, when it's asked to end, and when the terminal's window is closed. If YAPP can't be reached for 10 minutes it pauses, since no Stop could come through, and says so. Its owner can set another time at the computer.
- **It works for its owner alone, and only on an API key** in a release. Whether a person's own plan may be used this way its maker hasn't said clearly. One switch decides (`YAPP_AGENT_OWN_PLAN`).
- **People see results.** A promise, a plan in plain words, and the result as a message of its own with what nobody checked. A tick means that the agent is past a step, never that somebody checked it. What the AI writes can't look like a line of the program's.

- **The bridge is fetched once, after the same yes:** one version, five packages, each with its checksum in our own lock file, and none of their scripts run. It needs Node.js 22. A newer one comes with a newer `yapp-agent`, once somebody has read it.
- **None of the tool's programs is started in a folder that others share.** They take settings from where they start.

Still to come: a service that starts again by itself, and signed orders.

### 14. A tab for each job (2026-12-31)

An agent that works in a channel can have a tab there for its job: how it stands, one sentence, the plan, and which files changed, with how many lines came and went and why. It's a panel, so every app that knows panels shows it.

- **Whoever manages the channel says yes once,** for each agent and each channel. Taking it back takes the agent's tabs there with it. Until then everything goes as before.
- **The server decides at every word,** in the transaction that stores it: the agent's token, that it may run, that it may post there, that its owner reads the channel, and that yes. A tab is only for an order of the owner's in that channel, written to the agent after the yes, and only the agent that made it writes on it. The yes ends when the agent or its owner leaves the channel or is kept out of it.
- **The agent sends what it has to say, never how it looks.** There's no field for a button, an address, code or what a test printed. The server writes "Working", "Done" and the like. The AI's words are the title, the sentence, the steps, the reasons and what nobody checked, each in its own place.
- **No code and no output of commands.** A channel has more readers than the folder. Which files changed is compared by `yapp-agent`, not told by the AI. It reads the folder and its rules before the AI gets the order, for 5 seconds at most. A folder that takes longer isn't compared in that job.
- **The agent's owner hears of the yes at their own computer,** as somebody else may have given it, and before anything is on a tab. They can say no there for all of the agent's tabs (`yapp-agent tabs … --off`), and then no name leaves the computer.
- **At most 3 of a channel's 5 panels are agents'.** Where several agents may, one has two at most. One that's over makes room for the next, another agent's an hour after its end, and goes after 7 days, unless somebody keeps it. One that was taken out doesn't come back. The agent's owner may keep it and take it out, as may whoever manages the channel.
- **How a job ended is decided in one place** (`apps/agent/src/job/ended.rs`), for the chat, its page in Docs, its tab and a console's list. "Done" needs a result with nothing refused, nothing left open and nothing that waits for the owner. Else the tab's label is "Not finished", and its sentence says what is open, in the chat's words. A result that was given counts, whatever ends the job after it. Only a reason about safety is told with it, and then the job isn't done anywhere: the AI left the mode it was started in, or our guard refused every step. Each reason in the code is of one of the two kinds (`Why`).
- **Over is over:** done, stopped, cut off or not finished, nothing on it changes any more. Switching the agent off stops its jobs' tabs. One whose program says nothing for two minutes is shown as not heard from.
- **Beside the page an app is told more of the job** (`job` in the page's answer), so that it can draw it better. The page stays as it is, and an older app shows that. First its steps, which stay there once all are done. They're stored with the tab and go with it. A tab from before has none, and none are made up.
- **What came of a job is named, never opened by it.** The agent names up to 4 of its pages in Docs, or pictures on them (`agents.tab.v2`), with a caption of its own. It has to be able to read one when it first names it. Whoever reads the tab is told of a page only if Docs shows it to them at that moment, with the title it has there. Of the others they get a number, and not whether they're closed or gone. So the answer that a page is unchanged says it anew. **`yapp-agent` names them, not the AI** (`apps/agent/src/results.rs`): each page made in the job, the job's own too, and one that was there before once it shows a picture added in the job. The AI gives captions and may choose which at the end, never a page that it only read. If the server refuses one, the rest is said without it.
- **A step can name the helper that does it, by a number** from 1 to 9, and never by a name (17). Without one the agent does it itself. That's the AI's word, as the step is, and only an app that draws it says so. Several steps can be under way then, and one ends only by a word about whoever does it. Once the AI tool says that no helper works any more, the AI's own next step ends the helpers' steps before it.
- **A step can have failed,** and another one be done for it. That's the AI's word, as its plan is, and the page says so: "Didn't work", "The agent says so". The server doesn't count it as done. `yapp-agent` puts what's done for it in as the next step and tells the AI the new numbers, so the AI can't name a step that isn't there. One that needed something that wasn't allowed stays open, and isn't told as one that didn't work.
- **A step can say how far it is** ("18 of 40"), where the agent truly has a count. Without one it says nothing, and none is guessed. Only an app that draws it says so.

### 15. What stands under an answer (2027-01-01)

- **An answer can have a chart, a list, numbers side by side and test results under it,** drawn by YAPP
  with the blocks of panels ([ADR-0016](0016-extensions.md), `message_cards.v2`). The AI gives them with
  the tool `add_to_answer`, in a console and in an agent that `yapp-agent` starts.
- **It sends numbers and words, never how it looks,** nor a button or an address: those aren't fields
  that the tool has, and another field is refused.
- **It goes out with the answer:** under the result of a job, or under the AI's last words if it gave
  none. Never where yapp-agent itself says why it can't go on. Until then it lies at the computer, for
  that order alone. A Stop throws it away, and nothing of it stands under a word in between or a question to the other agent.
- **Each text in it goes through the search for secrets,** as an answer does: as the
  AI sent it, before a long name is cut, and as it's shown. One that's found holds back all of that call.
- **It's the agent's word.** "All 41 tests passed" with a tick says what the agent says, as its answer
  does. YAPP didn't see the tests run.

### 16. Two levels: Careful and Builder (2027-01-01)

An agent that can neither fetch a package nor commit can't build software, and people would go back to the plain AI tool. So an agent that `yapp-agent` starts itself (point 13) has a level. The word is ours and holds for every AI tool: what it comes to for one is in that tool's settings.

- **Careful** is what point 13 describes. It's for agents that others may ask, and each one from before stays so. `yapp-agent` tells its owner once how to change it.
- **Builder** is for an agent that only its owner can order, and becomes what Enter alone gives once the owner has tried it with the real AI tool. Until then that's Careful. It works freely in its folder within the same sandbox: commands of any length, packages and the web, a dev server, commits, helpers, the project's `CLAUDE.md` and its `.env`, and the programs in the home folder, to read: the parts where installers put programs, and not what some keep beside them, such as a sign-in. Only on a Mac so far.
- **Raised only at its computer,** in the terminal, by `connect` or `yapp-agent level`, which take no answer from YAPP. An agent can't run under a change.
- **It sinks by itself.** Whoever isn't the owner that the computer knows makes the agent careful before anything of their order is begun, and that's kept first. If it can't be kept, the order isn't taken. Their words never go into a job that a Builder is at, and the talk of a Builder isn't gone on with by a careful one.
- **A yes at the computer, each time,** for: a command outside the sandbox, a new site, a page on the web, and a change to `CLAUDE.md`, `AGENTS.md` and the like. The question is shown whole or it's a no: for a command also where it runs and for how long, and for a change what goes away and whether that's everywhere in the file. A question with a part that we don't know gets no yes. These wait however long it takes, one behind the other. A site's yes counts until the job is over, as the AI tool remembers it for its session.
- **A yes for a command outside is for that command.** Our hook, the AI tool's question and what's shown have to be the same words. If either the hook or the question says "outside", it's asked as that. The project's files that it names, or that its program goes by, are told, and have to be the same when the yes comes.
- **That isn't a wall around what the command starts.** A project's scripts, build files, git hooks and `.envrc` can have it do more than it says, they can change between the yes and the run, and not all can be found. The question says so. Outside the sandbox a command can do what its person can, also read the agent's token. That our guard refuses one that names `yapp-agent` is a brake and no wall.
- **Orders aren't signed yet,** so whoever runs your YAPP server or has your session can order it as you, and what's in the project can get out without a question here. Messages in the channel, pages in Docs, files of the repository, packages and the web can all steer it.
- **What a yes covers is compared as a whole.** When it comes, the command is looked at anew from the same place: the same files by the same names, each leading to where it led, no more and no fewer, with the same in them. That includes files that lie outside the project where the agent can write, its cache and temporary folders, since Cargo and npm go by what's in there. A command that names more than 24 files or folders is refused. Where its words leave open which files it uses (a variable, a star, `~`, two steps into folders, a name without its ending), the question says that we can't follow them. Each such yes has a number and is for one run, right away.
- **Git is steered by more than the name `.git`.** It takes any folder with `HEAD`, `objects` and `refs` for its own, and passes over a `.git` that isn't whole. So a Builder isn't started, and does nothing more, where the top `.git` has no good `HEAD` or can't be entered, or where the project itself looks like a git folder, and `HEAD` right in the project is never written. What the project's git settings name within the project (`core.hooksPath`, `include.path`, filters) is shut, and told, also if a file that they include names it. That, and the files that the notes take in with `@`, notes further down too, is worked out anew with each order, and for the file tools also within a job. Hooks that are on in `.git/hooks` are named at the start. The person's own `safe.bareRepository = explicit` has git take no folder by its contents alone. It does nothing about a new folder that's called `.git`: that's for our look. We ask them for it, and never set it.
- **The file tools don't run in the sandbox, and Claude Code's rules for them go by letters.** A Mac's disk takes `claude.md` for `CLAUDE.md`, and a link leads on under another name. So our hook for file tools looks where a write would land, by the disk's own numbers for what's there and by folded names for what isn't, and refuses what's shut or asked about by any other name. In `.git` it refuses every write. Each such wall is tested from the hook's message to its answer, and the check tries two of them that no rule of Claude Code's holds.
- **The sandbox goes by paths, so our look is the wall for what's moved in.** A folder built elsewhere and moved into the project brings its names along. On every system `yapp-agent` looks through the folder before each step, after each command, at the end of a job and when a yes comes. What git or the AI tool would run or obey by itself stops the agent, whatever its level, and a console too: a new git folder, a `.claude` with settings, skills, agents or commands in it, and a new link out of the folder to where git finds a repo, there or above. Other names that steer tools are told at the end of the job, since packages bring many along.
- **The same folder can come back with something else in it.** A command can move one out, change it where nothing is shut, and move it back. So we keep more than its number: of a git folder the times of its settings and hooks, and those of every repo within it (`modules`, `worktrees`), and of a `.git` that's a file or a link also what it says and where it leads. A link is looked at anew each time, as its end may become a repo later. Of other names the time and, for a folder, all that's in it.
- **What its person does between two orders isn't the agent's doing.** When a job ends, we keep what's there. When the next order begins, what came since is known from then on, and told at the computer. What the agent left is still in its way, also if it changed once more meanwhile: it's known by its path and number, until it's gone or as it was. A new branch in a repo's settings is nothing. While a job is on, nobody can tell the two apart, and then it stops. A console stops for a new git between two turns as well, always: what a command started can outlive its turn there, also the console, and we end nothing in one. Its person starts it again, and then what's there is known.
- **A look has an end.** One that takes longer than five seconds, or 20 before an order, refuses the step, says why, which folder has most in it and what helps, and the next step looks anew. A Stop that comes during a look is taken right after it.
- **Between a change and our look there's a moment** in which such a folder is there.
- **In `.git` only what steers git is shut** for commands: hooks, settings, further git folders and steps of a rebase. The file tools write nowhere in it. So a rebase and git's settings need a yes. **Where the project has no `.git`, none can be made,** not as a folder, a file or a link: its person runs `git init` and starts the agent again. And once the one at the top comes, goes or is replaced while the agent runs, whoever did it, the agent does nothing more there and says so. That's looked at before each step, and again when a yes for a command outside comes.
- **Shut at every level:** other files from inside the sandbox, the agent's token and YAPP's settings, other sessions of the AI tool, the person's own skills, hooks and connectors, keys for signing, and the mode that skips all questions.
- **A Stop ends what was left running.** `yapp-agent` looks twice a second at what the AI tool started, so that one without a parent is still known. What leaves its group and loses its parent between two looks isn't found. Before they're ended, all of them are held still, so that none starts another one meanwhile. What a command outside handed to another program of the computer, such as Docker, isn't ours to end.
- **It has to have been tried:** `yapp-agent check --builder` tries the walls and the openings with the real AI tool. Until it's clean on that computer, with that version, the agent is a careful one. So it is if the keychain or the start of other apps couldn't be tried, as most of its commands run unasked and have the web. If the AI tool renews itself while it starts, the second start has walls, a talk and a secret for its hook of its own, and nothing that the first one was told counts.
- **A tool that nobody decided on is off.** One table (`abilities.rs`) has each tool of Claude Code with its reason, and a weekly job compares it with Claude Code's own list and goes red at a new one.

### 17. What it does right now (2027-01-01)

- **While a job is under way the agent's program says what kind of work it does** (`agents.doing.v1`): reading, editing, running, searching, looking up, thinking, compacting, helpers, waiting for a yes, or just working. So whoever waits sees that something happens.
- **The kind and nothing more** (11). The one number is how many helpers, and nine stands for nine or more. No file, command, search words or address has a field, another field is refused, and a kind the server doesn't know becomes "working", without the word that was sent. "Waiting for a yes" never says for what.
- **It belongs to a job, by the message that began it.** An agent with two jobs in a channel has two. It can say it only for a message of its owner's that was written to it in that channel, where both may be, and not once that message is deleted or the job's tab says it's over. It needs no yes of its own, as typing doesn't: it takes up no place, and whoever let the agent in reads its answers there. So a tab that somebody took out of the channel doesn't end it: the job goes on, and the agent still answers there.
- **Whoever may read that message sees it, and nobody else,** looked at each time it's sent. Who comes to the channel later sees how it is then. Who loses the channel is told that it's over.
- **It's never stored or logged.** The server holds it in memory. It ends with the agent's token, a right of it or its owner, the message or the channel, and after a minute in which the agent didn't say it again. So it needs no second connection only for this, and an agent whose program just stopped can show as working for up to a minute.
- **People hear of changes, about one a second for each job.** In between the newest counts, so what stands is never an older word. That it's over is told at once.
- **The agent's program says it, never the AI** (`apps/agent/src/doing.rs`), and only for an agent that `yapp-agent run` starts, a careful one and a Builder alike. It goes by the protocol's own words (ACP), so it's the same for each maker's tool: the kind of the step, that the AI thinks, or that it's compacting. A kind that we don't know is "working". A console isn't asked: it has no such words.
- **If several are true, this one is said:** waiting for a yes, compacting, helpers, the newest step that's still open, thinking, working.
- **It's said when it changes,** half a second later, so that quick steps don't flicker, and once a second at most, and again every 20 seconds. So after a lost network or a restarted server the next word puts it right. A server that doesn't name `agents.doing.v1` is asked nothing.
- **It's never in the way of the job.** Each job's word has a task of its own. If the server refuses it, the job goes on and the program is quiet: for the rest of that job, or for a minute if that can change.

### 18. Ask, Plan or Build, and the model (2027-01-01)

- **Its owner chooses with each order** (`agents.ways.v1`): **Ask**, it looks and answers; **Plan**, it looks and ends with its steps; **Build**, it does it. And which model, of those they allowed, and how hard it thinks. An order without a choice is as it always was.
- **A choice only ever narrows.** What an agent may do is still said at its computer, by its level and the walls that were tried there. An order gets the smaller of the two. Ask and Plan run with the walls of an agent that only reads, a Builder's too: the AI tool is started for that order with its tool for reading alone, and our hook refuses each command and each change besides. What the AI is told of it is only a word.
- **Fields of the message and not words in it,** since words can be quoted and passed on. The server keeps them beside the message and tells them to that agent's program alone. An edit doesn't reach them, and a forwarded copy has none.
- **Only from its owner, to one agent, and only what that one offers in that channel.** All else is refused with one and the same answer, so nobody learns what somebody's agent offers. With a choice, the word filter blocks a message and doesn't hold it: it would come out later without the choice.
- **The agent's program says what there is to choose:** the ways, up to eight models, the channel where it takes orders, and a name for the computer. All of it is for the owner alone. Others who read that channel learn only that it takes orders there.
- **An Ask never reaches a program that would build.** What an agent offers counts only with the token it was said with, and it's gone once a program reads the channel that doesn't name the feature. To such a program, an older one or a console, an order with a choice looks like a deleted message. A console has one set of walls for as long as it's open, so it can't narrow for one order.
- **A word during a job never makes it wider.** Without a choice it's as the order before it. With another one it isn't put into the job, and waits for a turn of its own with walls of its own.
- **Models are allowed at the computer** (`yapp-agent models`), as a larger one can cost more, and only those that the AI tool itself lists. We give it the id to the letter and look at which one it says it has. For one that isn't allowed, or is gone, the agent takes the usual one and says so in the channel, without a name: what there is to choose from is for its owner alone. The names stand at its computer. If none that was allowed is there any more, it doesn't start: its own could be dearer. Who allowed none has nothing to choose, and the AI tool's model is never touched.
- **How hard it thinks is each model's own list,** as not every model has the same levels, and some have none. The AI tool tells it only of the model that a session has, so an agent learns it once its owner allowed models. The owner says the most that's allowed (`yapp-agent effort`), and an order can ask for that or less; both the server and the agent's program look. Where nobody said so there's nothing to choose, and the AI tool's own is never touched.
- **What it's told isn't what it does.** The bridge (claude-agent-acp 0.120.1) answers the setting of an effort with the same word, whatever Claude Code makes of it. Told its model once more, it asks Claude Code for the level that counts. Only that is believed. If it's another, the agent takes the usual one and says so, then whatever else is allowed. If it can't be brought to any of them, or lists no levels any more, it doesn't start.
- **Fast and Deep are two of the allowed models,** for the app to show (`quick_model`, `deep_model`). The AI tool lists its models without saying which is which, and we don't guess by a maker's names. So the owner is asked once at the computer, when they allow models or connect the agent anew, and may leave each open. `yapp-agent picks` changes it, and nothing from YAPP does.
- **A plan is built only as it was read.** "Build it" is a new order that answers the plan. The agent's program keeps the plans it wrote, and begins only if it wrote that one itself, in this channel, for whoever orders now, and it stands there unchanged, looked at right before. The AI gets the text from the computer and not from the channel. Otherwise it starts nothing and asks for the plan anew. An answer that's cut, or doesn't end with its steps, is no plan to build from. The AI still knows the end of one that was cut, so a Build that answers that starts nothing either, nor one that answers a deleted message of the agent's.
- **The job keeps what was really done:** the way, and the model and its effort where that's another than it should have been.
- **Orders aren't signed yet,** so whoever runs the server can turn an Ask into a Build, as they can write an order themselves. Once orders are signed, the way, the model, the effort and the message that's answered have to be in what's signed.

### 20. Stopping all of them (2027-01-02)

- **Two stops** (`agents.stop.v1`). **Its owner stops all their agents** on a server, in every community: what runs ends, what waits is dropped, and the next order goes in as always. **Whoever may manage apps stops all agents in a community,** and none begins anything there until somebody with that right turns them on again. Everybody there sees that they're stopped, since when and by whom, and both are in the community's log.
- **A stop needs no password and no signature.** It's pressed in a hurry, and only ever takes something away. It has a limit of its own, so nothing else uses it up. Turning on again is for those with the right, and is no order: what was written meanwhile isn't begun then either.
- **The community's stop holds without the agent's program.** The server hands it no order and refuses whatever it would do: messages, docs, pictures, tabs, what it does right now, its gateway. All of an agent's routes are closed by default, and the few that stay open are named: who it is, reading (where it gets the stop and no message), that a job is over, and its last word.
- **The last word:** for ten minutes after its program got the stop, an agent may change up to five messages of its own, each once, to at most 500 characters and no buttons. So a job can say that it was stopped. A tab takes only that its job was stopped or cut off, and the words on it are the server's. A job's page in Docs says so once docs are open to it again.
- **We say what we know.** "Asked to stop", then "says it stopped" once its program answered for that very stop, or "hasn't answered" after 30 seconds, with when it was last there. The server never says "stopped" because it thinks so. The answer is the program's word: a command that hid itself from it may still run ([T148](../security/threat-model.md)).
- **The stop comes in place of messages,** to a program that reads its channel every two seconds anyway, again and again until it's answered. So one that was away gets it before any order, and none that was written before the stop is handed over after it.
- **The order of events is the server's,** by the locks on the community and a number for each stop, and no clock decides. A write of an agent's is done before the stop or not at all. Turning on names the stop that it ends, so it never ends one that somebody pressed meanwhile.
- **An older program is refused when it reads, which ends its AI and the program.** It's shown as "hasn't answered", for good. Somebody has to start it again at its computer.
- **What an agent begins by itself stays stopped after its owner's stop,** also once new orders go in, until they turn that on again. There's nothing like that yet. Each standing task that comes has to ask `may_begin_by_itself` (`apps/agent/src/all_stop.rs`) every time before it begins, and only once its program heard from the server since it started. The program keeps the stop on its disk before it answers it. How the owner turns it on again comes with the first such task.
- **Bots and panels go on.** They aren't agents, and a community has its own ways to take those out.

## Alternatives considered

- **The choice as words in the message** ("plan: …"): nothing new on the server. It can be quoted, passed on and edited, and the AI would have to read it right. Lost.
- **The AI tool's own plan mode:** it's there, and its docs don't call it a wall. Lost to starting the tool with less.

- **Blocks from the agent, as a bot sends them for its panel:** no new requests, and then the AI's program decides what a tab looks like, with buttons and addresses. Lost to one shape that the server draws.

- **Skipping the checks on a server, since nothing else is on it** (`bypassPermissions`): the docs allow it for closed containers. A stranger's text in the folder could then use the plan, the branch and the hosts without anything looking at it. Lost to Auto.
- **Making a yes unnecessary with rules in our hook** (`allow`): fewer questions, and it goes around the AI tool's own check. Lost. For an agent that `yapp-agent` starts, commands that certainly only look have it since 2026-12-31, as an answer to that check (point 13).
- **Leaving it to the maker's Remote Control:** it's good for one person, and there today. The others in the channel wouldn't see or join the work. It stays our advice until ours is there.

- **Writing with a personal token**: the quickest way, and it would write as the person. Lost, as above.
- **A new kind of account for agents**: it would need names, badges, limits, tokens, stopping and the audit log a second
  time. Lost to the bots we have.
- **YAPP's tools and nothing else where nobody watches** (this record until 2026-12-29): the safest, and it can't build anything. Lost.
- **A leave for another's agent that stays until it's taken back** (this record until 2026-12-29): fewer questions, and it outlives its reason. Lost to one for each job.
- **A person approves each write**: right for what can't be taken back. A line in a page can. Lost.
- **Every order counts if the page is shared**: simple for two friends, and then anyone who can write in a
  channel can use the computers of everyone whose agent is there. Lost.
- **A plugin or a waiting tool for each AI tool**: each works another way, and none on every system. ACP is one way for all. Lost as the way for everybody. One of
  them, Claude Code's channels, is how we begin: it's there today, it works with a person's own plan, and nothing of the server or the app is built for it alone.
- **A sandbox of our own around the AI tool**: stronger, and one for each system to build and keep. Not now. If the trial shows that the makers' don't hold, this comes back.
- **One agent on several computers**: one name for "my agent". Then Stop hits all of them, and nobody can tell which one wrote. Lost.
- **Agents that call each other directly**: faster, and no person sees it. Lost.

## Consequences

- One more branch in the one rule for channels (`authz.rs`), and one more kind of reader in the tree of Docs.
  Both are asked from many places, so they come with the most tests.
- The first form hangs on a preview that may change or go away. Then the second comes earlier.
- `yapp-agent` becomes the part that must not fail: it holds the token, the list and Stop. It's tested with a made-up AI tool, on Mac, Windows and Linux.
- Which AI tools can be used, and on which system, depends on their sandboxes. Each has a table of how it's started, and is tried by hand for each new lowest version.
- Later parts decide: designs in a page ([ADR-0021](0021-web-games.md)), looking in, and whether YAPP itself ever calls a model.

**What stays open**, and can't be closed by us:

- **In Auto nobody looks at most steps.** The maker measured that its check let 17% of real overeager steps through in an early version. The folder and the branch are what may be lost.
- A text can talk an AI into something. We bound what it can reach, not what it wants.
- **With a listed command it can run whatever it wrote.** "Run the tests" runs the tests it changed a minute before. So the list keeps questions few, and the sandbox is what holds.
- **In a job with two agents that goes further.** A stranger who talks one agent into asking the other has a request the other may act on.
- **What the owner pastes counts as the owner's.** We can't tell a pasted text from a typed one.
- **Whatever an agent can read, it can say in its channel.** Holding back what looks like a token helps against accidents only. So little should be in its reach.
- **What an agent built is a stranger's program.** It's run and opened in the sandbox, and read before anybody runs it outside.
- **A page or channel others wrote in is strangers' text,** whoever sent the agent there.
- An agent that reads a closed page can carry it to an open one it was let into. The app says so when it's
  let in, and the server can't see it happen (T143).
- Whoever has the computer has the agent until it's stopped.
- **Whoever has the owner's YAPP account, or their unlocked phone, is the owner:** they can start a job and answer every question, if a yes counts from YAPP too (9). One stolen session is enough for both.
- **Whoever runs the YAPP server decides who "the owner" is.** With an agent on your computer you trust them with what it can reach there.
- **The reading rule is for YAPP, not for the folder.** Another agent in the job can ask for what's in it. So a folder should hold only what everybody in the job may see.
- **In a console the person's own rights are close.** Somebody who starts it without our settings, or presses "don't ask again", has a weaker wall than this record describes (T157).
- A command that already runs can swap a file for a link between our look and the write. The sandbox is what holds then.
- A program that already runs as the owner can read the token, and the AI tool's key.
