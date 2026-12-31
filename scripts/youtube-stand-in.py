#!/usr/bin/env python3
"""A stand-in for YouTube, to try its link cards without asking YouTube anything.

    scripts/youtube-stand-in.py            # answers on http://127.0.0.1:7398
    YAPP_DEV_YOUTUBE=http://127.0.0.1:7398 scripts/sandbox.sh up

Or start a server with `--dev-youtube http://127.0.0.1:7398`.

It has these made-up videos (any other is "not found"):

    https://youtu.be/paper-boat1   with a picture
    https://youtu.be/long-title1   a very long title and channel, with markup
    https://youtu.be/no-picture1   without a picture
    https://youtu.be/is-private1   private: no card
    https://youtu.be/is-deleted1   gone: no card
"""

import base64
import json
import sys
from http.server import BaseHTTPRequestHandler
from socketserver import TCPServer
from urllib.parse import parse_qs, urlsplit

VIDEOS = {
    "paper-boat1": ("Fold a paper boat that really floats", "Slow Harbour Crafts"),
    "long-title1": (
        "The **complete** and unabridged <b>history</b> of folding boats out of paper, from the "
        "first one ever made to the one that crossed a lake, told in one very long breath",
        "The Slow Harbour Society for Paper, String and Other Things That Mostly Float",
    ),
    "no-picture1": ("Harbour sounds for an hour", "Slow Harbour Crafts"),
}

