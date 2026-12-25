"""{{title}}: a YAPP bot that takes its events by signed webhook, with nothing but
Python's standard library (3.9 or newer). It checks each webhook's signature and answers
`/hello` in the channel with a button; the button answers only whoever pressed it.

`http.server` is fine for a hobby bot. For anything bigger, put it behind a real web
server (or move the handler into your framework of choice): `verify.py` works anywhere.

Settings come from the environment, never from flags (flags show up in `ps`):
  YAPP_SERVER              the server (default http://127.0.0.1:7171)
  YAPP_BOT_TOKEN           the bot's token (yapp_b_...), or YAPP_BOT_TOKEN_FILE, a file
                           only you can read (default .yapp/bot-token, which
                           `yapp-cli app install` writes)
  YAPP_WEBHOOK_SECRET      the app's webhook secret (yapp_whsec_...), or
                           YAPP_WEBHOOK_SECRET_FILE (default .yapp/webhook-secret)
  YAPP_WEBHOOK_SECRET_OLD  the previous secret, during a rotation (optional)
  HOST, PORT               where to listen (default 127.0.0.1 and 8787)
  YAPP_DEV_NONCE           set by `yapp-cli app dev`, which checks with it that the bot
                           on this port is the one it started (see do_GET)
"""

import calendar
import json
import os
import re
import stat
import sys
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from verify import Seen, parse_event, verify

# The biggest webhook body read; an event is far smaller.
MAX_BODY_BYTES = 1024 * 1024


def interaction(i, answer):
    """Someone used the bot: answer once, within three seconds.

    If it takes longer, answer {"later": True} first: the real answer then has two
    minutes from the use. Give it from a thread of its own, and return here at once.
    """
    if i.get("kind") == "command" and i.get("name") == "hello":
        # Answer in the channel, with a button.
        name = i["user"]["display_name"]
        return answer(
            {
                "body": "Hello, " + name + "!",
                "components": [{"type": "button", "custom_id": "wave", "label": "Wave back"}],
            }
        )
    if i.get("kind") == "button" and i.get("custom_id") == "wave":
        # Answer only whoever pressed it.
        return answer({"body": "👋", "ephemeral": True})
    return answer({"body": "Sorry, this bot doesn't know how to do that.", "ephemeral": True})


class Bot:
    def __init__(self, server, token, secrets):
        self.server = server.rstrip("/")
        self._token = token
        self.secrets = secrets
        self.seen = Seen()

    def answerer(self, i):
        """Sends the answer to `i` before it expires."""

        def answer(reply):
            left = seconds_until(i["expires_at"])
            if left <= 0:
                raise RuntimeError("too late to answer")
            request = urllib.request.Request(
                "{}/v1/bot/interactions/{}/answer".format(self.server, i["interaction_id"]),
                data=json.dumps(reply).encode("utf-8"),
                headers={
                    "authorization": "Bearer " + self._token,
                    "content-type": "application/json",
                },
                method="POST",
            )
            try:
                with urllib.request.urlopen(request, timeout=left) as response:
                    # After "later" there's more time.
                    said = json.loads(response.read() or b"{}")
                    i["expires_at"] = said.get("expires_at", i["expires_at"])
            except urllib.error.HTTPError as e:
                raise RuntimeError("answer refused: HTTP {}".format(e.code)) from None

        return answer


