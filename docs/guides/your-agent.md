# Your own Claude Code as an agent

`yapp-agent` starts the Claude Code on your computer as an agent of yours, with walls around it.
**It's the first part, and in no release yet:** the console opens and is guarded, and nothing goes
to YAPP or comes from there. The design is
[docs/plans/2026-12-29-agents-console.md](../plans/2026-12-29-agents-console.md), the risks are
rows T142 to T161 of the [threat model](../security/threat-model.md).

You need a Mac, Linux or WSL 2, Claude Code 2.1.341 or newer with your own plan, and an agent on
your server ([how to make one](ai-tools.md#an-agent-of-your-own-first-part)).

## Set it up

1. **Make it a clone of its own**, without submodules. Not the folder you work in.
2. In a terminal:

   ```sh
   yapp-agent setup
   ```

   It asks for the folder, the server, the file with the agent's token, and the commands it may
   run without asking you. It shows what it found, and writes nothing before you type `yes`.
3. It tells you the line that opens the console. Use that line each time: only then are the walls
   there. After that, delete the first file with the token.

It says no to a folder that brings hooks or settings for Claude Code along (`.claude/settings.json`,
`.claude/skills`, `.claude/agents`, `.claude/commands`), that holds your sign-ins, or whose git
folder is somewhere else. The start looks at all of it again.

## What it may do

- Read and write in its folder, and run what's on the list. For the rest it asks you, in the
  console. **Press the plain Yes.** "Yes, and don't ask again" may write a settings file into the
  project, and then the agent refuses every step until you take that file away.
- It never writes in `.git`, `.gitmodules`, `.github`, `.claude`, `.codex`, `.agents`, `.vscode`,
  `.idea`, `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md` or `AGENTS.md`. So **it doesn't commit**: you
  do, after you've read the changes.
- In another mode than the one that asks, in another folder, or when `yapp-agent` doesn't answer,
  every step is refused.

## Read this before you run something in its folder

The walls are around the agent. **Your own terminal has none.**

- **What it made is a stranger's program.** `cargo run`, `npm install` or a test in your terminal
  runs it with all your rights. Ask the agent to run it, or read it first.
- **Git can start programs too.** The agent can't write in `.git`. But it can make a folder that
  only looks like a git folder, with files such as `HEAD` and `config` and folders `objects` and
  `refs`, and a plain `git status` *inside that folder* runs what its `config` says. A prompt that
  shows the branch asks git by itself, as soon as you `cd` there. So look at the list of changed
  files from the top folder first, and tell git once that such folders don't count:

  ```sh
  git config --global safe.bareRepository explicit
  ```

- **On Linux and WSL 2** the ban on names further down covers what was there at the start. A `.git`
  that a command makes later in a new folder isn't covered, and the next start refuses only one
  that leads somewhere else.

## Where there's no wall

- **Another program of yours** can read and replace everything here: the token, the settings, the
  script, and `yapp-agent` itself. The files are closed to other users of the computer, not to
  programs that run as you. Against that only a user account of its own helps, or a computer.
- **A `.env` or a key in the project** can be read by the agent. `yapp-agent` doesn't look for them.
- **Starting `claude` yourself** in that folder gives you an ordinary Claude Code, with no walls.