# 320 x 180, as YouTube's are: a paper boat.
PICTURE = base64.b64decode(
    """
    /9j/4AAQSkZJRgABAQAAAQABAAD/2wBDABIMDRANCxIQDhAUExIVGywdGxgYGzYnKSAsQDlEQz85Pj1HUGZXR0thTT0+
    WXlaYWltcnNyRVV9hnxvhWZwcm7/2wBDARMUFBsXGzQdHTRuST5Jbm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5ubm5u
    bm5ubm5ubm5ubm5ubm5ubm5ubm7/wAARCAC0AUADASIAAhEBAxEB/8QAGgABAAMBAQEAAAAAAAAAAAAAAAIEBQMBBv/E
    ADAQAQABAgMFBgcBAAMAAAAAAAABAgMEERVBUpGi0RIhMVFj4QUTFCJhZHEyIzSB/8QAGgEBAAMBAQEAAAAAAAAAAAAA
    AAECAwQFBv/EACQRAQACAgAGAwEBAQAAAAAAAAABAgMRBBMUITFRElKxQSJh/9oADAMBAAIRAxEAPwD6IBu5wAAAAAAA
    AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACIznKEeASiiqdjrRRFP8AfNJyX4rv/mHR
    XD7V5oqjxh4soV24nvjxTTidzqyLYdd4cQHWwAAAAAAAAAAAAAAAAAAAAAAAIiapiI8ZACYynIAAAAAAAdLMeMubrZ/z
    P9YcRMxjlpij/ToA812AAOF2Mq/6i6Xv9R/HN6mKZmkbcV41aQBqoAAAAAAAAAAAAAAAAAAAALODt51TXPhHdCtETVMR
    HjLSt0RboimNil51C9I3Khcjag7TGfc4zGU5FJ3Gi8anYAuoAAAAJW6uzV3+EoitqxaNSmJ1O4WRxouTT3T3w6Rcpna8
    6+G9Z8OuuSspEzlGcoTcpjbn/HOuuavxCaYLWnv2hFskQ8qntVTLwHoxGo1Dkmd9wBIAAAAAAAAAAAAAAAAAAA9ppmqq
    KY8ZBYwdvOqa58I7oW0bdEW6IpjYkwtO5b1jUKKFyNqZMZxkiJ1KZjcOITGU5Doc4AAAAAAAAAAAAAAAAAAAAAAAAAAA
    AAAAAs4O3nM3J2d0K9NM1VRTHjLSopiiiKY8IUvOo0vSNzt6AyaqICEoXI2oO0xnDjMZTk1pPbTG8d9gDRQAAAAAAAAA
    AAAAAAAAAAAAAABC9XVbtzVTT25jZmp6n6XMvsvH4b5VfzKI+yqe/wDEsM03rG6y7OEjFefheO7rqfpcxqfpcygOXn39
    vR6PD9f1f1P0uY1P0uZQDn39nR4fr+tKz8Xi1X2psdqdn3ezvr/63P7MYROW8/1aOFxR4j9bOv8A63P7Gv8A63P7MYRz
    LezpsXpc179fn9jXv1+f2Y4n52R0+P02Ne/X5/ZGr432p/6/P7MkTGS0f1E8Nin+NXWvQ5/Y1r0Of2ZQtzr+1ekw+v1q
    616HP7Gtehz+zKDnX9nSYfX61da9Dn9l/C3qr9mLldv5fa8Izz7vNkfDcH9Td7dcf8VE9/5nybrowze3e0uDiq4qT8aR
    3AG7jAAAAAAAAfP67idy1wnqa7idy1wnqzRfUM9y0tdxO5a4T1NdxO5a4T1Zoag3LS13E7lrhPU13E7lrhPVmhqDctLX
    cTuWuE9TXcTuWuE9WaGoNy0tdxO5a4T1NdxO5a4T1Zoag3LS13E7lrhPV5X8bxFdE01W7UxMZT3T1Zwagi0x3hoWrkXa
    O1HjtjydGdZuzarz2bYaETFURMTnEvNz4uXbt4fQcJxHOp38w9AYOsAAABTAWVAAAAHlVUUxnL1wrq7U/jY1w4+Zb/jl
    4riIw07eZ8L1n4xfs2qbdFu1FNP4nqnruJ3LXCerNHpfGIeBNpmdy0tdxO5a4T1NdxO5a4T1Zoag3LS13E7lrhPU13E7
    lrhPVmhqDctLXcTuWuE9TXcTuWuE9WaGoNy0tdxO5a4T1NdxO5a4T1Zoag3LS13E7lrhPU13E7lrhPVmhqDcgCUAAAAA
    AAAAADvhb3YnsVT9s+H4lwFb0i9dS0xZbYrxarUFS3i+zREV0zMxtS+sp3KuLzZ4fJE+Hu143DMbmyyK31lO5VxPrKdy
    ricjJ6T1mD7fqyK31lO5VxPrKdyeJyMno6zB9v1AQ+dHlJ86PKU8jJ6V6vD9kxD50eUnzo8pORk9HV4fsmIfOjyl5N3u
    7oykjBk9E8ZhiN/Iu15/bH/rmD0aUildQ8PNltlvNpAFmYAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
    AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAD/9k=
    """
)


class StandIn(BaseHTTPRequestHandler):
    def do_GET(self):
        asked = urlsplit(self.path)
        if asked.path == "/oembed":
            page = parse_qs(asked.query).get("url", [""])[0]
            return self.about(parse_qs(urlsplit(page).query).get("v", [""])[0])
        for video in VIDEOS:
            if asked.path == f"/vi/{video}/mqdefault.jpg" and video != "no-picture1":
                return self.answer(200, "image/jpeg", PICTURE)
        return self.answer(404, "text/plain", b"Not Found")

    def about(self, video):
        if video == "is-private1":
            return self.answer(401, "text/plain", b"Unauthorized")
        if video not in VIDEOS:
            return self.answer(404, "text/plain", b"Not Found")
        title, channel = VIDEOS[video]
        said = {"title": title, "author_name": channel, "provider_name": "YouTube"}
        return self.answer(200, "application/json", json.dumps(said).encode())

    def answer(self, status, kind, data):
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 7398
    # Not HTTPServer: it looks up this computer's name first, which can take half a minute.
    TCPServer.allow_reuse_address = True
    with TCPServer(("127.0.0.1", port), StandIn) as server:
        print(f"YouTube's stand-in: http://127.0.0.1:{port}", flush=True)
        server.serve_forever()
