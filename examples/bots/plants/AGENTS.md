# For an AI that works in this folder

This is a bot for YAPP, a chat app. People write `/plants who needs water?`, and `bot.py` answers.

**Try it first, and after each change.** It needs no YAPP and sends nothing:

```sh
yapp-panel check --say "who needs water?" --say "add basil every 3 days"
```

`yapp-panel` is YAPP's helper. If the computer doesn't know that name, take the whole path from the
line that YAPP gave for this bot, or ask the person for it.

**Change**

- `answer_to` in `bot.py`: what people can write, and what the bot says. `say` is for whoever asked,
  `post` for everybody in the channel.
- `HELP`: always what the bot really understands.

**Leave as it is**

- `bot.toml`: it says how the program is started.
- The last lines of `bot.py`: one line of JSON comes in, one goes out. Print nothing else.
- `write_notes`: it never leaves half a file. In a check (`check` is true) nothing is written down.
- `.yapp`: it belongs to the helper. Don't open, copy or delete it.

**Never**

- Run what people write, or make it a file's name, a path or a web address. Only compare it with words
  you know, and keep it inside the notes. Everybody in the channel can write to this bot.
- Answer the helper's question whether this folder is the person's own. Let them answer.
