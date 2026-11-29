"""Storage in headless Chrome (desktop and phone): Server status → Storage
(disk, uploads, growth, the biggest users of space), the red banner on SITE
OWNER pages and the "uploads are paused" message while the (pretend) disk is
nearly full, and GIFs as looping MP4s: the GIF picker's previews and a posted
GIPHY link playing as a muted looping video (and, with "reduce motion", the
still until hovered). Fails on JavaScript errors and CSP violations; saves
screenshots D0-*.png.

Needs the server with OUTHOUSE_TEST_HOOKS=1 (the pretend-disk hook),
GIPHY_API_KEY=mock-giphy-key, GIPHY_API_URL and MEDIA_PROXY_ALLOW_ORIGINS
pointing at ci/media_mock.py (8094), and a site owner: OWNER_USER (default
carolui, made by ci/ui_test.py) signs in with password123, or is registered
when this runs on a new database. Polls with page.evaluate (the CSP blocks
wait_for_function's eval).

    BASE=http://127.0.0.1:8080 SHOTS=/tmp/ui-shots python3 ci/ui_storage.py
"""

import json
import os
import struct
import sys
import time
import urllib.error
import urllib.request
import uuid
import zlib

from playwright.sync_api import sync_playwright

BASE = os.environ.get("BASE", "http://127.0.0.1:8080")
SHOTS = os.environ.get("SHOTS", "/tmp/ui-shots")
OWNER_USER = os.environ.get("OWNER_USER", "carolui")
os.makedirs(SHOTS, exist_ok=True)
DESKTOP = {"viewport": {"width": 1280, "height": 860}}
PHONE = {"viewport": {"width": 390, "height": 844}, "is_mobile": True, "has_touch": True}
RUN = int(str(int(time.time()))[-5:])
problems = []
ip_n = [0]


def request(method, path, body=None, token=None, raw=None, ctype="application/json", ok=True):
    req = urllib.request.Request(BASE + path, method=method)
    req.add_header("Content-Type", ctype)
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    ip_n[0] += 1
    req.add_header("X-Forwarded-For", f"198.18.{RUN % 200 + 30}.{ip_n[0] % 250 + 1}")
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    try:
        with urllib.request.urlopen(req, data) as res:
            text = res.read().decode()
            return json.loads(text) if text else None
    except urllib.error.HTTPError as e:
        if not ok:
            return json.loads(e.read().decode() or "{}")
        sys.exit(f"{method} {path} -> {e.code}: {e.read().decode()}")


def api(method, path, body=None, token=None, ok=True):
    return request(method, path, body, token, ok=ok)


def upload(path, token, fields, files):
    boundary = uuid.uuid4().hex
    out = b""
    for k, v in fields.items():
        out += f"--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n".encode()
    for name, (filename, data, ctype) in files.items():
        out += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n"
                f"Content-Type: {ctype}\r\n\r\n").encode() + data + b"\r\n"
    out += f"--{boundary}--\r\n".encode()
    return request("POST", path, token=token, raw=out, ctype=f"multipart/form-data; boundary={boundary}")


def png(w, h, colour_at):
    rows = b"".join(b"\x00" + b"".join(bytes(colour_at(x, y)) for x in range(w)) for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"tEXt", b"Comment\x00holiday") + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def owner_token():
    r = api("POST", "/api/auth/login", {"username": OWNER_USER, "password": "password123"}, ok=False)
    if r.get("token"):
        return r["token"]
    return api("POST", "/api/auth/register", {"username": OWNER_USER, "email": f"{OWNER_USER}@example.test", "password": "password123",
                                              "birth_date": "1990-01-01", "display_name": "Carol"})["token"]


def disk(free_gb):
    return api("POST", "/api/safety/storage/test-disk", {"total_gb": 250, "free_gb": free_gb}, OWNER)


def until(pg, expr, timeout=20, what=None):
    end = time.time() + timeout
    while time.time() < end:
        if pg.evaluate(expr):
            return
        time.sleep(0.2)
    raise AssertionError(f"timed out waiting for {what or expr}")


def shot(pg, name):
    pg.screenshot(path=f"{SHOTS}/{name}.png")
    print(f"saved {SHOTS}/{name}.png")


