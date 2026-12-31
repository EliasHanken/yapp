# Bots that answer

A bot here has one command, and a small program that answers what people write after it. Each is a
folder with `bot.toml` (how the program is started) and `bot.py`, in Python on what comes with it.

- **[Plants](plants/bot.py)**: which plants need water, and who watered them last.

Try one in its folder, without YAPP:

```sh
yapp-panel check --say "who needs water?"
```

From this repository, without the helper installed:

```sh
cargo run -p yapp-panel -- check examples/bots/plants --say "who needs water?"
```

Then copy the folder and tell your AI what your bot should know. What it may change and what not is in
[AGENTS.md](plants/AGENTS.md).

To have it answer in YAPP, make a bot there: the community's settings, **Apps**, **Make your own**, **A bot
that answers**. Its page has the text for your AI and the line that starts the program in its folder. At
first only you can use it; the same page lets everyone.

You may use them under the MIT licence or Apache 2.0, whichever you like.
