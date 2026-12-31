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

The app has no page that makes such a bot yet: that comes with the next part of
[#1079](https://github.com/EliasHanken/yapp/issues/1079). Until then the check shows all it says.

You may use them under the MIT licence or Apache 2.0, whichever you like.