OWNER = owner_token()
assert api("GET", "/api/users/@me/site-owner", None, OWNER)["site_owner"], f"{OWNER_USER} isn't the site owner"
disk(160)
g = api("POST", "/api/guilds", {"name": f"Holiday Snaps {RUN}"}, OWNER)
CH = api("POST", f"/api/guilds/{g['id']}/channels", {"name": "gifs-and-photos"}, OWNER)["id"]
for i, c in enumerate([(255, 140, 60), (90, 160, 255)]):
    upload(f"/api/channels/{CH}/messages/upload", OWNER, {"content": f"photo {i + 1}"},
           {"files": (f"photo{i}.png", png(320, 200, lambda x, y, c=c: (c[0], (c[1] + y) % 256, (c[2] + x) % 256)), "image/png")})
gifs = api("GET", f"/api/gifs?q=dance{RUN}", None, OWNER)
assert gifs and all(x.get("preview_mp4", "").startswith("/api/media/") for x in gifs), gifs
posted = api("POST", f"/api/channels/{CH}/messages", {"content": gifs[0]["url"]}, OWNER)
for _ in range(50):
    msgs = api("GET", f"/api/channels/{CH}/messages?limit=10", None, OWNER)
    m = next((x for x in msgs if x["id"] == posted["id"]), None)
    if m and m["embeds"]:
        break
    time.sleep(0.2)
assert m and m["embeds"][0]["kind"] == "gifv", m
api("POST", f"/api/channels/{CH}/messages", {"content": "That one's my favourite 🧻"}, OWNER)

COLLECT = """
window.__csp = [];
document.addEventListener('securitypolicyviolation', (e) => { window.__csp.push(`${e.effectiveDirective} blocked ${e.blockedURI || '(inline)'}`); });
"""
POSTED_PLAYING = f"""(() => {{ const v = document.querySelector('#msg-{posted["id"]} .embed-gifv video');
  return !!v && v.readyState >= 2 && !v.paused && v.currentTime > 0 && v.muted && v.loop && v.getAttribute('src').startsWith('/api/media/'); }})()"""
# Chrome pauses muted autoplay videos scrolled out of view, so the ones in
# view must play and every one must be an MP4 from us with a still poster.
PICKER_PLAYING = """(() => { const v = [...document.querySelectorAll('.gif-grid video.gif-pick')];
  const grid = document.querySelector('.gif-grid').getBoundingClientRect();
  const seen = v.filter((x) => x.getBoundingClientRect().bottom <= grid.bottom);
  return v.length === 6 && seen.length >= 2 && seen.every((x) => x.readyState >= 2 && !x.paused && x.currentTime > 0)
    && v.every((x) => x.getAttribute('src').startsWith('/api/media/') && (x.getAttribute('poster') || '').startsWith('/api/media/')); })()"""


def open_page(browser, kind, label, **ctx):
    context = browser.new_context(**kind, **ctx)
    pg = context.new_page()
    pg.on("pageerror", lambda e: problems.append(f"[{label}] page error: {e}"))
    pg.on("console", lambda m: m.type == "error" and "favicon" not in m.text and "status of 507" not in m.text
          and "Failed to load resource" not in m.text and problems.append(f"[{label}] console: {m.text}"))
    pg.add_init_script(COLLECT)
    pg.add_init_script(f"localStorage.setItem('outhouse_token', {json.dumps(OWNER)}); localStorage.setItem('outhouse_guild', {json.dumps(g['id'])}); "
                       f"localStorage.setItem('outhouse_channel_{g['id']}', {json.dumps(CH)});")
    pg.goto(BASE + "/app")
    pg.wait_for_selector(f"#msg-{posted['id']}", timeout=20000)
    return context, pg


def storage_page(pg, label):
    until(pg, "typeof state !== 'undefined' && !!state.safety?.owner", what="the site owner check")
    pg.evaluate("openSafetyConsole('status')")
    pg.wait_for_selector(".st-section", timeout=15000)
    text = pg.inner_text(".st-section").lower()
    for want in ["storage", "used of", "uploaded files", "database", "media proxy cache", "growth", "photo clean-up", "safety stop"]:
        assert want in text, f"[{label}] Storage section lacks {want!r}: {text}"
    pg.click(".st-top-btn")
    pg.wait_for_selector(".st-top-list li", timeout=10000)
    assert pg.locator(".st-top-list").count() == 2, pg.inner_text(".st-top")
    assert pg.evaluate("[...document.querySelectorAll('.st-top-list')].every((l) => l.querySelectorAll('li').length >= 1 && l.querySelectorAll('li').length <= 10)")
    pg.evaluate("document.querySelector('.st-section').scrollIntoView({ block: 'start' })")
    pg.wait_for_timeout(300)
    shot(pg, f"D0-{label}-storage")


