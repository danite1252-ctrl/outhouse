"""No third-party requests from the browser (crates/server/src/media_proxy.rs),
in headless Chrome under the real Content-Security-Policy, desktop and phone:
the GIF picker (GIPHY through the server), a link preview card, a Wowhead
item card, a webhook embed, an old stored video link and a YouTube card. A
request collector (page.on("request")) fails the test on any request to
another origin, except YouTube's privacy-enhanced player after Play is
clicked (stubbed here, so nothing leaves the machine). Also fails on CSP
violations and JavaScript errors. Screenshots C0-*.png.

Needs the server with GIPHY_API_KEY=mock-giphy-key,
GIPHY_API_URL=http://127.0.0.1:8094, MEDIA_PROXY_ALLOW_ORIGINS=http://127.0.0.1:8094,
the WoW stand-in (ci/wow_mock.py on 8099, WOWHEAD_* pointing at it),
ci/media_mock.py on 8094, and DATABASE_URL (psql, for an "old" message).
Polls with page.evaluate (the CSP blocks wait_for_function's eval).

    BASE=http://127.0.0.1:8080 SHOTS=/tmp/ui-shots python3 ci/ui_media_proxy.py
"""

import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import urlparse

from playwright.sync_api import sync_playwright

BASE = os.environ.get("BASE", "http://127.0.0.1:8080")
SHOTS = os.environ.get("SHOTS", "/tmp/ui-shots")
MEDIA = os.environ.get("MEDIA", "http://127.0.0.1:8094")
DB = os.environ["DATABASE_URL"]
os.makedirs(SHOTS, exist_ok=True)
DESKTOP = {"viewport": {"width": 1280, "height": 860}}
PHONE = {"viewport": {"width": 390, "height": 844}, "is_mobile": True, "has_touch": True}
PLAYER = "https://www.youtube-nocookie.com"
RUN = int(str(int(time.time()))[-5:])
problems = []
ip_n = [0]


