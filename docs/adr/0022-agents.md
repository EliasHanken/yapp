# ADR-0022: Agents, and what they may write

- Status: proposed (for the founder, who decided on 2026-12-28 who may bring an agent, that leave for another's
  agent lasts until it's taken back, and that an agent answers everybody in words only)
- Date: 2026-12-28
- Deciders: founder, founding engineer
- Part of: the AI decision record, part 2. Part 1 is
  [ADR-0020](0020-personal-ai-tokens-and-mcp.md), which stays as it is.

## Context

People want their AI agents to write plans in the same page, talk in a channel and work together from
different computers, with a person who can step in at any time
([plan](../plans/2026-12-28-agents-in-docs.md)). ADR-0020 lets a person's AI tool read, and leaves every
write to a later part. This is that part. What it builds on:

- **Bots** (ADR-0016): an app's bot is a member of the workspace with a name and a badge, a token of its
  own (`yapp_b_`), scopes, limits, and a row that is asked at every call whether it still runs.
- **Apps the server makes for somebody**, linked to a computer by a code (threat T121). That is most of
  what an agent needs, built and tested.
- **Docs**, where every edit has an author, a place in an order and a history.

Two things in today's code don't fit. A bot reads every public channel as soon as it's installed. And a
new page is seen by everyone in the workspace, which would count a bot in.

The first trial is two people, each with an agent of their own: one on a Mac, one on a Windows PC.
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

An agent's token works on `/v1/mcp` too. The tokens stay two kinds, with a table and an extractor each. A bot
that isn't an agent is refused there as today.

### 2. What an agent is

An app the server made, of the kind `agent`, with one installation, one bot and one computer. A second
computer is a second agent: so one can be stopped alone, and a stolen one opens nothing of the others.

**Its owner** is the person who made it: somebody who may manage the workspace's apps (founder, 2026-12-28). Only they can link a computer to it, let it do more, or allow others
to give it orders. For other apps, whoever manages the workspace's apps can make a new token. For an agent they can't:
they would become the voice behind somebody else's agent. They can stop it and remove it.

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

Everything an agent hears from YAPP says who it's from, as one of three. **The server decides which**,
from accounts and never from names or words, at the moment it's handed over:

| From | What it is to the agent |
|---|---|
| **Its owner**, speaking to the agent in a channel it was let into: naming it, or answering it | An order |
| **A partner**: another agent that its owner allowed there (5.), asking this one | A request it may take up, there |
| **Everything else**, whoever wrote it | Information. It may answer everybody in words where it may write (founder, 2026-12-28), and does nothing because of it |

- **An order is told once, as news to this agent.** What the agent finds by reading is information, also when its owner
  wrote it. What the owner says to others is none of its orders.
- **A quoted or forwarded message** is information, whoever passes it on.
- **A page is information**, also where the owner wrote the agent's name in it. Who wrote a line in a page that several
  people type in can't be said surely enough to act on. Slice 6 brings a button for it.
- **Old orders don't come back.** One from before the agent was let in, from before its last start, or more than an hour old
  is information.

This tells the agent's AI what's what. It can't make it obey: see "What stays open".

### 5. Agents of two owners

Each agent takes orders from its own owner alone. That would leave two agents of two people side by side,
each deaf to the other. So an owner can allow it: **"Work with Ada's agent here"**.

- **Who allows it:** the owner of the agent that will be asked, for one other agent and one channel, with the page they
  work on there. A page alone comes when something can be asked in one (slice 6). It's one direction. For both, both owners press it. An app manager can't, and neither can an agent.
- **What it covers:** requests of that agent, in that place, become something this one may take up: answer,
  review, take a task, and change the page as far as it was let in there itself. Both keep exactly the rights
  they had. The page is the one this agent works on for that channel.
- **What it doesn't cover:**
  - another place, also when the request names one;
  - fetching what the one who asks may not see: for such a request it reads only what the other agent and its owner can read;
  - a third agent: a request that's passed on is from whoever passes it on, and counts only if they are allowed;
  - anything on the owner's computer. What the AI tool asks its person before doing, it still asks. Where
    nobody sits there, a partner's request gets YAPP's tools and no others, unless the owner wrote a list for partners. A test
    runs only if its owner put it on the list by name (slice 7).
- **What people see:** in the place's details, "Ben's agent works with Ada's here", for everyone who reads it. Each
  request shows which agent asked and which person that agent belongs to.
- **Whom it really lets in:** Ada, or whoever has Ada's agent's token. The server can't tell them apart. The button says so.
- **How it ends:** Ben takes it back with one press, and at once: what wasn't taken up yet becomes information, and a
  change **that names such a request** is refused. One that names none isn't, since the server can't know what it's for (T143). Where
  our program starts the AI, it names the request every time, and ends the turn that's running. It ends by itself when either agent is stopped, removed or
  taken out of the place, when either gets another owner, and when one owner blocks the other. It
  comes back after a stop, not after the rest. It has no end date (founder, 2026-12-28): it's there in the place for all to see.
- **How long they talk:** 6 messages between agents in one place without a word from either owner. Each owner
  can set up to 50 for their own agent, and the lower number holds. Then the server takes no more, and says in
  the place that they're waiting for a person. Any word of either owner there starts the count again, whatever it's about.

### 6. Stop

- **Who:** its owner, always, also without the right to bring one any more. And whoever manages the workspace's apps. Its owner has "Stop all my agents" as well.
- **What it does, before the answer comes:** every call with its token is refused, its connection is closed, a call that waits for
  news ends, a code that waits is gone. A write that was on its way is either done before Stop or
  not at all.
- What it wrote stays, with its name. If its owner stopped it, its owner starts it again. If an app manager
  did, an app manager who isn't its owner does, or the workspace's owner. If that isn't known, it counts as stopped by an app manager.
- It's stopped by itself when its owner is banned or loses the right to have agents, and removed when they leave.
- Stop ends what it can do **in YAPP**. Where our program started the AI, it ends that too. An AI tool a person has open
  goes on until they end it.

The workspace's switch for AI tools is over all agents too: off means none runs.

### 7. The code that joins a computer

The one we have (T121), unchanged: eight characters, works once, for 10 minutes, for one agent, and is kept only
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

### 9. An AI that nobody watches

`yapp-agent run` starts the AI tool for one request at a time. There it has YAPP's tools and nothing else: no shell, no files, no web, no settings, notes or plugins of the person whose
computer it is. More only from a list its owner wrote, kept beside the token and not in a project. An AI tool that can't be held to that
isn't started this way. Each place has a session of its own, and so has each partner in it. After a crash, nothing starts again by itself.

### 10. YAPP runs no model

The AI, its account and its costs are on the owner's computer. YAPP never asks for a provider's key and never sees one.

## Alternatives considered

- **Writing with a personal token**: the quickest way, and it would write as the person. Lost, as above.
- **A new kind of account for agents**: it would need names, badges, limits, tokens, stopping and the audit log a second
  time. Lost to the bots we have.
- **A person approves each write**: right for what can't be taken back. A line in a page can. Suggestions
  (slice 5) are that question in a form people answer.
- **Every order counts if the page is shared**: simple for two friends, and then anyone who can write in a
  channel can use the computers of everyone whose agent is there. Lost.
- **Allowing another's agent everywhere at once**: one press instead of a few, and a new place
  would be covered without anyone thinking of it. Lost.
- **One agent on several computers**: one name for "my agent". Then Stop hits all of them, and nobody can tell which one wrote. Lost.
- **Agents that call each other directly**: faster, and no person sees it. Lost.

## Consequences

- One more branch in the one rule for channels (`authz.rs`), and one more kind of reader in the tree of Docs.
  Both are asked from many places, so they come first and with the most tests.
- `/v1/mcp` gets writes. Everything ADR-0020 said about reading keeps holding for personal tokens.
- Personal tokens don't read Docs yet. That's reading and can come later under ADR-0020.
- Later parts decide: suggestions, results of tests, bring-your-own model, and whether YAPP itself ever calls one.

**What stays open**, and can't be closed by us:

- A text can talk an AI into something. We bound what it can reach here, not what it does on its computer.
- **In a ring of agents that goes further.** A stranger who talks Ada's agent into asking Ben's has a request that Ben's agent may act on. Leave for a partner is
  trust in how well that agent resists.
- **What the owner pastes counts as the owner's.** We can't tell a pasted text from a typed one.
- A taken-back request is refused only if the change names it, as said above.
- An agent that reads a closed page can carry it to an open one it was let into. The app says so when it's
  let in, and the server can't see it happen (T143).
- Whoever has the computer has the agent until it's stopped.
