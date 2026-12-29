#!/usr/bin/env python3
"""A stand-in for GitHub's API, to try link cards without asking GitHub anything.

    scripts/github-stand-in.py            # answers on http://127.0.0.1:7399
    YAPP_DEV_GITHUB_API=http://127.0.0.1:7399 scripts/sandbox.sh up

Or start a server with `--dev-github-api http://127.0.0.1:7399`.

It has these, all in acme/app (any other link is "not found"), and answers for a pull
request's number as an issue too, as GitHub does: set acme/app for a channel to try #412.

    https://github.com/acme/app/pull/412           open
    https://github.com/acme/app/pull/413           a draft, with markup in its title
    https://github.com/acme/app/issues/7           open, assigned to two people
    https://github.com/acme/app/actions/runs/9001  running
    https://github.com/acme/app/commit/1a2b3c4
    https://github.com/acme/app/releases/tag/v1.2.0
    https://github.com/acme/app/blob/main/src/login.rs#L3-L8

Change one, or use up the hour's requests (0 brings them back after a minute):

    curl -X POST http://127.0.0.1:7399/set/pulls/412/merged
    curl -X POST http://127.0.0.1:7399/set/runs/9001/failure
    curl -X POST http://127.0.0.1:7399/used-up/1

A pull request can be open, draft, merged or closed; an issue open, completed or
not_planned; a run in_progress or how it ended (success, failure, cancelled, ...).
Any of them can be gone (made private, or deleted).
"""

import base64
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

PAGE = "https://github.com/acme/app"
REPOSITORY = {"full_name": "acme/app", "private": False}
state = {
    "pulls/412": "open",
    "pulls/413": "draft",
    "issues/7": "open",
    "runs/9001": "in_progress",
}
used_up = False

COMMIT = "1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d"
LOGIN = '''use crate::session::Session;

/// Sign in, or say why not.
pub fn log_in(name: &str, password: &str) -> Result<Session, Refused> {
    let account = find(name).ok_or(Refused)?;
    account.check(password)?;
    Ok(Session::of(account))
}
'''
# What goes by a name and never changes here.
NAMED = {
    "commits/1a2b3c4?per_page=1": {
        "sha": COMMIT,
        "html_url": f"{PAGE}/commit/{COMMIT}",
        "commit": {"message": "Make the login faster\n\nIt was slow.", "author": {"name": "Ana"}},
        "author": {"login": "ana"},
    },
    "releases/tags/v1.2.0": {
        "tag_name": "v1.2.0",
        "name": "Faster login",
        "draft": False,
        "prerelease": False,
        "html_url": f"{PAGE}/releases/tag/v1.2.0",
        "author": {"login": "ana"},
    },
    "contents/src/login.rs?ref=main": {
        "html_url": f"{PAGE}/blob/main/src/login.rs",
        "encoding": "base64",
        "content": base64.encodebytes(LOGIN.encode()).decode(),
    },
}


def item(key):
    """What the API says of `key` now; None if it isn't there."""
    if key.startswith("issues/") and key.replace("issues/", "pulls/") in state:
        pull = item(key.replace("issues/", "pulls/"))
        return pull and {**pull, "pull_request": {"merged_at": pull["merged_at"]}}
    now = state.get(key)
    if now in (None, "gone"):
        return None
    kind, number = key.split("/")
    number = int(number)
    if kind == "pulls":
        title = "Make the login faster" if number == 412 else "**Bold** <b>not markup</b> @everyone"
        return {
            "number": number,
            "title": title,
            "state": "open" if now in ("open", "draft") else "closed",
            "draft": now == "draft",
            "merged_at": "2026-12-22T14:00:00Z" if now == "merged" else None,
            "assignees": [],
            "html_url": f"{PAGE}/pull/{number}",
            "base": {"repo": REPOSITORY},
        }
    if kind == "issues":
        return {
            "number": number,
            "title": "Signing in twice shows an empty window",
            "state": "open" if now == "open" else "closed",
            "state_reason": None if now == "open" else now,
            "assignees": [{"login": "ana"}, {"login": "ben"}],
            "html_url": f"{PAGE}/issues/{number}",
        }
    ended = now != "in_progress"
    return {
        "id": number,
        "run_number": 77,
        "name": "CI",
        "display_title": "Make the login faster",
        "status": "completed" if ended else now,
        "conclusion": now if ended else None,
        "head_branch": "faster-login",
        "html_url": f"{PAGE}/actions/runs/{number}",
        "repository": REPOSITORY,
    }


class StandIn(BaseHTTPRequestHandler):
    def do_GET(self):
        if used_up:
            headers = {"x-ratelimit-remaining": 0, "x-ratelimit-reset": int(time.time()) + 60}
            return self.answer(403, {"message": "API rate limit exceeded"}, headers)
        key = self.path.removeprefix("/repos/acme/app/").replace("actions/runs/", "runs/")
        found = NAMED.get(key) or item(key)
        return self.answer(200 if found else 404, found or {"message": "Not Found"})

    def do_POST(self):
        global used_up
        parts = self.path.strip("/").split("/")
        if len(parts) == 2 and parts[0] == "used-up":
            used_up = parts[1] != "0"
        elif len(parts) == 4 and parts[0] == "set" and "/".join(parts[1:3]) in state:
            state["/".join(parts[1:3])] = parts[3]
        else:
            return self.answer(404, {"message": "Not Found"})
        return self.answer(200, {"state": state, "used_up": used_up})

    def answer(self, status, body, headers=None):
        data = json.dumps(body).encode()
        self.send_response(status)
        for name, value in (headers or {}).items():
            self.send_header(name, str(value))
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 7399
    print(f"GitHub's stand-in: http://127.0.0.1:{port}")
    HTTPServer(("127.0.0.1", port), StandIn).serve_forever()