def api(method, path, body=None, token=None):
    req = urllib.request.Request(BASE + path, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    ip_n[0] += 1
    req.add_header("X-Forwarded-For", f"198.18.{RUN % 200 + 20}.{ip_n[0]}")
    data = json.dumps(body).encode() if body is not None else None
    try:
        with urllib.request.urlopen(req, data) as res:
            text = res.read().decode()
            return json.loads(text) if text else None
    except urllib.error.HTTPError as e:
        sys.exit(f"{method} {path} -> {e.code}: {e.read().decode()}")


def psql(sql):
    subprocess.run(["psql", DB, "-qc", sql], check=True)


for _ in range(60):
    try:
        urllib.request.urlopen(BASE + "/api/health")
        urllib.request.urlopen(MEDIA + "/__hits")
        break
    except Exception:
        time.sleep(1)

me = api("POST", "/api/auth/register", {"username": f"pxy{RUN}", "email": f"pxy{RUN}@example.test", "password": "password123",
                                        "birth_date": "1990-01-01", "display_name": "Privy"})
T = me["token"]
g = api("POST", "/api/guilds", {"name": "No Peeking"}, T)
chan = api("POST", f"/api/guilds/{g['id']}/channels", {"name": "media"}, T)
CH = chan["id"]

# A webhook post with a rich embed (picture, thumbnail, author icon) and a remote avatar.
hook = api("POST", f"/api/channels/{CH}/webhooks", {"name": "Raid News"}, T)
api("POST", f"/api/webhooks/{hook['id']}/{hook['token']}", {"username": "Raid News", "avatar_url": f"{MEDIA}/ok.png", "embeds": [{
    "title": "Molten Core tonight", "url": "https://news.example/mc", "description": "Bring fire resistance.",
    "color": 0xFF6B35, "image": {"url": f"{MEDIA}/card.png?hook={RUN}"}, "thumbnail": {"url": f"{MEDIA}/ok.png?t={RUN}"},
    "author": {"name": "Officer Bot", "icon_url": f"{MEDIA}/ok.png?a={RUN}"}}]})
# /item: a Wowhead card with its icon (WOWHEAD_ICON_URL, the WoW stand-in).
api("POST", f"/api/channels/{CH}/wow/item", {"query": "thunderfury"}, T)
# Messages saved before the proxy (raw third-party addresses in the database):
# a link preview with an og:image, a direct video link and a YouTube link.
old = api("POST", f"/api/channels/{CH}/messages", {"content": "look https://blog.example/post and https://youtu.be/dQw4w9WgXcQ"}, T)
psql(f"""INSERT INTO message_embeds (message_id, position, url, kind, title, description, site_name, image_url) VALUES
  ({old['id']}, 0, 'https://blog.example/post', 'link', 'Ten tips for a cleaner outhouse', 'Lime, ventilation and a good book.', 'The Blog', '{MEDIA}/card.png?blog={RUN}'),
  ({old['id']}, 1, 'https://youtu.be/dQw4w9WgXcQ', 'link', 'Never Gonna Give You Up', NULL, 'YouTube', '{MEDIA}/yt-thumb.png?yt={RUN}')""")
vid = api("POST", f"/api/channels/{CH}/messages", {"content": "clip https://clips.example/c.mp4"}, T)
psql(f"INSERT INTO message_embeds (message_id, position, url, kind, image_url) VALUES ({vid['id']}, 0, 'https://clips.example/c.mp4', 'video', '{MEDIA}/clip.mp4?v={RUN}')")
api("POST", f"/api/channels/{CH}/messages", {"content": "That's everything. 🧻"}, T)

base = urlparse(BASE)


def same_origin(url):
    u = urlparse(url)
    if u.scheme in ("data", "blob", "about", "chrome-extension"):
        return True
    return u.hostname == base.hostname and (u.port or 80) == (base.port or 80)


COLLECT = """
window.__csp = [];
document.addEventListener('securitypolicyviolation', (e) => {
  window.__csp.push(`${e.effectiveDirective} blocked ${e.blockedURI || '(inline)'}`);
});
"""


def until(pg, expr, timeout=20, what=None):
    end = time.time() + timeout
    while time.time() < end:
        if pg.evaluate(expr):
            return
        time.sleep(0.2)
    raise AssertionError(f"timed out waiting for {what or expr}")


def all_loaded(sel):
    return f"""(() => {{ const imgs = [...document.querySelectorAll({json.dumps(sel)})];
      return imgs.length > 0 && imgs.every((i) => i.complete && i.naturalWidth > 0); }})()"""


GIFS_READY = """(() => { const v = [...document.querySelectorAll('.gif-grid video.gif-pick')];
  return v.length === 6 && v.every((x) => x.readyState >= 2); })()"""


def shot(pg, name):
    pg.screenshot(path=f"{SHOTS}/{name}.png")


def check(kind, label):
    third = []
    clicked = {"play": False}
    pg = browser.new_page(**kind)
    pg.on("pageerror", lambda e: problems.append(f"[{label}] page error: {e}"))
    pg.on("console", lambda m: m.type == "error" and ("Content Security Policy" in m.text or "Refused to" in m.text)
          and problems.append(f"[{label}] console: {m.text}"))

    def on_request(req):
        if same_origin(req.url):
            return
        if clicked["play"] and req.url.startswith(PLAYER + "/"):
            return
        third.append(req.url)
    pg.on("request", on_request)
    # YouTube's player, stubbed: the click-to-load check never leaves this machine.
    pg.route(f"{PLAYER}/**", lambda r: r.fulfill(status=200, content_type="text/html",
                                                 body="<!doctype html><body style='margin:0;background:#000;color:#fff;font:16px sans-serif;display:grid;place-items:center;height:100vh'>YouTube player (test stand-in)</body>"))
    pg.add_init_script(COLLECT)
    pg.add_init_script(f"localStorage.setItem('outhouse_token', {json.dumps(T)}); localStorage.setItem('outhouse_guild', {json.dumps(g['id'])}); "
                       f"localStorage.setItem('outhouse_channel_{g['id']}', {json.dumps(CH)});")
    pg.goto(BASE + "/app")
    pg.wait_for_selector(f"#msg-{old['id']}", timeout=20000)
    # Link preview card, YouTube card, webhook embed, Wowhead card, video: pictures from us.
    until(pg, all_loaded(f"#msg-{old['id']} .embed img"), what="link preview pictures")
    until(pg, all_loaded("#messages .embed.rich img"), what="webhook embed pictures")
    until(pg, all_loaded("#messages .wow-embed img.wow-icon"), what="the Wowhead icon")
    srcs = pg.evaluate("[...document.querySelectorAll('#messages img, #messages video')].map((n) => n.getAttribute('src'))")
    assert srcs and all(s.startswith("/") and not s.startswith("//") for s in srcs), srcs
    assert any(s.startswith("/api/media/") for s in srcs), srcs
    assert pg.evaluate("document.querySelectorAll('#messages iframe').length") == 0, "an iframe loaded before Play"
    until(pg, "(() => { const v = document.querySelector('#messages .embed-image video'); return v && v.readyState >= 0 && v.getAttribute('src').startsWith('/api/media/'); })()",
          what="the video")
    # The cards: webhook embed, Wowhead item and link preview, all from our copies.
    # (The channel stays pinned to the bottom for 3 s while pictures load.)
    pg.wait_for_timeout(3300)
    pg.evaluate("document.querySelector('#messages .embed.rich').scrollIntoView({ block: 'start' })")
    pg.wait_for_timeout(400)
    shot(pg, f"C0-{label}-cards")
    card = pg.query_selector(f"#msg-{old['id']} .video-card")
    assert card, "no click-to-load card for the YouTube link"
    assert "loads from YouTube" in card.inner_text()
    card.scroll_into_view_if_needed()
    pg.wait_for_timeout(300)
    shot(pg, f"C0-{label}-video-card")
    if kind is DESKTOP:
        card.screenshot(path=f"{SHOTS}/C0-{label}-video-card-close.png")
    assert not third, f"[{label}] third-party requests before Play: {third}"

    # Play: only now YouTube's privacy-enhanced player, and nothing else.
    clicked["play"] = True
    card.query_selector(".ctl-play").click()
    pg.wait_for_selector(f"#msg-{old['id']} .video-card iframe", timeout=5000)
    src = pg.get_attribute(f"#msg-{old['id']} .video-card iframe", "src")
    assert src.startswith(f"{PLAYER}/embed/dQw4w9WgXcQ"), src
    pg.wait_for_timeout(500)
    shot(pg, f"C0-{label}-video-playing")
    clicked["play"] = False

    # The GIF picker: GIPHY through the server, pictures through the proxy.
    if kind is PHONE:
        # Phones: GIFs are in the composer's + menu.
        pg.click("#attach-btn")
        pg.click(".menu >> text=GIFs")
    else:
        pg.click("#gif-btn")
    pg.wait_for_selector(".gif-panel", timeout=5000)
    # Previews are looping MP4s (like Discord), their posters the first frame.
    until(pg, GIFS_READY, what="GIF previews")
    gsrcs = pg.evaluate("[...document.querySelectorAll('.gif-grid .gif-pick')].flatMap((n) => [n.getAttribute('src'), n.getAttribute('poster')].filter(Boolean))")
    assert len(gsrcs) == 12 and all(s.startswith("/api/media/") for s in gsrcs), gsrcs
    assert "Powered by GIPHY" in pg.inner_text(".gif-panel")
    pg.fill(".gif-panel input", "murloc")
    until(pg, "[...document.querySelectorAll('.gif-grid .gif-pick')].some((i) => (i.title || '').startsWith('murloc'))", what="GIF search results")
    until(pg, GIFS_READY, what="GIF search previews")
    pg.wait_for_timeout(300)
    shot(pg, f"C0-{label}-gif-picker")
    pg.keyboard.press("Escape")

    violations = pg.evaluate("window.__csp")
    assert not violations, f"[{label}] CSP violations: {violations}"
    assert not third, f"[{label}] third-party requests: {third}"
    pg.close()


with sync_playwright() as p:
    browser = p.chromium.launch()
    check(DESKTOP, "desktop")
    check(PHONE, "phone")
    browser.close()

if problems:
    print("\n".join(problems))
    sys.exit(1)
print("media proxy UI test passed: no third-party requests")
