# Setting up and working on YAPP

From nothing to the app open on your screen, signed in as `alice` on a server of your own.
Then how a normal day of changes goes. Every option is in [running.md](running.md), how we
work together is in [CONTRIBUTING.md](../CONTRIBUTING.md), and what's where in the code is in
[architecture.md](architecture.md#where-to-look).

**How well tried is this?** The commands are the ones our scripts and CI use. On Linux the page
was followed once from an empty computer, in a container. On Windows it was followed on a PC that
had Git, Rust and Visual Studio already, and without Docker. Nobody has followed it on macOS, or on
an empty Windows PC. If you do, please open an issue with whatever didn't match.

| | What we know |
|---|---|
| **macOS**, Apple silicon | Built and used every day |
| **Windows 11**, x86-64 | Set up once from new on one PC ([notes](benchmarks/raw/win-markus/results.md)), and used there; followed on a second one, with Windows 11 Home and [without Docker](#windows-without-docker), up to the open app (2027-01-01); CI builds and tests it too |
| **Linux**, Ubuntu 24.04 | Followed from an empty 24.04 in a container, up to the open app on a drawn screen (2027-01-01); CI builds and tests it and opens the app's window; nobody has used it on a real desktop yet |

Windows on ARM can't build the app: there's no libwebrtc for it.

**Room and time.** Keep at least 25 GB free, which is what one CI run needs; build folders
grow from there. The first build is the slow one: about 14 minutes for the tests and a release
build on a fast Windows PC (Ryzen 7 9800X3D). On Linux with 4 cores, the build in step 2 took 7
minutes and 8 GB. On a laptop with Windows (Ryzen 5 4500U, 8 GB of memory), three things at a
time, it took 19 minutes, and the disk had 13 GB less once the app was open. After that, only what
you changed is built.

## 1. Install the tools

### macOS

```sh
xcode-select --install        # Apple's command line tools
```

Then [rustup](https://rustup.rs) and [Docker Desktop](https://www.docker.com/products/docker-desktop/).
Start Docker.

### Windows

In PowerShell, or with the installers from each site:

```powershell
winget install Git.Git
winget install Rustlang.Rustup
winget install Docker.DockerDesktop
winget install Microsoft.VisualStudio.2022.BuildTools
```

- The last line installs no compiler yet. Open the **Visual Studio Installer** from the Start menu,
  press **Modify** and tick **Desktop development with C++**. Visual Studio 2022 Community with the
  same box ticked works too.
- If rustup asks, choose the **MSVC** toolchain.
- Docker Desktop needs WSL 2. If `wsl --status` says it isn't installed, run
  `wsl --install --no-distribution` as administrator and restart the PC. Docker asks for
  [8 GB of memory](https://docs.docker.com/desktop/setup/install/windows-install/). You can also do
  [without Docker](#windows-without-docker).
- Start Docker Desktop, and wait until it says it runs.
- With 8 GB of memory, build fewer things at a time: `export CARGO_BUILD_JOBS=3` in Git Bash.
- Clone to a short path such as `C:\dev\yapp`. Some of libwebrtc's paths are long, and
  Windows stops at 260 characters unless long paths are turned on.

**From here on, use Git Bash**, which came with Git: open it from the Start menu once
everything is installed, or it won't find the new programs. Our scripts are bash scripts, and in Git
Bash every command below is the same as on macOS and Linux. Not WSL: it would build the Linux app.

If you prefer PowerShell, `cargo` and `docker` work there as they are. Two things differ:

| In this guide | In PowerShell |
|---|---|
| `export NAME=value` | `$env:NAME = "value"` |
| `scripts/x.sh` | `& "C:\Program Files\Git\bin\bash.exe" scripts/x.sh` |

#### Windows without Docker

The sandbox can use a PostgreSQL that runs without Docker. Get the **zip archive** of version 18 for
Windows x86-64, which PostgreSQL's [download page](https://www.postgresql.org/download/windows/)
links to, and unpack it in `C:\dev`, so that you have `C:\dev\pgsql\bin`. It installs nothing. Then,
in Git Bash:

```sh
export YAPP_PG_BIN=/c/dev/pgsql/bin      # in every terminal you run the sandbox from
cd /c/dev
echo yapp-dev-only > pg-password.txt
"$YAPP_PG_BIN/initdb" -D pgdata -U yapp --pwfile=pg-password.txt -A scram-sha-256 -E UTF8 --locale=C
"$YAPP_PG_BIN/pg_ctl" -D pgdata -l pg.log -o "-p 55532 -h 127.0.0.1" start
```

In step 2, leave out the `docker compose` line. After a restart of the PC, run the
`export`, `cd` and `pg_ctl` lines again. To stop it, run `"$YAPP_PG_BIN/pg_ctl" -D pgdata stop` in
`C:\dev`. `scripts/test-postgres.sh` still needs Docker.

### Linux (Ubuntu 24.04)

[rustup](https://rustup.rs), [Docker](https://docs.docker.com/engine/install/) with the
compose plugin, and these packages:

```sh
sudo apt install git curl jq unzip build-essential pkg-config libssl-dev \
  libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev \
  libvulkan1 mesa-vulkan-drivers libasound2-dev libglib2.0-dev libx11-dev libxext-dev \
  libxfixes-dev libxdamage-dev libxrandr-dev libxcomposite-dev libdrm-dev libgbm-dev
```

Docker answers only to `root` at first. Let yourself in, then sign out of Ubuntu and in again.
Whoever is in this group can do everything that `root` can
([Docker's page on it](https://docs.docker.com/engine/install/linux-postinstall/)):

```sh
sudo usermod -aG docker $USER
```

You also need **clang 21 or newer**, and Ubuntu 24.04 has 18. Install `clang-21` from
[apt.llvm.org](https://apt.llvm.org), then tell the build to use it, in every terminal or in
your shell's profile:

```sh
export CXX=clang++-21
```

What CI installs, step by step, is in
[`linux-desktop-deps/action.yml`](../.github/actions/linux-desktop-deps/action.yml). On
another distribution, look for the same libraries under its names.

## 2. Get the code and open the app

The same on every system (Windows: in Git Bash).

```sh
git clone https://github.com/EliasHanken/yapp.git
cd yapp
scripts/libwebrtc.sh                                        # voice library, downloaded once
docker compose -f deployment/compose.dev.yaml up -d --wait  # the database
cargo build -p yapp-server -p yapp-cli -p yapp-gpui         # the slow one
scripts/sandbox.sh up                                       # server, demo people, app
```

YAPP opens, signed in as `alice`. It asks for her password to make recovery codes: press
**Later**, or type `password-alice-dev`. Then you're in a workspace called Dev Collective. This is your
**sandbox**: its own server, database and demo people, on your computer only. Break what you
like, and `scripts/sandbox.sh reset` deletes it.

Want somebody to talk to? `scripts/sandbox.sh app bob` opens a second window as `bob`.

## If something goes wrong

| What you see | What to do |
|---|---|
| `There's no libwebrtc in …`, or `libwebrtc isn't the checked copy` | Run `scripts/libwebrtc.sh`. Did you build libwebrtc yourself? Then set `LK_CUSTOM_WEBRTC` to its folder and `YAPP_OWN_WEBRTC=1`. |
| `Cannot connect to the Docker daemon`, or `No such container: yapp-dev-postgres-1` | Start Docker, then run the `docker compose` line again. |
| Windows: `docker: command not found` | Docker isn't installed, or this Git Bash was open before it was: open a new one. |
| Windows: an error about `link.exe` | The C++ tools are missing or too old. Install Build Tools 2022 and tick **Desktop development with C++**. |
| Linux: `permission denied while trying to connect to the docker API` | You aren't in the `docker` group yet, or didn't sign out and in again: see [Linux](#linux-ubuntu-2404). |
| Linux: `clang++ is required …`, or `… is clang 18, but …` | Install clang 21 and set `CXX=clang++-21`. |
| macOS: it asks for your keychain password after each build | Only outside the sandbox. Start the app with `YAPP_TOKEN_STORE=file`. |

Still stuck? Open an issue with your system, the command and the last lines it printed. Take
out your user name first if it's in a path.

## Every day

### See your change

```sh
cargo check -p yapp-gpui      # does it compile? The fastest answer
scripts/sandbox.sh app        # rebuild the app and open it again
scripts/sandbox.sh up         # the same, and the server too
scripts/sandbox.sh down       # stop everything
```

The first `scripts/sandbox.sh app` takes minutes too (4 on Linux with 4 cores, 13 on the laptop
with Windows): for the app alone, cargo builds most libraries once more. The same goes for the first
test and the first `cargo check`.

### Run one test

Tests of the server and the client make their own databases. `scripts/test-postgres.sh` starts
a Postgres for this folder alone, in Docker, and runs your command with it. It's gone by
itself 15 minutes after the last command, or at once with `scripts/test-postgres.sh --stop`.
It takes up to 650 MB of memory, and each folder has its own.

```sh
scripts/test-postgres.sh cargo test -p yapp-server --test server gateway::          # the server: tests/gateway.rs
scripts/test-postgres.sh cargo test -p yapp-client-core --test client_core inbox::  # the client: tests/inbox.rs
scripts/test-postgres.sh cargo test -p yapp-server --lib                            # only what's inside src/
cargo test -p yapp-gpui unread                                                      # the app: tests with "unread" in their name
```

Two folders, or two people's agents, can then run the same tests at once. On one Postgres they
take each other's databases away. To use one of your own, set `DATABASE_URL`, such as
`postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp` for the one from `compose.dev.yaml`.

The app's own tests need no database.

**Going back and forth on one file of the server's or the client's tests?** Those are one big
program each, which takes long to build again. This builds the one file as a program of its
own, in seconds:

```sh
scripts/one-test.sh server gateway              # apps/server/tests/gateway.rs
scripts/one-test.sh client inbox -- unread      # crates/client-core/tests/inbox.rs, tests with "unread"
```

In PowerShell: `& "C:\Program Files\Git\bin\bash.exe" scripts/one-test.sh server gateway`.

Run the big one once before you're done. It's what CI runs, and it has to have every file.

### Try new tests many times

A test that fails now and then costs everybody a round of checks. Before a pull request, run
the ones you added or changed 30 times each, half of them on a busy computer:

```sh
scripts/try-changed-tests.py --list     # which ones
scripts/try-changed-tests.py
```

If one fails even once, mend it. Don't run it again until it's green.

Green 30 times is no proof: it finds what fails one time in ten or more often. What fails one
time in two hundred gets through.

### Before a pull request

```sh
cargo install cargo-deny      # once
scripts/check.sh              # formatting, lints, licences, every test
```

It also needs `python3`. **On Windows**, `check.sh` last passed as a whole on 2026-12-15, and
it has grown since. If a step before `fmt` stops it, run the rest yourself; CI does all of it
again on your pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
python3 scripts/licences.py --check
cargo test --workspace
```

### Try calls, cameras and shares without a real device

These work in debug builds, which is what the sandbox runs. Put them in front of the command:
`YAPP_TEST_CAMERA=1 scripts/sandbox.sh app`.

| Switch | What you get |
|---|---|
| `YAPP_TEST_MICROPHONE=1` | Voice messages record a made-up sound, and they and videos play into nothing |
| `YAPP_TEST_CAMERA=1` | A drawn camera, and calls that open no microphone or speakers |
| `YAPP_TEST_SCREEN=1` | Drawn screens to share, never your own |

Each has more values, for a device that's missing, busy or refused:
[running.md](running.md#desktop-app). Sound in calls also needs a media server:
[running.md](running.md#voice-audio).

### Where the logs are

- The sandbox's server: `target/sandbox/server.log`.
- The sandbox's app: `target/sandbox/app-alice.log`, or the other person's name.
- Started by hand, both write to the terminal. `RUST_LOG=debug` says more.

### Free some disk

`cargo clean` deletes everything that was built, and the next build is slow again. On macOS,
`scripts/clean-dev.sh` shows what can go and asks first.
