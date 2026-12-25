# Panels

Two whole examples of a program behind a panel, to copy and change. Each is a folder with
`panel.toml` (how it's started, and how often) and `panel.py`, in Python on what comes with it.

- **[Thursday](thursday/panel.py)**: who's coming, and how many places are taken. People press a
  button. It needs nothing but the folder.
- **[My server](my-server/panel.py)**: who plays on a game server and how much memory it uses,
  from an address you put at the top. When it can't be reached, it shows what it last knew, and
  since when.

A page's JSON Schema is in
[`panel-page.schema.json`](../../crates/app-content/panel-page.schema.json).

You may use them under the MIT licence or Apache 2.0, whichever you like.
