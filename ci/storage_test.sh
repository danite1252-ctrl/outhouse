#!/usr/bin/env bash
# Storage (crates/server/src/storage.rs, photos.rs, api/gifs.rs): Server
# status → Storage (shape, site owner only, the logged "biggest users" look),
# photos stored without EXIF/GPS and upright (and big JPEGs smaller only when
# that saves 30%), GIFs as MP4 like Discord, and the low-disk safety stop:
# uploads 507 while text, evidence and the media proxy keep working, one
# alert per threshold crossing (email in MAIL_DIR, the ntfy stand-in), and
# recovery. ci/smoke.sh runs it last; it can also run on its own:
#
#   BASE=http://127.0.0.1:8080 DATABASE_URL=... OWNER_TOKEN=<site owner's token> \
#   MAIL_DIR=/tmp/outhouse-mail PUSH=http://127.0.0.1:8097 MEDIA=http://127.0.0.1:8094 \
#   UPLOAD_DIR=/tmp/outhouse-uploads bash ci/storage_test.sh
#
# The server needs OUTHOUSE_TEST_HOOKS=1 (the pretend-disk hook), SMTP_* at
# ci/smtp_sink.py, ALERT_NTFY_URL=$PUSH/alert/safety-ntfy, and the GIPHY /
# media stand-in (ci/media_mock.py) as for ci/media_proxy_test.sh.
set -euo pipefail
set -E
trap 'echo "Storage test failed at line $LINENO" >&2' ERR

