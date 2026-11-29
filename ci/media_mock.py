"""A stand-in for the remote sites behind the media proxy (link-preview
pictures, GIFs, videos) and for GIPHY's API, so CI can test
crates/server/src/media_proxy.rs and the GIF picker without the internet.

    python3 ci/media_mock.py [port]     (default 8094)

Pictures:  /ok.png /yt-thumb.png /card.png (real PNGs), /photo.jpg,
           /clip.mp4 (4 KB of "MP4"), /gifs/<id>.gif (real GIFs)
Refusals:  /page.html (text/html), /evil.svg (image/svg+xml), /svg-as-png
           (says image/png, is SVG), /lying.png (says image/png, is HTML),
           /big.png (16 MB PNG, over the 15 MB picture cap), /huge.mp4
           (Content-Length 40 MB), /redirect-private (302 to the LiveKit
           mock on 127.0.0.1:8098, which isn't an allowed origin),
           /redirect-loop (redirects forever), /redirect-ok (302 to /ok.png)
GIPHY:     /v1/gifs/trending and /v1/gifs/search?q=… (needs api_key), and
           GIPHY-style renditions /media/<id>/{200w.gif, 200w.mp4, 200w.webp,
           200w_s.gif, giphy.gif, giphy.mp4, giphy_s.gif, giphy-downsized-medium.gif}
           (the MP4/WebP/GIF from ci/fixtures/, made from the same frames, so
           the storage test can compare their sizes)
Test hooks: /__hits?path=/ok.png counts requests for a path; /__last gives
           the headers of the last request (no cookies, referer or client
           address must reach here).
"""

import json
import os
import struct
import sys
import zlib
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 8094
HITS = Counter()
LAST = {}


def png(w, h, colour_at):
    rows = b""
    for y in range(h):
        rows += b"\x00" + b"".join(bytes(colour_at(x, y)) for x in range(w))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


