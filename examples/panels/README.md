# Panels

Whole examples of a program behind a panel, to copy and change. Each is a folder with
`panel.toml` (how it's started, and how often) and `panel.py`, in Python on what comes with it.

- **[Thursday](thursday/panel.py)**: who's coming, and how many places are taken. People press a
  button. It needs nothing but the folder.
- **[My server](my-server/panel.py)**: who plays on a game server and how much memory it uses,
  from an address you put at the top. When it can't be reached, it shows what it last knew, and
  since when.
- **[Football](football/panel.py)**: who comes on Saturday, who drives, and who has the shirts.
  People take something and give it back, and each week starts anew.
- **[Printers](printers/panel.py)**: what's on four 3D printers and how long it still takes, with
  bars that move by themselves. The printers are pretend ones, and part of the program.
- **[Code](code/panel.py)**: a change that waits for somebody to look at it. Its files are on
  sheets, with line numbers and words in colours, beside what the failed test printed. The tests
  run again when someone asks, with a bar that moves until they're through.
- **[Night bus](night-bus/panel.py)**: a band's songs. Which mix waits for whose ears, the chords
  over their words in letters of one width, and the plan for Friday.
- **[Greenhouse](greenhouse/panel.py)**: how wet the soil was over the last day, as a chart with
  a line where it's too dry, and a button that waters for five minutes, twice a day at most. The
  greenhouse is a pretend one, and part of the program.
- **[Roof](roof/panel.py)**: the wind of half a day as a chart, a countdown to when the space
  station flies over, and the newest lines of what a radio hears. All made up from the time
  alone, so it keeps no notes but who saw the station.
- **[Shop](shop/panel.py)**: what's left on a small shop's shelf and for how long, and what sold
  today. It only looks: ordering more is a promise to somebody outside. The shop is a pretend one,
  and part of the program.

All but the first two are in the showcase ([testing on screen](../../docs/testing-on-screen.md)).
Football and Printers were each made as anyone makes one: from the text that YAPP gives you for
your AI.

A page's JSON Schema is in
[`panel-page.schema.json`](../../crates/app-content/panel-page.schema.json).

You may use them under the MIT licence or Apache 2.0, whichever you like.