BASE=${BASE:-http://127.0.0.1:8080}
MEDIA=${MEDIA:-http://127.0.0.1:8094}
PUSH=${PUSH:-http://127.0.0.1:8097}
MAIL_DIR=${MAIL_DIR:?set MAIL_DIR to the SMTP sink folder}
OWNER=${OWNER_TOKEN:?set OWNER_TOKEN to the site owner token}
UPLOAD_DIR=${UPLOAD_DIR:-/tmp/outhouse-uploads}
SB=/tmp/storage-body
RUN=$(date +%s | tail -c 6)
RUN=$((10#$RUN)) # a leading 0 would make bash read it as octal
S=/tmp/storage-files
rm -rf "$S"; mkdir -p "$S"
sstep() { echo "== storage: $*"; }

# sreq METHOD PATH [JSON] [TOKEN] -> HTTP status (body in $SB)
sreq() {
  local method=$1 path=$2 body=${3:-} token=${4:-}
  local args=(-sS -X "$method" -o "$SB" -w "%{http_code}" -H "Content-Type: application/json")
  [ -n "$token" ] && args+=(-H "Authorization: Bearer $token")
  [ -n "$body" ] && args+=(-d "$body")
  curl "${args[@]}" "$BASE$path"
}
# expect STATUS METHOD PATH [JSON] [TOKEN]
expect() {
  local want=$1; shift
  local got; got=$(sreq "$@")
  if [ "$got" != "$want" ]; then echo "EXPECTED $want, GOT $got: $1 $2" >&2; head -c 1500 "$SB" >&2; echo >&2; return 1; fi
}
# form STATUS TOKEN PATH -F... -> multipart upload
form() {
  local want=$1 token=$2 path=$3; shift 3
  local got; got=$(curl -sS -o "$SB" -w "%{http_code}" -H "Authorization: Bearer $token" "$@" "$BASE$path")
  if [ "$got" != "$want" ]; then echo "EXPECTED $want, GOT $got: upload $path" >&2; head -c 600 "$SB" >&2; echo >&2; return 1; fi
}
ok() { jq -e "$@" "$SB" >/dev/null || { echo "unexpected reply:" >&2; head -c 3000 "$SB" >&2; echo >&2; return 1; }; }
q() { psql "$DATABASE_URL" -tAc "$1"; }
new_user() {
  local got; got=$(curl -sS -o "$SB" -w "%{http_code}" -H "Content-Type: application/json" -H "X-Forwarded-For: 198.18.73.$((RANDOM % 200 + 1))" \
    -d "{\"username\":\"$1\",\"email\":\"$1@example.test\",\"password\":\"password123\",\"birth_date\":\"1990-01-01\",\"display_name\":\"$1\"}" \
    "$BASE/api/auth/register")
  [ "$got" = 200 ] || { echo "register $1 -> $got" >&2; cat "$SB" >&2; return 1; }
  jq -r .token "$SB"
}
# get PATH OUT -> HTTP status of a plain GET (headers in OUT.h)
get() { curl -sS -o "$2" -D "$2.h" -w '%{http_code}' "$BASE$1"; }
ctype() { grep -i '^content-type:' "$1.h" | head -1 | cut -d: -f2- | tr -d '\r ' ; }
# mails SUBJECT-REGEX -> how many mails in MAIL_DIR have a subject like it
mails() { local n=0 f; for f in "$MAIL_DIR"/*.json; do [ -f "$f" ] && jq -e --arg s "$1" '.subject | test($s)' "$f" >/dev/null 2>&1 && n=$((n + 1)); done; echo "$n"; }
# wait_mails SUBJECT-REGEX N -> waits until there are N such mails
wait_mails() { for _ in $(seq 1 40); do [ "$(mails "$1")" -ge "$2" ] && return 0; sleep 0.25; done; echo "no mail like '$1' (want $2, have $(mails "$1"))" >&2; return 1; }
alerts() { curl -fsS "$PUSH/alerts/safety-ntfy" | jq --arg s "$1" '[.[] | select(.title | test($s))] | length'; }
disk() { expect 200 POST /api/safety/storage/test-disk "$1" "$OWNER"; }
size_of() { stat -c %s "$1"; }

python3 -c "import PIL" 2>/dev/null || python3 -m pip install --quiet pillow >/dev/null 2>&1 \
  || python3 -m pip install --quiet --break-system-packages pillow >/dev/null 2>&1 || true
python3 ci/storage_photos.py make "$S"

sstep "Server status → Storage: its shape, and only the site owner sees it"
# A healthy pretend disk to start from (the CI runner's own disk may be fuller).
disk '{"total_gb":100,"free_gb":60}'
expect 200 GET /api/safety/storage "" "$OWNER"
ok '(.disk.total_bytes > 0) and (.disk.free_bytes > 0) and (.disk.used_bytes >= 0) and (.disk.free_pct | type) == "number"
    and (.uploads.bytes | type) == "number" and (.uploads.files | type) == "number" and (.uploads.by_kind | type) == "array"
    and (.database_bytes > 0) and (.media_cache.limit_bytes > 0) and (.growth.added_7d | type) == "number"
    and (.growth.added_30d | type) == "number" and .level == "ok" and .banner == null and (.uploads_paused | not)
    and .thresholds.min_free_gb == 5 and .thresholds.warn_pct == 20 and .thresholds.crit_pct == 10
    and (.photos.photos | type) == "number" and has("backups")'
U=$(new_user stor$RUN)
expect 403 GET /api/safety/storage "" "$U"
expect 403 GET /api/safety/storage/top "" "$U"
expect 403 POST /api/safety/storage/test-disk '{"free_gb":1}' "$U"
expect 401 GET /api/safety/storage
G=$(curl -fsS -H "Authorization: Bearer $OWNER" -H "Content-Type: application/json" -d '{"name":"Storage '"$RUN"'"}' "$BASE/api/guilds" | jq -r .id)
CH=$(curl -fsS -H "Authorization: Bearer $OWNER" -H "Content-Type: application/json" -d '{"name":"photos"}' "$BASE/api/guilds/$G/channels" | jq -r .id)

sstep "photos: GPS and camera details removed, turned upright, pixel size kept"
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=holiday snap" -F "files=@$S/gps.jpg;type=image/jpeg"
PIC_MSG=$(jq -r .id "$SB"); PIC_URL=$(jq -r '.attachments[0].url' "$SB"); PIC_KEY=$(jq -r '.attachments[0].url | split("/")[2]' "$SB")
[ "$(get "$PIC_URL" "$S/gps.out")" = 200 ]
python3 ci/storage_photos.py check-gps "$S/gps.out"
[ "$(jq -r '.attachments[0].size' "$SB")" = "$(size_of "$S/gps.out")" ]
cmp -s "$S/gps.out" "$UPLOAD_DIR/$PIC_KEY"
# Files added from the message box first (drafts) are cleaned the same way.
form 200 "$OWNER" "/api/channels/$CH/drafts" -F "file=@$S/gps.jpg;type=image/jpeg"
DKEY=$(q "SELECT storage_key FROM message_drafts WHERE id = $(jq -r .draft_id "$SB")")
python3 ci/storage_photos.py check-gps "$UPLOAD_DIR/$DKEY"

sstep "photos: a big JPEG is stored smaller only when that saves at least 30%"
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=big" -F "files=@$S/big.jpg;type=image/jpeg"
BIG_STORED=$(jq -r '.attachments[0].size' "$SB"); BIG_ORIG=$(size_of "$S/big.jpg")
[ "$(get "$(jq -r '.attachments[0].url' "$SB")" "$S/big.out")" = 200 ]
[ "$(python3 ci/storage_photos.py size "$S/big.out")" = "1600 1200" ]
[ $((BIG_STORED * 10)) -le $((BIG_ORIG * 7)) ] || { echo "big JPEG: $BIG_ORIG -> $BIG_STORED (not 30% smaller)"; exit 1; }
echo "   big JPEG (quality 100): $BIG_ORIG -> $BIG_STORED bytes ($(( (BIG_ORIG - BIG_STORED) * 100 / BIG_ORIG ))% smaller), still 1600x1200"
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=modest" -F "files=@$S/modest.jpg;type=image/jpeg"
[ "$(get "$(jq -r '.attachments[0].url' "$SB")" "$S/modest.out")" = 200 ]
cmp -s "$S/modest.out" "$S/modest.jpg" || { echo "a JPEG that wouldn't get 30% smaller was changed"; exit 1; }
echo "   JPEG at quality 80 ($(size_of "$S/modest.jpg") bytes): stored byte for byte (re-encoding wouldn't save 30%)"
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=drawing" -F "files=@$S/meta.png;type=image/png"
[ "$(get "$(jq -r '.attachments[0].url' "$SB")" "$S/meta.out")" = 200 ]
python3 ci/storage_photos.py check-png "$S/meta.png" "$S/meta.out"
expect 200 GET /api/safety/storage "" "$OWNER"
ok '.photos.photos >= 5 and .photos.gps_removed >= 3 and .photos.rotated >= 2 and .photos.reencoded >= 1 and .photos.bytes_after < .photos.bytes_before'
jq -r '.photos | "   photos since start: \(.photos), \(.bytes_before) -> \(.bytes_after) bytes, GPS removed from \(.gps_removed), \(.rotated) turned upright, \(.reencoded) re-encoded"' "$SB"

sstep "biggest users of space: the site owner's look is logged"
BEFORE_LOOKS=$(q "SELECT count(*) FROM safety_log WHERE action = 'storage_top_view'")
expect 200 GET /api/safety/storage/top "" "$OWNER"
ok --arg g "$G" '(.outhouses | length) >= 1 and (.outhouses | length) <= 10 and any(.outhouses[]; .id == $g and .bytes > 0 and .files >= 4)
    and (.people | length) >= 1 and (.people | length) <= 10 and all(.people[]; (.name | type) == "string" and .bytes >= 0)'
[ "$(q "SELECT count(*) FROM safety_log WHERE action = 'storage_top_view'")" = $((BEFORE_LOOKS + 1)) ]

sstep "GIFs: the picker gets MP4 / WebP previews and stills, through the media proxy"
expect 200 GET "/api/gifs?q=storage$RUN" "" "$OWNER"
ok 'length == 6 and all(.[]; (.preview_mp4 | startswith("/api/media/")) and (.preview_webp | startswith("/api/media/"))
    and (.still_url | startswith("/api/media/")) and (.preview_url | startswith("/api/media/")))'
GIF=$(jq -c '.[0]' "$SB")
[ "$(get "$(jq -r .preview_mp4 <<<"$GIF")" "$S/p.mp4")" = 200 ] && [ "$(ctype "$S/p.mp4")" = video/mp4 ]
[ "$(get "$(jq -r .preview_webp <<<"$GIF")" "$S/p.webp")" = 200 ] && [ "$(ctype "$S/p.webp")" = image/webp ]
[ "$(get "$(jq -r .still_url <<<"$GIF")" "$S/p.still")" = 200 ] && [ "$(ctype "$S/p.still")" = image/gif ]
sstep "GIFs: a posted GIPHY link keeps the link and plays its MP4 (Discord's gifv)"
LINK=$(jq -r .url <<<"$GIF")
expect 200 POST "/api/channels/$CH/messages" "$(jq -nc --arg c "$LINK" '{content: $c}')" "$OWNER"
GMSG=$(jq -r .id "$SB")
ok --arg l "$LINK" '.content == $l'
for _ in $(seq 1 40); do
  sreq GET "/api/channels/$CH/messages?limit=20" "" "$OWNER" >/dev/null
  jq -e --arg id "$GMSG" '.[] | select(.id == $id) | .embeds | length == 1' "$SB" >/dev/null && break; sleep 0.25
done
ok --arg id "$GMSG" --arg l "$LINK" '.[] | select(.id == $id) | .embeds[0] | .kind == "gifv" and .url == $l
    and (.image_url | startswith("/api/media/") and contains("giphy.mp4")) and (.thumbnail_url | startswith("/api/media/") and contains("giphy_s.gif"))'
VIDEO=$(jq -r --arg id "$GMSG" '.[] | select(.id == $id) | .embeds[0].image_url' "$SB")
[ "$(get "$VIDEO" "$S/g.mp4")" = 200 ] && [ "$(ctype "$S/g.mp4")" = video/mp4 ]
GID=$(jq -r .id <<<"$GIF")
[ "$(q "SELECT kind || ' ' || image_url FROM message_embeds WHERE message_id = $GMSG")" = "gifv $MEDIA/media/$GID/giphy.mp4" ]
# A message from before (a .gif picture embed in the database) plays as MP4 too.
OLD=$(curl -fsS -H "Authorization: Bearer $OWNER" -H "Content-Type: application/json" -d '{"content":"old gif"}' "$BASE/api/channels/$CH/messages" | jq -r .id)
q "INSERT INTO message_embeds (message_id, position, url, kind, image_url) VALUES ($OLD, 0, '$MEDIA/media/$GID/giphy.gif', 'image', '$MEDIA/media/$GID/giphy.gif')" >/dev/null
expect 200 GET "/api/channels/$CH/messages?limit=20" "" "$OWNER"
ok --arg id "$OLD" '.[] | select(.id == $id) | .embeds[0] | .kind == "gifv" and (.image_url | contains("giphy.mp4"))'
GIF_BYTES=$(curl -fsS "$MEDIA/media/$GID/giphy.gif" | wc -c); MP4_BYTES=$(curl -fsS "$MEDIA/media/$GID/giphy.mp4" | wc -c)
WEBP_BYTES=$(curl -fsS "$MEDIA/media/$GID/200w.webp" | wc -c)
[ "$MP4_BYTES" -lt "$GIF_BYTES" ]
echo "   the same animation: GIF $GIF_BYTES bytes, WebP $WEBP_BYTES, MP4 $MP4_BYTES ($(( (GIF_BYTES - MP4_BYTES) * 100 / GIF_BYTES ))% smaller than the GIF)"

sstep "alerts: one per threshold crossing (email and the ntfy stand-in), logged, banner for the owner"
LOW0=$(mails "getting low"); PAUSE0=$(mails "Uploads are paused"); FINE0=$(mails "fine again")
NTFY0=$(alerts "getting low")
disk '{"total_gb":100,"free_gb":15}'
ok '.level == "warn" and .banner.level == "warn" and (.banner.message | test("15.0 GB free")) and (.uploads_paused | not)'
wait_mails "getting low" $((LOW0 + 1))
for _ in $(seq 1 20); do [ "$(alerts "getting low")" -ge $((NTFY0 + 1)) ] && break; sleep 0.25; done
[ "$(alerts "getting low")" = $((NTFY0 + 1)) ]
expect 200 GET /api/users/@me/site-owner "" "$OWNER"
ok '.site_owner and .storage.level == "warn"'
expect 200 GET /api/users/@me/site-owner "" "$U"
ok '(.site_owner | not) and (has("storage") | not)'
# Lower still, but the same level: no second alert.
disk '{"total_gb":100,"free_gb":14}'
ok '.level == "warn"'
sleep 1.5
[ "$(mails "getting low")" = $((LOW0 + 1)) ]
[ "$(alerts "getting low")" = $((NTFY0 + 1)) ]
# Uploads still work at this level.
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=still fine" -F "files=@$S/meta.png;type=image/png"

sstep "the safety stop: under 5 GB free uploads get 507, everything else keeps working"
expect 200 GET /api/safety/server-status "" "$OWNER"
PASSED0=$(jq -r '.media_proxy.passed_through' "$SB")
# Someone reports the photo before the stop (evidence is taken when reporting).
INV=$(curl -fsS -H "Authorization: Bearer $OWNER" -H "Content-Type: application/json" -d '{"max_age_secs":3600,"max_uses":1}' "$BASE/api/guilds/$G/invites" | jq -r .code)
expect 200 POST "/api/invites/$INV" "" "$U"
disk '{"total_gb":100,"free_gb":3}'
ok '.level == "stop" and .uploads_paused and .banner.level == "stop" and .banner.uploads_paused and .media_cache.paused'
MSG="The server is nearly out of space, so uploads are paused for now. Messages still work."
form 507 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=one more" -F "files=@$S/meta.png;type=image/png"
ok --arg m "$MSG" '.error == $m and .code == "storage_full"'
form 507 "$U" "/api/channels/$CH/messages/upload" -F "content=" -F 'voice={"duration_ms":1000}' -F "files=@$S/meta.png;type=audio/ogg"
form 507 "$OWNER" "/api/channels/$CH/drafts" -F "file=@$S/meta.png;type=image/png"
form 507 "$U" "/api/users/@me/avatar" -F "file=@$S/meta.png;type=image/png"
form 507 "$OWNER" "/api/guilds/$G/emojis" -F "name=full$RUN" -F "file=@$S/meta.png;type=image/png"
form 507 "$OWNER" "/api/guilds/$G/icon" -F "file=@$S/meta.png;type=image/png"
# Text, text through the upload form, edits and reactions: all fine.
expect 200 POST "/api/channels/$CH/messages" '{"content":"messages still work"}' "$U"
TXT=$(jq -r .id "$SB")
form 200 "$U" "/api/channels/$CH/messages/upload" -F "content=text through the form"
expect 200 PATCH "/api/channels/$CH/messages/$TXT" '{"content":"messages still work (edited)"}' "$U"
# A safety report keeps its evidence (the photo, hashed) while uploads are paused.
expect 201 POST /api/reports "$(jq -nc --arg i "$PIC_MSG" '{target_kind:"message",target_id:$i,category:"spam",details:"low disk test"}')" "$U"
[ "$(q "SELECT sha256 FROM report_files WHERE storage_key = '$PIC_KEY' ORDER BY report_id DESC LIMIT 1")" = "$(sha256sum "$UPLOAD_DIR/$PIC_KEY" | cut -d' ' -f1)" ]
# The media proxy still shows pictures from other sites, but doesn't keep them.
expect 200 POST /api/media/sign "$(jq -nc --arg u "$MEDIA/card.png?low=$RUN" '{urls: [$u]}')" "$OWNER"
LOWPIC=$(jq -r '.urls[0]' "$SB")
expect 200 GET /api/safety/storage "" "$OWNER"
CACHED0=$(jq -r '.media_cache.files' "$SB")
[ "$(get "$LOWPIC" "$S/low.png")" = 200 ] && [ "$(ctype "$S/low.png")" = image/png ]
expect 200 GET /api/safety/server-status "" "$OWNER"
ok --argjson p "$PASSED0" '.media_proxy.passed_through == $p + 1 and .media_proxy.low_space'
expect 200 GET /api/safety/storage "" "$OWNER"
ok --argjson c "$CACHED0" '.media_cache.files <= $c'
wait_mails "Uploads are paused" $((PAUSE0 + 1))
[ "$(alerts "Uploads are paused")" -ge 1 ]

sstep "space comes back: uploads start again by themselves, and one all-clear"
disk '{"total_gb":100,"free_gb":60}'
ok '.level == "ok" and (.uploads_paused | not) and .banner == null and (.media_cache.paused | not)'
form 200 "$OWNER" "/api/channels/$CH/messages/upload" -F "content=back" -F "files=@$S/meta.png;type=image/png"
form 200 "$OWNER" "/api/channels/$CH/drafts" -F "file=@$S/meta.png;type=image/png"
wait_mails "fine again" $((FINE0 + 1))
[ "$(mails "getting low")" = $((LOW0 + 1)) ] && [ "$(mails "Uploads are paused")" = $((PAUSE0 + 1)) ]
LOGGED=$(q "SELECT string_agg(action, ',' ORDER BY id) FROM safety_log WHERE action LIKE 'storage\_%' AND action <> 'storage_top_view' AND created_at > now() - interval '10 minutes'")
echo "   logged: $LOGGED"
grep -q "storage_warning" <<<"$LOGGED" && grep -q "storage_uploads_paused" <<<"$LOGGED" && grep -q "storage_recovered" <<<"$LOGGED"
expect 200 GET /api/users/@me/site-owner "" "$OWNER"
ok '.site_owner and (has("storage") | not)'
echo "storage test passed"
