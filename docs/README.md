# YAPP's documents

**New here?** [What YAPP is and how to get it](../README.md) → [how to help](../CONTRIBUTING.md)
→ [set up and work on it](development.md).

## Which one is right

Two documents can disagree. This is the one to trust, and the one to change:

| Question | The truth is in |
|---|---|
| What does YAPP do today? | the code on `main` |
| What did a version bring? | its notes in [`whats-new/`](../apps/desktop-gpui/assets/whats-new) |
| What comes next, and why? What was decided? | [roadmap.md](roadmap.md) |
| Who is working on what? | the [issues](https://github.com/EliasHanken/yapp/issues) and the open pull requests |
| How should a feature work? | its plan in [plans/](plans/), until it's built. After that a plan is history |
| Why is it built this way? | the decision records in [adr/](adr/README.md) |
| How do we work together? | [CONTRIBUTING.md](../CONTRIBUTING.md) |

## Working on YAPP

| | |
|---|---|
| [development.md](development.md) | Setting up on macOS, Windows and Linux, and every day after that |
| [architecture.md](architecture.md) | How it's put together, and where to look for what |
| [conventions.md](conventions.md) | How the code is written |
| [running.md](running.md) | Every option of the server, the app and `yapp-cli` |
| [testing-on-screen.md](testing-on-screen.md) | The sandbox, and testing by hand or with Claude |
| [design/](design/README.md) | Colours, sizes, menus, sounds and other rules of the look |
| [pictures/](pictures/README.md) | The pictures in the README, and taking them again |
| [ops/releasing.md](ops/releasing.md) | Making a release |

## Using YAPP

| | |
|---|---|
| [your-own-server.md](your-own-server.md) | Your own server in a few steps, on a rented Ubuntu machine |
| [self-hosting.md](self-hosting.md) | The same by hand: every step, and every setting |
| [guides/first-bot.md](guides/first-bot.md) | Your first bot in 10 minutes |
| [guides/ai-tools.md](guides/ai-tools.md) | Letting your own AI tool read YAPP |
| [guides/your-agent.md](guides/your-agent.md) | Your own Claude Code as an agent, with walls (first part) |

## Background

| | |
|---|---|
| [vision.md](vision.md), [AGENT.md](../AGENT.md) | What YAPP wants to be, and the rules no change may break |
| [history.md](history.md), [reports/](reports/) | What was built, stage by stage |
| [research/](research/) | What we tried before deciding |
| [benchmarks/](benchmarks/README.md) | How fast it is, and how that was measured |
| [security/threat-model.md](security/threat-model.md) | What could go wrong, and what we do about it |
| [security/signed-orders.md](security/signed-orders.md) | How an agent's owner signs orders: the format, the checks and their limits |

## Keeping this up to date

A pull request that changes what people see also changes its line in `whats-new/`. When it
finishes something the roadmap lists under Now, it moves that line too, and `Closes #…` closes
the issue. That's all: nothing else repeats what's built.