OK_PNG = png(8, 8, lambda x, y: (255, 107, 53))
# A 16:9 "video still": a dusk gradient with a darker band, like a thumbnail.
YT_THUMB = png(320, 180, lambda x, y: (40 + x // 4, 30 + y // 3, 90 + (x + y) // 6) if 60 < y < 120 else (20 + x // 6, 20, 40 + y // 2))
CARD_PNG = png(240, 126, lambda x, y: (255 - x // 2, 140 + y // 2, 60 + x // 3))
JPEG = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00" + b"\x00" * 200 + b"\xff\xd9"
MP4 = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2" + bytes(range(256)) * 16
SVG = b'<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><script>alert(1)</script></svg>'
HTML = b"<!doctype html><html><body><script>alert(document.domain)</script></body></html>"
GIF_COLOURS = {"a": (255, 107, 53), "b": (74, 222, 128), "c": (96, 165, 250), "d": (248, 113, 113), "e": (255, 179, 71), "f": (167, 139, 250)}


def gif(colour, w=40, h=30):
    """A real 2-frame GIF (w x h): diagonal stripes in two shades of `colour`
    that swap between frames. LZW with a clear code every 2 pixels keeps the
    codes 3 bits wide (simple, and valid)."""
    r, g, b = colour
    dark = (r * 6 // 10, g * 6 // 10, b * 6 // 10)
    head = b"GIF89a" + struct.pack("<HHBBB", w, h, 0x80, 0, 0) + bytes([r, g, b, *dark])
    loop = b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00"

    def frame(shift):
        pixels = [((x + y + shift) // 6) % 2 for y in range(h) for x in range(w)]
        codes = []
        for i in range(0, len(pixels), 2):
            codes.append(4)  # clear
            codes.extend(pixels[i:i + 2])
        codes.append(5)  # end
        bits, nbits, out = 0, 0, bytearray()
        for c in codes:
            bits |= c << nbits
            nbits += 3
            while nbits >= 8:
                out.append(bits & 0xFF)
                bits >>= 8
                nbits -= 8
        if nbits:
            out.append(bits & 0xFF)
        blocks = b"".join(bytes([len(out[i:i + 255])]) + bytes(out[i:i + 255]) for i in range(0, len(out), 255))
        return (b"\x21\xf9\x04\x04\x28\x00\x00\x00" + b"\x2c" + struct.pack("<HHHHB", 0, 0, w, h, 0)
                + b"\x02" + blocks + b"\x00")
    return head + loop + frame(0) + frame(3) + b"\x3b"


FIXTURES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures")


def fixture(name):
    with open(os.path.join(FIXTURES, name), "rb") as f:
        return f.read()


# One animation in three formats (ffmpeg, 200x150, 2 s): a real VP9 MP4
# (plays in the test's Chromium), an animated WebP and the GIF.
CLIP_MP4 = fixture("gif-clip.mp4")
CLIP_WEBP = fixture("gif-clip.webp")
CLIP_GIF = fixture("gif-clip.gif")
CLIP_STILL = fixture("gif-clip-still.gif")


def giphy_id(k):
    return f"mock{k}Gif{k.upper()}1"


def giphy_item(k, title, host):
    base = f"http://{host}/media/{giphy_id(k)}"
    return {"id": giphy_id(k), "title": title, "images": {
        "fixed_width": {"url": f"{base}/200w.gif", "mp4": f"{base}/200w.mp4", "webp": f"{base}/200w.webp", "width": "200", "height": "150"},
        "fixed_width_still": {"url": f"{base}/200w_s.gif", "width": "200", "height": "150"},
        "downsized_medium": {"url": f"{base}/giphy-downsized-medium.gif", "width": "200", "height": "150"},
        "original": {"url": f"{base}/giphy.gif", "mp4": f"{base}/giphy.mp4", "width": "200", "height": "150"}}}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, code, body, ctype, extra=None):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        # Must never reach the browser through the proxy.
        self.send_header("Set-Cookie", "tracker=1; Path=/")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_GET(self):
        url = urlparse(self.path)
        q = parse_qs(url.query)
        if url.path == "/__hits":
            return self.send(200, json.dumps(HITS[q.get("path", [""])[0]]).encode(), "application/json")
        if url.path == "/__last":
            return self.send(200, json.dumps(LAST).encode(), "application/json")
        HITS[url.path] += 1
        LAST.clear()
        LAST.update({k.lower(): v for k, v in self.headers.items()})
        LAST["path"] = self.path
        host = self.headers.get("Host", f"127.0.0.1:{PORT}")
        p = url.path
        if p == "/ok.png":
            return self.send(200, OK_PNG, "image/png")
        if p == "/yt-thumb.png":
            return self.send(200, YT_THUMB, "image/png")
        if p == "/card.png":
            return self.send(200, CARD_PNG, "image/png")
        if p == "/photo.jpg":
            return self.send(200, JPEG, "image/jpeg")
        if p == "/clip.mp4":
            return self.send(200, MP4, "video/mp4")
        if p.startswith("/gifs/") and p.endswith(".gif"):
            name = p[len("/gifs/"):-4]
            return self.send(200, gif(GIF_COLOURS.get(name, (200, 200, 200))), "image/gif")
        if p.startswith("/media/"):
            parts = p.split("/")
            if len(parts) == 4:
                gid, name = parts[2], parts[3]
                k = gid[4:5] if gid.startswith("mock") else ""
                if name == "200w.gif":
                    return self.send(200, gif(GIF_COLOURS.get(k, (200, 200, 200))), "image/gif")
                if name in ("200w.mp4", "giphy.mp4"):
                    return self.send(200, CLIP_MP4, "video/mp4")
                if name == "200w.webp":
                    return self.send(200, CLIP_WEBP, "image/webp")
                if name in ("200w_s.gif", "giphy_s.gif"):
                    return self.send(200, CLIP_STILL, "image/gif")
                if name in ("giphy.gif", "giphy-downsized-medium.gif"):
                    return self.send(200, CLIP_GIF, "image/gif")
        if p == "/page.html":
            return self.send(200, HTML, "text/html; charset=utf-8")
        if p == "/evil.svg":
            return self.send(200, SVG, "image/svg+xml")
        if p == "/svg-as-png":
            return self.send(200, SVG, "image/png")
        if p == "/lying.png":
            return self.send(200, HTML, "image/png")
        if p == "/big.png":
            return self.send(200, OK_PNG + b"\x00" * (16 * 1024 * 1024), "image/png")
        if p == "/huge.mp4":
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(40 * 1024 * 1024))
            self.end_headers()
            self.wfile.write(MP4)
            return
        if p == "/redirect-ok":
            return self.send(302, b"", "text/plain", {"Location": "/ok.png?via=redirect"})
        if p == "/redirect-private":
            return self.send(302, b"", "text/plain", {"Location": "http://127.0.0.1:8098/secret.png"})
        if p == "/redirect-metadata":
            return self.send(302, b"", "text/plain", {"Location": "http://169.254.169.254/latest/meta-data"})
        if p == "/redirect-loop":
            n = int(q.get("n", ["0"])[0])
            return self.send(302, b"", "text/plain", {"Location": f"/redirect-loop?n={n + 1}"})
        if p in ("/v1/gifs/trending", "/v1/gifs/search"):
            if q.get("api_key", [""])[0] != "mock-giphy-key":
                return self.send(403, b'{"message":"bad key"}', "application/json")
            words = q.get("q", ["trending"])[0]
            items = [giphy_item(k, f"{words} {k}", host) for k in "abcdef"]
            return self.send(200, json.dumps({"data": items}).encode(), "application/json")
        return self.send(404, b"not here", "text/plain")

    do_HEAD = do_GET


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
