"""Checking that a webhook came from the YAPP server (ADR-0016 section 5), as the Rust
SDK does (crates/yapp-bot/src/webhook.rs in the YAPP repository).

`YAPP-Signature` is `v1=<hex>`, or `v1=<hex>,v1=<hex>` while the app's secret is being
rotated: lowercase hex HMAC-SHA256, keyed with the secret's UTF-8 bytes, over `v1:` +
`YAPP-Timestamp` + `:` + the raw body. A request is genuine when any `v1` value matches
any secret held (compared in constant time) and its timestamp is within five minutes of
our clock. Replays inside the window are caught by delivery id.
"""

import hashlib
import hmac
import json
import re
import threading
import time
from collections import OrderedDict

# How far a webhook's timestamp may be from our clock, either way, in seconds.
REPLAY_WINDOW_S = 300

# Two signatures during a rotation, room for a future scheme beside them; no more.
MAX_SIGNATURES = 4

# Unix seconds: twelve digits last until the year 33658, and a longer one isn't read.
_TIMESTAMP = re.compile(r"[0-9]{1,12}")
_SIGNATURE = re.compile(r"v1=([0-9a-fA-F]{64})")


def sign(secret, timestamp, body):
    """`v1=<hex>` for `body` (bytes) signed at `timestamp` with `secret`: what the
    server sends."""
    mac = hmac.new(secret.encode("utf-8"), digestmod=hashlib.sha256)
    mac.update("v1:{}:".format(timestamp).encode("ascii"))
    mac.update(body)
    return "v1=" + mac.hexdigest()


def verify(timestamp_header, signature_header, body, secrets, now_s=None):
    """Why a webhook isn't genuine, or None if it is. `secrets` holds the app's secret
    and, for a day after a rotation, the previous one. `now_s` is our clock in Unix
    seconds."""
    if not timestamp_header or not signature_header:
        return "missing YAPP-Timestamp or YAPP-Signature"
    if not _TIMESTAMP.fullmatch(timestamp_header.strip()):
        return "YAPP-Timestamp isn't a Unix time"
    timestamp = int(timestamp_header.strip())
    now_s = int(time.time()) if now_s is None else now_s
    if abs(now_s - timestamp) > REPLAY_WINDOW_S:
        return "stale timestamp"
    matched = False
    for value in signature_header.split(",")[:MAX_SIGNATURES]:
        found = _SIGNATURE.fullmatch(value.strip())
        if not found:
            continue
        given = found.group(1).lower()
        for secret in secrets:
            expected = sign(secret, timestamp, body)[3:]
            # No early exit: every pair is compared, in constant time.
            matched = hmac.compare_digest(given, expected) or matched
    return None if matched else "no signature matches"


def parse_event(body):
    """The event in a verified body, or None if it isn't a JSON object with a delivery
    id (answer those 400)."""
    try:
        event = json.loads(body)
    except (ValueError, RecursionError):
        return None
    if not isinstance(event, dict) or not isinstance(event.get("delivery_id"), str):
        return None
    return event


class Seen:
    """Delivery ids handled in the last ten minutes: delivery is at least once."""

    def __init__(self, keep_s=600):
        self._ids = OrderedDict()
        self._keep_s = keep_s
        self._lock = threading.Lock()

    def first_time(self, delivery_id, now_s=None):
        """True the first time `delivery_id` is offered while remembered."""
        now_s = time.monotonic() if now_s is None else now_s
        with self._lock:
            while self._ids:
                oldest, at = next(iter(self._ids.items()))
                if now_s - at < self._keep_s:
                    break  # Insertion order is age order.
                del self._ids[oldest]
            if delivery_id in self._ids:
                return False
            self._ids[delivery_id] = now_s
            return True

    def forget(self, delivery_id):
        """Forget `delivery_id`, so a retry after a failed handler runs it."""
        with self._lock:
            self._ids.pop(delivery_id, None)
