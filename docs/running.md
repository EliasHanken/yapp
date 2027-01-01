# Running YAPP locally: every option

**New here? Start with [development.md](development.md)**: what to install on macOS, Windows
and Linux, and the short way to an open app. This page is the reference. To run a server for
other people, see [self-hosting.md](self-hosting.md).

This is a development setup: the server listens on your computer only and speaks plain HTTP
and WebSocket. Don't open it to a network; self-hosting.md covers TLS. The commands are for a
bash shell; on Windows that's Git Bash.

## What it needs

- Rust, at the version in `rust-toolchain.toml` (rustup installs it by itself).
- Docker, for the development PostgreSQL.
- libwebrtc, for voice: `scripts/libwebrtc.sh` downloads LiveKit's prebuilt copy for your
  machine once (about 270 MB on a Mac, 1.1 GB unpacked into `.libwebrtc/`), checks its
  SHA-256 and unpacks it where cargo looks (`.cargo/config.toml`). `scripts/check.sh` and
  `scripts/dev-app.sh` run it for you; a plain `cargo build` without it stops and says so.
- `curl` and `jq` for the smoke test and the demo script; `cargo-deny` and `python3` for
  `scripts/check.sh`.
- The compilers and libraries of each system: [development.md](development.md#1-install-the-tools).

## Database

```sh
docker compose -f deployment/compose.dev.yaml up -d --wait
export DATABASE_URL=postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp
```

PostgreSQL 18 listens on `127.0.0.1:55532`. The credentials are development-only.

## Server

```sh
cargo run -p yapp-server -- serve --migrate            # http://127.0.0.1:7171
cargo run -p yapp-server -- seed --profile demo         # idempotent
cargo run -p yapp-server -- admin create-user --username dana   # password on stdin; --admin
cargo run -p yapp-server -- admin set-admin --username alice    # may create invites
cargo run -p yapp-server -- admin invite --workspace "Dev Collective"   # prints a link
```

Uploaded files are stored under `--data-dir` (default `./yapp-data`, or `YAPP_DATA_DIR`), in
`objects/`. Back that folder up with the database.

- `serve --bind ADDR` changes the address. A non-loopback address is refused unless you
  pass `--insecure-dev-allow-nonlocal`, which prints a warning (threat model T7).
- Sharing a development server with friends through `tailscale serve` (or any other
  proxy on this machine)? Add `--trusted-proxy 127.0.0.1 --per-address-ipv6
  fd7a:115c:a1e0::/48`, or every friend shares one login limit as the proxy's address
  (or, over IPv6, as the tailnet's one /64). Add `--public-origin
  https://<machine>.<tailnet>.ts.net` too, or invite links made in your app name
  `127.0.0.1`, which only works on your machine. See self-hosting.md, "Behind a reverse
  proxy instead".
- The demo seed creates `alice`, `bob` and `carol`, with passwords
  `password-<name>-dev`.
  - Workspace "Dev Collective" has channels `general`, `development` and `private`
    (`private` is alice only).
  - Workspace "Studio North" belongs to carol.
- `seed --profile load --users N --emit-tokens FILE` creates load-test users and writes
  their session tokens to `FILE` (mode 0600). See `docs/benchmarks/`.
- Logs go to stderr. `RUST_LOG=debug` adds detail. The code does not log tokens,
  passwords or message bodies. The test `logs_never_contain_token` checks that trace-level
  logs of login and authentication contain neither the token nor the password; message
  bodies are not yet covered by a test.

## Desktop app

```sh
cargo run --release -p yapp-gpui
```

It shows a sign-in screen (server, username, password) until you sign in, then keeps
the session in the OS keychain and opens straight into the chat on later launches.
**Have an invite? Create an account** switches to registration: paste the invite link
(it fills in the server), press **Continue**, then say what to call you and choose a
password. Your username is made from the name; **Change** beside it picks another.
Signing out revokes the session and deletes this device's data, all but the server's
address: the sign-in screen starts with the last server used and lists the others under
the arrow in its field, where **Forget** removes one, with
anything a session that ran out left here. While the same account is open in another copy
of YAPP, messages, drafts and files stay until that one signs out too, and the sign-in
screen says so. What couldn't be deleted, it says too. A device whose session is
revoked elsewhere does the same and returns to sign-in. **Settings** open with ⌘, (Ctrl+,
elsewhere) and have a search box; ⌘K finds channels, people and actions.

- `YAPP_SERVER`: the server to start with. Without it the app starts with the last one it signed in to, and asks for one the first time.
- `YAPP_DATA_DIR`: where it keeps its data (default: `yapp` in the platform's data directory).
- `YAPP_TOKEN_STORE=file`: keep the session in a user-only file instead of the keychain.
- `YAPP_SOUNDS=off`: play no sounds (rings, joins, mute); handy on a machine that may be on a call. In a debug build the sound of a share you open isn't played either, but written to stderr (`share sound: about 330 Hz at 3 %`), whoever sends it; voices are.
- `YAPP_DISPLAY=<n>`: open the window centered on display `n` (1 is the first in the system's list; the app logs them at start with `RUST_LOG=yapp_gpui=info`). Handy for keeping a test window on a spare screen.
- `YAPP_TEST_MICROPHONE=1` (debug builds only): voice messages record generated sound and play into nothing, so neither your microphone nor your speakers are opened. `silent` gives only silence, `unplug` stops after three seconds, `none` has no microphone, `stuck` has one that opens and gives nothing, `hangs` one that takes 20 seconds to open. `asks` behaves as on a Mac that never asked about the microphone, and is told yes after ten seconds; `denied` as one that was told no.
- On macOS, `scripts/dev-app.sh` wraps the debug build as `target/debug/YAPP Dev.app` (bundle id `dev.yapp.desktop.dev`), so accessibility and screen-capture tools can find it; run its `Contents/MacOS/yapp-gpui` with the same variables.
  Useful while developing: macOS asks for keychain permission again after each rebuild,
  because the binary's signature changes.
- `YAPP_TEST_CAMERA=1` (debug builds only): a drawn camera (moving bars) in place of this machine's, and calls open no microphone or speakers: you send silence and hear nothing. `unplug` goes away after ten seconds, `denied` has no permission, `in-use` is held by another app, `none` isn't there, `slow` takes four seconds to close.
- `YAPP_TEST_SCREEN=1` (debug builds only): never the real screen, and macOS isn't asked for permission. Quick capture (⌘K or Ctrl+K › "Send part of your screen", macOS and Windows) gets drawn pictures of the displays, which cover them until you choose or press Esc. Sharing in a call offers two drawn displays and a drawn window in the app's own list, on every system: 2560 × 1440 at 60 frames a second (sent at 1080p), an upright 1080 × 1920 and a 960 × 640 window at 30. Each shows its number, a running clock, the frame's number, and lines, stripes and a circle to judge sharpness and scaling by. `denied` behaves as if the permission had been refused and `fails` as if no picture came. `real` is this computer's own screens after all, picked by hand, for trying a share with the silent calls below. Each drawn one has a quiet tone of its own for its sound (330, 440 and 550 Hz), sent to whoever opens the share once you turn it on in the bar at the top. With `YAPP_SOUNDS=off` or `YAPP_TEST_CAMERA=1` too, calls open no microphone or speakers. Use a server of your own: apps up to 0.0.3 play any sound in a call without being asked, so on a server other people use, the tone reaches everyone in the call.
- `YAPP_TEST_UPDATE=ready` (debug builds only): says a made-up version 99.0.0 is ready, to walk the notice over your bar and Settings › About and updates. `download` says one has to be downloaded by hand. No update server is asked and nothing restarts: Restart to update says it couldn't.
- `YAPP_TEST_ALONE=<seconds>` (debug builds only): you leave a call this long after you're alone in it, whether or not anyone was there, and your bar says so for the last half of that (30 seconds at most). For walking what otherwise takes 2 or 10 minutes.
- `YAPP_TEST_DIRECT=on` (debug builds only): this app speaks direct calls, which are switched off in the app we ship, so two people can try one ([how](plans/2026-12-20-fast-voice.md#trying-it-with-two-people)). Both need it, and each learns the other's network addresses. Settings › Privacy then has "Who can connect to me directly".
- `YAPP_TEST_STARTUP='Software\YAPP-test'` (debug builds only, Windows): Settings offers starting with Windows, and keeps it in this key of your registry instead of the one Windows reads. Without it a debug build doesn't offer it, so no build folder ends up in your startup. Delete the key afterwards.
- `YAPP_TEST_PICK=/a.wav:/b.png` (debug builds only; `;` between them on Windows): no file dialog opens, these are picked instead, wherever the app asks for a file. A message takes all of them; what takes one gets the next each time, and the first again after the last. Empty is a dialog that's closed.
- `YAPP_TEST_SAVE=/folder` (debug builds only): what you save goes into that folder, under the name that was offered and over what's there, and no dialog opens.
- `YAPP_TRY_VIDEOS=1` (Windows, any build): videos play in their message there too. They did on one real PC; off for everyone else until the founder decides whether that waits for slice 6 of [the plan](plans/2026-12-24-videos-in-chat.md). Without it they're files to save.
- `YAPP_FIXTURE=<cache.sqlite3>`: open a fixture with no network (benchmarks).

## Voice audio

Without a media server, voice channels show who is in them, with no sound. For audio, run
LiveKit on this machine (its documented development key `devkey` and secret `secret`, on
127.0.0.1 only) and point the server at it:

```sh
docker run -d --name yapp-livekit \
  -p 127.0.0.1:17890:7880 -p 127.0.0.1:17891:17891 -p 127.0.0.1:17892:17892/udp \
  -v "$PWD/crates/media-livekit/tests/livekit.yaml:/livekit.yaml:ro" \
  livekit/livekit-server:v1.14.0 --dev --bind 0.0.0.0 --node-ip 127.0.0.1 --config /livekit.yaml
YAPP_MEDIA_URL=ws://127.0.0.1:17890 YAPP_MEDIA_API_URL=http://127.0.0.1:17890 \
  YAPP_MEDIA_API_KEY=devkey YAPP_MEDIA_API_SECRET=secret \
  cargo run -p yapp-server -- serve --migrate
```

Joining a voice channel in the desktop app (double-click it in the side bar, or press
**Join**) then connects audio with the microphone and speakers. macOS asks once for microphone access (for the terminal, or for
`YAPP Dev.app`). To also run the call engine's test against that LiveKit in
`scripts/check.sh` (it is skipped otherwise), set `YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890
YAPP_TEST_LIVEKIT_KEY=devkey YAPP_TEST_LIVEKIT_SECRET=secret`. Stop LiveKit with
`docker rm -f yapp-livekit`.

## Simulating a bad network

`yapp-cli dev netsim` is a proxy in front of the server that adds delay, jitter and a
bandwidth cap, and can go offline, cut connections or lose replies. HTTP and the live
gateway both go through it. It only runs between loopback addresses.

```sh
cargo run -q -p yapp-cli -- dev netsim --preset slow     # listens on 127.0.0.1:7172
YAPP_SERVER=http://127.0.0.1:7172 cargo run --release -p yapp-gpui
```

Type at its prompt: `o` offline on/off, `x` cut connections, `r` lose replies on/off,
`fast` / `slow` / `awful` presets, `rtt 300`, `jitter 100`, `kbps 64`, `kbps off`, `q`.

For a slow computer, run a debug build (`cargo run -p yapp-gpui`), or keep the release
build on the efficiency cores: `taskpolicy -c background target/release/yapp-gpui`.

## CLI client

`yapp-cli` is a headless client built on the same `yapp-client-core` sync engine and
SQLite cache that the desktop app uses.

```sh
alias yc='cargo run -q -p yapp-cli --'
YAPP_PASSWORD=password-alice-dev yc login alice   # or omit YAPP_PASSWORD to be prompted
                                                   # two-step sign-in on: YAPP_CODE=123456, or be asked
yc channels
yc send "Dev Collective/general" "hello from the CLI"
yc tail "Dev Collective/general"                   # live; Ctrl-C to stop
yc history "Dev Collective/general" --json --all
yc inbox                                           # For you: all that needs you
yc inbox done <id> …                               # finish rows by the ids it prints
yc inbox back <message id> …                       # put mentions and replies back
yc logout                                          # revokes the session, deletes local data
```

Global options:

- `--server URL`: default `http://127.0.0.1:7171`, or the `YAPP_SERVER` environment
  variable.
- `--data-dir DIR`, or `YAPP_DATA_DIR`: default is `yapp-cli` in the platform's data
  directory, beside the app's `yapp`. Each (server, user) pair gets its own cache file under
  `DIR/instances/<hash of origin>/`. Give it a folder of its own: in one shared with the
  app the two are still signed in apart, and signing out of one deletes what the other
  keeps for that account, also what wasn't sent yet, unless the other is open.
- `--wait-s N`: how long to wait for the server.

`send` exits with:

- `0` once the server acknowledges the message (it prints the seq);
- `1` if the server rejects it;
- `2` if it is still queued when `--wait-s` runs out. A queued message is delivered the
  next time this account runs.

Up to December 2026 the CLI kept its sign-in in the app's folder. That one isn't used any
more: log in once more, and sign the old "YAPP CLI" out in the app under **Settings** ›
**Devices**, or it runs out by itself within a week. If the app isn't signed in to that
account, `yapp-cli --data-dir <the app's folder> logout` ends it and deletes what it kept.
The CLI says so until you log in.

`inbox` works offline too: it shows what was there last, and `done` and `back` exit with
`2` when what they changed is saved but not sent yet. `inbox --json` is for scripts.

## Two-client demo

```sh
scripts/demo-m0.sh
```

The script uses a throwaway database and data directory, runs two clients against a
server that it `kill -9`s and restarts mid-conversation, and checks that the receiving
client has seqs 1 to 20 exactly once, both live and from history. It prints `PASS` or
`FAIL`. A recorded run is in `docs/benchmarks/raw/mac-m5pro/2026-12-13-demo-m0.txt`.

## curl smoke test

```sh
S=http://127.0.0.1:7171
TOKEN=$(curl -fsS -X POST $S/v1/sessions -H 'content-type: application/json' \
  -d '{"username":"alice","password":"password-alice-dev"}' | jq -r .token)
CH=$(curl -fsS $S/v1/workspaces -H "authorization: Bearer $TOKEN" \
  | jq -r '.workspaces[] | select(.name=="Dev Collective") | .channels[] | select(.name=="general") | .id')
curl -fsS -X POST $S/v1/channels/$CH/messages -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d "{\"client_message_id\":\"$(uuidgen | tr A-Z a-z)\",\"body\":\"hi\"}" | jq .
curl -fsS "$S/v1/channels/$CH/messages?limit=5" -H "authorization: Bearer $TOKEN" | jq .
curl -fsS -X DELETE $S/v1/sessions/current -H "authorization: Bearer $TOKEN" -o /dev/null -w '%{http_code}\n'
```

`client_message_id` is the idempotency key: posting the same key again returns the
original message (HTTP 200 instead of 201) and does not create a duplicate.

## Quality gate

```sh
scripts/check.sh   # fmt, clippy -D warnings, cargo deny, all tests (needs the database)
```

CI runs the same on Linux and Windows for each pull request that's ready for review
(`.github/workflows/ci.yml`), as jobs beside each other:

| Job | What it runs |
|---|---|
| Linux lint, Windows lint | fmt, `cargo deny`, the licences of what's built in and the release files' checks (Linux only), clippy |
| Linux tests (media) | The call engine's tests with a LiveKit, every library's unit tests, the desktop app's too, and the measurements over a bad network |
| Linux tests (server) | The server's and the client's tests |
| Linux tests (app) | The programs' unit tests and every other crate's tests; then the app opens its window |
| Windows tests (media), (server), (app) | The same parts, without a LiveKit |

The long parts are built once and run on two to four machines (`linux-tests.yml`,
`windows-tests.yml`). `scripts/test-shares.py` shares the tests out by the time they take, and
its last job, "Every test ran once", holds what ran against what the build has. A machine
that failed can be started again by itself for a day. To find a red test, open the red
"Tests" job: it ends with the programs that failed, and "FAILED" is in its log beside the test.

`scripts/affected-tests.sh` says which tests are in which part, and leaves out those a pull
request can't break. The call engine's run on main after every merge in any case
(`calls-on-main.yml`). Two more jobs, `Linux (fmt, clippy, deny, test)` and
`Windows (clippy, test)`, are the ones a merge waits for: they pass only if every job of
their system did. macOS is checked on our own machines. `scripts/xplat/` measures
the app on a real computer and lists the checks a person has to do by hand
([README](../scripts/xplat/README.md)).
