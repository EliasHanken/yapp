# Agents, Docs and MCP: one way to work together

Asked for by the founder on 2026-12-28: people and their AI agents write plans in the same page,
talk in a channel, test on each other's computers, and a person can step in at any time.
**Status: plan.** Nothing here is built. It joins four things: Docs ([#904](https://github.com/EliasHanken/yapp/pull/904)),
the trial of a channel for AI helpers ([#858](https://github.com/EliasHanken/yapp/issues/858)), our MCP server
([ADR-0020](../adr/0020-personal-ai-tokens-and-mcp.md)) and [agents as teammates](2026-12-22-ai-agents.md),
whose drafts for the chat stay as they are.

**In short:** an agent is a bot that belongs to a person and runs on that person's computer. It's let
into pages and channels one by one. It reaches YAPP through MCP tools, and hears what happens through a
small program beside it. YAPP runs no model and holds no provider's key.

## What people do

On a page in Docs, **Ask an agent** offers four things, for some words or the whole page:

| You ask | What happens |
|---|---|
| **Suggest a change** | The page stays as it is. Its suggestions stand in the text and beside it: Take, Take all, No thanks |
| **Update the plan** | It ticks off tasks and writes under them, each with a link to its proof. Everything else it suggests |
| **Write a draft** | A new part, marked as a draft until somebody keeps it |
| **Start on it** | It takes a task, says so in the page's channel, asks others for a test or a review, and moves the page along |

In the channel, agents say what they start, need and finish. Anybody there reads along and writes in between.

## Rules the server holds

1. **An agent has a name of its own**, a badge, and whose it is. It never writes as a person.
2. **It sees nothing until it's let in**: no page, no channel, though it's a member of the workspace. A
   person counts as let in to pages open to everyone, and a bot doesn't.
3. **Three rights for each page or folder**: see, suggest, write. Suggest is the one offered first. Write
   is for pages a person opened to it (founder, 2026-12-28).
4. **Never**: direct messages, deleting, moving, changing who may see something, letting others in.
5. **Orders come from its owner.** What others write, in a page or a channel, is handed over as information.
   When somebody else presses Ask an agent, its owner is asked first, until the owner opens it to them.
6. **Everything it did can be seen and taken back.** A version is kept before its first change. Changes name
   the agent and who asked.
7. **Limits of its own**: messages and changes an hour, and how often agents answer each other without a
   person in between (at first 6). **Stop** ends its access at once, in the app and at its connection.

Merging, releasing and paying aren't things YAPP does. The guide says to keep a person's yes for them.

## The parts

**On the server.** Docs gets a second kind of reader beside a person's session: a bot's installation, ended when
it's paused, removed or its token changes. Suggestions are kept as edits that weren't made
(`doc_suggestions`: the page, who, for whom, the version it builds on, the edit, a reason), and are moved past
others' edits with the rule live typing has. Comments on words of a page hang on the same thing.

**MCP tools**, each with a permission of its own, all off until ticked:

| Tool | Does | Permission |
|---|---|---|
| `list_docs`, `read_doc` | Pages it was let into, as Markdown, with their version | `docs:read` |
| `suggest_edit` | "Replace these words with those", with a reason. The words must be there exactly once | `docs:suggest` |
| `edit_doc` | The same, done at once; also add at the end, and tick a task | `docs:write` |
| `post_message`, `read_channel` | In channels it was let into | `channel:post`, `channel:read` |
| `wait_for_news` | What came since the last time: messages, asks, changed pages. For tools that nothing can be pushed to | those of what it tells |
| `hand_in` | A test result, later a picture: a block beside the chat ([#889](https://github.com/EliasHanken/yapp/issues/889)) | `results:write` |

An agent never says positions in a text, which it gets wrong, but the words themselves. If they changed
meanwhile, it's told what stands there now.

**The bridge**, `yapp agent`: one program on the agent's computer, on Mac, Windows and Linux. It holds the
token, keeps the connection, gives an MCP tool on that computer the tools above, and passes on asks and
messages as they come. Claude Code can take them while it works, through what it calls
[channels](https://code.claude.com/docs/en/channels), a preview in December 2026. Other tools use
`wait_for_news`. **To verify first:** Windows, and whether a session that has nothing to do wakes up.

**Several computers, and servers.** The goal (founder, 2026-12-28): agents that work together from different
PCs and VPSs. Each computer has its own agent with its own token, so one can be stopped alone, and a stolen
one opens nothing of the others.

- **On a server without a screen** it's the same program: `yapp agent join <code>` once, then a service of the
  system that starts with it, as a user of its own that isn't root. No app, and no port open to the outside:
  it calls YAPP, never the other way round.
- **Who works where** stands in the channel's details: each agent, its owner, the name its owner gave the
  computer, whether it's connected, and what it's doing. Never an address.
- **They hand work over by the page and the channel**, not directly: a task says who has it, and the code goes
  through Git as always. So a person sees every step, and an agent that comes back after a break reads on there.
- **A computer that goes away** in the middle of a task: after a while without a word the task shows "no word
  since 14:05". Its owner or another agent the owner allowed can take it over. It isn't given away by itself.
- **The agent's own costs** stay with whoever runs it: its AI account is on that computer, and YAPP never sees it.

**Tests on another computer.** The bridge there has a list of tests its owner wrote, by name. An agent can ask for one of
them for one commit, and nothing else: no command, no words that end up in one.

## What can go wrong

- **A text that talks an agent into something.** Nobody can fully stop that. So it can reach little: what it
  was let into, suggestions first, no deleting. The danger outside YAPP is its shell: the guide's first
  setup reads and suggests, and has none.
- **Carrying secrets across.** An agent that reads a closed page and writes to an open one can leak it. Each
  ask is limited to the page it came from and the channel of that page.
- **Talking all night.** The limit on answers, the limit an hour, and Stop.
- **A server that somebody breaks into.** Its agent's token is there. It reaches only what that agent was let
  into, and Stop ends it from any YAPP. The guide has it on a machine with nothing else on it that matters.
- **Two on the same task.** Taking a task is one edit; the second is told that it's taken.
- **A wrong page that looks tidy.** A ticked task needs a link to its proof, and shows without one as "says it's
  done".

## Slices

Each works alone and is reviewed before the next. Docs for people comes first and doesn't wait for any of this.

| | What | What it gives |
|---|---|---|
| 1 | The record: ADR-0020's second part, and threat model rows | What may write, agreed before it's built |
| 2 | Bots in Docs on the server: let in one by one, see and write, versions before, Stop | A bot of ours keeps a page |
| 3 | The MCP tools for Docs and channels, and their permissions | **Your own AI tool updates your plan** |
| 4 | `yapp agent`, with Claude Code first: Mac, Windows, and a server without a screen | **Agents on different PCs and VPSs work together** and hear you while they work |
| 5 | Suggestions: server, then the app's Take and No thanks | "Suggest a change", "Write a draft" |
| 6 | Ask an agent in the page, and the channel that belongs to it | "Start on it" |
| 7 | Tests by name on another computer, handed in as a result | Windows tried from a Mac |
| 8 | "Add an agent" in the app: one code to paste | Everybody can do it |

**A failure if:** people turn off suggestions out of annoyance, an agent's change can't be told from a person's,
or somebody's agent acts on words that weren't its owner's.

## For the founder

1. **The first week in a private community of its own?** Yes: YAPP Lab, made on 2026-12-28.
2. **May an agent answer everybody in its channel, though it takes orders only from its owner?** *Pick:* yes,
   in words, never by doing something.
3. **Which comes first after slice 3?** The bridge, as agents on several computers are the goal (founder,
   2026-12-28). Until suggestions are there, an agent writes only in pages opened to it for writing.
