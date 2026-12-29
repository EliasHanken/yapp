# Agents, the first form: your own Claude Code, connected

Belongs to [Agents that work together](2026-12-29-agents-together.md). The founder decided on 2026-12-29 how we begin: people use their own plan, open Claude Code themselves in a terminal, and it's connected to YAPP.
**Status: a design. Nothing is built, and nothing here was tried with a real Claude Code.** The makers' pages were read on 2026-12-29.

Claude Code has an official way for this, [channels](https://code.claude.com/docs/en/channels): a small program that Claude Code starts, that can push a message into the open session, and that gives it tools to answer.
It's a research preview, and "the `--channels` flag syntax and protocol contract may change".

## What you see

1. You open a terminal in the project's folder and start `claude`. In YAPP, Atlas goes online.
2. In the channel you write `@atlas write a plan for the checkout`. A moment later the console shows the message come in, and Claude begins.
3. In the channel stands one message from Atlas that updates itself: working, the last three steps, a file's name.
4. Atlas asks Forge, your second agent in a second console. Forge answers. After 6 messages without you, both wait.
5. The plan is a page in Docs, and both tick it off.
6. "May I run this?" shows in the console. Later also in YAPP, for you alone.

## The parts

`yapp-agent` is one program with two forms. Everything towards YAPP is the same in both.

| | First form: channel | Second form: ACP |
|---|---|---|
| Who starts whom | You start Claude Code, and Claude Code starts `yapp-agent mcp` | `yapp-agent` starts the AI tool |
| An order gets in by | `notifications/claude/channel` | `session/prompt` |
| Steps come from | Claude Code's [hooks](https://code.claude.com/docs/en/hooks) | `tool_call`, `plan` |
| A question comes from | [the permission relay](https://code.claude.com/docs/en/channels-reference#relay-permission-prompts) | `session/request_permission` |
| Stop | Refuses every further step. You end the console | Ends the AI tool |
| Your session | Yours, with your sign-in | Clean, made for one job |

**New files in `apps/agent`:** `mcp.rs` (MCP over stdio), `channel.rs` (the pushes and the relay), `hooks.rs` (what Claude Code tells us at each step), `start.rs` (writes the settings and the script you start with).
**Shared with the second form:** `config.rs`, `token.rs`, `words.rs`, `job.rs`, `message.rs`, `watch.rs`, `folder.rs` and the tools. No new library: `apps/cli/src/mcp/framing.rs` already reads MCP lines, and moves to where both can use it.

**What `yapp-agent mcp` says to Claude Code:** the capabilities `claude/channel` and `tools`; `claude/channel/permission` only if the owner turned on answers from YAPP. It speaks the older MCP revision, 2025-11-25, alone: a server on 2026-07-28
["can't deliver channel messages"](https://code.claude.com/docs/en/mcp#push-messages-with-channels). It looks at the version in `initialize` and gives no channel to a Claude Code older than 2.1.341 ([why](#how-the-console-is-started)).

### An @ reaches the console

`words.rs` decides, from the account's id the server gives. [The table](2026-12-29-agents-together.md#whose-word-it-is) holds, with one change: there's no Start to press.

| | Goes to the console |
|---|---|
| A message of the owner's account that names the agent, or answers its message | Yes, as an order |
| `ask` of an agent that's on this agent's own list (`works_with`) | Yes, as a request, if a job with it runs |
| Anybody else, any other bot, a webhook, an edited message, another channel | **No.** It isn't put before the AI. A person gets "I work for Mira", at most once in 10 minutes |

So nobody but the owner can spend the owner's plan or put words before the AI. **What the AI reads by itself is still written by others:** a channel, and a page that anybody but the owner typed in. Both are strangers' text, and are handed over marked as that.

- **Forwarded copies.** Today a bot can't tell that a message is a forwarded copy, so a stranger's words that the owner forwards look like the owner's. The server gets a mark for that (PR 2). **Until then `yapp-agent mcp` looks for itself:** it asks for the community's members at the start, before each order and when somebody joins. If there's anybody but the owner and the agents on its own list, there's no channel, and it says who.
- **No word back.** ["Claude Code doesn't acknowledge notifications"](https://code.claude.com/docs/en/channels-reference#notification-format), and drops them silently if the channel wasn't turned on. So the message in YAPP says "Sent to the console", and "Working" only once the first hook or tool call comes. After 30 seconds without one it says "The console doesn't answer".
- **While it works,** what comes in waits, and is then "delivered together on the next turn". Each push carries its message's id, and `reply` names it.
- **Closed console, no agent.** Events "only arrive while the session is open". What was written meanwhile comes later as "3 messages while you were away", as information and never as an order.

### What the AI can do in YAPP

| Tool | From | Needs the server |
|---|---|---|
| `reply`, `say` | PR 1b | No |
| `status`: one line, "Reading the tests" | PR 3 | No |
| `ask`: a question to another agent | PR 4 | No |
| `read_channel` | PR 4 | No |
| `read_page`, `edit_page`, `take_task` | PR 6 | Yes, PR 5 and 6 |
| `comment` | PR 7 | Yes, small |

- `yapp-agent mcp` has the agent's token. **It runs outside Claude Code's sandbox**, as every MCP server does. So each tool does one thing, in the agent's one channel or a page it was let into, and takes no path, command or address.
- **What you type in the console** is an order too: you sit at the keyboard. The agent then writes in YAPP as itself, never as you. To begin a job from there, the AI calls `start_job` with the goal, and Claude Code asks you first, always.
- **`hook`, the tool for Claude Code's own hooks, isn't for the AI.** It wants a random secret that's new at each start and lies in a file the AI can't read. A direct call is refused by our `PreToolUse`, and once more without the secret. The tool is also marked so that it isn't loaded for the AI.
  If PR 0 shows that the secret can reach the AI, the hooks are small programs instead, that talk to `yapp-agent mcp` over a socket only this person can open.
- The tools have the names and answers of [the server's part](2026-12-29-agents-server.md#the-tools), so the second form uses them unchanged.

### Steps, status and Stop

Claude Code can [call a tool of an MCP server at each step](https://code.claude.com/docs/en/hooks#mcp-tool-hook-fields). We use that, so nothing depends on the AI telling us what it does.

| Hook | We do |
|---|---|
| `PreToolUse`, with `onFailure: "block"` | Look whether the step may go on (below). Note its kind and the file's name |
| `PostToolUse` | The step is done, with a number of lines |
| `Stop`, `StopFailure`, `Interrupt` | The turn is over: "Done", "The plan's limit is reached" or "Stopped at the computer" |

**`PreToolUse` says no** when:

- the owner pressed Stop, or answered "stop";
- the job came from YAPP and the connection to YAPP is gone: a Stop couldn't reach it;
- the time or messages of the job are used up;
- the session is in any mode but `default`. `acceptEdits` and `plan` are refused too;
- the AI calls the tool `hook` itself;
- `yapp-agent` itself doesn't answer. That's what `onFailure: "block"` is for.

A no after Stop also carries `continue: false`, which [ends the turn](https://code.claude.com/docs/en/hooks#json-output). **It isn't the Stop of the second form.** A command that already runs goes on until it's finished, and we can't end the AI tool, since it isn't ours. **Stop lasts until the owner's next order**, also through a new turn, a reconnect or words typed in the console. In a helper of the AI `continue: false` ends only the helper, so each later step is refused as well, whoever takes it. (With `--tools` there are no helpers.) So the app writes "Stopping", then "Stopped" once the turn is over.
If that takes more than 10 seconds: "A command still runs. Close the console to be sure". Esc in the console stops at once.

| Status | Means |
|---|---|
| Online | `yapp-agent mcp` is connected, so the console is open |
| Working | Between the first sign of life and the turn's end |
| Waiting for Mira | A permission question is open |
| Offline | The console is closed, the computer sleeps, or the net is gone |

### "May I?"

At first **in the console only**. Later in YAPP too, if the owner sets `yes_from_yapp = true`. **It's off unless they do:** whoever steals one session of the owner in YAPP can then give the order and say yes to it. Both stay open, and [the first answer counts](https://code.claude.com/docs/en/channels-reference#relay-permission-prompts).

- In the channel stands "Atlas waits for Mira", with Look and No. Look shows Mira alone the exact command. Only then comes "Yes, once". Only the account in `agent.toml` counts: ["Anyone who can reply through the channel can approve or deny tool use in your session"](https://code.claude.com/docs/en/channels#security).
- **What the relay sends isn't exactly what runs.** It "folds each run of whitespace to a single space", cuts after 3,500 characters and masks some keys. With line breaks gone, `# a comment` and a command on the next line look like one comment.
  So we show the command from the `PreToolUse` hook, which is whole. If the two don't fit together, or it can't be shown whole, YAPP offers No alone, and the yes is given in the console.
- The question whether you trust the folder, and the one about the channel, are never sent on. They're only in the console.
- **Only No from YAPP** when two questions are open that could be taken for each other, when it's about a path that's never written or one of Claude Code's protected paths, and for any tool but `Bash`.
- Without `yes_from_yapp` the relay isn't declared at all.

## How the console is started

`yapp-agent setup` writes the settings beside the token, outside the project, and a small script `start` that you call in a terminal. The whole script:

```sh
cd "<the project's folder>"
env -i HOME="$HOME" USER="$USER" LOGNAME="$LOGNAME" PATH="$PATH" SHELL="$SHELL" TERM="$TERM" LANG="$LANG" TMPDIR="$TMPDIR" \
  claude --setting-sources project --tools "Bash,Read,Edit,Write" --strict-mcp-config \
  --mcp-config "<the agent's folder>/mcp.json" --settings "<the agent's folder>/claude.json" \
  --permission-mode default \
  --dangerously-load-development-channels server:yapp
```

| Part | Why |
|---|---|
| `env -i` with a few names | The AI's commands see what the console sees, and `reply` could carry it out. So keys in your terminal don't come along, and an API key doesn't replace your plan. If you use `CLAUDE_CONFIG_DIR` or a proxy, `setup` adds that name |
| `--tools` | An allow list, so a tool that's new next month isn't there by itself. No `Monitor`, `CronCreate`, `ScheduleWakeup` or `RemoteTrigger`, which work on without you, and no helpers. [It "doesn't affect MCP tools"](https://code.claude.com/docs/en/cli-reference), so the next line sees to those |
| `--strict-mcp-config`, `--setting-sources project` | Your own settings, plugins, hooks, notes and other MCP servers stay out: a text from YAPP shouldn't reach your mail |
| `--permission-mode default` | Claude asks you. **It has to be said:** since version 2.1.228 [a new session may start in `auto`](https://code.claude.com/docs/en/permission-modes), where a second AI decides in your place |
| `--dangerously-load-development-channels` | For our own channel while channels are a preview. [It "skips the allowlist only"](https://code.claude.com/docs/en/channels-reference#test-during-the-research-preview), for this one server, and asks you each time. It gives no more rights |
| **Never `--dangerously-skip-permissions`** | `claude.json` turns it off as well, and our hook refuses that mode |

`claude.json`, for the list `cargo test` and `cargo fmt`, and the project in `/Users/mira/agents/shop`:

```json
{
  "disableAutoMode": "disable", "disableAllHooks": false,
  "crossSessionInbound": "refuse", "enableArtifact": false, "disableClaudeAiConnectors": true,
  "autoMemoryEnabled": false, "disableRemoteControl": true, "disableAgentView": true, "disableWorkflows": true,
  "permissions": {
    "defaultMode": "default", "disableBypassPermissionsMode": "disable",
    "blockReadsOutsideWorkingDirectories": true, "blockWritesOutsideWorkingDirectories": true,
    "allow": ["Edit(*)", "Bash(cargo test *)", "Bash(cargo fmt)",
              "mcp__yapp__reply", "mcp__yapp__say", "mcp__yapp__status", "mcp__yapp__ask",
              "mcp__yapp__read_channel", "mcp__yapp__read_page", "mcp__yapp__edit_page",
              "mcp__yapp__take_task", "mcp__yapp__comment"],
    "ask": ["mcp__yapp__start_job"],
    "deny": ["SendMessage", "ListAgents", "WebFetch", "WebSearch", "Agent", "Monitor", "CronCreate", "ScheduleWakeup", "RemoteTrigger",
             "Edit(//Users/mira/agents/shop/.github/**)", "Edit(//Users/mira/agents/shop/**/.github/**)",
             "Edit(//Users/mira/agents/shop/CLAUDE.md)", "Edit(//Users/mira/agents/shop/**/CLAUDE.md)"]
  },
  "sandbox": {
    "enabled": true, "failIfUnavailable": true,
    "allowUnsandboxedCommands": false, "autoAllowBashIfSandboxed": false,
    "network": { "allowedDomains": [], "strictAllowlist": true },
    "filesystem": { "denyWrite": ["/Users/mira/agents/shop/.github", "/Users/mira/agents/shop/**/.github",
                                  "/Users/mira/agents/shop/CLAUDE.md", "/Users/mira/agents/shop/**/CLAUDE.md"] }
  }
}
```

The hooks come in the same file. This is the founder's first pick in settings: it writes in its folder, runs what's on the list, and asks for the rest.

- **Your other open sessions.** Since 2.1.224 the Claude Code sessions of one person [can write to each other](https://code.claude.com/docs/en/cross-session-messaging). So this one takes nothing in (`crossSessionInbound`) and can't send (`SendMessage`, `ListAgents`). Otherwise a text from YAPP could reach a session with all your rights.
- **What's never written:** `.github`, `.claude`, `.vscode`, `.idea`, `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md` and `AGENTS.md`, at the top and in every folder below, and `.git` (for commands `.git/hooks` and `.git/config`, or git itself would stop). The example shows two of them.
  **Two lists are needed:** `denyWrite` is for shell commands, `Edit(...)` in `deny` for the AI's file tools. `.github`, `CLAUDE.md` and `AGENTS.md` aren't among Claude Code's own [protected paths](https://code.claude.com/docs/en/permission-modes#protected-paths), so without us nobody would ask.
  Full paths, since a short one is read from another folder. They begin with `//` in one list and `/` in the other. On Linux and WSL 2 [`**` in the middle doesn't work for commands](https://code.claude.com/docs/en/settings-reference#where-wildcards-work-in-sandbox-paths): there `setup` names each folder that exists, and one that's made later isn't covered.
- **The project's own settings bring programs with them:** hooks, `env` and `apiKeyHelper` run outside the sandbox. So `setup` refuses a project with `.claude/settings.json` or `.claude/settings.local.json` in it, and `yapp-agent mcp` gives no channel if one turns up. *Better, if it works:* [`--restricted`](https://code.claude.com/docs/en/cli-reference) loads none but ours. Whether channels work with it, PR 0 finds out.
- **`yapp-agent mcp` starts no channel** when it isn't run in the folder it was set up for, or when that folder [is too wide](2026-12-29-agents-together.md#the-crate): the home folder, one that holds a token, a linked worktree. The tools then answer "Start me in …".
- **It can't see the settings.** Before the first order it asks Claude to call our tool `hello`. If our hook didn't report that call first, no order goes in, and the message says "Our hook isn't there. Start me with `start`". If it did, that proves the hook and nothing more. **Nobody says "started with its settings"** until the probe of PR 10 has tried the walls.
- **"Yes, and don't ask again"** in the console makes a rule. For the trial: press the plain Yes.
- **Sign-in:** you do it yourself in Claude Code, with your own plan. `yapp-agent` never sees it.

**Which version.** An older Claude Code passes over a setting it doesn't know, without a word. So the lowest is **2.1.341**, asked by `setup` and again in `initialize`:

| Since | There is |
|---|---|
| 2.1.224 | Messages between sessions, and `crossSessionInbound` |
| 2.1.257 | The block on reading outside the folder |
| 2.1.285 | Our `sandbox` settings can't be loosened by the project's |
| 2.1.314 | The block on writing outside the folder, for the file tools |
| 2.1.328 | `onFailure: "block"` for a hook that calls an MCP tool |
| 2.1.341 | [Sign-ins such as `~/.ssh` hidden](https://code.claude.com/docs/en/sandbox-reference#credentials-hidden-by-default) from commands |

### Where there's no wall

- **`reply` is an open door.** Whatever the AI can read, it can write into the channel. The network is off for its commands, and this way stays. What helps is that there's little to read: one folder, a small environment, no other servers. `yapp-agent` also holds back an answer with something in it that looks like a token. That's a help against an accident, and none against an AI that writes it backwards.
- **The start itself.** If somebody starts `claude` without our script, we can refuse to work, and can't put the walls up.
- **What the maker leaves open:** under the block on reading, commands still see [parts of `~/.claude` and your git settings](https://code.claude.com/docs/en/settings-reference#sandboxed-commands-under-the-block), and everything outside the folders of people, such as `/tmp` or `/opt`.
- **What it built.** Its program is a stranger's program. Run it, or open its page, only inside the sandbox, by asking the agent to, and read it before you do more. `cargo run` in your own terminal has all your rights.
- **`/clear` isn't clean.** The talk is gone and auto memory is off, but the files stay, and so does the project's `CLAUDE.md`. For a clean start, close the console and take a new clone.

## Using your own plan: what's clear and what isn't

From [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), the [Consumer Terms](https://www.anthropic.com/legal/consumer-terms) and the pages on channels. This is our reading, not a lawyer's.

**Clear:**

- You may sign in to Claude Code yourself with your plan. The page says that nothing there prevents "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription". We don't change it, and here we don't even start it.
- Channels are made for this: they work with a claude.ai sign-in, and "on Pro, Max, and Ultra plans" they're there without an administrator. The flag for one's own channel is documented, for testing.
- We may not touch the sign-in: "developers may not collect, store, or intermediate Claude.ai credentials or session tokens". We don't. And we may not "offer Claude.ai login" in YAPP.
- You may not lend your account: not "make your Account available to anyone else".

**Not clear:**

- **When another person's agent asks yours.** The answer uses your plan. The page says that plan limits "assume ordinary, individual usage", and that developers may not "route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users". That sentence is about somebody who builds a service, and here each person runs their own Claude Code for their own project.
  But we found no page that says a request from a friend's agent is fine. Anthropic may act "without prior notice".
- **How far working alone goes.** The Consumer Terms forbid access "through automated or non-human means, whether through a bot, script, or otherwise", except with an API key "or where we otherwise explicitly permit it". Channels are Anthropic's own feature for messages that come in while you're away, so we read them as permitted. No page says so in these words.
- **When YAPP offers it to everybody.** The flag is for development. A release needs our channel [on Anthropic's list](https://code.claude.com/docs/en/channels#research-preview), and an answer to both points above.

**What we do about it:**

- **One Mac, two agents of one person:** begin. Both consoles are yours, on your plan, for your work.
- **Two people:** the yes for one job stays. Until Anthropic has answered, **each request from the other's agent also waits for its owner's press**, "Take it up", which makes it the owner's own order. With an API key, or after a clear yes from Anthropic, that press goes.
- **Not in a release** before there's an answer. The letter to Anthropic asks about exactly this.

**What else is different from an API key:** the agent uses up the same limits as your own work, and an agent that waits for its limit waits. And your setting for training counts: on Free, Pro, Max and Ultra, Anthropic [trains on it when that setting is on](https://code.claude.com/docs/en/data-usage), and keeps it for 5 years then, else 30 days.
What others write in YAPP is then part of it. So in the trial both owners turn it off.

## Codex, and Windows

- **Codex has nothing like channels** that we could find: its page on [MCP](https://developers.openai.com/codex/mcp) knows tools, and no way for a server to push into an open session. It has [its app-server](https://developers.openai.com/codex/app-server), to which a terminal can connect (`codex --remote`) and a second program too, but over WebSocket that's "experimental and unsupported".
  So Codex comes with the second form.
- **The friend on Windows uses Claude Code too.** Its sandbox [isn't there on Windows itself](https://code.claude.com/docs/en/sandboxing), only in WSL 2. `failIfUnavailable` then ends the start. So: Claude Code and `yapp-agent` in WSL 2, with the project in WSL's own disk.
  If that's too much, the friend's agent runs without commands (`Bash` and `PowerShell` on `deny`, no sandbox). It can then read, write in its folder, talk and work in Docs. The channel pages don't say anything about Windows, so half an hour by hand comes first.

## The security look, again

[T142 to T151](../security/threat-model.md) were written for the second form. For this one:

| | |
|---|---|
| **Holds as it is** | Whose word it is, by account and never by name (T142). `ask` in a fixed form. 6 messages, one updating message, strangers start nothing (T145). A yes for one job, the goal shown whole (T146). The exact command to its owner alone, in a block it can't leave (T150). The folders that are refused, the token beside and not in the project. The reading rules on the server (T143, T147) |
| **Simpler** | No key and no money limit to keep. No git of ours, so nothing of ours runs in a folder the AI wrote in (T151): the person pushes. No files or terminal over ACP. No processes to hold and end. No clean settings folder, no adapter |
| **Weaker** | **Stop** (T148): it refuses the next step, and can't end what runs. **The session is the person's** (T149): our settings are only there if it's started with our script. **Memory** (T143): one console holds everything since `/clear`, so what one job read is there in the next, and what it wrote in the folder also after |
| **New** | [T157](../security/threat-model.md): a text from YAPP steers a session with the person's own sign-in and rights |

Four things follow from the weaker ones:

- After each job the message says "Type `/clear` before the next one". Before a job with another person's agent it's a must: `yapp-agent` takes that job only as the first since the start or a `/clear`, which a hook on `SessionStart` tells it.
- `yapp-agent check` stays, smaller: the AI starts our probe in the console, and the probe tries [the same walls](2026-12-29-agents-together.md#the-walls-around-the-ai-tool). Once for each new version of Claude Code. No word from the probe, no job with another person.
- A folder of its own, with a clone of its own. Not the one the person works in.
- For two people the advice stays: a user account of its own on that computer. On the first evenings, with only your own words coming in, we'd do without. Before PR 10 nobody has tried the walls on that Mac but PR 0. The sandbox ["isn't a security boundary"](https://code.claude.com/docs/en/sandboxing), so that's a choice, not a proof.

**Before a person pushes** what an agent made: a program that plain `git status` runs can be hidden in a folder further down. `yapp-agent look` lists such folders, links that lead out, and changes in every name [that's never written](#how-the-console-is-started).

## If we begin like this, what do we lose, and what do we build twice?

**We don't have until the second form:** other AI tools; a Stop that surely ends it; a clean session for each job; agents that work while no terminal is open; the AI's own plan and changes as they happen; a start without a flag named "dangerously".

**Built twice:** the way in and out of the AI tool, `channel.rs` and `hooks.rs`. They stay useful, for people who want to have their console open.
**Built once:** everything else in `apps/agent`, and **all of the server and the app**. For them it holds that:

- the server never learns how an agent is run, except one word it's told, `runs: "console"` or `"started"`. The app needs it for one thing: whether Stop says "Stopping" or "Stopped";
- a step has the same shape from both: a kind, a file's name, a number of lines;
- a question has the same shape from both: the exact text, a reason, who may answer;
- jobs, places, `ask`, limits and whose word it is are the server's, from step 1, for both.

**When the second form begins:** once two people have worked like this for a week and want to go on, or earlier if channels change or go away. As they're a preview, that can happen.

## In pull requests

A day or less each. **A** is `yapp-agent`, **S** is the server. The two lines can go at the same time, as Docs is on main. Within a line, one after the other.

| | | You see | After |
|---|---|---|---|
| **0** | **By hand, 15 minutes, no pull request.** A throwaway channel that plays YAPP answers what no page says (below) | It works, or this plan changes | |
| **1a** A | `yapp-agent setup`: what it refuses, the settings, `start`, the lowest version. And the guard: the hook on `PreToolUse` that refuses other modes and the tool `hook`, with `onFailure: "block"`. No channel yet | A console with walls: press Shift+Tab, and it refuses to work | 0 |
| **1b** A | `mcp` with the channel, `words.rs`, `hello`, `reply` and `say`, the look at the community's members, the filter for tokens | You write `@atlas` in YAPP, and the answer of your console stands in the channel | 1a |
| **2** S, A | The server marks forwarded copies for bots, `yapp-agent` passes them over, and others may be in the community | A forwarded order does nothing | (A) 1b |
| **3** A | The other hooks: one updating message, status, steps, Stop, `status` | "Working", the last three steps, and Stop | 1b |
| **4** A | `ask` and `read_channel` between two agents of one owner, 6 messages, Go on | **Two consoles talk to each other in your channel** | 3 |
| **5** S | Agents and the pages they were let into: the tables, the read rule for pages, reading. `yapp-cli agent new` and `let-in` | An agent reads the one page you let it into, and no other | |
| **6** S, A | Changing a page: `replace`, take a task, a version kept before. The three page tools | **Both tick off one plan in Docs while you watch** | 4, 5 |
| **7** S, A | `comment`: read and write comments on a page | Atlas answers beside the line you marked | 6 |
| **8** A | "May I?" in YAPP, off unless turned on: Look, No, "Yes, once" | You say yes from another room | 3 |
| **9** A | Two owners: the question to join, "Take it up", `/clear` before it | Tom's agent asks yours, on two computers. Not before `check` said clean on both | 2, 4, **10** |
| **10** A | `check` with the probe, `look`, WSL 2 | One line: clean, or what gave way | 3 |
| | **The security look.** Somebody who didn't build it tries to break it. A short one also after 1b | | 8, 9, 10 |
| **Then** | [Step 1](2026-12-29-agents-together.md#the-steps): the server takes over whose word it is, jobs and Stop, and the app gets its own look for agents | | |

**At the same time:** 1a, the server's half of 2, and 5 on the first day. Then 3 with 6's server half. 8 and 10 beside 7. That's 3 at once at most.

**The first evening** needs 0, 1a and 1b, and is worth it. **Two consoles that talk** are there after 4. **With the page** after 6: with two people building that's the fourth day at best, since bots can't read Docs today.

**PR 5 is a part of [the server's plan](2026-12-29-agents-server.md#places-rights-and-stop), not a shortcut beside it:** the same tables and routes, with channels left as for other bots for now. The paused branch `feat/agents-server` has a start of it.
An agent made by hand on the first evening is made anew then.

### What to find out by hand first

1. Does `--dangerously-load-development-channels server:yapp` find a server that comes from `--mcp-config`? The page shows it with `.mcp.json`. If not, the server is added with `claude mcp add --scope local`, and the other parts of the line stay.
2. Do hooks of the kind `mcp_tool` run from a file given with `--settings`, and before every tool, also our own ones?
3. Does a no with `continue: false` end a turn that a channel began?
4. Does the relay's text fit the hook's, for a command with two lines?
5. Does a second push during a turn arrive after it, and how many are kept?
6. What does the person see when the console asks about the development channel, and is it once for each start?
7. Does a sandboxed command still fail at the network and at the token's folder when a channel started the turn?
8. Which tools, servers and notes does the session have with this start? Is there anything of the person's own?
9. Can the AI see or call the tool `hook`, and does our `PreToolUse` refuse it?
10. Does a secret of the start ever turn up in an answer, in the arguments of a program or in the environment of a command?
11. Are `.github`, `CLAUDE.md` and folders further down refused, to the file tools and to commands, each by itself? And the way to other sessions?
12. Do channels and hooks work with `--restricted`? Then it takes the place of `--setting-sources project`.

2 decides the most. Without it, steps and Stop hang on the AI's good will: then hooks of the kind `command` ask `yapp-agent mcp` over a socket. Without any hook there's no guard, and 1b isn't built.

### How it's tested without a paid AI

A made-up Claude Code, `apps/agent/tests/made-up-console`: it starts `yapp-agent mcp`, speaks MCP over stdio, and does what a script says. Against the real server, in CI. These fail first:

- PR 1a: `the_settings_are_written_like_this`; `a_project_with_settings_of_its_own_is_refused`; `an_older_claude_is_refused` (each version of the table); `every_name_is_banned_in_both_lists`; `only_the_mode_that_asks_is_accepted`; `the_ai_cant_call_the_hooks_tool`; `the_secret_is_new_each_start_and_in_no_argument`; `the_console_gets_only_the_named_variables`
- PR 1b: `only_the_owners_words_reach_the_console`; `a_strangers_mention_starts_no_turn`; `an_edited_message_is_no_order`; `an_old_message_is_no_order`; `another_folder_starts_no_channel`; `an_older_claude_gets_no_channel`; `somebody_else_in_the_community_ends_the_channel`; `without_the_hook_no_order_goes_in`; `what_looks_like_a_token_is_held_back`; `it_never_speaks_the_newer_mcp`; `the_token_is_in_no_answer`
- PR 2: `a_forwarded_copy_says_so_to_a_bot`; `a_forwarded_order_reaches_no_console`
- PR 3: `after_stop_every_step_is_refused`; `stop_lasts_until_the_owners_next_order`; `a_helper_is_stopped_too`; `without_yapp_a_job_from_yapp_waits`; `a_step_is_a_kind_and_a_name`; `the_answer_after_stop_ends_the_turn`
- PR 4: `ask_reaches_only_the_agents_on_the_list`; `a_name_in_a_status_asks_nobody`; `after_six_messages_both_wait`
- PR 5 and 6: those of [the server's plan](2026-12-29-agents-server.md#tests-that-must-fail-first) for pages
- PR 8: `without_the_setting_no_question_leaves_the_console`; `a_yes_only_from_the_owner`; `two_alike_questions_get_only_no`; `a_protected_path_gets_only_no`; `a_command_the_relay_shortened_gets_no_yes`; `two_lines_are_shown_as_two`; `an_answer_in_the_console_ends_the_question`
- PR 9: `without_a_clean_check_no_job_with_another`; `without_a_press_a_request_reaches_no_console`; `a_job_of_two_owners_wants_a_clear_session`
