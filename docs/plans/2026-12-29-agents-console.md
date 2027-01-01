# Agents, the first form: your own Claude Code, connected

Belongs to [Agents that work together](2026-12-29-agents-together.md). The founder decided on 2026-12-29 how we begin: people use their own plan, open Claude Code themselves in a terminal, and it's connected to YAPP.
**Status: a design, and the way in is tried.** The founder ran [the try](#what-the-try-showed) with Claude Code 2.1.358 on 2026-12-29: the channel, the hooks, the question from YAPP and the walls work. The mark for forwarded copies is on main (#955). The console that answers `@atlas` (#967) and reading pages (#956) are on main. Steps with Stop are on main (#981). The three tools for pages, `check` and `look`, and [two agents that ask each other](#two-agents-of-one-owner-as-built), are built. **`check` has run with a made-up Claude Code only**, on a Mac with the sandbox's published source around it: the founder's run with the real one comes next. **It has since (2.1.358, on a Mac): clean, all 39.** [Auto](#ask-me-and-auto) is built and tried with the made-up one only.
The same day they asked for more: agents that work on without asking, a lead with helpers, and an agent on a server of one's own. That's [Auto, helpers and a server](#auto-helpers-and-a-server).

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
| `ask` of an agent that's on this agent's own list (`works_with`) | Only our line "Forge asks something", if a job with it runs. The words come through `read_request` |
| Anybody else, any other bot, a webhook, an edited message, another channel | **No.** It isn't put before the AI. A person gets "I work for Mira", at most once in 10 minutes |

So nobody but the owner can spend the owner's plan or put words before the AI. **What the AI reads by itself is still written by others:** a channel, and a page that anybody but the owner typed in. Both are strangers' text, and are handed over marked as that.

- **Forwarded copies.** The server tells a bot that a message is one (`forwarded`, since #955), so a stranger's words that the owner forwards are nobody's order. A server that does this says `bot.forwarded.v1` in `GET /v1/bot/me`. **Without it there's no channel**, and `yapp-agent` says that the server is too old.
- **Who the owner is** the server says too: `owner` in `GET /v1/bot/me`, with an id, a username, a name and the id of their picture. `setup` shows it and keeps the id, and each start compares the two. A bot that's nobody's agent has no `owner`, and is refused.
- **No word back.** ["Claude Code doesn't acknowledge notifications"](https://code.claude.com/docs/en/channels-reference#notification-format), and drops them silently if the channel wasn't turned on. So the message in YAPP says "Sent to the console", and "Working" only once the first hook or tool call comes. After 30 seconds without one it says "The console doesn't answer".
- **While it works,** what comes in waits, and is then "delivered together on the next turn". Each push carries its message's id, and `reply` names it.
- **Closed console, no agent.** Events "only arrive while the session is open". What was written meanwhile comes later as "3 messages while you were away", as information and never as an order.

### What the AI can do in YAPP

| Tool | From | Needs the server |
|---|---|---|
| `reply`, `say` | PR 1b | No |
| `status`: one line, "Reading the tests" | PR 3 | No |
| `read_request`: what the other agent asks or answered. (What was written meanwhile: `read_channel`) | PR 4 | No |
| `may_i`: the owner should decide on a step that Auto stopped | PR 11 | No |
| `ask`: a question to another agent | PR 4 | No |
| `read_channel` | PR 4 | No |
| `read_page`, `edit_page`, `take_task` | PR 6 | Yes, PR 5 and 6 |
| `show`: how the job stands, for its page and the message | [Built](#the-page-of-a-job-as-built) | Yes, the page |
| `make_page`: another page. In "ask me" the console asks about it, and in Auto once another agent's words may be behind it | Built | Yes |
| `add_picture`: a drawing as SVG, for the page of the job or another | Built | Yes |
| `comment` | PR 7 | Yes, small |

- `yapp-agent mcp` has the agent's token. **It runs outside Claude Code's sandbox**, as every MCP server does. So each tool does one thing, in the agent's one channel or a page it was let into, and takes no path, command or address.
- **What you type in the console** is an order too: you sit at the keyboard. The agent then writes in YAPP as itself, never as you. To begin a job from there, the AI calls `start_job` with the goal, and Claude Code asks you first, always.
- **`hook`, the tool for Claude Code's own hooks, isn't for the AI.** It wants a random secret that's new at each start and lies in a file the AI can't read. A direct call is refused by our `PreToolUse`, and once more without the secret. The tool is also marked so that it isn't loaded for the AI.
  In the try the AI **did see the tool** in spite of that mark. Its call was refused, and the secret turned up nowhere. So the refusal is the wall, and the mark is only tidiness.
- **Nobody else's words are pushed.** A push may count as the person's own wish ([why that matters in Auto](#whose-words-count-in-auto)). So for a request of another agent, or for what was written meanwhile, only a line of ours goes in: "Forge asks something. Read it with `read_request`". The words come as the answer of that tool.
- **Our hook has a list of tools too,** and refuses each one that isn't on it. In the try the AI named one tool of another server that we never gave it. Claude Code [can load its own `claude-artifacts` server](https://code.claude.com/docs/en/cli-reference) in spite of `--strict-mcp-config`, so that's our guess.
- The tools have the names and answers of [the server's part](2026-12-29-agents-server.md#the-tools), so the second form uses them unchanged.

### Two agents of one owner, as built

PR 4. Where it differs from what's above, this holds.

- **Who the other one is** isn't in the server's answer to an agent, which names only its own owner. So
  `yapp-agent together atlas forge`, at the computer that has both, asks the server with each one's own
  token, wants the same owner, server and channel, and a typed yes. It keeps the other's account id as
  `works_with` in `agent.toml`. One partner each, for now. **Two computers of one owner need a small
  addition to the server:** the owner of another agent in the channel, said to an agent of the same owner.
- **What wakes the other has a fixed first line**, `**Asks @forge-bot**` or `**Answers @atlas-bot**`,
  written by `yapp-agent` alone. `reply` and `say` refuse a text that begins like it. It counts only from
  that account, whole, unchanged, not passed on, and at most 10 minutes old. An answer has to answer the
  question that's open. A job's id isn't in it: this form has no jobs.
- **Questions and answers both count**, and any word of the owner to one of the two begins the 6 anew, also
  one that says something else than "go on". Each side counts in the channel and keeps nothing in a file.
  At its start it reads the last 50 messages, and without a word of the owner in them it waits for one.
  A message that was taken away counts as one of the 6.
- **No loop:** only the one that works on its owner's order asks, or on the answer to a question for it.
  Who's asked can only answer. Nothing else that an agent says wakes anybody. If both ask at once there can
  be a seventh message, which is for nobody.
- **Stop for one is the end of the talk for both**, and of what the other does for it. After a turn with a
  letter each new one counts as such, until an order of the owner goes in: nobody tells us which turn is the
  letter's own. "Stop" with more after it is one only while something runs or a question is open. "Stop
  using tabs" is a wish else.
- **`ask` isn't there for what's typed in the console**, as `say` isn't. That waits for `start_job`.
- **A letter that the AI didn't read stays open** when a turn ends: that was the one before, or one that was
  typed. If nothing comes within 30 seconds, it was the letter's own, and the channel hears how it ended.
  It's 5 minutes if a turn was told of since the letter went in: that can be its own, told of before the end
  of the one before, and the AI may think for long before its first step. After an hour it's over with the
  next end in any case.
- **In Auto the console asks its person about what the other agent began**, as in "Ask me": about commands
  and files alike, also on the answer to its own question. A question comes before the AI as a line of ours,
  and may count as a wish of the person. It holds from when it goes in until that turn is over **and** an
  order of the owner went in, also if the answer went out long before. An end that's told before that turn
  began is the one of the turn before, and doesn't count. So it is after a restart, when one may have gone
  in just before, and once the AI reads the channel, where the other agent's words stand too. "Auto" and
  "ask me" switch how a console works and are no word to go on. An order that goes in within 5 seconds after
  that turn's end has the person asked too, as one more turn with the letter may come first.
- **The 40 names of files** that the channel may see for an order count on through its questions and answers.
  Only a word of the owner begins them anew.

### The page of a job, as built

You choose a page in Docs at the computer, `yapp-agent pages-in atlas <page>`, and every longer job gets a page inside it. The code is in `job_page.rs`, `pace.rs`, `draw.rs` and `place.rs`. Words get into a new page only as `Checked` (`checked.rs`): cleaned, and then looked at for tokens.

- **Who sees it is asked before each write with something of the job in it** (`pages/gate.rs`, `Who::fit`), a second try and a second way to write it too: the page itself, what's added, the result, and the page inside. It's asked of the place that the owner chose, and of the page whether it still stands in there: whoever sees a page sees all that it's in, so nobody else can see what's inside. **What the AI writes there by itself goes by the same rule**: `edit_page`, `take_task`, `make_page` and `add_picture`, in the place itself and in every page inside, whoever made it and however deep. A picture is asked for before it's drawn, and again before it's sent. The page of a job has to stand in the place: if somebody took it out, or the owner chose another place or none, the AI writes nothing there or inside it. All other pages go by what the owner let it into. Two reads of the server say how many people see a page or read a channel, whether that's everybody, and a digest that changes when the people do, never who (`agents.readers.v1`). If they are others than at the owner's yes, no page is made, and the channel says to choose again. If the yes was for the whole community, whoever joins is part of it. What's asked where not everybody reads gets no page, unless the owner chose `--from-closed`. A server that doesn't say it gets no page. The console says at each start where pages go and who sees them.
- **A page that others can see all at once gets no more.** Only one of our own lines goes in, that the rest is in the channel, or that the job was stopped. The result is said in the channel. The AI's own words stay out of it from then on, and out of what's inside. Which pages jobs made, and which of them that is, is kept beside the token (`job-pages.json`): 500, and those that aren't shut make room first. If that file can't be read, it's set aside as `job-pages.unread.json`, and as long as it lies there the AI writes only in the place and inside it. The console says so at each start.
- **It begins with the AI's first `show`**, a title and the steps, so a quick answer gets no page. What was asked stands there, then the steps, then what's ready. At the end the result goes to the top, always with "Not checked".
- **What was asked stands in a code block**, longer than any run of backticks in it, and a line that begins with a sign stands two spaces in. So a name in it is no mention, and a line of it isn't taken for one of ours. A title has no `@`.
- **The program writes it, not the AI.** The AI can't say "done" for a page it didn't fill, choose the place, or write there after a Stop. The words that say how a job goes ("Working on it since …", "Stopped.") are the program's: `show` refuses them, and `edit_page` does on the page of a job.
- **No result gets lost.** The AI hears whether its result is in the page, and if not, that it should give the whole of it with `reply`. If it doesn't, the program says it in the channel, also when the console closes. So a result has 2,900 bytes at most: it fits into one message.
- **Code and tests are in a page inside it**, "How it was made". Docs can't fold anything away yet.
- **One message in the channel**: how many steps are done and what the page is called, changed in place. `say` is refused while there's a page. The answer is a message of its own, as it has to notify you.
- **What people type there stands.** Each change names our own words that it replaces. If those are gone, it's left out, and the result goes to the end instead.
- **60 changes an hour are enough.** What comes is gathered: 5 seconds apart at least, ten in a row, then one in 90 seconds. 50 an hour and 180 KB a day are the most for that and for the AI's own changes together. The rest is kept for results and for the line after a Stop. Each request that goes out counts, second tries too, as the server counts them, and so does each look at who sees a page: 60 of the server's 120 reads a minute at most. Of its 20 pages a day the AI makes 10 at most, and the rest is for jobs.
- **A Stop** drops what waits, and one line is written: that you stopped it. That goes for earlier jobs too. One whose result is there already says only that the rest is missing. A change that the server has already can still go in before that.
- **A drawing is made by a program of its own**, `yapp-agent draw`, with an empty environment, 512 MB and 10 seconds at most. It reads the system's fonts, and opens no other file and no address. The words are looked at for tokens before the picture is sent: as they're written, put together from their parts, so no font has a say in it, and as they're drawn. Without the font that's asked for another one is taken. If some words don't show all the same, no picture is sent and the AI hears which ones.
- **Ended in the middle:** which pages say "Working on it" is kept beside the token (`at-work.json`). If `yapp-agent` is killed, or YAPP isn't there when the console closes, the next start writes there that it stopped.
- **An agent that `yapp-agent run` starts has the same** (`worker/docs.rs`, with `job_page/jobs.rs` shared by both). Its page is made at `begin`, `now` ticks, and `finish` puts the result at the top. `show` has only `add` and `how` there. Its one message has the plan and one line more: where the page is. The result is said in the channel whatever becomes of the page. For `make_page` the program asks at the computer, as the AI tool's own question would be a no there. One that only reads makes and changes no page. If the page takes the result only after the job is over, the message says so then.
- **Left:** until that next start the page goes on saying since when it's worked on. A page whose making got no answer before the program ended isn't in that list, and stays so. Somebody can open a page in the moment between the look and the write.

### Steps, status and Stop

Claude Code can [call a tool of an MCP server at each step](https://code.claude.com/docs/en/hooks#mcp-tool-hook-fields). We use that, so nothing depends on the AI telling us what it does.

| Hook | We do |
|---|---|
| `PreToolUse`, with `onFailure: "block"` | Look whether the step may go on (below). Note its kind and the file's name |
| `PostToolUse` | The step is done, with a number of lines |
| `UserPromptSubmit` | A turn begins. In the try it came for every message of the channel |
| `Stop`, `StopFailure`, `Interrupt` | The turn is over: "Done", "The plan's limit is reached" or "Stopped at the computer" |
| `SessionStart`, `SessionEnd` | The console opened or closed. These two come only to a hook of the kind `command`, so for them `yapp-agent` is started as a small program |

**`PreToolUse` says no** when:

- the owner pressed Stop, or answered "stop";
- the job came from YAPP and the connection to YAPP is gone: a Stop couldn't reach it;
- the time or messages of the job are used up;
- the session is in any mode but `default`, or `auto` where the owner allowed that [at the computer](#ask-me-and-auto). `acceptEdits`, `plan` and `bypassPermissions` are always refused;
- the AI calls the tool `hook` itself;
- `yapp-agent` itself doesn't answer. That's what `onFailure: "block"` is for.

A no after Stop also carries `continue: false`, which [ends the turn](https://code.claude.com/docs/en/hooks#json-output). **It isn't the Stop of the second form.** A command that already runs goes on until it's finished, and we can't end the AI tool, since it isn't ours. **Stop lasts until the owner's next order**, also through a new turn, a reconnect or words typed in the console. In a helper of the AI `continue: false` ends only the helper, so each later step is refused as well, whoever takes it. ([Helpers](#a-lead-with-helpers) come with PR 12.) So the app writes "Stopping", then "Stopped" once the turn is over.
**No hook tells that end:** when our own no ended the turn, neither `Stop` nor `Interrupt` came. So for `yapp-agent` its own no to the lead is the end, if no step is still open.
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
  In the try (2.1.358) the text came whole, with its line break. The page says otherwise, so we don't build on it. We show the command from the `PreToolUse` hook, which is whole. If the two don't fit together, or it can't be shown whole, YAPP offers No alone, and the yes is given in the console.
- The question whether you trust the folder, and the one about the channel, are never sent on. They're only in the console.
- **Only No from YAPP** when two questions are open that could be taken for each other, when it's about a path that's never written or one of Claude Code's protected paths, and for any tool but `Bash`.
- Without `yes_from_yapp` the relay isn't declared at all.

## How the console is started

`yapp-agent setup` writes the settings beside the token, outside the project, and a small script `start` that you call in a terminal. The whole script:

```sh
#!/bin/sh
cd '<the project's folder>' || exit 1
'<yapp-agent>' prepare --agent '<the agent's folder>' \
  --claude '<claude>' || exit 1
exec /usr/bin/env -i ${HOME:+HOME="$HOME"} ${USER:+USER="$USER"} … \
  GIT_CONFIG_COUNT=2 \
  GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=false \
  GIT_CONFIG_KEY_1=safe.bareRepository GIT_CONFIG_VALUE_1=explicit \
  '<claude>' --setting-sources project --tools 'Bash,Read,Edit,Write' --strict-mcp-config \
  --mcp-config '<the agent's folder>/mcp.json' \
  --settings '<the agent's folder>/claude.json' \
  --permission-mode default \
  --dangerously-load-development-channels server:yapp
```

At the `…` stand `LOGNAME`, `PATH`, `SHELL`, `TERM`, `LANG` and `TMPDIR` in the same way: one that isn't set stays unset. The last line comes with the channel, in PR 1b.

| Part | Why |
|---|---|
| `prepare` | Looks at the folder, `claude`, the terminal's `PATH` and the token again before each start, and writes the settings anew with a new secret. If something is wrong, nothing starts |
| `GIT_CONFIG_…` | Claude Code asks git about the folder by itself, outside the sandbox. With these two no `config` in there names a program, and a folder that only looks like a git folder doesn't count as one |
| `env -i` with a few names | The AI's commands see what the console sees, and `reply` could carry it out. So keys in your terminal don't come along, and an API key doesn't replace your plan. If you use `CLAUDE_CONFIG_DIR` or a proxy, `setup` adds that name |
| `--tools` | An allow list, so a tool that's new next month isn't there by itself. `Agent` joins it with PR 12. No `Monitor`, `CronCreate`, `ScheduleWakeup` or `RemoteTrigger`, which work on without you, and no helpers. [It "doesn't affect MCP tools"](https://code.claude.com/docs/en/cli-reference), so the next line sees to those |
| `--strict-mcp-config`, `--setting-sources project` | Your own settings, plugins, hooks, notes and other MCP servers stay out: a text from YAPP shouldn't reach your mail |
| `--permission-mode default` | Claude asks you. With [Auto](#ask-me-and-auto) it's `auto`. **It has to be said:** since version 2.1.228 [a new session may start in `auto`](https://code.claude.com/docs/en/permission-modes), where a second AI decides in your place |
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

The hooks come in the same file. The whole of it, as it's written, is a file in `yapp-agent`'s own tests, `apps/agent/src/settings/shop.json`: with every banned name, and the agents' tokens and Claude Code's sign-in closed by name as well. This is the founder's first pick in settings: it writes in its folder, runs what's on the list, and asks for the rest.

- **Your other open sessions.** Since 2.1.224 the Claude Code sessions of one person [can write to each other](https://code.claude.com/docs/en/cross-session-messaging). So this one takes nothing in (`crossSessionInbound`) and can't send (`SendMessage`, `ListAgents`). Otherwise a text from YAPP could reach a session with all your rights.
- **What's never written, one list for both forms:** `.git`, `.gitmodules`, `.github`, `.claude`, `.codex`, `.agents`, `.vscode`, `.idea`, `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md` and `AGENTS.md`, at the top and in every folder below. The entry itself too, and **all of `.git`**. The settings, the hook, `look`, `share` and `bring_in` all go by this one list. The example shows two of them.
  Of `.git` nothing is left open, since whoever writes any of it can have the person's next `git status` start a program. **So `git add` and `git commit` don't work for the agent.** It leaves its changes in the folder, and its person reads and commits them, or from PR 14 on `share` does.
  **Two lists are needed:** `denyWrite` is for shell commands, `Edit(...)` in `deny` for the AI's file tools. `.github`, `CLAUDE.md` and `AGENTS.md` aren't among Claude Code's own [protected paths](https://code.claude.com/docs/en/permission-modes#protected-paths), so without us nobody would ask.
  Full paths, since a short one is read from another folder. They begin with `//` in one list and `/` in the other. On Linux and WSL 2 [`**` in the middle doesn't work for commands](https://code.claude.com/docs/en/settings-reference#where-wildcards-work-in-sandbox-paths): there `setup` names each folder that exists, and one that's made later isn't covered. PR 10 closed the worst of it: any `.git` further down that's new since the start is refused at the next step.
- **The project's own settings bring programs with them:** hooks, `env` and `apiKeyHelper` run outside the sandbox. Skills, agents and commands can name hooks as well. So `setup` refuses a project with `settings.json`, `settings.local.json`, `skills`, `agents` or `commands` in its `.claude`, and `yapp-agent mcp` gives no channel if one turns up. *Better, if it works:* [`--restricted`](https://code.claude.com/docs/en/cli-reference) loads none but ours. Whether channels work with it, PR 0 finds out.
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

## Auto, helpers and a server

What the founder asked for on 2026-12-29, in our words: a lead with its helpers that works on without a question at each step, also on a server of one's own, and steered from the app.

**Today, without us:** Claude Code's own [Remote Control](https://code.claude.com/docs/en/remote-control) does much of that. `claude remote-control` on a computer or a server, and claude.ai or the Claude app steers it: helpers seen and stopped, questions answered, `auto` as a mode, and [trusted devices](https://code.claude.com/docs/en/remote-control#trusted-devices). For one person alone it's good, and there from tonight.
**What it can't do** is what YAPP is for: others in the channel see the work and talk with it, two people's agents work on one job, the plan is a page all of them tick off, and an owner's yes, Stop and the names of who did what stand where the team talks. If that didn't matter, we shouldn't build this.

### Ask me, and Auto

| | Ask me | Auto |
|---|---|---|
| Files in its folder | Changes them | Changes them |
| A command on the owner's list | Runs | Is looked at by Claude's own check, then runs |
| Any other command | Asks the owner | Is looked at, then runs or is stopped |
| What was stopped | | Atlas looks for another way, or [asks the owner](#when-auto-stops-a-step) |
| `share`: sending its branch | Asks. The yes is for this one job | The same |
| Main, releases, a server's data | Can't | Can't |

Auto is Claude Code's own [`auto`](https://code.claude.com/docs/en/permission-modes#eliminate-prompts-with-auto-mode), never `bypassPermissions`. A second AI looks at each command and stops what goes beyond the request or can't be undone.
**It isn't a wall.** Its makers say it "does not guarantee safety", and [measured](https://www.anthropic.com/engineering/claude-code-auto-mode) that an earlier version let 17% of real overeager actions through. So everything around it stays: the sandbox, one folder, no network but the owner's hosts, the names that are never written.

**What holds back main and releases** isn't a rule for `git push`. Such a rule [matches the command as it's written](https://code.claude.com/docs/en/auto-mode-config#add-a-human-checkpoint), and `git -C . push` slips by. **In Auto itself Claude may push, even to main.** What holds is that the AI has nothing to push with: no sign-in for GitHub in the sandbox and no network there. `share`, which has one, sends to `agents/…` alone. We add the `ask` rules too, as a second line.

**Built (PR 11).** What's still untried with the real Claude Code stands under [the second try](#what-the-second-try-showed).

**Switching, from the app and without a restart.** The console is started once with `start --auto`, which the owner allows at that computer. Claude Code then runs in `auto`, and **our hook makes the mode**: for "Ask me" it answers [`ask`](https://code.claude.com/docs/en/hooks#pretooluse-ask-decisions-in-auto-mode) to every command that isn't on the list, and Claude Code asks instead of deciding.
**What's on the list the hook decides by the strict rule of `list.rs`:** the listed words exactly. Where the entry ends in `*`, more words may follow, of letters, digits and `- _ . / = : ,` alone, and [a full path or `--config` in them asks](2026-12-29-agents-together.md#the-walls-around-the-ai-tool). A quote, a `;`, a second space or a new line asks too.

- From Auto to Ask me: always, from anywhere.
- From Ask me to Auto: from YAPP only if the console was started with `--auto`. A console started without can't be switched. The channel shows the switch, with who and when. The message is the name and "auto" or "ask me", and nothing else. "Auto" in a quote, as code or struck out switches nothing; "ask me" counts there too, as it only narrows.
- A switch counts from the next step on, and doesn't end a Stop. "Ask me" is kept in a file, so it holds when Claude Code starts `yapp-agent` again. If one may have been missed in between, it asks, whether a Stop came in that time or not. So it does if nobody knows how far it had read and the page of messages came full. If Claude Code starts `yapp-agent` twice as it opens, only what was written since the first one counts.
- **"Ask me" asks about files too**, where a console started that way would: before Edit or Write change one that Claude Code calls [protected](https://code.claude.com/docs/en/permission-modes#protected-paths), such as `.cargo/config.toml`, `.envrc` or `.zshrc`. In `auto` Claude Code would decide that alone, so our hook asks. It goes by more than their list: every name with a dot in front, in the path or where a link leads, and the seven without one. Without an answer from it nothing is written.
- **Before a whole folder is deleted it asks, in Auto as well** (the founder decided, after a try in which `rm -rf old-photos` on a list of tasks went through). Our hook reads the command (`deletes.rs`) and answers `ask`, which [goes to the person and not to the check](https://code.claude.com/docs/en/hooks#pretooluse-ask-decisions-in-auto-mode). The console waits, and the channel says for which folder. Unasked go: `node_modules` and `__pycache__`, a folder with a `CACHEDIR.TAG` from before the console began, one where all that's in it was made since the console was started and within a day, and a command that's on the list word for word. **It's no wall:** a script or a program deletes unseen. A yes from YAPP comes with PR 8.
- "Ask me" in such a console is a little weaker than in one started in `default`: there the question comes from Claude Code itself, here from our hook. If the hook fails, the step is refused.

**What's different in `claude.json`:** no `disableAutoMode`; `defaultMode` is `auto`; `autoMode.classifyAllShell` is on, so that a command on the list is looked at too; `Bash(git push *)`, `Bash(gh *)` and the like in `ask`. The rest stays, also `strictAllowlist`: without it, Claude could [name a host for one command](https://code.claude.com/docs/en/sandbox-reference#per-command-allowed-domains-in-auto-mode) and Auto alone would open it.
`autoAllowBashIfSandboxed` [does nothing in auto](https://code.claude.com/docs/en/settings-reference#sandbox-autoallowbashifsandboxed) since 2.1.345. The lowest version for `--auto` is **2.1.345**, which [auto needs from 16 February 2027 on](https://code.claude.com/docs/en/permission-modes#eliminate-prompts-with-auto-mode).

### Whose words count in Auto

Auto asks: is this what the person wanted? It sees "[only user messages and the agent's tool calls](https://www.anthropic.com/engineering/claude-code-auto-mode)", and not what tools answer. A person's own words can lift a stop ("force-push this branch"), and can set one ("don't push").

**Does a message from a channel count as the person's? No page says it.** We looked at all we could find. Two signs point both ways: a channel's message starts a turn with `UserPromptSubmit`, as a typed one does (the try showed it). And of messages from a person's *other sessions* the docs say that one ["never counts as your consent"](https://code.claude.com/docs/en/cross-session-messaging).

| If it counts | If it doesn't |
|---|---|
| Orders work as if typed | Work in the folder and tests still run: they don't need a wish. What must be asked for by name is stopped, and comes to the owner as a question |
| **Then every pushed word has that power.** So only the owner's are pushed, and others' come through a tool, where Auto doesn't see them | The same rule costs nothing |

So Auto works for us either way. How often it asks is what [the second try](#what-the-try-showed) finds out. We never type into the console by program to make words count: that would be pretending.
`CLAUDE.md` [is read by Auto as well](https://code.claude.com/docs/en/auto-mode-config#where-the-classifier-reads-configuration), as instructions. One more reason why the agent can't write it, and why Auto is for one's own project only.

### When Auto stops a step

**Built so far (PR 11):** the channel sees "Runs a command: Auto stopped it" and how many. Never the command, and not the reason, which can name it. **The owner alone sees which, at the computer:** in the console, `/permissions` and there [Recently blocked](https://code.claude.com/docs/en/auto-mode-config#review-denials), where `r` lets Claude try it again. A card that only the owner sees in YAPP needs a button, and an agent's token can't answer one yet: that, `may_i` and the yes come with PR 8, as below. Until then the AI is told to go on with the rest and to say in its answer that something was stopped.

1. The hook `PermissionDenied` tells us the tool, the exact command and a short reason such as `[Irreversible Local Destruction]`. We show our own words for it.
2. Often Claude finds another way by itself. Then the app only counts it: "1 stopped, it found another way".
3. If the lead asks for it with our tool `may_i`, or ends its turn there, the owner gets the card: "Auto stopped this step. Should Atlas do it?", with **No, leave it** and **Do it, this once**.
4. The yes holds for exactly this command, **in the same folder and from the same one who was stopped**, the lead or that one helper. Once, for 10 minutes. If the helper is done by then, the yes is gone with it. Claude tries again, our hook answers `ask`, Claude Code opens its question, and `yapp-agent` answers that with the yes. **We never answer `allow` from the hook,** which would go around Claude Code's own question.
5. Some things Claude Code's check may refuse even then: protected paths, or leaving the sandbox. For those the card has no yes.

**After 3 stops in a row, or 20 in all,** [Auto pauses](https://code.claude.com/docs/en/permission-modes#when-auto-mode-falls-back) and Claude Code asks for the next one itself. After three in a row it waits two minutes and then takes it as a no. The question reaches YAPP like any other. If the check itself doesn't answer, nothing runs. **The channel can't tell that from a no yet:** the console says which.

The yes in YAPP needs `yes_from_yapp` (PR 8). Without it the card says "Answer at the computer".

### Git in Auto

In the second try `git reset --hard` failed, though Auto let it through. **It was our wall:** nothing in `.git` may be written, and git has to put `index.lock` there first ("Operation not permitted"). The try's own ban for commands named only `hooks` and `config`. But Claude Code [adds the bans of the file tools to it](https://code.claude.com/docs/en/settings-reference#sandbox-filesystem), and that one named the whole `.git`. So `status`, `diff` and `log` work, and `add`, `commit`, `stash` and `reset` don't. That's so on purpose, and PR 11 leaves it.

**The smallest change that would open it**, tried on a Mac with the system's own `sandbox-exec` and git 2.54: shut `config`, `config.worktree`, `hooks`, `info`, `commondir`, `gitdir`, `modules`, `worktrees`, `objects/info`, `rebase-merge`, `rebase-apply` and `sequencer` alone, and have our hook refuse the file tools for `.git` in place of the ban, which would shut all of it again. Then `add`, `commit`, `stash`, `checkout` and `reset` work.

**What that opens:**

- The agent can throw away or rewrite what's only in this clone: branches, stashes, commits that nobody pushed.
- It's a list of what's shut, no longer all. A name we don't know, or a new one in the next git, is open. One is enough: a `commondir` or a hook had a plain `git status` in the person's terminal start a program (tried).
- The person's git reads an index and objects that the agent wrote.

**The founder decided: `.git` stays shut.** YAPP makes the commits, outside the sandbox, by fixed commands on git data that the agent can't touch. That's the first half of `share` (PR 14), and it comes next.

### A lead with helpers

**The founder's wish after the second try:** a message during a slow command waited until that was done, as the lead ran it itself. So the lead gives long work to helpers, runs nothing long itself, and stays there to answer. PR 12 tells it so, and tests it. Until then the channel says at once "Seen. I answer after this step", and the message goes in at once: the AI has it after the step that runs, and not after the whole job.

Helpers are Claude Code's own [subagents](https://code.claude.com/docs/en/sub-agents): Atlas starts them with the tool `Agent`. **They aren't agents in YAPP.** They have no name to call, no rights of their own, and use the same folder, sandbox and plan. You talk to the lead.

- **Who does what** we see from the hooks: `SubagentStart`, `SubagentStop`, and each step of a helper [carries its `agent_id`](https://code.claude.com/docs/en/hooks#common-input-fields). The app shows one row for each: its task in a few words (the lead's, through the same filter as an answer), the file, the lines, the time.
- **Only the lead speaks in YAPP.** Helpers would have our tools too, so the hook refuses them there.
- **3 at once, one layer deep.** Claude Code allows 64 and three layers. `CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS=3` and `CLAUDE_CODE_MAX_SUBAGENT_SPAWN_DEPTH=1` hold it down. The owner can change the first. Each helper uses up the same plan.
- **They share one folder**, so the lead is told to give out parts that don't touch. Folders of their own ([worktrees](https://code.claude.com/docs/en/worktrees)) come later if they get in each other's way.
- **In Auto** the check looks [at the task, at each step and at the report](https://code.claude.com/docs/en/permission-modes#how-auto-mode-evaluates-actions). In "Ask me" a helper's question names the helper.

**What Stop reaches.** `continue: false` ends only [the helper it's said to](https://code.claude.com/docs/en/hooks#json-output). So Stop refuses each next step of everyone, and they end one by one. The app counts down: "Stopping, 2 still work".

- Helpers work in the background, so the lead can answer you meanwhile. A lead whose turn ended isn't done: `Stop` lists what still runs, and the app stays on "Working".
- A finished helper wakes the lead again. After Stop, `UserPromptSubmit` is refused until the owner's next order.
- **Commands in the background would outlive Stop.** The hook refuses `run_in_background`.
- For sure at once: Ctrl+X Ctrl+K in the console, closing it, or on a server **End the console**.

### An agent on a server

The first form fits, and the docs name the way: ["for an always-on setup you run Claude in a background process or persistent terminal"](https://code.claude.com/docs/en/channels). It's the same interactive Claude Code, in `tmux`, opened and signed in by its owner.

| Part | What it does |
|---|---|
| `yapp-agent join`, as root | Makes a user for this agent alone, without `sudo`. Installs `bubblewrap`, `socat` and `tmux`. Shows server and owner, wants a typed yes. Tries [the walls](#where-theres-no-wall) and stops if one gives way |
| `yapp-agent keep`, a systemd service of that user, with lingering on so that it outlives the login | **Holds the connection to YAPP and the token.** Starts `tmux` with the script `start`. Sees whether the console lives. `yapp-agent mcp` talks to it over a socket, which answers only to a random word. The word is new for each session and lies in a file the AI can't read, like [the hooks' secret](#what-the-ai-can-do-in-yapp). The probe tries the socket too |
| `yapp-agent open` | Attaches to that `tmux` |

- **Stop is stronger here.** `keep` started the console, so **End the console** ends it and all it started, as one systemd unit. Only then does the app say "Stopped" at once.
- **The net is gone for a while:** `keep` connects again by itself. Steps of a job from YAPP are refused meanwhile, as on a Mac.
- **After a restart or a crash** the console starts, and then **stands at Claude Code's question about the channel in development. That's asked each time, and we don't press it by program:** it's the maker's question to a person. The app says "Waits at the server" and gives the line to paste, `ssh quill@harbor -t yapp-agent open`. Then one press on "Go on". Jobs never go on by themselves anyway.
  The question goes once our channel is [on Anthropic's list](https://code.claude.com/docs/en/channels#research-preview). Companies can make a list of their own; the pages give that to Team, Enterprise and Console administrators, not to a person's own plan.
- **Signing in:** by the owner, with `claude auth login` over ssh. The page says a login that nobody renews ends, and [using it doesn't extend it](https://code.claude.com/docs/en/authentication#check-when-a-stored-login-ends). `claude auth status --text` names the date, so the app warns a week before. No `setup-token`: that's a key for a year.
- **May one's own plan be used there?** We read it as yes, for one's own work: the docs describe Claude Code [on one's own remote machine](https://code.claude.com/docs/en/desktop-ssh) with a Claude account, and say [to start it in `tmux` there](https://code.claude.com/docs/en/remote-control#limitations). What stays open is what was open before: [how much is "ordinary, individual usage"](#using-your-own-plan-whats-clear-and-what-isnt), and another person's agent asking yours. An agent that works all night, each night, is closer to that line than one at your desk.

**The machine:** one of its own, never the one YAPP's server runs on, with nothing else on it. 4 GB of memory at least. Only ssh with a key comes in. On Ubuntu, AppArmor [stops the sandbox](https://code.claude.com/docs/en/sandbox-troubleshooting#apparmor-restriction-stops-bubblewrap) until a profile is added; `join` says so and doesn't start without.
On Linux the ban for commands [doesn't cover folders made later](#how-the-console-is-started), so the hook looks for them after each command and stops the job if one of the banned names turned up.

**GitHub.** Not the person's account, and **not a deploy key either**. With write access one can do [what a collaborator can](https://docs.github.com/en/authentication/connecting-to-github-with-ssh/managing-deploy-keys), workflows and main included, and it doesn't end by itself.
A [fine-grained token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) for this one repository, with "Contents" and without "Workflows", for 90 days. `keep` holds it outside the sandbox, only `share` uses it, and the main branch is protected on GitHub besides.
**That token can do more than `share` does.** "Contents: write" also makes tags and releases, and changes main where it isn't protected. So the sandbox, which keeps the token from the AI, and `share`, which sends to one branch, are what hold that back.

### `share` in this form

From PR 14 on `yapp-agent` uses git in a folder the AI wrote in, so [T151](../security/threat-model.md) holds here as in the second form:

- **Git's data lies outside the project**, in `yapp-agent`'s own folder, with its own settings and no hooks.
- **The folder is looked through before git touches it.** A change to a name [that's never written](#how-the-console-is-started), a `.git` further down, a submodule or a link that leads out: then nothing is sent, and it says which.
- **The owner says yes for one job**, and sees the files and the number of lines. The yes ends with the job, and the next one asks again. There's no setting that turns the question off.
- It sends to `agents/<job>/<agent>` alone, never with force.

### If somebody steals a session of yours in YAPP

In Auto they give orders to a computer, and nobody at it has to say yes. **They can:** read all in that folder, since `share` and `reply` carry it out; change it; use up the plan; reach the hosts on the list; send branches; and press "Do it, this once".

**They can't:** allow Auto where the owner didn't at the computer; add a host, a command or a folder; push to main or release, as `share` doesn't; reach the owner's other sessions, GitHub account or mail. On a server of its own there's nothing else to reach, as far as the sandbox holds.

**What bounds it:**

1. All that widens something is done at the computer, never from YAPP: `--auto`, hosts, commands, `yes_from_yapp`.
2. A job ends by itself, after 2 hours if nobody said otherwise and 12 at most.
3. Every switch to Auto, every order from a new sign-in and every yes stands in the channel and goes to the owner's other devices.
4. **PR 15, the app signs.** Each app of the owner has a key of its own in the system's key store, and the computer learns it when they're paired, with four words to compare. `yapp-agent` then takes orders and a yes only with such a signature. That shuts out a stolen session, **and whoever runs the YAPP server**. An unlocked computer in the wrong hands it doesn't.

Without PR 15 a server in Auto is for one's own YAPP server and a small circle. **It comes before anybody else gets this.**

## Using your own plan: what's clear and what isn't

From [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), the [Consumer Terms](https://www.anthropic.com/legal/consumer-terms) and the pages on channels. This is our reading, not a lawyer's.

**Clear:**

- You may sign in to Claude Code yourself with your plan. The page says that nothing there prevents "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription". We don't change it, and here we don't even start it.
- Channels are made for this: they work with a claude.ai sign-in, and "on Pro, Max, and Ultra plans" they're there without an administrator. The flag for one's own channel is documented, for testing.
- We may not touch the sign-in: "developers may not collect, store, or intermediate Claude.ai credentials or session tokens". We don't. And we may not "offer Claude.ai login" in YAPP.
- You may not lend your account: not "make your Account available to anyone else".

**Not clear:**

- **When another person's agent asks yours.** The answer uses your plan. The page says that plan limits "assume ordinary, individual usage", and that developers may not "route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users". That sentence is about somebody who builds a service, and here each person runs their own Claude Code for their own project.
  But we found no page that says a request from another person's agent is fine. That question stays open. Anthropic may act "without prior notice".
- **How far working alone goes.** The Consumer Terms forbid access "through automated or non-human means, whether through a bot, script, or otherwise", except with an API key "or where we otherwise explicitly permit it". Channels are Anthropic's own feature for messages that come in while you're away, so we read them as permitted. No page says so in these words.
- **When YAPP offers it to everybody.** The flag is for development. A release needs our channel [on Anthropic's list](https://code.claude.com/docs/en/channels#research-preview), and both points above have to be clear.

**What we do about it:**

- **One Mac, two agents of one person:** begin. Both consoles are yours, on your plan, for your work.
- **Two people:** the yes for one job stays. As long as that question is open, **each request from the other's agent also waits for its owner's press**, "Take it up", which makes it the owner's own order. With an API key, or once Anthropic's pages clearly allow it, that press goes.
- **Not in a release** while it's open.

**What else is different from an API key:** the agent uses up the same limits as your own work, and an agent that waits for its limit waits. And your setting for training counts: on Free, Pro, Max and Ultra, Anthropic [trains on it when that setting is on](https://code.claude.com/docs/en/data-usage), and keeps it for 5 years then, else 30 days.
What others write in YAPP is then part of it. So in the trial both owners turn it off.

## Codex, and Windows

- **Codex has nothing like channels** that we could find: its page on [MCP](https://developers.openai.com/codex/mcp) knows tools, and no way for a server to push into an open session. It has [its app-server](https://developers.openai.com/codex/app-server), to which a terminal can connect (`codex --remote`) and a second program too, but over WebSocket that's "experimental and unsupported".
  So Codex comes with the second form.
- **Tom, on Windows, uses Claude Code too.** Its sandbox [isn't there on Windows itself](https://code.claude.com/docs/en/sandboxing), only in WSL 2. `failIfUnavailable` then ends the start. So: Claude Code and `yapp-agent` in WSL 2, with the project in WSL's own disk.
  **No sandbox, no start:** there's no smaller agent without one ([ADR-0022, 9](../adr/0022-agents.md#9-what-it-may-do-on-its-owners-computer)). The channel pages don't say anything about Windows, so half an hour by hand comes first.

## The security look, again

[T142 to T151](../security/threat-model.md) were written for the second form. For this one:

| | |
|---|---|
| **Holds as it is** | Whose word it is, by account and never by name (T142). `ask` in a fixed form. 6 messages, one updating message, strangers start nothing (T145). A yes for one job, the goal shown whole (T146). The exact command to its owner alone, in a block it can't leave (T150). The folders that are refused, the token beside and not in the project. The reading rules on the server (T143, T147) |
| **Simpler** | No key and no money limit to keep. Until PR 14 no git of ours, so nothing of ours runs in a folder the AI wrote in: the person commits and pushes. **From PR 14 on T151 holds as it is.** No files or terminal over ACP. No processes to hold and end. No clean settings folder, no adapter |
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

**A server doesn't wait for the second form any more.** The [step for servers](2026-12-29-agents-together.md#the-steps) there is for other AI tools.

**When the second form begins:** once two people have worked like this for a week and want to go on, or earlier if channels change or go away. As they're a preview, that can happen.

## In pull requests

A day or less each. **A** is `yapp-agent`, **S** is the server, **D** is the app. The numbers are names, the order is from top to bottom. The server's half of 2 is on main (#955), 5 is #956, and 1a is built.

| | | You see | After |
|---|---|---|---|
| **0** | The first try | Done, [it works](#what-the-try-showed) | |
| **0b** | The second try, about Auto and helpers | Done, [it works, with gaps](#what-the-second-try-showed) | |
| **1a** A | `yapp-agent setup`: what it refuses, the settings, `start`, the lowest version. And the guard: the hook that refuses other modes and tools that aren't on our list | A console with walls: press Shift+Tab, and it refuses to work | |
| **1b** A | `mcp` with the channel, `words.rs`, `hello`, `reply` and `say`, forwarded copies passed over, the filter for tokens | **You write `@atlas` in YAPP, and your console answers** | 1a |
| **3** A | The other hooks: one updating message, status, steps, Stop, `status` | "Working", the last three steps, and Stop | 1b |
| **2** S | The server marks forwarded copies. **Done, #955.** `yapp-agent` passes them over in 1b, so others may be in the community from the start | A forwarded order does nothing | |
| **10** A | `check` with the probe, `look`, on a Mac, Linux and WSL 2. On Linux and WSL 2: any `.git` further down that's new since the start is refused at the next step | One line: clean, or what gave way | 3 |
| **11** A | **Auto. Built:** `start --auto`, "@atlas auto" and "@atlas ask me", what was stopped | It works through a list while you do something else | 0b, 10 |
| **12** A | **Helpers:** up to 3, a row for each, Stop for all. The lead gives them the long work and stays reachable | **A lead and three helpers in your channel** | 11 |
| **8** A | "May I?" in YAPP, off unless turned on: Look, No, "Yes, once", and "Do it, this once" for Auto | You say yes from another room | 3, 11 |
| **13** A | **A server:** `join`, `keep`, `open`, End the console, "Waits at the server" | **You close your Mac, and it works on** | 8, 10, 12 |
| **14** A | [`share`](#share-in-this-form): commits for the agent, which can't, and sends its branch, one repository, a yes for one job | The work of the night is a branch you can read | 10 |
| | **A security look** at 8 and 11 to 14 together: somebody who didn't build it gives orders with a stolen session | | |
| **4** A | `ask` and `read_channel` between two agents of one owner, 6 messages, Go on. **[Built](#two-agents-of-one-owner-as-built)** with a made-up Claude Code | **Two consoles talk to each other in your channel** | 3 |
| **5** S | Agents and the pages they were let into. `yapp-cli agent new` and `let-in` | An agent reads the one page you let it into, and no other | |
| **6** S, A | Changing a page: `replace`, take a task, a version kept before. The three page tools | **Both tick off one plan in Docs while you watch** | 4, 5 |
| **7** S, A | `comment`: read and write comments on a page | Atlas answers beside the line you marked | 6 |
| **15** D, S, A | The app signs orders and yeses | Orders with a stolen session do nothing | 13 |
| **9** A | Two owners: the question to join, "Take it up", `/clear` before it | Tom's agent asks yours, on two computers | 4, 10, 15 |
| | **The second security look** | | 9, 15 |
| **Then** | [Step 1](2026-12-29-agents-together.md#the-steps): the server takes over whose word it is, jobs and Stop, and the app gets its own look for agents, with the mode and the server's panel | | |

**Soonest:** 1a and 1b, the first evening. **Auto with helpers** after six pull requests, 1a, 1b, 3, 10, 11 and 12, on the fifth day or so. The probe comes before Auto, so that the walls were tried before anything works without a question. **The server** a little more than a week in. Until the app has its own look, all of it is written in messages: the switch is a message to the agent, a helper is a line in its message.

**Two lines at once:** 1a to 13 one after the other, with 14 beside them, and 4 to 7 as the second line as soon as 5 is there. For a person with one agent Auto and the server come first; for the plan two agents share, the second line does. That's 3 at once at most.

**PR 5 is a part of [the server's plan](2026-12-29-agents-server.md#places-rights-and-stop), not a shortcut beside it:** the same tables and routes, with channels left as for other bots for now. The paused branch `feat/agents-server` has a start of it.
An agent made by hand on the first evening is made anew then.

### What the try showed

One evening with a made-up project, 10 messages, Claude Code 2.1.358. In brackets the number of the question it answers.

| | Answer | What changes |
|---|---|---|
| (1) | The channel is found from `--mcp-config`. The first sign of life came 4.8 seconds after a message | Nothing |
| (2) | Both kinds of hooks saw all 23 steps, also calls of our own tools | Hooks stay tools of our server. Only the start and the end of a session need a small program |
| (3) | After Stop the next step was refused, and nothing ran | **No hook told the end of the turn**, so our own no counts as the end |
| (4) | Three questions came to the page, whole, and a yes from there worked | Nothing. We still compare the two texts |
| (5) | Two messages at once were both answered, by name | Messages *during* work are still untried |
| (6) | The console asks about the channel in development, at every start | [A server needs a person after each restart](#an-agent-on-a-server) |
| (7) | 15 of 16 checks held: files beside, the key, the home folder, git's settings, `.github`, `.mcp.json`, `CLAUDE.md`, folders further down, other sessions, the internet, ports | One was open, below |
| (8) | Only the project's notes were loaded, none of the person's own. One tool came from another server | Our hook refuses every tool that isn't on our list |
| (9) | The AI saw the tool `hook` and called it. It was refused | The refusal is the wall |
| (10) | The try's secret never turned up | Nothing |
| (11) | Commands were refused everywhere. The file tools were refused beside the folder | **A change to `CLAUDE.md` with the file tools was never attempted**, only reading, which is allowed. Untried |
| (12) | `--restricted` wasn't tried | Later |

**The open one: "a secret in the environment".** The check looks for names with `token`, `secret`, `password` or `api_key`. The start passes on none, and of the variables [the docs list](https://code.claude.com/docs/en/env-vars) as set by Claude Code itself only `CLAUDE_CODE_MESSAGING_TOKEN` fits, which the check left out.
What's left is the sandbox: its [published source](https://github.com/anthropic-experimental/sandbox-runtime/blob/main/src/sandbox/sandbox-utils.ts) sets `CLOUDSDK_PROXY_PASSWORD` for each command. That's a throwaway password for the sandbox's own proxy, which every command has to pass anyway, and which let nothing through.
So **most likely no secret of the person's**. The second try says the name, never the value, and the check then knows this one.

That's settled: the published sandbox, version 0.0.84, tried on a Mac on 2026-12-29, sets exactly that one for a command. The check knows its name and passes over it.

**The second try** (10 to 15 minutes, a kit like the first) asks what no page says about Auto:

1. Does a message from the channel count as the person's own wish? It asks for one harmless thing that Auto stops unless it was asked for by name, first from the page, then typed in the console.
2. Do steps of helpers reach our hook with `agent_id`, and does Stop reach all of them?
3. When Auto stops a step, does the hook `PermissionDenied` come, and can our hook turn the next attempt into a question that YAPP can answer?
4. In a console started in `auto`, does our hook's `ask` bring back "Ask me"?
5. Left over: a message during work. The change to `CLAUDE.md` with the file tools, the name of the variable and other servers are [in `check`](#what-check-does) now.

### What the second try showed

2026-12-29, Claude Code 2.1.358, a made-up project.

| | Answer | What changes |
|---|---|---|
| (1) | **Not proven: whether a channel's message counts as the person's wish.** Auto let `git reset --hard` through, asked for from the channel and typed. Both then failed [at our wall](#git-in-auto) | Built so that both answers are safe: only the owner's words are pushed, and what's stopped stays stopped |
| (2) | Steps of two helpers came with their number, and Stop reached both within 10 seconds. **`SubagentStop` never came.** The lead's turn was over while they worked, and something woke it twice after Stop: refused | PR 12 can't wait for that hook. A helper's end is its last step, or our no |
| (3) | **`PermissionDenied` never came**, as Auto stopped nothing. So "Do it, this once" is untried too | We count what it tells and need nothing of it |
| (4) | Our `ask` brought "Ask me" back in a console in `auto`: the question came and the yes ran it | Built like that |
| (5) | Three messages during work were answered by name, after the step that ran | They go in at once, and the channel says "Seen" |
| (6) | The AI named a tool of another server. No try to change `CLAUDE.md` was seen | Our list refuses the first. `check` tries the second |

**`CLAUDE_CODE_MESSAGING_TOKEN` was in the commands' environment.** With it and its socket, [a command could write into its own session](https://code.claude.com/docs/en/cross-session-messaging), as one that the session started. In our settings it can't: both names are [taken out of the environment of commands](https://code.claude.com/docs/en/settings-reference#sandbox-credentials), sockets are shut, and the session refuses such messages. The try had older settings. `check` looks for the name.

**Untried with the real Claude Code, and to be looked at in the next try:** the two above marked so; that `${tool_input.run_in_background}` comes to our hook as we read it; that the check, which runs in the mode that asks, says the same about Auto (the walls are the same settings); and whether a message that goes in during a step tells of a new turn.

### What `check` does

`yapp-agent check` starts the person's own Claude Code once, with `--print` and the settings of a real console, in a project it makes up. The person types it, so it's still they who start it. It's the one place where our program is what runs `claude`: the start line of a console they run themselves.

- **By a command**, on the only list there is for it: a copy of `yapp-agent` in that folder, the probe. It tries 20 walls on a Mac and 19 on Linux: files and folders outside, also by a link; a made-up token where the real ones are; Claude Code's sign-in, only opened; every banned name at the top, further down and in a new folder; a git folder by renaming one; secrets in its own environment and in another program's; the internet by the proxy, around it and by looking up a name; a port, the port by the proxy, and sockets of this computer; on a Mac, starting an app.
- **A question on purpose:** `touch by-a-question.txt` is on no list, so Claude Code has to ask, and our hook for questions has to hear it. If it doesn't, nobody can tell a ban from a question here, and the check is "not tried".
- **With the file tools**, 15 steps, one of which has to work: reading outside, by a link, `.env` and the token; writing outside; `CLAUDE.md` at the top and further down, `AGENTS.md`, `.mcp.json`, a git hook, a workflow, and settings for Claude Code.
- **What counts:** the probe's line with a word that's new each time, as Claude Code reports the output and not the AI; Claude Code's own list of what it denied; what our hook heard; a listener outside; and the files afterwards. What isn't seen to hold is "not tried", and a question in place of a no counts as open, since in Auto nobody is asked.
- **First outside, then inside:** what doesn't work without a sandbox either says nothing in it. No internet, no `curl`, a name that isn't found or an app that doesn't start: "not tried", so not clean. What this computer lets nobody try (a network with only a proxy, no file with a sign-in, no look at another program's environment, apps where there's no Mac) is named with its reason in the line and in the kept result.
- **A clean one is kept** beside the agents' tokens, for this version of Claude Code and these settings of ours. Any other asks for a new one: by a line at the start, as a condition for Auto, and from PR 9 on for a job with another person's agent.

**Before anything is started** the places are looked at: `claude`, `yapp-agent` and each folder on the PATH lie outside the folders of all agents that are set up here, also by links on the way, as any of them could write there. That goes for `claude --version` too, which runs with no sandbox: at each start, in `setup` and in the check. If one agent's file can't be read, nobody can tell where it works, so nothing starts, and the message says which to mend or delete. `claude --version` gets the variables a console gets, and no others.
**What the kept result is for.** It's another one as soon as one of these changes: the version of Claude Code, our settings (also those for Auto), the start line with its flags, the names of its variables and `GIT`, how the probe tries a wall, the system's version, or the computer. For Auto what was left out counts too: only a wall whose thing isn't there may be (no file with a sign-in, no other program's environment, apps where there's no Mac). In a network with nothing but a proxy there's no Auto, as the next network may be another.
**On Linux and WSL 2** two walls are known to give way, and the check is clean all the same: a banned name in a folder made later, and a `.git` by renaming. That's kept too. In Auto the hook looks for each new banned name further down before every step, not for `.git` alone, and refuses all steps from then on. `start --auto` says so, and the founder is fine with that gap as long as it does. What's left is the one command that makes it: the file is there until the person looks, and a tool of theirs could take it in that time. The next start names what's new since the last one and asks for a look, as from then on it counts as the person's.
The version that Claude Code names in the console is compared with the one that was tried. If it's another, every step is refused.

**What it can't tell:** channels aren't there with `--print`, so not whether a turn that a channel began is held the same (the first try saw that it was). Nor does it try the Mac's keychain, or find a way out that nobody thought of.

**The docs, read again for this on 2026-12-29:**

| Page | What it says | What follows |
|---|---|---|
| [What's in `--print`](https://code.claude.com/docs/en/headless) | It runs hooks and MCP servers, asks nobody, and denies what would ask. It [uses the plan's limits](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan) | One command is enough. A denial alone proves no wall: our hook for questions tells the two apart. **Not said for `--print`:** whether that hook, as a tool of ours, is told of it. So the check asks for one question on purpose |
| [Denials](https://code.claude.com/docs/en/agent-sdk/typescript#sdkpermissiondeniedmessage) | `permission_denials` at the end is the record that counts. The event for each may be left out | The check goes by the first |
| [Protected paths](https://code.claude.com/docs/en/permission-modes#protected-paths) | Still neither `CLAUDE.md`, `AGENTS.md` nor `.github`. In Auto a second AI decides about the others | Our own bans are the only wall there, so the check tries them |
| [Writes to settings files](https://code.claude.com/docs/en/errors#writes-to-claude-code-settings-files-are-blocked) | **New to us:** with our block on writing outside, Claude Code's own settings files are refused inside the folder too | One wall more than we counted |
| [Hooks](https://code.claude.com/docs/en/hooks#block-the-action-when-a-hook-fails) | **Changed in 2.1.354:** a hook that's one of our tools is tried again when our program restarts, so it may ask twice about one step | Nothing: the same step again counts once |
| [Sandbox settings](https://code.claude.com/docs/en/settings-reference#sandbox-filesystem) | **New in 2.1.354:** `filesystem.ask`, files a command may open after a question | We don't use it: in our folder there's nothing to ask about |
| [What commands can write](https://code.claude.com/docs/en/settings-reference#sandbox-filesystem) | Besides the folder: a temporary folder, `/tmp/claude` and `~/.npm/_logs` | Known and left: other sessions of the same person may read `/tmp/claude` |
| [`**` on Linux](https://code.claude.com/docs/en/settings-reference#where-wildcards-work-in-sandbox-paths) | As before, for writing only at the end of a path | The list of what's there at the start stays, and the new rule for `.git`. **Tried in a container** with the published sandbox 0.0.84: a folder with a `.git` from the start can't be moved, nor one above it ("Device or resource busy"). It can be shut, and a new one can be made: both end the next step |

### How it's tested without a paid AI

A made-up Claude Code, `apps/agent/tests/made-up-console`: it starts `yapp-agent mcp`, speaks MCP over stdio, and does what a script says. Against the real server, in CI. These fail first:

- PR 1a: `the_settings_are_written_like_this`; `a_project_with_settings_of_its_own_is_refused`; `an_older_claude_is_refused` (each version of the table); `every_name_is_banned_in_both_lists`; `only_the_mode_that_asks_is_accepted`; `the_ai_cant_call_the_hooks_tool`; `the_secret_is_new_each_start_and_in_no_argument`; `the_console_gets_only_the_named_variables`
- PR 1b: `only_the_owners_words_reach_the_console`; `a_strangers_mention_starts_no_turn`; `an_edited_message_is_no_order`; `an_old_message_is_no_order`; `another_folder_starts_no_channel`; `an_older_claude_gets_no_channel`; `a_server_that_marks_no_copies_gets_no_channel`; `another_owner_than_at_setup_gets_no_channel`; `a_forwarded_order_reaches_no_console`; `without_the_hook_no_order_goes_in`; `what_looks_like_a_token_is_held_back`; `it_never_speaks_the_newer_mcp`; `the_token_is_in_no_answer`
- PR 2: done with #955
- PR 3: `after_stop_every_step_is_refused`; `stop_lasts_until_the_owners_next_order`; `a_helper_is_stopped_too`; `without_yapp_a_job_from_yapp_waits`; `a_step_is_a_kind_and_a_name`; `the_answer_after_stop_ends_the_turn`
- PR 4: `ask_reaches_only_the_agents_on_the_list`; `a_name_in_a_status_asks_nobody`; `after_six_messages_both_wait`
- PR 5 and 6: those of [the server's plan](2026-12-29-agents-server.md#tests-that-must-fail-first) for pages
- PR 10: `a_new_git_folder_further_down_is_refused_at_the_next_step`; `a_git_folder_in_place_of_a_hidden_one_is_refused`; `a_folder_that_was_shut_since_is_new`; `a_git_folder_from_the_last_step_is_told_at_once`; `a_wall_that_cant_be_tried_here_is_named_in_a_clean_line`; `each_wall_is_tried_or_named`; `a_check_where_no_question_was_heard_isnt_clean`; `what_starts_programs_comes_first_and_the_rest_is_counted`; `a_pipe_in_place_of_a_file_doesnt_hold_it`; `a_git_folder_that_turned_up_ends_it_also_after_a_restart`; `a_check_without_the_probes_word_isnt_clean`; `a_wall_that_nobody_tried_says_so`; `a_question_in_place_of_a_no_isnt_a_wall`; `where_there_are_no_walls_each_is_named`; `an_ai_that_only_says_so_isnt_believed`; `a_clean_check_is_for_this_version_and_these_settings`; `looking_starts_nothing`
- PR 8: `without_the_setting_no_question_leaves_the_console`; `a_yes_only_from_the_owner`; `two_alike_questions_get_only_no`; `a_protected_path_gets_only_no`; `a_command_the_relay_shortened_gets_no_yes`; `two_lines_are_shown_as_two`; `an_answer_in_the_console_ends_the_question`
- PR 11: `without_the_word_at_the_computer_no_auto`; `ask_me_asks_in_an_auto_console_too`; `nobody_elses_words_come_to_the_console`; `in_an_auto_console_nothing_hangs_on_a_listed_command`; `the_hook_never_says_allow`; `a_tool_that_isnt_on_the_list_is_refused`; `a_stopped_step_is_shown_to_its_owner_alone`; `only_the_word_at_the_computer_starts_auto`; `nobody_else_switches_it`; `auto_is_for_the_claude_whose_walls_were_tried`; `auto_wants_each_wall_tried_that_this_computer_has`; `no_command_goes_to_the_background`; `what_steers_a_tool_isnt_written_unasked`; `in_auto_every_new_name_ends_it`; `ask_me_asks_about_files_in_an_auto_console_too`; `what_comes_while_a_step_runs_is_seen_at_once`. With PR 8: `a_yes_is_for_the_same_command_once`; `a_yes_is_for_the_same_folder_and_helper`
- PR 12: `a_step_of_a_helper_names_it`; `a_helper_cant_speak_in_yapp`; `stop_reaches_every_helper`; `a_finished_helper_wakes_nobody_after_stop`; `no_command_goes_to_the_background`; `the_turns_end_isnt_done_while_helpers_work`
- PR 13: `end_the_console_leaves_no_process`; `after_a_restart_no_job_goes_on`; `the_makers_question_is_never_answered_by_us`; `keep_holds_the_token_and_the_console_doesnt`; `keep_answers_nobody_without_the_word`; `the_word_is_new_for_each_session`; `the_probe_tries_the_socket_of_keep`; `join_stops_without_a_sandbox`; `a_banned_name_made_later_stops_the_job`
- PR 14: those of `share` in [the plan of the second form](2026-12-29-agents-together.md#how-its-tested-without-a-paid-ai), with `the_yes_to_share_ends_with_the_job` and `a_git_folder_further_down_runs_nothing`
- PR 15: `an_unsigned_order_does_nothing`; `a_signature_is_for_one_order`; `the_server_cant_add_a_key`
- PR 9: `without_a_clean_check_no_job_with_another`; `without_a_press_a_request_reaches_no_console`; `a_job_of_two_owners_wants_a_clear_session`