def handler(bot):
    class Webhook(BaseHTTPRequestHandler):
        timeout = 10  # Seconds a slow client may take.

        def do_GET(self):
            # `yapp-cli app dev` asks this before it sends the bot any event: only the
            # bot it started knows YAPP_DEV_NONCE, so nothing else that took the port
            # gets events.
            nonce = os.environ.get("YAPP_DEV_NONCE", "")
            if nonce and self.path == "/yapp-dev":
                self.send_response(200)
                self.send_header("YAPP-Dev-Nonce", nonce)
                self.send_header("Content-Length", "0")
                self.end_headers()
            else:
                self.finish_with(404)

        def do_POST(self):
            try:
                length = int(self.headers.get("Content-Length", ""))
            except ValueError:
                return self.finish_with(411)
            if length < 0 or length > MAX_BODY_BYTES:
                return self.finish_with(413)
            try:
                body = self.rfile.read(length)
            except OSError:
                return  # The client went away mid-request: nobody to answer.
            if len(body) != length:
                return  # Nor did it send the body it promised.
            why = verify(
                self.headers.get("YAPP-Timestamp"),
                self.headers.get("YAPP-Signature"),
                body,
                bot.secrets,
            )
            if why:
                print("refused a webhook: " + why, file=sys.stderr)
                return self.finish_with(401)
            event = parse_event(body)
            if event is None:
                return self.finish_with(400)
            delivery = event["delivery_id"]
            if not bot.seen.first_time(delivery):
                return self.finish_with(200)  # A retry of one we handled.
            try:
                if event.get("type") == "interaction":
                    i = event["data"]
                    interaction(i, bot.answerer(i))
                self.finish_with(200)
            except Exception as e:  # Whatever went wrong, let the server retry it.
                bot.seen.forget(delivery)
                print("handler failed: {}".format(e), file=sys.stderr)
                self.finish_with(500)

        def finish_with(self, status):
            self.send_response(status)
            self.send_header("Content-Length", "0")
            self.end_headers()

    return Webhook


_RFC3339 = re.compile(
    r"(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(\.\d+)?(Z|[+-]\d\d:\d\d)", re.IGNORECASE
)


def seconds_until(rfc3339, now_s=None):
    """Seconds from now until `rfc3339` (such as `2026-12-16T10:15:33.123Z`), negative
    once it's past. Python before 3.11 can't read every RFC 3339 time itself."""
    found = _RFC3339.fullmatch(rfc3339)
    if not found:
        raise ValueError("not an RFC 3339 time: " + rfc3339)
    year, month, day, hour, minute, second = (int(found.group(n)) for n in range(1, 7))
    at = calendar.timegm((year, month, day, hour, minute, second))
    offset = found.group(8)
    if offset.upper() != "Z":
        sign = 1 if offset[0] == "+" else -1
        at -= sign * (int(offset[1:3]) * 3600 + int(offset[4:6]) * 60)
    # The fraction last, so it isn't rounded against a large number.
    return (at - (time.time() if now_s is None else now_s)) + float(found.group(7) or 0)


def secret(name, default_file):
    """`name` from the environment, else from the file `<name>_FILE` names (or
    `default_file`), which must be readable by its owner alone. Never printed."""
    value = os.environ.get(name, "").strip()
    if value:
        return value
    path = os.environ.get(name + "_FILE", default_file)
    try:
        if os.name != "nt" and stat.S_IMODE(os.stat(path).st_mode) & 0o077:
            sys.exit("{0} can be read by others; run `chmod 600 {0}`".format(path))
        with open(path, encoding="utf-8") as f:
            value = f.read().strip()
    except OSError:
        sys.exit(
            "set {0}, or {0}_FILE to a file only you can read "
            "(`yapp-cli app install` writes {1})".format(name, default_file)
        )
    if not value:
        # An empty webhook secret would let anyone sign a webhook.
        sys.exit("{} is empty".format(path))
    return value


def main():
    secrets = [secret("YAPP_WEBHOOK_SECRET", ".yapp/webhook-secret")]
    old = os.environ.get("YAPP_WEBHOOK_SECRET_OLD", "").strip()
    if old:
        secrets.append(old)
    bot = Bot(
        os.environ.get("YAPP_SERVER", "http://127.0.0.1:7171"),
        secret("YAPP_BOT_TOKEN", ".yapp/bot-token"),
        secrets,
    )
    host = os.environ.get("HOST", "127.0.0.1")
    port = int(os.environ.get("PORT", "8787"))
    server = ThreadingHTTPServer((host, port), handler(bot))
    print(
        "{{name}} is listening on {}:{}: type /hello in a channel. Ctrl-C stops it.".format(
            host, port
        ),
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
