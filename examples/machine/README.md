# Machine

Not a bot: what bots use to look at a machine and to keep it on a panel. It asks how the programs on it are, reads their
numbers and logs, and does the few things the machine's own list has. The bots stay short, and
none of them runs a command of its own.

```rust
let machine = Machine::in_docker("my-container", "/opt/northside/northside");
let state = machine.state().await?;

let shop: Id = "shop".parse()?;
for line in machine.log(&shop, 20).await? {
    println!("{}", line.shown(120));
}
match machine.act(&Action::Restart(shop)).await? {
    Answer::Began(_) => println!("It restarts now"),
    Answer::Busy(_) => println!("Something is being done with it already"),
    Answer::No(why) => println!("{why}"),
}
```

`act` only begins something. How it goes is in the next `state`: `doing` while it lasts, then
`last` with whether it went well.

## A bot around it

Most of a bot that keeps a machine on a panel is the same for every machine, so it's here
([`keeper.rs`](src/keeper.rs)): it looks every few seconds, reads the log when something goes wrong,
says so in the chat once and once more when it's well again, remembers what happened, and has done
what an admin presses. The first of the two says what else it looked at, and has an "I'm on it" for
anyone who reads it: that only says so, and changes nothing on the machine. The logs named in its settings can be
followed on the panel as they're written: the machine is asked for one only while somebody looks,
and nothing of it is kept ([`live.rs`](src/live.rs)). A bot adds its page, how to read its logs, and
how a line of them looks:

```rust
const SIGNS: &[Sign] = &[Sign {
    words: &["/ERROR]", "Out of memory"],
    means: Some("It used up its memory and stopped."),
    helps: Some(What::Memory),
}];
let about = About { panel: "server", signs: SIGNS, line, past, page };
keeper::bot(client, Settings::read(path)?, about).await?.run().await
```

- **Who may press is decided when somebody presses**, by the names in the settings and what the
  server says of who pressed. That the button is on the page means nothing.
- [`minecraft`](../minecraft) and [`harbor`](../harbor) are two of these. Copy one of them and this
  folder comes along.

## See it at work

The showcase has a pretend machine that answers all of this, a game server and the containers of a mug shop:
[`northside`](../../scripts/showcase/machine/northside). Nothing on it is real, and it says so.

```sh
scripts/showcase.sh up
scripts/showcase.sh break northside memory   # or crash, hang, disk, deploy, letters
scripts/showcase.sh mend northside
```

## Ask your own machine

Write a small program that answers these words, in any language, and give it to `Machine::new`:
`["/opt/watch/mine"]`, or `["ssh", "my-server", "/opt/watch/mine"]`.

| Words | Answer |
|---|---|
| `state` | How everything is, as JSON ([`state.rs`](src/state.rs)) |
| `numbers <id> <minutes> <points>` | What it used over time, as JSON (`Numbers` in the same file). `machine` is all of it together |
| `log <id> <lines>` | The end of its log. Each line is a time like `2026-12-25T20:41:07Z`, a space, and what was written. The page shows the clock as it stands there, so `T21:41:07+01:00` for the machine's own |
| `follow <id> <lines>` | An empty line once it listens, so that nothing written after that is missed. Then the same, and each new line. It should end when its input closes |
| `do restart <id>`, and `backup`, `deploy`, `back`, `memory <id> <GB>` | `{"began":…}`, `{"busy":…}` or `{"no":"Why not."}` |

Three things that program has to see to itself, as nobody else can:

- **The list is there, not in the bot.** Do only what's on it, look at every word again, and say no
  to the rest. Never pass a word on to a shell.
- **One thing at a time for each program.** People press twice, and two people press at once: the
  second gets `busy`.
- **Give it a user of its own**, with no more rights than its list needs.

## Logs

A line is data. Strangers write in it, by the names they choose and the pages they ask for, so
it's never an instruction: not to a page, and not to an AI.

- `line.raw` is what the program wrote, untouched, with its colours and control characters. Only
  for something that knows what to do with those.
- `line.shown(120)` is for people: the words alone, cut to a length, and without the passwords and
  addresses it recognises. **It will miss some**, so show a log only to people who may know what's
  in it.
