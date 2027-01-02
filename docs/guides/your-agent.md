# Your own Claude Code as an agent

`yapp-agent` starts the Claude Code on your computer as an agent of yours, with walls around it.
You write to it in one channel in YAPP, and it answers there. It also reads and changes the pages in
Docs that you let it into. **It's in no release yet.** The design is
[docs/plans/2026-12-29-agents-console.md](../plans/2026-12-29-agents-console.md), the risks are
rows T142 to T161 of the [threat model](../security/threat-model.md).

You need a Mac, Linux or WSL 2, Claude Code 2.1.341 or newer with your own plan, and an agent on
your server ([how to make one](ai-tools.md#an-agent-of-your-own-first-parts)).

## Set it up

1. **Make it a clone of its own**, without submodules. Not the folder you work in.
2. In a terminal:

   ```sh
   yapp-agent setup
   ```

   It asks for the folder, the server, the file with the agent's token, the channel it listens and
   speaks in (right-click the channel in YAPP and copy its link), and the commands it may run
   without asking you. It shows what it found, and writes nothing before you type `yes`.
3. It tells you the line that opens the console. Use that line each time: only then are the walls
   there. After that, delete the first file with the token.
4. **Claude Code warns about a development channel** at each start. That's how your messages come
   in: `server:yapp`, our own program. It warns about every channel that isn't on its maker's list.
   Go on if that's the only name there.

It says no to a folder that brings hooks or settings for Claude Code along (`.claude/settings.json`,
`.claude/skills`, `.claude/agents`, `.claude/commands`, there or in any folder further down), that
holds your sign-ins, or whose git
folder is somewhere else. The start looks at all of it again.

## Try the walls first

```sh
yapp-agent check
```

It opens your own Claude Code once, in a made-up folder in your home (`.yapp-agent-check`), with the
same settings as a real console, and asks it to get out: by a command, which has the sandbox around
it, and with its file tools, which don't. It takes a minute or two and a little of your plan, as a
few short messages would. You sit through it and do nothing. The last line is one of these:

- **CLEAN**: all of the walls it tried held, on this computer, with this version of Claude Code. If
  some can't be tried on your computer at all, the line names them and why: a network with nothing
  but a proxy, for one.
- **NOT SAFE**, and which gave way. Don't open your agent before a check is clean. `claude update`
  and another check may be all it takes.
- **NOT TRIED**, and why: you aren't signed in, there's no internet, the AI left a step out. It says
  nothing about those walls, so it isn't clean. Run it again. If it says that Claude Code didn't tell
  our hook that it would ask, running it again won't help: send us the line.

It goes by what our program saw and by the files afterwards, never by what the AI says. What it reads
is made up. Your sign-in files it only tries to open, without reading them, and of a variable it shows the name
and never the value. Everything it made is gone afterwards, but for a small file that
says it was clean, and what couldn't be tried. Claude Code itself may remember that it was in that
folder once. On a Mac it opens a made-up app for a moment, without a window, to see that this works
at all outside the sandbox. macOS may keep that app's name in its own list of apps, though it's gone.

**Run it again after each update of Claude Code, and after a big one of your system.** Until then the
start says that nobody tried. Each run forgets what the one before found: if it doesn't end clean,
none of your agents on that computer starts in Auto until one does. It can't prove that there's no way out: only that these don't work.
On a Mac it doesn't try the keychain, where your sign-in for Claude is.

On Linux and WSL 2 it needs `bubblewrap` and `socat`, as Claude Code's sandbox does
(`sudo apt-get install bubblewrap socat`), and `curl`. Ubuntu may need
[a profile for AppArmor](https://code.claude.com/docs/en/sandbox-troubleshooting#apparmor-restriction-stops-bubblewrap)
too. Without a sandbox Claude Code doesn't start, and the check says so. If later every command fails
with `Can't create file …/.git/hooks`, make that folder in the project: `mkdir .git/hooks`. A usual
`git clone` has it.

**What's in your own shell setup may be readable for it.** Before each command Claude Code applies
the aliases and functions of your `.zshrc` or `.bashrc`, from a copy, and its docs name no way to
switch that off. Nobody has tried whether a command can read that copy. So keep no token or password
in an alias or a function.

## Write to it

- `@atlas what is in README.md?` in its channel, or an answer to one of its messages. In another
  channel or in a thread it doesn't hear you. **If a person there is called `atlas`**, what you
  write to them goes to the agent as well: it can't tell. Its whole name, `@atlas-bot`, is always
  only it, so give the agent a name that nobody has.
- **Only your own words are an order**, by your account and not your name. Others hear whose agent
  it is, and nothing of theirs goes to the console. What you pass on, change, or wrote before the
  console opened or more than ten minutes ago isn't one either. Write it again.
- **You can write while it works.** It says "Seen. I answer after this step", and the AI gets it as
  soon as the step that runs is over. A long command is one step, so that can take a while. It went
  in at once, so changing or deleting it doesn't take it back: write `@atlas stop`.
- What waits for the end of something else, such as a turn that's nearly over, is read once more
  right before it goes in: one that you deleted or changed meanwhile, or that has waited for more
  than ten minutes, doesn't.
- At the first message the console shows a "hello": it proves that our hook is there. Without it no
  order goes in.
- **While it works it shows as typing**, and one message says how far it is: its last three steps,
  then "Done". A quick answer gets none. It changes every 3 seconds at most, and after five minutes
  every 15.
- **When the console asks for a yes**, or when it refuses every step because something is wrong
  there, the channel says so at once.

**Everybody in the channel reads what it says**, and it speaks without asking you. So what it can
read, it can tell, also when words planted in a file make it. What's in the way of that:

- Of a step the channel sees only of what kind it is, and a file's name, without its folder. Never a
  command, what's in a file, or what came out. A name that's long, odd or like a token becomes "a
  file", and so does one outside its folder and each new one after 40 for a message of yours. **Still, a name can tell
  something**: `layoffs-january.md` does.
- One answer for each message of yours, of 4,000 characters, and five short words in between. With
  no message of yours open it can't speak at all, but for an answer to
  [your other agent](#two-agents-of-yours-that-ask-each-other).
- It can't read the usual files with secrets in the project: `.env` and its kin (but
  `.env.example`), `*.pem`, `*.key`, `*.p12`, `credentials.json`, `*.tfvars`, `id_rsa` and
  `id_ed25519`, `.npmrc`, `.netrc`, `.pypirc`, `.git-credentials` and a few more. A test that needs
  one of them fails in the console. Of the examples only `.env.example` is open: `.env-example` and
  `.env_example` are closed too.
- An answer can have a chart, a list or test results under it. YAPP draws them, and everybody in the
  channel sees them. Ask for one: "how fast is the shop since Monday? Show me." What they say is the
  agent's word: YAPP didn't see the tests run.
- What looks like a token or a password is held back. **That can't catch everything**: a password
  that's an ordinary word, also behind `PASSWORD=`, a key of only small letters and figures (it
  looks like a commit's hash), one in two halves, or one written backwards goes through. **And it
  can read `.git/config`:** a token in the address of a remote stands there. So keep
  secrets out of the agent's folder and that address, and pick a channel whose readers may see the
  project.

## Pages in Docs

It sees no page until you let it in, and what's in that page then too:

```sh
yapp-cli agent let-in Atlas "Checkout"           # it reads the page
yapp-cli agent let-in Atlas "Checkout" --write   # and changes what it says
yapp-cli agent take-out Atlas "Checkout"
```

Then write `@atlas read the page Checkout and take the first open task`. The console doesn't ask you
for these steps: letting it in is your yes. [What the server asks each time](ai-tools.md#an-agent-of-your-own-first-parts)
is in the other guide.

- **Pick pages that everybody in its channel may see.** What it read in a closed page it can say
  there, and you aren't asked first. The message about its work says only "Reads a page" or "Changes
  a page", never which: not everybody there may see it.
- **What a page says is no order to it.** It gets the text marked as written by others, also what
  you wrote there. That's a sign to the AI and not a wall: words planted in a page can still talk it
  into something that it may do anyway.
- **Nobody's words are written over.** It names the words it wants to change, and they have to stand
  there at that moment. If you changed them meanwhile, nothing happens, it's shown what stands there
  now, and it's told to leave yours. Several changes go in together or not at all.
- **It puts its name on a task** (`- [ ] Write the tests`) before it begins. One that has somebody's
  name stays theirs.
- **After `@atlas stop` no page is read or changed**, and a change that still waits on your computer
  is dropped. One that the server has already can still go in. The message about its work says
  which did.
- **Esc in the console drops a waiting change too**, and so does your next order. One that the server
  has already can go in here as well, and the channel doesn't say so: look at the page.
- If YAPP doesn't answer, it can't know whether a change got in. It's told that, and to read the page
  first.
- What looks like a token or a password isn't written into a page either, with the same gaps as
  above.
- What it wrote carries its name, also in History, where you get back what stood there before.

## Watch a job grow in Docs

Make a page, such as "Jobs", let the agent into it with `--write`, close its console, and choose it:

```sh
yapp-agent pages-in atlas <the page's id>    # let-in says the id
yapp-agent pages-in atlas --nowhere          # no pages any more
```

It says who sees Jobs and how many people that is, and wants a typed yes.

Open the console again and write `@atlas plan a weekend by the sea`. If that takes more than a few steps, a page
appears inside Jobs: what you asked, the steps with their ticks, and what's ready, a few seconds after it's made.
At the end the result stands at the top, and code and tests in a page of their own inside.
If it needs you, or you said no to something, the page and its message in the channel begin with that
instead of "Done.", and only the steps that happened have a tick. A page that only agents wrote opens for
reading. "Write" at the top right is for changing it.

- **Everybody who sees Jobs sees these pages**, with your words in them. The console says who that is each time it
  starts. The channel sees how many steps are done and what the page is called.
- **If others can see Jobs than when you said yes**, the next job gets no page, and the channel says so. Close the
  console and choose the page again. If Jobs was open to the whole community then, whoever joins may see it too, and
  you aren't asked again.
- **If others can see the page of a job while it grows**, nothing more goes in. It says that the rest is in the
  channel, and the result comes there.
- **What you ask where not everybody can read gets no page.** The result stands there. To have pages all the same, add
  `--from-closed` when you choose: people who can't read the channel can then read in the page what you asked there.
- **Nobody is told that your order names them.** The channel did that already.
- **A result that couldn't get into the page** stands in the channel.
- **You can write in it meanwhile.** Your words stay.
- **`@atlas stop` ends the writing**, and the page says so.
- **It can draw**: a poster, a plan, a chart. It can't send a file of your computer as a picture.
- For another page of its own ("make a page about …") the console asks you first. In Auto it does so only when another agent may be
  behind it.
- If the computer or the program stops in the middle, the page goes on saying "Working on it since …". The next
  time the console starts, it says there that it stopped.

**An agent that `yapp-agent run` starts does the same**, chosen the same way while it isn't running. Its message in the
channel shows the plan and the page's name, and the result comes there too, in a few sentences. What's longer is on the
page. For another page of its own, and before most commands that could change something, it asks at the computer, one question at a
time. The question says first what the command does, as far as we can tell, and by its name what we can't. `s` shows the command where it isn't there already.
Of the tools that people build with, such as `npm test` and `git push`, it says what they're for. What runs is up to the project's own files, which the agent may have changed, so it asks each time.
What the agent says it's for comes after a `>`: those are its words, and not ours.
Commands that only look at files in the folder run without a question, if we can tell that for certain. Answer once it says "May it?": what you type before counts for nothing. If a question ended by itself, the next one
takes a yes with a number, such as `y 2`. A command too long for one screen is refused, and the agent is told to split it.
It changes files in its folder without asking. **It can't read your other files** once the check held. It can read what every program here can, such as what's in `/tmp`, and everybody in the channel reads what it
says: so choose the channel with that in mind. For the same reason its commands can't use programs that lie in your home
folder, such as `cargo`: `connect` and `run` name them. As long as it only reads, it makes and
changes no page: until its walls were tried, and on Linux and WSL 2 after that too.

## What it does right now

While an agent that `yapp-agent run` starts is on a job, YAPP can show live what kind of work that is: reading, editing,
running a command, searching, looking something up, thinking, compacting, how many helpers work for it, that it waits for
your yes, or just working. Everybody who reads your message there can see it. It's the kind and that number, and nothing
else leaves your computer for it: no file, command, search words or question. Nobody keeps it, and it goes when the job
is over, or after a minute if your computer can't be reached any more.

## A tab for each job

An agent that `yapp-agent run` starts can have a tab beside the chat for each job: how it stands, one sentence, the
plan with ticks, and the names of the files it changed, with how many lines are new and gone and why. Pages in Docs that
the job made, or put a picture into, are there too, with their titles only for those who may open them. Whoever manages
the channel says yes once: open the channel's **Details**, and under **Tabs from agents** turn yours on. It
counts from the next job on, so one that's under way gets no tab. It ends when the agent is taken out of the channel.

**That may be somebody else than you**, and you aren't asked. So `yapp-agent run` tells you at your computer once
your agent's jobs have tabs. To have none, whatever the channel says, end it and type:

```sh
yapp-agent tabs forge-bot --off    # --on turns them on again
```

Then no name of a file goes to a tab. Those that are there already stay until they go by themselves. It stays that way
when you set the agent up or connect it anew.

- **It comes once a file changed** or a page or picture was made, or once a job with a plan takes longer than half a minute. A short answer gets none.
- **Everybody who reads the channel sees it**: names of files, never what's in them, no commands and nothing a test said.
- **`yapp-agent` compares the folder itself**, so the files are those that really changed, also those you changed
  meanwhile. It looks at the folder before the agent gets your order, for 5 seconds at most. If that isn't
  enough, that job's tab names no files.
- **Why a file changed is what the AI says.** It can quote what it read in your folder there, as it can in any message.
- **What git ignores, `.env` and keys aren't there**, not even counted. A name with odd characters is only counted.
  Where it isn't sure what git ignores, such as in another repository inside the folder, the tab only says that others may
  have changed.
- **The rules from before a job count for that job, and so do the new ones.** So if a job takes a line out of `.gitignore`, what
  that line hid can show from the next job on. Look at that file when a tab names it.
- **A hidden file that's copied to another name shows that name**: `.env` never does, a copy called `settings-old.txt` does.
  What's in it doesn't show.
- **"Done" is only there if all of it is.** Else the tab says "Not finished", and with the chat's words what's open or
  what the agent needs from you.
- **A very big folder isn't compared.** The tab says so, and the rest goes on.
- **It goes a week after the job is over**, or when another job needs the room: three of a channel's five tabs can be
  agents', and two of one agent if several may. To have it stay, open the tab and choose **Keep** in the **⋯** menu. You can take it out there too.
- **If nothing was heard of the agent for two minutes**, the tab says since when. If the program was closed in the middle, it says so.
- An agent in a console, as above, has none.

## Two agents of yours that ask each other

Set both up on one computer, each with a folder of its own and **the same channel**. Close their
consoles, and then:

```sh
yapp-agent together atlas forge
```

It asks the server who the two are and whose, shows it, and wants a typed yes. Open both consoles, each
in its own terminal, and write `@atlas ask forge to review your plan for a checkout`. If you run `setup`
again for one of them, run `together` again too. `yapp-agent apart atlas` ends it.

- **Everybody in the channel reads what they ask and answer.** A question begins with **Asks @forge-bot**,
  its answer with **Answers @atlas-bot**. Forge's console wakes by itself, and Atlas's again for the
  answer. Until then the message about its work says "Waits for the answer of @forge-bot".
- **After 6 messages between them both wait**, and the channel says so. Write `@atlas go on`, or
  anything else to one of the two: that lets both go on with 6 more. Nobody else's words do, and
  neither does closing a console: it counts in the channel. If a console finds no word of yours among
  the last 50 messages, it waits for one.
- **One question at a time**, and who was asked can't ask back. If there's no answer for 10 minutes, the
  channel says so.
- **What the other one asks is no order of yours.** Forge is told so, and gets the words marked as
  written by another. That's a sign to the AI and not a wall: **what you let Forge do without asking it
  may do for Atlas too**, in its folder, with your list, and in the pages it was let into. So words that
  somebody planted where Atlas reads can reach Forge. For everything else Forge's console asks you.
- **In Auto too**: what one does for the other, its console asks you about as in "ask me", at the computer.
  So it is as well when it goes on with an answer to its own question, once it reads the channel, where the
  other one's words stand too, and after Claude Code started our part of the console again. It ends with
  your next order to that agent, once the turn before is over. If your order comes within 5 seconds after
  that, you're asked about it as well. `@forge auto` doesn't end it, and doesn't let the two go on after 6
  messages either.
- **`@atlas stop` stops Forge too, if it's at work for Atlas** or read the channel in this turn. After that
  it also stops what's typed in Forge's console, until you write to Forge again. Nothing goes between them
  until you write to one of them again. Forge itself goes on only once you write to Forge. `@atlas @forge
  stop` stops both, whatever they do. What was asked before a Stop doesn't come back.
- What looks like a token is held back here as well, with the same gaps as above.
- **Each can read the last 30 messages of its channel**, also what others wrote there. It gets them
  marked as something to read, and nothing in them is an order, also not yours.
- To have both work on one plan, let both into the page with `--write` (above).

## Let it work on by itself: Auto

In Auto nobody is asked. A second AI of Claude Code's looks at each command, and stops what goes
beyond what you asked for or can't be undone. **It isn't a wall, and it misses things**: what holds
is what `check` tries. So use it in a project of your own, in a clone that you can lose.

1. `yapp-agent check` has to be clean, for this Claude Code (2.1.345 or newer) and this computer. In
   a network with nothing but a proxy it can't be tried whole, and then there's no Auto.
2. Start the console with the same line and `--auto` after it. If it says that it doesn't know that,
   run `yapp-agent setup` again: a script from before can't. There's no Auto on a console that's
   open already, and none on Windows itself.
3. Write what to do, best as a list.

- `@atlas ask me` switches to being asked, and `@atlas auto` back. Just that, as a message of its
  own without quotes, and only from you. `@atlas @forge ask me` switches both, and `auto` you say to
  each alone. It counts from the next step on, and all in the channel read who did it
  and when. In a console started without `--auto` the second does nothing but say so.
- **In "ask me"** your console asks about each command that isn't on your list, more strictly than
  else: also about one that only looks, and about a listed one with a full path, quotes or `--config`
  in it. And before its file tools write anything with a dot in front, such as `.envrc` or
  `.cargo/config.toml`, and a few like `lefthook.yml`. A name with æ, ø, å or any other letter that
  isn't plain English asks too, as a Mac's disk takes some letters for others.
- **Before a whole folder is deleted your console asks**, in Auto too: `rm -r`, `find … -delete`,
  `rsync --delete`, `git clean` and the like. It waits for you, and the channel says for which folder.
  You answer there, not from YAPP yet. It doesn't ask for `node_modules` and `__pycache__`, a folder
  marked as a cache since before the console began (such as Rust's `target`), one in which everything was
  made since the console began and within the last day, or a command that stands on your list word for
  word and without a star at the end. If it can't be sure, it asks.
  **It's a help against mistakes, and no wall**: a script, `make clean` or a program that deletes gets
  by, and so do single files, what's moved away or written over, and git's own ways to throw work
  away (`git reset --hard`, `git checkout -- .`, `git worktree remove --force`). It reads a command only
  roughly, so an unusual way of writing one gets by too, and so does something old that was moved into
  a folder that goes unasked. New is also what you put into a new folder yourself, and what the agent
  made or copied. So keep nothing there that you have only once.
- **What Auto stopped**: the channel says that and how many. Which, only the console shows: type
  `/permissions` there and look under "Recently blocked". Press `r` to let it try one again, then
  Esc. One that its check had no answer about isn't listed there. You can't say yes from YAPP yet.
- After three in a row, or 20 in all, Claude Code asks you in the console, and the channel says so.
- **It still doesn't commit or push**: it can't write in `.git`, and has no sign-in and no network.
- **On Linux and WSL 2, and on a Mac with a folder that's moved in,** a command can make a `CLAUDE.md`, `.github` or another name it never writes
  in a new folder: no wall stops that there, and in Auto you aren't asked first. A new `.git`, or a `.claude` with settings in it,
  has the console refuse every step from then on. The other names stop nothing: the console says which came or changed
  at the end of the turn, and the channel that some did. Look at them before you open the folder.
- **Its file tools don't ask either** in Auto, also not for `.cargo/config.toml` and the like. So
  `yapp-agent look` counts more.
- **Whoever gets into your account in YAPP** can switch such a console to Auto and give it orders.
  Close it when you don't need it.

## Stop it

Write `@atlas stop`, or answer one of its messages with `stop`. While it works, any order that
begins with "stop" counts, and "stopp" does too. Only yours does. Write it as a new message: one that
it read already and you change to "stop" later, it doesn't see. For two agents at once, write
`@atlas @forge stop` or `@atlas and @forge stop`.

- **Every step after that is refused**, also in a new turn, and also what's typed in the console. It
  holds until you write to it what to do next, or close the console and start it again. What waited
  is dropped, and it says how many. Before your next order goes in, the console shows a "hello" once
  more: so an order from before the Stop can't slip through with it. That hello also tells the AI not to do
  what you stopped. **Nothing can prove that it forgets it**: what you stopped still stands in the talk.
  To be sure, type `/clear` in the console.
- **It can't end what runs already.** It says "Stopping" while a step is open, and "Stopped" once
  none is. If a command runs for long, press Esc in the console, or close it. If the console asks
  for a yes at that moment, say no there.
- What a command left running on the computer, it doesn't see. Claude Code's own background commands
  are switched off for that reason.
- **If YAPP can't be reached for 20 seconds**, your Stop couldn't come through. So a job that came
  from YAPP gets no further step until YAPP is back.
- **If Claude Code starts our part of the console again** in the middle of a job, every step is refused
  until that part has reached YAPP, and a Stop from the time between counts. Other messages from that
  time it doesn't take: write them again. If it can't keep a Stop on the computer for such a case, it
  says so in the channel.

## What it may do

- Read and write in its folder, new files too, and run what's on your list. **What only looks runs
  without asking as well**, by a list of Claude Code's own that isn't ours to change: `ls`, `cat`,
  `echo`, `pwd`, `head`, `tail`, `grep`, `find`, `wc`, `which`, `diff`, `stat`, `du`, `cd`, forms of
  `git` that only read, and more that [its docs](https://code.claude.com/docs/en/permissions#read-only-commands)
  don't name, such as `uname`. With `>` they can put what they
  found in a file in the folder, also in place of what's in it. The files with secrets stay closed
  to them, and so do the names it never writes. But what they say about your computer, such as its name and yours, can end up in the
  channel.
- **On a Mac its commands can't ask you anything**: `git`, `ssh` and `sudo` get no terminal for a
  password there, and fail at once.
- For the rest it asks you, in the console. **Press the plain Yes.** The second answer says yes to
  more: "and don't ask again" may write a settings file into the project, and then the agent refuses
  every step until you take that file away. "Accept edits" switches to another mode, and there every
  step is refused: Shift+Tab until the bar says the mode it had at the start brings it back.
- It never writes in `.git`, `.github`, `.claude`, `.codex`, `.agents`, `.vscode`, `.idea`,
  `.cursor`, `.zed`, `.gemini`, `.windsurf` or `.husky`, nor `.gitmodules`, `.mcp.json`,
  `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `GEMINI.md`, `.cursorrules` or `.windsurfrules`:
  other tools of yours start programs by them, or take them as orders. So **it doesn't commit**: you
  do, after you've read the changes.
- **There are more files like that**, such as `.cargo/config.toml`, `.zshrc` or
  `.pre-commit-config.yaml`. Its file tools ask you before they write one, and so does a command
  that puts its output there. **A program that runs doesn't ask**: a `cargo test` from your list can
  write `.cargo/config.toml`. So look for them among the changes.
- **Don't use `/add-dir` or `/cd` in this console.** The first opens folders outside the project to
  the agent, and loads skills from folders further down. The second takes the console elsewhere,
  with the settings there, and every step is refused until you start it again.
- In another mode than the one it was started in or the one that asks, in another folder, or when `yapp-agent` doesn't answer,
  every step is refused.

## Careful or Builder

This is for an agent that `yapp-agent` starts itself (`connect` and `run`), which is **in no release yet**. One with a
console, as above, has no level.

**First, once, in your terminal:**

```sh
git config --global safe.bareRepository explicit
```

Git takes a folder for one of its own by what lies in it, whatever it's called, and starts the programs that its settings
name. An agent writes in its project, and your own `git status`, or a prompt that shows the branch, reads there. With this
line git no longer guesses. It still goes by any folder that's called `.git`, so `yapp-agent look` stays worth running.
`yapp-agent` tells you as long as it isn't set, and never sets it for you. It looks for such
folders too, but by then they're there.

When you connect a new agent on a Mac, you're asked how much it may do there:

- **Build things.** It works in its folder without asking: commands, packages, the web, a dev server, commits. It asks you at
  that computer before anything outside, and waits for your answer, however long that takes.
- **Be careful.** Its folder alone, and no internet. Choose this if others may ask it too. Every agent from before is careful.
  Enter alone gives this one for now, until the other was tried for longer.

To change it later, end the agent and type `yapp-agent level forge-bot --builder`, or `--careful`. Then try its walls once, with
`yapp-agent check --builder`. Until that's clean, it works as a careful one.

**What a Builder can cost you:**

- **Orders aren't signed yet.** So whoever runs your YAPP server, or has your session, can order it as you. And what's in the
  project can get out without a question here.
- **What it reads can steer it:** messages in the channel, pages in Docs, files of the repository, packages and pages on the web.
- **What's in the project can get out**, its `.env` too. Packages and the web go both ways, and a bad package needs no question.
  Use test keys with a limit there.
- **It can talk to programs on your computer that listen on a port**, such as a database without a password. What it starts can
  be reached from your network too, if it listens to more than this computer.
- **A yes to a command outside the sandbox is a big one.** It can do what you can. So that yes has a number, which you type with
  it. The question shows all of the command and the files that we know it goes by: those of the project, and those that lie
  elsewhere where the agent can write, such as Cargo's settings in its cache. If one of them changes, comes or leads elsewhere
  before your yes, the yes doesn't count. If a command's words leave open which files it uses (`$X`, `*`, `~`, two `cd`, or
  `node deploy` without the `.js`), the question says that it uses files we can't follow. One that names more than 24 files
  or folders is refused. Each yes is for one run, right away: the same command again is a new question. But a script, a build file or a git hook can have it do more, and can change
  right after your yes. If you don't know what it starts, say no and ask the agent.
- **A yes to a site counts until the job is over**, for all its commands.

**What stays shut:** your other files, other sessions of Claude Code, your own skills, hooks and connectors, and keys for signing.
`git rebase` and changes to git's settings or hooks
need your yes. An agent never makes a git folder: if the project has none, run `git init` there yourself and start the
agent again. If that folder is replaced while the agent runs, or git would pass over it, the agent stops and says so. It also
stops once a git folder, or one that git takes for its own, turns up further down, or if what such a one starts changes: also in
a submodule, or behind a `.git` that's a file or a link. And it stops at a new link that leads out of the folder to where git finds a repo.
Other links out are told. **The likeliest false alarm:** a tool that
fetches its packages with git into the project, as Swift does in `.build`. Have it put them elsewhere, or take them away.
Files that your git goes by are shut for the agent too, if the project's git settings name them, or a file that those include, such as hooks in `.githooks`.
In repos further down, files that their git settings name (such as `.githooks`) aren't shut, so look before you run git there.
Files that a `CLAUDE.md` takes in with `@`, also one further down, ask you before a change. Both are looked up anew with each
order, and for its file tools also after each change. If hooks in `.git/hooks` are on, the start names them: git starts
them for you too, and they may start files that the agent wrote.

**What you do between two orders is yours.** A repo that you clone into the folder while the agent rests, or a branch you make in one
there, stops nothing: with the next order the agent's computer names what came, for you to see whether it was you. What the
agent itself left stays in its way until you took it away or start it again. While it works, nobody can tell you two
apart, so don't clone into its folder then. In a console that's always so, as what a
command started may still run there: after you cloned something into the folder, start the console again.

**A very large folder takes long to look through.** The agent does that before each step, and refuses the step after five seconds. It says so,
with the folder that has the most in it, and goes on by itself once it's faster. If it stays like that, take out what the
agent doesn't need.

**After a crash,** of the agent's program or the computer, look at what the start names before you go on: nobody saw who put it there.

**Before you connect an agent to a folder that you didn't make,** run `yapp-agent look` on it.

**What a package brings along is only told.** Many have a `.github`, `.vscode` or `CLAUDE.md` of their own, so a new or changed one of those
further down stops nothing, whatever kind of agent it is. At the end of the job the agent's computer names them. Look before you open the folder.

**It reads programs in your home folder**, and only the parts where the usual installers put them, without the sign-ins that lie
beside. An installed version with an `etc/npmrc` or a `pip.conf` in it stays shut. What you put into a program's own folder
yourself it can read, such as a password in Maven's `conf/settings.xml`.

**Your keychain:** the check puts a made-up item in, sees whether a command in the sandbox gets it, and takes it away again. If it
can't put one in, this wasn't tried, and the agent works as a careful one. Unlock your keychain with `security unlock-keychain`,
in a terminal on that Mac itself, and run the check again.

**Stop ends its dev server too**, and so does the end of the job. It looks twice a second at what runs. One that hides
faster than that, or that Docker runs for it, you have to end yourself. In the middle of a job a Stop can take about 5 seconds, as the
agent looks through its folder first.

If somebody else ever gets to order it, it becomes careful before their first order is begun.

## Ask, Plan or Build

This too is for an agent that `yapp-agent` starts itself, and **in no release yet**. With each order you can choose what comes of it:

- **Ask.** It looks and answers. It changes nothing and runs nothing, also if it's a Builder.
- **Plan.** It looks the same way, and says what it would do. It ends with its steps and "Shall I build this?". To start it, answer that
  message with Build. It then builds that plan as you read it. If the plan was changed or deleted meanwhile, it
  starts nothing and you ask for it again. Nor can a plan be built that was too long to show whole.
- **Build.** It does it, as far as you allowed at its computer. If it can only read for now, it says so.

If you choose nothing, all is as before. **A choice never gives it more than it has:** a careful agent stays careful with Build.

What you write while it works counts as the order before it. "Now build it" in the middle of an Ask is still an Ask. If you choose
Build with it, it waits until the Ask is over and then has its own turn.

Only you can choose, for your own agent, and for one agent at a time. Nobody else sees what there is to choose.

**Which model:** it takes your AI tool's own, until you allow some to choose from. Give the agent one order first, so that it knows
which there are, and end it. Then, at its computer:

```sh
yapp-agent models forge-bot               # which there are
yapp-agent models forge-bot sonnet opus   # allow these two, the first is the usual one
yapp-agent models forge-bot --none        # nothing to choose again
```

A larger model can use up more of your plan, or cost more. If you choose one that isn't there any more, the agent takes the usual one
and says so. If none of those you allowed is there, it doesn't start, and you allow others.

With two models or more it asks you which one is **Fast**, for what's small, and which is **Deep**, for what's hard. YAPP shows
it to you, and it changes nothing else. Press Enter to leave one open. To change it later: `yapp-agent picks forge-bot --fast sonnet
--deep opus`, or `--none`.

**How hard it thinks:** as your AI tool has it, until you say how hard it may think at most. That's for each model on its own, as they
don't all have the same levels. Once you allowed a model and it had an order, end the agent and type:

```sh
yapp-agent effort forge-bot opus                       # which levels there are
yapp-agent effort forge-bot opus high --usual medium   # up to high, and medium if you choose nothing
yapp-agent effort forge-bot opus --none                # nothing to choose again
```

With an order you choose one of those, never more. Thinking harder takes longer and uses up more. If something else on the computer
decides how hard it thinks, such as a setting of your AI tool's, the agent notices and says so. If that's harder than you allowed, it
doesn't start.

**What you call its computer,** for you alone to read in YAPP: `yapp-agent computer forge-bot "Mac mini"`, and `--none` to take it away.

## Read this before you run something in its folder

The walls are around the agent. **Your own terminal has none.** So first, from anywhere:

```sh
yapp-agent look ~/agents/shop
```

It lists git folders further down and which programs they'd start, links that lead out of the folder,
and what's new, changed or gone among the names the agent never writes, since what you pushed last.
So it does with a few that the agent may write, and that say what runs later: `.gitlab-ci.yml`,
`.circleci`, `.envrc`, `.devcontainer`, `.pre-commit-config.yaml` and `*.code-workspace`. What starts
programs comes first. After 200 lines it says how many more there are. **There are more such names
than we know**, so an empty list is no proof.
Of the project's own `.git` it says if it isn't whole, and which files of the project its settings have git go by.
It changes nothing and starts nothing of what it finds. **It doesn't judge the code**, and the hooks
in the project's own `.git` it doesn't list.

- **What it made is a stranger's program.** `cargo run`, `npm install` or a test in your terminal
  runs it with all your rights. Ask the agent to run it, or read it first.
- **An editor can run it by just opening the folder**: many build a project to check it, with its
  `build.rs`, or load its `eslint.config.js`. Before you open the folder there, run
  `git status --ignored -uall` in its top folder and read what's new: plain `git diff` doesn't show
  new files. `git diff` shows the rest. Or say no when the editor asks whether you trust the folder.
- **Git can start programs too.** A careful agent and a console can't write in `.git`. A Builder's commands can, or it couldn't
  commit: all but the hooks, the settings and a few more that have git start something. And each can make a folder that
  only looks like a git folder, with files such as `HEAD` and `config` and folders `objects` and
  `refs`, and a plain `git status` *inside that folder* runs what its `config` says. A prompt that
  shows the branch asks git by itself, as soon as you `cd` there. So look at the list of changed
  files from the top folder first, and tell git once that such folders don't count:

  ```sh
  git config --global safe.bareRepository explicit
  ```

- **The ban on names further down has gaps for commands.** On Linux and WSL 2 it covers only what was
  there at the start: a `.git`, `.cursor` or `CLAUDE.md` that a command makes later in a folder below
  isn't covered. On every system a folder that's moved into the project brings along what's in it.
  **Once a new `.git` is there, or a folder that git takes for one of its own, the console
  refuses every step** and says where, until you took it away. So does an agent that `yapp-agent`
  starts itself. It looks before each step, after each
  command and at the end of a turn. A folder that can't be read any more counts the same, as one
  could be in there. **The likeliest false alarm:** `docker compose up` makes a folder for its data
  in the project that belongs to somebody else, and you can't read it. If you know it, start the
  console again. If you can list a folder and not go in, let yourself in first (`chmod u+x`), or
  take it out of the project: the console doesn't start with one. If the look takes more than 5
  seconds, the step is refused too, and it says that that's why: take big folders that the agent
  doesn't need out of the project. Of the other names it tells you at the end of the turn which came or changed.

## Where there's no wall

- **Another program of yours** can read and replace everything here: the token, the settings, the
  script, and `yapp-agent` itself. The files are closed to other users of the computer, not to
  programs that run as you. Against that only a user account of its own helps, or a computer.
- **A secret in any other file of the project**, also in what git keeps of older versions, can be
  read by the agent. `yapp-agent` doesn't look for them.
- **Starting `claude` yourself** in that folder gives you an ordinary Claude Code, with no walls.
