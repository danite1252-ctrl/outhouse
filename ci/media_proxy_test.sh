#!/usr/bin/env bash
# The media proxy (crates/server/src/media_proxy.rs): remote pictures and
# videos only ever reach browsers through this server.
#
# Run from ci/smoke.sh, or on its own against a local server started with
#   MEDIA_PROXY_ALLOW_ORIGINS=http://127.0.0.1:8094 GIPHY_API_KEY=mock-giphy-key
#   GIPHY_API_URL=http://127.0.0.1:8094 (and the WoW stand-in on 8099)
# and ci/media_mock.py on 8094:
#   BASE=http://127.0.0.1:8080 OWNER_TOKEN=<site owner's token> bash ci/media_proxy_test.sh
set -euo pipefail
trap 'echo "media proxy test failed at line $LINENO"' ERR

BASE=${BASE:-http://127.0.0.1:8080}
MEDIA=${MEDIA:-http://127.0.0.1:8094}
TOKEN=${OWNER_TOKEN:?set OWNER_TOKEN to the site owner token}
RUN=$(date +%s | tail -c 6); RUN=$((10#$RUN))

call() {
  local method=$1 path=$2 body=${3:-}
  local args=(-sS -X "$method" -o /tmp/body -w "%{http_code}" -H "Content-Type: application/json")
  [ -n "$TOKEN" ] && args+=(-H "Authorization: Bearer $TOKEN")
  [ -n "$body" ] && args+=(-d "$body")
  local code
  code=$(curl "${args[@]}" "$BASE$path")
  if [[ "$code" != 2* ]]; then echo "FAILED: $method $path -> $code"; cat /tmp/body; echo; exit 1; fi
  cat /tmp/body
}
# sign URL -> the proxied address
sign() { call POST /api/media/sign "$(jq -cn --arg u "$1" '{urls: [$u]}')" | jq -r '.urls[0]'; }
# status PATH [curl args...] -> HTTP status of a GET (headers in /tmp/media-h.out, body in /tmp/media-b.out)
status() { local p=$1; shift; curl -sS -o /tmp/media-b.out -D /tmp/media-h.out -w '%{http_code}' "$@" "$BASE$p"; }
expect() { # expect CODE URL-TO-SIGN WHY
  local got; got=$(status "$(sign "$2")")
  [ "$got" = "$1" ] || { echo "expected $1 for $2 ($3), got $got:"; cat /tmp/media-b.out; echo; exit 1; }
}
hits() { curl -fsS "$MEDIA/__hits?path=$1"; }
header() { grep -i "^$1:" /tmp/media-h.out | head -1 | cut -d: -f2- | tr -d '\r' | sed 's/^ //'; }

for _ in $(seq 1 20); do curl -fsS "$MEDIA/__hits" >/dev/null 2>&1 && break; sleep 0.5; done

echo "-- signing: proxied addresses, local paths kept, scripts dropped"
call POST /api/media/sign '{"urls":["'"$MEDIA"'/ok.png","/files/abc/x.png","javascript:alert(1)","//evil.example/x.png","data:image/png;base64,AA"]}' \
  | jq -e '(.urls[0] | startswith("/api/media/") and contains("ok.png")) and .urls[1] == "/files/abc/x.png" and .urls[2] == null and .urls[3] == null and .urls[4] == null' >/dev/null
[ "$(TOKEN="" curl -s -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' -d '{"urls":[]}' "$BASE/api/media/sign")" = 401 ]

echo "-- a picture through the proxy: the right headers, nothing of the visitor's sent upstream"
# A new address each run (the cache outlives a server restart).
OK=$(sign "$MEDIA/ok.png?run=$RUN")
code=$(status "$OK" -H "Referer: https://secret.example/page" -H "Cookie: session=abc" -H "X-Forwarded-For: 203.0.113.9" -H "Authorization: Bearer $TOKEN")
[ "$code" = 200 ]
[ "$(header content-type)" = image/png ]
[ "$(header x-content-type-options)" = nosniff ]
header content-security-policy | grep -q "default-src 'none'"
header content-disposition | grep -q '^inline'
header cache-control | grep -q immutable
[ -n "$(header etag)" ]
! grep -qi '^set-cookie:' /tmp/media-h.out
LAST=$(curl -fsS "$MEDIA/__last")
cmp -s /tmp/media-b.out <(curl -fsS "$MEDIA/ok.png")
jq -e '(.["user-agent"] | contains("OuthouseMediaProxy")) and .referer == null and .cookie == null and .authorization == null
       and .["x-forwarded-for"] == null and .["x-real-ip"] == null and .forwarded == null' <<<"$LAST" >/dev/null \
  || { echo "the upstream saw: $LAST"; exit 1; }
echo "-- the second time it comes from the cache (one fetch), and If-None-Match gets 304"
BEFORE=$(hits /ok.png)
[ "$(status "$OK")" = 200 ]
[ "$(hits /ok.png)" = "$BEFORE" ]
ETAG=$(curl -sS -D - -o /dev/null "$BASE$OK" | grep -i '^etag:' | cut -d: -f2- | tr -d '\r ')
[ "$(status "$OK" -H "If-None-Match: $ETAG")" = 304 ]

echo "-- unsigned, wrongly signed or tampered addresses: 403"
SIG=$(echo "$OK" | sed -E 's#^/api/media/([^?]+)\?.*#\1#')
[ "$(status "/api/media/AAAAAAAAAAAAAAAAAAAAAAAA?u=$(jq -rn --arg v "$MEDIA/ok.png" '$v|@uri')")" = 403 ]
[ "$(status "/api/media/$SIG?u=$(jq -rn --arg v "$MEDIA/photo.jpg" '$v|@uri')")" = 403 ]
[ "$(status "/api/media/$SIG")" = 403 ]
[ "$(status "/api/media/$SIG?u=")" = 403 ]
[ "$(hits /photo.jpg)" = 0 ]

echo "-- SSRF: private, loopback, link-local and metadata addresses, http, odd ports, user names: refused"
expect 403 "https://127.0.0.1/x.png" "loopback"
expect 403 "https://[::1]/x.png" "IPv6 loopback"
expect 403 "https://10.0.0.1/x.png" "private"
expect 403 "https://192.168.1.1/x.png" "private"
expect 403 "https://169.254.169.254/latest/meta-data" "cloud metadata"
expect 403 "https://100.64.0.1/x.png" "CGNAT"
expect 403 "https://[fd00::1]/x.png" "IPv6 unique local"
expect 403 "https://[::ffff:127.0.0.1]/x.png" "IPv4-mapped loopback"
expect 403 "https://localhost/x.png" "a name for loopback"
expect 403 "http://127.0.0.1:8098/x.png" "plain http to a host that isn't allowed"
expect 403 "http://img.example/x.png" "plain http"
expect 403 "https://img.example:8443/x.png" "not port 443"
expect 403 "https://user:pass@img.example/x.png" "user name and password"
echo "-- redirects are checked at every hop (at most 3)"
expect 403 "$MEDIA/redirect-private" "redirect to a private address"
expect 403 "$MEDIA/redirect-metadata" "redirect to cloud metadata"
BEFORE=$(hits /redirect-loop)
expect 502 "$MEDIA/redirect-loop?n=$RUN" "too many redirects"
[ "$(hits /redirect-loop)" = $((BEFORE + 4)) ]
expect 200 "$MEDIA/redirect-ok?run=$RUN" "a redirect to a picture"
[ "$(header content-type)" = image/png ]

echo "-- only pictures and videos (decided from the first bytes): HTML and SVG never"
expect 415 "$MEDIA/page.html" "HTML"
expect 415 "$MEDIA/evil.svg" "SVG"
expect 415 "$MEDIA/svg-as-png" "SVG calling itself PNG"
expect 415 "$MEDIA/lying.png" "HTML calling itself PNG"
echo "-- size caps (15 MB pictures, 30 MB GIFs and videos)"
expect 413 "$MEDIA/big.png" "16 MB picture"
expect 413 "$MEDIA/huge.mp4" "40 MB video"
echo "-- a failure is remembered for a while (no refetching)"
BEFORE=$(hits /page.html)
expect 415 "$MEDIA/page.html" "HTML again"
[ "$(hits /page.html)" = "$BEFORE" ]

echo "-- videos: byte ranges"
CLIP=$(sign "$MEDIA/clip.mp4?run=$RUN")
[ "$(status "$CLIP")" = 200 ]; [ "$(header content-type)" = video/mp4 ]; [ "$(header accept-ranges)" = bytes ]
SIZE=$(stat -c %s /tmp/media-b.out)
[ "$(status "$CLIP" -H 'Range: bytes=0-99')" = 206 ]
[ "$(header content-range)" = "bytes 0-99/$SIZE" ]; [ "$(stat -c %s /tmp/media-b.out)" = 100 ]
[ "$(status "$CLIP" -H 'Range: bytes=-10')" = 206 ]; [ "$(stat -c %s /tmp/media-b.out)" = 10 ]
[ "$(status "$CLIP" -H "Range: bytes=$SIZE-")" = 416 ]

echo "-- GIF search through the server: only proxied pictures"
GIFS=$(call GET "/api/gifs?q=murloc")
jq -e 'length == 6 and all(.[]; (.preview_url | startswith("/api/media/")) and (.preview_url | contains("giphy") | not))' <<<"$GIFS" >/dev/null
[ "$(hits /v1/gifs/search)" -ge 1 ]
[ "$(status "$(jq -r '.[0].preview_url' <<<"$GIFS")")" = 200 ]; [ "$(header content-type)" = image/gif ]
call GET "/api/gifs" | jq -e 'length == 6 and all(.[]; .preview_url | startswith("/api/media/"))' >/dev/null

echo "-- embeds from webhooks, bots and /item: only same-origin pictures; saved with the original addresses"
G=$(call POST /api/guilds '{"name":"Proxy '"$RUN"'"}' | jq -r .id)
CH=$(call POST "/api/guilds/$G/channels" '{"name":"pictures"}' | jq -r .id)
W=$(call POST "/api/channels/$CH/webhooks" '{"name":"Feeder"}')
WID=$(jq -r .id <<<"$W"); WTOK=$(jq -r .token <<<"$W")
HOOK=$(TOKEN="" call POST "/api/webhooks/$WID/$WTOK?wait=true" '{"content":"news","avatar_url":"'"$MEDIA"'/ok.png","embeds":[{"title":"Patch notes","url":"https://news.example/patch",
  "image":{"url":"'"$MEDIA"'/card.png"},"thumbnail":{"url":"https://cdn.example/t.png"},"author":{"name":"Newsbot","icon_url":"https://cdn.example/a.png"}}]}')
jq -e '(.author_avatar_url | startswith("/api/media/")) and (.embeds[0] | (.image_url | startswith("/api/media/")) and (.thumbnail_url | startswith("/api/media/"))
       and (.author_icon_url | startswith("/api/media/")) and .url == "https://news.example/patch")' <<<"$HOOK" >/dev/null
HOOK_ID=$(jq -r .id <<<"$HOOK")
[ "$(psql "$DATABASE_URL" -tAc "SELECT image_url || ' ' || thumbnail_url FROM message_embeds WHERE message_id = $HOOK_ID")" = "$MEDIA/card.png https://cdn.example/t.png" ]
# Messages saved before the proxy existed (raw third-party addresses in the
# database) come out proxied too: rewritten when read, not migrated.
OLD=$(call POST "/api/channels/$CH/messages" '{"content":"watch https://www.youtube.com/watch?v=dQw4w9WgXcQ"}' | jq -r .id)
psql "$DATABASE_URL" -qc "INSERT INTO message_embeds (message_id, position, url, kind, title, site_name, image_url) VALUES
  ($OLD, 0, 'https://www.youtube.com/watch?v=dQw4w9WgXcQ', 'link', 'A video', 'YouTube', NULL),
  ($OLD, 1, 'https://clips.example/c.mp4', 'video', NULL, NULL, '$MEDIA/clip.mp4'),
  ($OLD, 2, 'https://pics.example/p', 'image', NULL, NULL, 'https://pics.example/p.jpg'),
  ($OLD, 3, 'https://news.example/a', 'link', 'Old news', 'News', 'https://news.example/og.png')"
call GET "/api/channels/$CH/messages" | jq -e --arg id "$OLD" '.[] | select(.id == $id) | .embeds | length == 4
  and (.[0].image_url | startswith("/api/media/") and contains("i.ytimg.com")) and all(.[1:][]; .image_url | startswith("/api/media/"))
  and .[0].url == "https://www.youtube.com/watch?v=dQw4w9WgXcQ"' >/dev/null
call POST "/api/channels/$CH/wow/item" '{"query":"thunderfury"}' | jq -e '.embeds[0].thumbnail_url | startswith("/api/media/") and contains("inv_sword_39")' >/dev/null
ICON=$(call GET "/api/channels/$CH/messages" | jq -r '[.[] | .embeds[] | select(.kind == "wow-item") | .thumbnail_url][0]')
[ "$(status "$ICON")" = 200 ]; [ "$(header content-type)" = image/png ]
# Every picture address in the channel is a path on this site (no other site, no //host).
call GET "/api/channels/$CH/messages" | jq -e '[.[] | (.author_avatar_url // empty), (.embeds[] | .image_url, .thumbnail_url, .author_icon_url | select(. != null))]
  | length >= 8 and all(.[]; test("^/[^/]"))' >/dev/null
# Forwarding keeps the original addresses in the copy, and readers get proxied ones.
FWD=$(call POST "/api/channels/$CH/messages/$HOOK_ID/forward" '{"destinations":["'"$CH"'"]}' | jq '.[0]')
jq -e '.forward.embeds[0].image_url | startswith("/api/media/")' <<<"$FWD" >/dev/null
FID=$(jq -r .id <<<"$FWD")
psql "$DATABASE_URL" -tAc "SELECT forward::text FROM messages WHERE id = $FID" | grep -qF "$MEDIA/card.png"
psql "$DATABASE_URL" -tAc "SELECT forward::text FROM messages WHERE id = $FID" | grep -qv "/api/media/"

echo "-- the site owner's Server status shows the proxy"
call GET /api/safety/server-status | jq -e '.media_proxy | .fetched >= 5 and .hits >= 2 and .refused >= 5 and .cache_files >= 3 and .cache_bytes > 0 and .cache_limit_bytes > 0' >/dev/null
echo "-- the page's policy: no other sites for pictures, video or connections"
CSP=$(curl -sSI "$BASE/app" | grep -i '^content-security-policy:' | tr -d '\r')
grep -q "img-src 'self' data: blob:;" <<<"$CSP"
grep -q "media-src 'self' blob:;" <<<"$CSP"
! grep -qE "(img|media)-src[^;]*https:" <<<"$CSP"
grep -q "frame-src outhouse: https://www.youtube-nocookie.com" <<<"$CSP"
echo "media proxy test passed"
