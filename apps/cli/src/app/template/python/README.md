# {{title}}

A YAPP bot in Python, made with `yapp-cli app new --template python`. It answers
`/hello` with a button. Python 3.9 or newer runs it with its standard library alone: no
SDK, no `pip install`.

```sh
yapp-cli login <your username>        # once, on your server
yapp-cli app install "<workspace>"   # register and install it; saves the token and secret
python3 -m unittest                  # the signature checks
yapp-cli app dev                     # run it against your server; Ctrl-C stops it
```

`app dev` runs `python3 bot.py` on `127.0.0.1` and hands it its events: it opens the bot
gateway with the bot's token and sends each event on as a signed webhook, so the bot
needs no public address. It prints a line for each of the bot's API calls (never a body
or a token), and reads a prompt: `/hello` sends the bot that command as you, `press
wave` presses the button, `?` lists the rest. The answers to those are caught and
printed, never sent. Then type `/hello` in any channel of that workspace for the real
thing. Keep `do_GET` in the bot: `app dev` asks `GET /yapp-dev` first, and sends events
only to the bot that answers with the `YAPP_DEV_NONCE` it was given.

On a real server, run `python3 bot.py` (it listens on `HOST` and `PORT`, by default
127.0.0.1:8787) and point the app's webhook at it (`PUT /v1/apps/{id}/webhook`; the
guide shows how). A server sends webhooks to `http://` or local addresses only when it runs with
`--dev-webhooks`; anywhere else, put the bot behind HTTPS. An app with a webhook address
gets no events under `app dev`: clear it first (`{"url": null}`).

- `yapp-app.toml` says what the bot is and what it may do (its scopes and commands).
  After changing it, raise `version` and run `yapp-cli app install` again.
- `bot.py` is the bot: an HTTP handler that checks each webhook and answers it.
  `http.server` is fine for a hobby bot; for anything bigger, put it behind a real web
  server, or move the handler into the framework you like: `verify.py` works anywhere.
- `verify.py` checks a webhook's signature (in constant time, five minutes either way,
  both secrets during a rotation) and drops repeated deliveries. Keep it as it is.
- `.yapp/` holds the bot's token and the app's webhook secret, readable by you alone.
  Never commit it (it's in `.gitignore`) or paste it anywhere; if it leaks, an admin
  rotates the token. On a server, use `YAPP_BOT_TOKEN_FILE` and
  `YAPP_WEBHOOK_SECRET_FILE` (or the variables themselves); `bot.py` lists them all.

Guide: `docs/guides/first-bot.md` in the YAPP repository.