def check(browser, kind, label):
    context, pg = open_page(browser, kind, label)
    # The posted GIF: a muted looping MP4 through the proxy, playing.
    until(pg, POSTED_PLAYING, what="the posted GIF playing as video")
    assert pg.evaluate(f"document.querySelectorAll('#msg-{posted['id']} .embed-gifv video').length") == 1
    assert pg.evaluate(f"!document.querySelector('#msg-{posted['id']} .msg-text')"), "the GIPHY link text should be hidden like an image"
    pg.evaluate(f"document.querySelector('#msg-{posted['id']}').scrollIntoView({{ block: 'center' }})")
    pg.wait_for_timeout(600)
    shot(pg, f"D0-{label}-gif-posted")

    # The picker: MP4 previews, playing.
    if kind is PHONE:
        pg.click("#attach-btn")
        pg.click(".menu >> text=GIFs")
    else:
        pg.click("#gif-btn")
    pg.wait_for_selector(".gif-panel", timeout=5000)
    until(pg, PICKER_PLAYING, what="the picker's MP4 previews playing")
    pg.wait_for_timeout(400)
    shot(pg, f"D0-{label}-gif-picker")
    pg.keyboard.press("Escape")

    # Server status → Storage, with the biggest users of space.
    storage_page(pg, label)

    # Nearly out of space: the banner on SITE OWNER pages, and uploads say why.
    disk(3)
    pg.evaluate("document.querySelectorAll('dialog').forEach((d) => d.close())")
    pg.evaluate("openSafetyConsole('status')")
    pg.wait_for_selector(".st-section[data-level='stop'] .st-banner.bad", timeout=15000)
    assert "uploads are paused" in pg.inner_text(".st-section .st-banner").lower()
    pg.evaluate("document.querySelector('.st-section').scrollIntoView({ block: 'start' })")
    pg.wait_for_timeout(300)
    shot(pg, f"D0-{label}-storage-low")
    pg.click("dialog.safety-console [data-tab='open']") if kind is DESKTOP else pg.evaluate("openSafetyConsole('open')")
    pg.wait_for_selector(".st-banner-wrap .st-banner.bad", timeout=10000)
    pg.wait_for_timeout(300)
    shot(pg, f"D0-{label}-banner")
    pg.evaluate("document.querySelectorAll('dialog').forEach((d) => d.close())")
    pg.set_input_files("#file-input", files=[{"name": "beach.png", "mimeType": "image/png", "buffer": png(64, 40, lambda x, y: (40, 120 + y, 200))}])
    pg.wait_for_timeout(500)
    box = pg.locator("#composer-input")
    box.fill("one more from the beach")
    box.press("Enter")
    toast = pg.locator("#toast", has_text="nearly out of space")
    toast.first.wait_for(timeout=10000)
    pg.wait_for_timeout(300)
    shot(pg, f"D0-{label}-upload-paused")
    disk(160)

    violations = pg.evaluate("window.__csp")
    assert not violations, f"[{label}] CSP violations: {violations}"
    context.close()


def reduced_motion(browser):
    context, pg = open_page(browser, DESKTOP, "reduced", reduced_motion="reduce")
    sel = f"#msg-{posted['id']} .embed-gifv video"
    pg.wait_for_selector(sel, timeout=10000)
    until(pg, f"(() => {{ const v = document.querySelector('{sel}'); return v.paused && !v.autoplay && (v.getAttribute('poster') || '').startsWith('/api/media/'); }})()",
          what="a still GIF with reduce motion")
    pg.wait_for_timeout(800)
    assert pg.evaluate(f"document.querySelector('{sel}').paused"), "it shouldn't play by itself with reduce motion"
    pg.hover(sel)
    until(pg, f"(() => {{ const v = document.querySelector('{sel}'); return !v.paused && v.currentTime > 0; }})()", what="playing on hover")
    context.close()


with sync_playwright() as p:
    browser = p.chromium.launch()
    try:
        check(browser, DESKTOP, "desktop")
        check(browser, PHONE, "phone")
        reduced_motion(browser)
    finally:
        disk(160)
        browser.close()

if problems:
    print("\n".join(problems))
    sys.exit(1)
print("storage UI test passed")
