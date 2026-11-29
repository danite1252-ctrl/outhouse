# Outhouse

A small, self-hosted Discord-style chat app for our WoW group and family, written in Rust.

> Chat out the back.

## What works right now (v0.5)
- **Accounts:** sign up, sign in, sign out (Argon2 password hashing, 30-day login tokens)
- **Outhouses (servers):** create, invite, join, leave, delete (owner)
- **Invite links:** **Invite people** gives a link (`https://<your server>/invite/<code>`) with **Copy link**, lasting 30 minutes to 7 days or forever, for 1–100 people or unlimited; the link opens a page showing the outhouse, who invited you and who's online (plus a preview card in Discord, Messenger and WhatsApp). Signed in, **Join** puts you straight in; signed out, **Accept invite** signs you up or in and then joins. On Windows and Android, **Open in the Outhouse app** opens it in the app (Android opens invite links in the app automatically). Outhouse settings → **Invites** lists and revokes them; the join box takes links too
- **Channels:** text channels with unread markers; owner/managers can create and delete them
- **Live chat:** messages, edits, deletes, replies, reactions, typing indicator, @mentions highlighted
- **Uploads:** images, video, audio and files (up to 10 × 25 MB) via the + button, drag and drop, or paste
- **Link previews:** title, description and image for links (fetched safely by the server)
- **GIF picker** (needs a free Giphy API key in `.env`; results are cached for 10 minutes so the free key goes a long way)
- **Pinned messages:** pin up to 50 messages per channel (needs Manage Messages) from a message's hover buttons or right-click menu; **📌 Pins** in the channel header lists them
- **Search:** the search box in the channel header searches every channel you can read in the outhouse, with `from:@name`, `in:#channel` and `has:image|video|file|link` filters; click a result to jump to it
- **Direct messages:** the Home button (top of the left rail) holds your DMs; click someone's name and pick **Message**, or press **+** to start a group DM with up to 10 people (anyone you share an outhouse with). Groups can be renamed, people added, and you can leave. Unread DMs show a red count on the Home button
- **Friends:** Home → **Friends** lists your friends (Online / All), friend requests (Pending, with a count on the Home button) and people you've blocked, plus an **Add friend** box (by username). Send requests from someone's profile card or right-click menu too; accept, ignore, cancel or remove them. **Block** someone and they can't DM you or send friend requests, don't see you online, and their messages in shared channels fold away ("Blocked message — Show"). User settings → **Privacy & friends**: allow DMs from everyone in your outhouses or friends only, and friend requests from everyone, people in your outhouses, friends of friends or nobody. The group DM picker lists friends first
- **Profiles & message requests:** left-click anyone (member list, names and pictures on messages, voice, mentions, friends, DMs, raid sign-ups) for their card, with a **Message @name** box at the bottom (Enter sends a DM; a bottom sheet on phones). **View full profile** opens a page with the names they've gone by (display names and, from outhouses you share, nicknames; friends and outhouse-mates only, the newest 20, all kept), outhouses and friends in common, roles, WoW characters and every action (friend, block, report, copy ID, moderation, and "Open in Safety console" for the site owner). Your own profile page is where you edit your profile. DMs from someone who isn't your friend and shares no outhouse with you arrive as **message requests** (Home → Message requests, a quiet count, text only until you accept; Accept, Ignore, Block or Report); senders get 3 messages per request and 10 new requests a day (`MESSAGE_REQUEST_MAX_MESSAGES`, `MESSAGE_REQUESTS_PER_DAY`). Becoming friends or sharing an outhouse accepts them; adults can refuse them entirely in Privacy & friends. Teens' rules are stricter (adults who aren't their friends can't DM them at all), and their profiles show adults who aren't their friends only their name, picture and outhouses in common
- **Voice messages:** the 🎤 in the composer (channels, threads and DMs): click to record and ➤ to send on a computer, or press and hold on a phone (let go to send, slide left to cancel), up to 5 minutes. They play in a compact player with a waveform, seeking and 1× / 1.5× / 2× speed. Recorded from its own microphone stream (the one picked in Voice & audio), so a voice channel's mic and push to talk aren't touched
- **Stickers:** Outhouse settings → **Stickers** (Manage Outhouse) uploads up to 60 PNG/APNG/GIF/WebP stickers (512 KB each) with a name, emoji and description; send them (and six built-in Outhouse classics) from the 🏷 Stickers tab of the emoji picker, in any outhouse you're in and in DMs
- **Forwarding:** a message's ↪ hover button or right-click → **Forward** sends it to up to 5 channels and DMs at once with an optional note; it shows as "↪ Forwarded from #channel (Outhouse) · Author" with the text, link cards, sticker and files (shared, not uploaded again). Messages from an age-restricted channel can only go to other age-restricted channels
- **Scheduled messages:** the ▾ next to Send (or press and hold Send on a phone) → **Send later**: in an hour, tonight at 7, tomorrow at 9 or any time, in your own time zone. A bar above the composer shows "You have N scheduled messages here" to edit, send now or cancel them (up to 50 waiting). They go out with your permissions at the time; if you can't post there any more (or the channel's gone) you're told and it stays in the list to fix
- **Threads:** start a thread from any message (🧵 hover button) or from **🧵 Threads** in the channel header; replies open in a side panel and the message shows "N replies". Threads with new replies get a dot, and @mentions in them (you, your roles, @everyone/@here) a red count, in the thread list, on the "N replies" link and the 🧵 Threads button; mentions add up into the channel, the outhouse icon and the tab title and send push notifications. Plain replies don't make the channel unread. Opening a thread marks it read on all your devices
- **Polls:** the 📊 composer button or `/poll` asks a question with 2–10 options, one or many picks, and an optional end time; votes update live and "See votes" shows who picked what
- **Time tags:** Discord-style `<t:1767225600>` / `<t:1767225600:STYLE>` in messages, threads, DMs, pins, search, forwards and bot cards show in each reader's own time zone, as a subtle chip: `t` 8:30 pm, `T` 8:30:00 pm, `d` 1/01/2026, `D` 1 January 2026, `f` (default) date and time, `F` with the weekday, `R` "in 2 hours" (kept up to date). Hover (or tap / long-press on a phone) for the full date, your time zone and UTC. The 🕒 composer button (channels and threads; a bottom sheet with the phone's own date and time pickers) picks a date, time and style with live previews and inserts the tag; typed times like "8:30 tonight" are left alone. Raid cards' ⋯ menu → **Copy time tag**; raid reminders and "your raid moved" DMs use tags too. Inside `code` they stay as typed; notifications and previews write them out
- **Custom emoji:** Outhouse settings → Emoji (needs Manage Outhouse) uploads PNG/GIF/WebP up to 256 KB; use them as `:name:` in messages (and DMs) and as reactions, from the ⭐ Outhouse tab in the emoji picker
- **Scroll-back:** older messages load as you scroll up in channels, DMs and threads
- **Unread and mentions:** unread channels light up, and red counts show mentions of you, your roles, @everyone and @here (and replies to you) on channels, outhouses and the browser tab
- **Roles and permissions:** Discord-style roles with colours, 28 permissions, "show separately" in the member list, and per-channel allow/deny overrides for roles or members (e.g. private or read-only channels)
- **Moderation:** kick, ban (with reasons, unban list), time out (5 min to 1 week)
- **Safety & reports:** **Report** on any message (channels, DMs, threads), file, sticker, emoji, person or outhouse, with categories, details and "Block this person too"; reporters stay anonymous. Reports go to the site owner only (shield on the left rail, Outhouse settings → Reports): an evidence snapshot that survives deletion (with the 10 messages either side and SHA-256 hashes), child-safety reports first with their files quarantined (never served, never shown) and an urgent alert, actions from warn to site-wide suspension, a safety log, and evidence handed to police in the app (a one-time download link for a sealed package with the original files, never opened, and everything known). Sign-up asks for a date of birth (13+; only the age group is kept) and teens get DM, friend-request and 18+ channel protections. See `deploy/README.md` → "Safety & reports"
- **Voice channels** (via LiveKit): join/leave, who's-in-voice list with speaking rings, mute, deafen, push-to-talk or voice activity, mic/speaker picker, noise suppression; right-click (or long-press) someone in voice for their volume (0–200%) and **Mute for me** (both only on your device)
- **Voice moderation:** with Mute / Deafen / Move Members, right-click someone in voice to **server mute** or **server deafen** them (enforced by LiveKit, shown with a red icon, and it sticks when they rejoin until a moderator undoes it), **move** them to another voice channel, or **disconnect** them
- **Screen sharing:** the 🖥 button in the voice panel shares a screen or window (optionally with its sound) in browsers and the Windows app; everyone in the channel sees it above the chat (click to enlarge, double-click for full screen) and a red **LIVE** badge in the voice list. Needs the Share screen permission (on for everyone by default). Not on phones (they can watch)
- **Soundboard:** each outhouse has its own clips (MP3/OGG/WAV up to 10 seconds and 1 MB, with a name and emoji); everyone in the voice channel hears them, with their own soundboard volume and mute; ☆ marks your favourites, shown at the top; a short cooldown stops spam
- **Entrance sounds:** User settings → Voice & audio: upload a sound (up to 5 seconds and 200 KB) that plays for everyone in a voice channel when you join it; anyone can switch other people's entrance sounds off or turn them down
- **News feeds:** follow any RSS/Atom feed in a channel (presets for Wowhead news), with keyword filters; checked every 10 minutes
- **Webhooks:** Discord-compatible, so any app with a "Discord webhook" option can post into Outhouse (rich cards with colours, fields, thumbnails)
- **Presence:** online / gone home in the member list, live
- **Right-click menus** on messages, channels, outhouses and members, plus hover buttons on messages
- Shortcuts: Enter sends, Shift+Enter new line, ↑ edits your last message, Esc cancels, Shift-click 🗑 deletes without asking
- **Raid planner:** the 📅 button plans a raid (time, length, tank/healer/DPS slots); people sign up from the card with class and spec, as late, tentative or "can't make it"; organisers can bench or remove people and copy the roster; everyone signed up gets an @mention 15 minutes before
  - **The sign-up card:** calm and compact, like the Discord raid bots: title and game tag, a one-line description (tap "more" for the rest), one row with the leader, date, time (yours), countdown and sign-ups ("25/25 (+2)" with the bench), small chips for "Closes in 4 days" / "Sign-ups closed" / "Sign-ups open …", then one line of role counts (tanks, healers, ranged, melee, DPS; short ones in amber). The roster is grouped by class in up to three columns (two on phones), each person on one line: a role glyph (shield, cross, sword, target), their sign-up number and their name in class colour, with small markers for late, tentative and notes, and an "SR" tag when soft reserves are on and they've reserved (raid leaders also see a faint dot for who hasn't). Hover a name for their outhouse name, spec and Armory level / item level / guild; raid leaders click (or press Enter on) a name to bench, move or remove them. Bench and "can't make it" are single lines underneath. One **Sign up** button plus a status menu (running late, tentative, can't make it, withdraw); small links at the bottom: Soft reserves (N), Loot won, Take attendance, Invite list and Calendar. Raid leaders get a "⚠ 3 gaps" chip that opens the Composition fold-out. The icons are our own simple shapes, not Blizzard art
  - **Repeating raids:** weekly on chosen days or every 2–4 weeks, ending after N raids, on a date, or never. The server makes each raid four weeks ahead (each with its own sign-ups). Edit or cancel "this raid" or "this and future raids". "Edit this and future raids" can also change the days, how often it repeats, the end, the start time and length from that raid on: a preview shows the next four dates and warns how many raids (and sign-ups) would go; raids still on a matching day keep their sign-ups, the rest are cancelled and the people signed up get a DM from the Outhouse Helper. Earlier raids, their attendance and cards stay as they were
  - **When sign-ups go up:** "Post sign-ups" picks when the raid's card is posted in chat: right away, 1–14 days before, or on a set weekday and time before the raid (repeating raids default to 9am the day after the last raid day, e.g. Monday 9am for a Sunday raid). Until then the raid shows in the calendar as "Sign-ups open …" and only its leaders can add people. Worked out in the planner's time zone, so daylight saving doesn't shift it
  - **Channel and game:** the plan dialog asks which text channel the sign-ups go in (handy from the calendar) and, optionally, which game it's for (character picks are filtered to that game)
  - **Old sign-up cards tidy themselves away:** "Remove the chat card after the raid" in Plan/Edit raid: keep it, 3 hours after it ends, or (repeating raids, the default) when the next raid's sign-ups go up (never before 3 hours after it ends if those went up early). Only the chat message goes: the raid stays in the calendar with its sign-ups, roster, invite list and attendance. Pinned cards are kept; a thread started on a card stays in the channel's thread list. Outhouse settings → Raids sets what new raids start with
  - **Raid managers and sign-up channel:** Outhouse settings → Raids (Manage Outhouse) picks roles whose members run every raid (move people between roster and bench, add and remove sign-ups, take attendance, edit or cancel raids, export invite lists) without Manage Events, and the channel "Plan a raid" starts on (you can still pick another per raid). Changes are audit-logged
  - **Characters on sign-ups:** pick one of your characters when signing up and the roster shows its name ("First Last" for WoW: Forever) with your outhouse name alongside; the name is copied onto the sign-up, so renaming or removing the character later doesn't break old rosters. Raid managers can add someone (picking one of their characters) or change someone's character or role from the card
  - **Invite list:** "Invite list" at the bottom of a raid card (raid managers) copies the roster for in-game invites: one name per line (Method Raid Tools, VortexInviter, RInvite…), comma-separated, MRT raid groups (groups of five, tanks → healers → DPS) or `/invite` macros split under 255 characters; with or without the bench and tentative/late people, and a First Last / First-Last / First only switch for WoW: Forever names. People without a character are flagged
  - **Calendar:** month view from the raid list (an agenda list on phones), in your own time zone; click a day to see its raids, sign up, or plan one
  - **Sign-up deadline:** optionally lock sign-ups 1 hour to 2 days before the start; after that only the raid leader (or anyone with Manage Events) can change the roster
  - **Bench:** when a role is full, new sign-ups go on the bench in sign-up order; when a spot opens the first one moves up automatically and gets a live notice plus a DM from the Outhouse Helper. Leaders can move people between roster and bench by clicking their name (people benched by hand aren't moved up automatically)
  - **Attendance (one place):** each raid card has one 📋 Attendance section. Raid leaders import Method Raid Tools' attendance export (⋯ → Import attendance (MRT)…, or the Loot & attendance window) and/or, once the raid has started, mark people by hand there (**Edit attendance**, also the card's "Take attendance" link): present / late / benched (attended), excused (not counted either way) or absent (a no-show if they signed up), with "mark everyone signed up as present" and a search to add anyone else. A hand mark overrides the import for that person on that raid (say they joined after the last boss); undoing an import never removes hand marks; every edit is audit-logged. A raid has attendance if it has imported bosses or hand marks. Attended = there for at least one boss or marked present/late/benched; no-show = signed up yes/late/tentative and not there (or marked absent); attendance % = attended ÷ (attended + no-shows). The numbers show in the Raid attendance table (📊 Attendance in the raid list and calendar: the last 5–50 raids with attendance, no-shows as Absent, the bench as Benched), the Loot & attendance window's By character tab, profile cards, full profiles and the raid leaders' no-show hint
  - **Composition:** every raid card has a fold-out **🧩 Composition**: tanks / healers / DPS against the slots (short roles in red), the class mix in class colours, armour types, and a checklist of raid buffs, boss debuffs, utility and dispels worked out from the classes and specs signed up (Fortitude, Mark of the Wild, Arcane Intellect, Blessings, Shaman totems, Trueshot Aura, Battle Shout, Warlock curses and stones, Innervate and battle res, Shadow Weaving, Moonkin Aura, Leader of the Pack, Faerie Fire, Sunder Armor, Improved Scorch / Winter's Chill, who can remove curses, poison, disease and magic; TBC raids add Bloodlust/Heroism, Misery, Wrath of Air and more). ✓ / ✗ with who brings it on hover (tap on phones). The roster counts by default; "Count tentative & bench" adds the rest. It spells out what's missing ("Need: 1 healer · No Mage (Arcane Intellect) · No decurse"); raid leaders see a small "⚠ N gaps" chip on the card that opens it (or "✓ Comp complete"). Factions aren't assumed (WoW: Forever mixes them). The buff list is one table in `crates/common/src/raidplan.rs`
  - **Soft reserves:** Plan/Edit raid picks the raid's **Loot list** (Molten Core, Onyxia, BWL, ZG, AQ20, AQ40, Naxxramas, the TBC raids, or "Other…" for a new WoW: Forever raid) and **Soft reserves: off / 1 / 2 per person**, locking when sign-ups close (or at the start), when the raid starts, or only by hand. Each raid's full loot list is read from its Wowhead zone page (every boss's drops, with icons and slots; bosses the zone page says little about, like Onyxia, Attumen or the Chess event's chest, from their own pages; drop chances from the bosses' pages, read slowly in the background; encounters such as Attumen and Midnight or the Opera event as one boss; Season of Discovery's copies left out; kept in the database and refreshed weekly, so it works when Wowhead is down). Wowhead has no WoW: Forever section yet (its `/forever` pages answer 403), so Forever raids use Classic Era's lists until it does, and raid leaders can import any Wowhead zone, boss (NPC) or chest (object) link for new WoW: Forever raids. People signed up pick boss by boss (filters for weapons, armour, trinkets, rings, necks and backs, what suits their class, trash and grey items) or any item by Wowhead link, ID or name, with icons, quality colours, links to Wowhead and the app's own item tooltips, and see how many reserves each item already has. Raid leaders get the full table by item or by player, lock/unlock, remove reserves, add items to a raid's list for the whole outhouse, and export them (📤 Export on Everyone's): a **Gargul** import string (softres.it's "Gargul export" format; in game `/gl softreserves` → paste → Import), **softres.it's CSV** (copy or download), or "Item — Player, Player" text, with WoW: Forever names as "First Last" or first name only
  - **Loot log:** from a raid's card ("Loot won" link, once it starts) raid leaders log who won what (with "reserved" marked and a note); the outhouse's **📜 Loot** log (raid list) filters by person, raid and text, and profile cards show someone's last few items. Leaders' loot changes are audit-logged
- **WoW tools:**
  - **Group finder:** the 🔎 composer button or `/lfg` posts a "looking for group" card for a Classic dungeon or raid (levels and group size fill in) or anything else, with tank / healer / DPS spots, an optional start time and a note. People join as a role with their character from the card; it shows Full when every spot's taken, the leader can remove people or close it, and the listing ends on its own (2 hours by default)
  - **Item cards:** `/item Thunderfury` (or an item ID) posts the item with its Wowhead tooltip and quality colour; Wowhead links in chat get the same card. If Wowhead can't be reached you get a search link instead
  - **Link cards** for Wowhead, Warcraft Logs and Raider.IO links, even when the site can't be fetched
  - **Characters:** add your characters in Settings → Profile & picture, per game: **WoW: Forever** (no realms: first and last name, ruleset Normal/PvP/Roleplay/Roleplay PvP, level 60, plus the Skyborne race as Alliance or Horde; race/class combinations aren't enforced since Forever changed them), **TBC** (name and realm, level 70, Jewelcrafting, Blood Elves and Draenei) or **Classic Era** (name and realm, level 60), plus class, race, level, main/alt, professions and armory link. `/char` finds Forever characters by first, last or full name (`Name-Realm` for TBC/Era). They show on your profile card, fill in your class when you sign up for a raid or group, and `/char Name` shows a character card. Optional Battle.net keys add WoW: Forever import, **Look up on the Armory** (class, race, level, ruleset, guild, item level, portrait), Refresh (and automatic refreshes for upcoming raids), "View on Armory" links and portraits on cards and rosters (see `deploy/README.md`)
- **Profiles:** profile picture, banner, "about me", accent colour and ten built-in backgrounds; click anyone's name or picture for their card
- **Bots and slash commands:** Server settings → Bots makes a bot with a token; bots can use the API and offer commands like `/roll` (example in `web/bots/`)
- **Bot buttons and menus:** bots can put Discord-style components under their messages (up to 5 rows of buttons, or a select menu), answer clicks by changing the message, replying, or replying so only the clicker sees it ("Only you can see this · Dismiss"). Buttons spin until the bot answers and say "This interaction failed" after 3 seconds. See `web/bots/README.md`
- **Automod (per channel, opt-in):** Edit channel → Automod: blocked words (whole words, `*` wildcards, leetspeak, plus an outhouse-wide list from Outhouse settings → Automod) that either block the message (the sender keeps their text) or hide it behind a "Filtered" notice; spam limits (messages per N seconds, the same message 3 times a minute, most mentions / links / attachments) with an optional timeout after repeat offences; exempt roles (and moderators); alerts to a mod-log channel; blocks go in the audit log with a short snippet
- **Quiet threads tidy themselves away:** threads archive after 1 hour, 24 hours, 3 days (default) or a week without replies (picked when you start one; channel default under Edit channel → Overview). Archived threads sit under "Archived threads" in the list, show a banner with Unarchive, and come back when someone replies. Moderators can lock a thread so only they can bring it back
- **Desktop app (Windows):** push to talk that works in game, notifications, tray (`desktop/`)
- **Phones:** the site works on phones (slide-out channel and member lists, hold-to-talk button) and installs as an app from Chrome; an experimental Android app builds in CI
- **Backups:** nightly database + uploads backup on the server, with a one-command restore (`deploy/backup.sh`, `deploy/restore.sh`), optionally copied to a Windows share and/or an rclone remote
- **Push notifications:** Settings → Notifications turns on Web Push per device (phones via Chrome's "Install app", desktops, iPhone from the Home Screen) for DMs, @mentions, replies, raid reminders and bench promotions while you're away; each outhouse can notify about all messages, only mentions or nothing, and channels and DMs can be muted (right-click, or ⋯ in a group DM) for 15 minutes, 1, 8 or 24 hours, or until you turn it back on. Muted DMs are greyed out and don't count towards the Home badge or tab title; @mentions in a muted group DM still show a count but never notify
- **Audit log:** Outhouse settings → Audit log shows who changed what (roles, channels, permissions, kicks, bans, timeouts, deleted messages, pins, emoji, sounds, voice moderation, bots, webhooks, cancelled raids, raid settings, badges), filterable by action and person, kept 90 days. Needs View audit log or Manage Outhouse
- **Badges:** automatic (Outhouse owner, Admin, Raid leader, Perfect attendance, Founder, Early member, Bot) plus custom badges admins make and hand out (Outhouse settings → Badges); shown on profile cards and next to names
- **Animated profile backgrounds:** Ember drift, Starfield and Aurora (still for people who prefer less motion)
- **Server status and uptime alerts:** Outhouse settings → Server status (version, uptime, database size, last backup); `deploy/healthcheck.sh` sends ntfy / webhook alerts when the server, voice or backups go wrong (see `deploy/README.md`)

## Run it on Windows

### 1. Install the tools (once)
1. **Rust**: download and run `rustup-init.exe` from https://rustup.rs (accept the defaults; it may ask you to install the Visual Studio C++ Build Tools, say yes).
2. **Docker Desktop**: https://www.docker.com/products/docker-desktop/ (used to run Postgres).
3. **Git** (optional but recommended): https://git-scm.com/download/win

### 2. Start the database and voice server
Open PowerShell in this folder:
```powershell
copy .env.example .env
docker compose up -d db livekit
```
Already have a `.env` from an older version? Add the `LIVEKIT_...` lines from `.env.example` to it.

### 3. Run the server
```powershell
.\start.ps1
```
This starts Postgres and the voice server (advertising your PC's home-network IP so other devices can join voice), then runs Outhouse. Or do it by hand: `docker compose up -d db livekit` then `cargo run -p outhouse-server`.

If PowerShell says scripts are disabled, run this once: `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned`
The first build downloads crates and takes a few minutes. When you see
`Outhouse is open for business on http://0.0.0.0:8080`, open **http://localhost:8080**.

### 4. (Optional) Turn on GIFs
Create a free API key at https://developers.giphy.com/dashboard/ and put it in `.env`:
```
GIPHY_API_KEY=your-key-here
```
Restart the server.

GIF searches go through the server, and every remote picture or video (GIFs,
link previews, Wowhead and Battle.net pictures, bot and webhook embeds) comes
through its media proxy (`/api/media/...`, cached in `UPLOAD_DIR/.media-cache`,
`MEDIA_PROXY_CACHE_MB`, default 2048), so people's browsers only ever talk to
your server. YouTube links show a picture and a Play button; YouTube's player
(youtube-nocookie.com) loads only when someone clicks Play.

### 5. Try it
1. Create an account, then press **+** to build an outhouse.
2. Open a second browser (or a private window), create another account.
3. In the first window press the invite icon next to the server name and **Copy link**.
4. Open the link in the second window (or press the join icon under **+** and paste it).
5. Chat between the two windows.

To let family on your home network try it, they can open `http://<your-PC's-IP>:8080`.

### Handy commands
```powershell
cargo test --all          # run the tests
cargo fmt --all           # format the code
cargo clippy --all-targets
docker compose down       # stop Postgres (data is kept)
docker compose down -v    # stop Postgres and DELETE all data
```

## Project layout
```
crates/
  common/     shared types: models, gateway events, snowflake IDs
  server/     axum server: REST API, WebSocket gateway, Postgres
    migrations/   SQL schema (applied automatically at start-up)
web/          the web client (HTML/CSS/JS, served by the server)
docker-compose.yml, Dockerfile
ci/github-ci.yml   GitHub Actions workflow: move it to .github/workflows/ci.yml when you push to GitHub
```

## API overview
All endpoints except register/login need `Authorization: Bearer <token>`.

| Method | Path | What it does |
|---|---|---|
| POST | `/api/auth/register` | `{username, password, display_name?}` → `{token, user}` |
| POST | `/api/auth/login` | `{username, password}` → `{token, user}` |
| POST | `/api/auth/logout` | Ends the current session |
| GET | `/api/users/@me` | The signed-in user |
| GET/POST | `/api/guilds` | List your outhouses / create one `{name}` |
| GET/POST | `/api/guilds/{id}/channels` | List / create `{name, kind?}` (owner only for now) |
| GET | `/api/guilds/{id}/members` | Member list |
| POST | `/api/guilds/{id}/invites` | Create an invite code |
| POST | `/api/invites/{code}` | Join with a code |
| GET/POST | `/api/channels/{id}/messages` | History (`?before=&around=&thread=&limit=`) / send `{content, reply_to_id?, thread_id?}` |
| GET/POST | `/api/dms` | Your DMs / start one `{user_ids, name?}` (one person = one-to-one, more = group) |
| PATCH | `/api/dms/{id}` | Rename a group DM `{name}`; `POST /api/dms/{id}/recipients {user_id}` adds someone, `DELETE /api/dms/{id}/recipients/@me` leaves |
| GET/POST | `/api/channels/{id}/threads` | Threads in a channel / start one `{name, message_id?}`; `GET/PATCH/DELETE /api/threads/{id}` |
| POST | `/api/channels/{id}/polls` | `{question, options, multi?, duration_minutes?}`; vote with `PUT …/polls/{message}/votes {options}`, end with `POST …/polls/{message}/close` |
| GET/POST | `/api/guilds/{id}/emojis` | Custom emoji (multipart `name` + `file`); `PATCH/DELETE /api/emojis/{id}`; pictures at `/emojis/{id}` |
| PATCH/DELETE | `/api/guilds/{id}/voice/{user}` | Voice moderation: `{mute?, deafen?, channel_id?}` server-mutes/deafens or moves someone; DELETE disconnects them |
| GET/POST/DELETE | `/api/users/@me/entrance-sound` | Your entrance sound (multipart `file`) |
| GET | `/api/guilds/{id}/audit-log` | Audit log (`?action=&user=&before=&limit=`); needs View audit log or Manage Outhouse |
| GET | `/api/guilds/{id}/server-status` | Version, uptime, DB size, last backup (Manage Outhouse) |
| GET/POST | `/api/guilds/{id}/badges` | Badges and who has them / make one `{name, emoji, color?, description?}`; `PATCH/DELETE /api/badges/{id}`, `PUT/DELETE /api/badges/{id}/members/{user}` |
| GET | `/api/events/{id}/composition` | Roles, classes, armour, buffs and what's missing (`?extra=1` counts tentative and bench) |
| PUT/DELETE | `/api/events/{id}/reserves` | Soft-reserve `{item_id}` or `{query}` (link/ID/name); `DELETE …/reserves/{item}` (`?user_id=` for raid leaders); `PUT …/reserves/lock {locked}`; `GET …/reserves/export[?names=first]` (softres.it CSV + text); `GET /api/events/{id}/softres/gargul[?names=first]` (Gargul import string) |
| GET/POST | `/api/events/{id}/loot` | Loot won in a raid / log `{user_id, item_id or query, note?}`; `DELETE /api/loot/{id}`; `GET /api/guilds/{id}/loot?user=&q=&instance=&before=` |
| GET | `/api/events/{id}/loot-table` | The raid's loot list; `POST …/loot-items {query}` and `DELETE …/loot-items/{item}` (raid leaders); `GET /api/guilds/{id}/loot-instances`; `GET /api/wow/items?q=` and `/api/wow/items/{id}` |
| GET/POST | `/api/users/@me/relationships` | Friends, requests and blocks / send a friend request `{username}`; `PUT …/relationships/{user}` sends or accepts one, `DELETE` unfriends, ignores or cancels |
| PUT/DELETE | `/api/users/@me/blocks/{user}` | Block / unblock someone |
| GET/PUT | `/api/users/@me/privacy` | `{allow_dms: everyone\|friends, allow_friend_requests: everyone\|shared\|friends_of_friends\|nobody, message_requests: allow\|block}` |
| GET | `/api/users/{id}/profile/full` | Everything about someone you're allowed to see (`level`: full, limited, teen, minimal or suspended), with names they've gone by, outhouses and friends in common, roles, characters and whether you can message them |
| GET | `/api/users/{id}/contact` | `{can_message, reason, request}`: can you message them now, and would it be a message request |
| GET | `/api/dms/requests` | Message requests waiting for you (sender and a text-only preview); `POST /api/dms/requests/{channel}/accept` or `/ignore` |
| GET/POST | `/api/guilds/{id}/stickers` | Stickers (multipart `name`, `emoji`, `description`, `file`); `PATCH/DELETE /api/stickers/{id}`; pictures at `/stickers/{id}`; `GET /api/users/@me/stickers` lists all you can use |
| POST | `/api/channels/{id}/stickers` | Send a sticker `{sticker_id, reply_to_id?, thread_id?}` (`builtin:gg` etc. for the built-in ones) |
| POST | `/api/channels/{id}/messages/upload` | With a `voice` field `{duration_ms, waveform}` and one audio file: a voice message (≤ 5 minutes, 10 MB) |
| POST | `/api/channels/{id}/messages/{message}/forward` | `{destinations: [channel/DM IDs], note?}` (up to 5) |
| GET | `/api/users/@me/scheduled` | Your scheduled messages; `POST /api/channels/{id}/scheduled {content, send_at, thread_id?}`, `PATCH/DELETE /api/scheduled/{id}`, `POST /api/scheduled/{id}/send` |
| GET | `/api/users/@me/notifications` | VAPID key, levels, muted channels, push devices; `PUT …/notifications/guilds/{id} {level}` (0 = DMs), `PUT …/notifications/channels/{id} {muted}` |
| POST/DELETE | `/api/push/subscriptions` | Save / remove a browser's push subscription; `POST /api/push/test` sends a test |
| GET | `/api/health` | `{status, db, version, uptime_seconds}` (503 if the database is down) |
| PUT/DELETE | `/api/sounds/{id}/favourite` | Add/remove a soundboard favourite |
| … | | Roles, members, bans, channel permissions, uploads, reactions: see `crates/server/src/api/mod.rs` |
| GET | `/api/gateway` | WebSocket: send `{"op":"IDENTIFY","d":{"token":"…"}}`, then `{"op":"HEARTBEAT"}` every 30 s |

IDs are 64-bit snowflakes, sent as strings in JSON.

## Premium: Golden Throne and Golden Outhouse
Premium features are built and switched on per entitlement; payments (Stripe)
come later and will only add entitlements. There are no tiers: something is
premium or it isn't. Until then the site owner grants them.

- **Golden Throne** is a person's premium. **Golden Outhouse** is an
  outhouse's. Any member will be able to sponsor an outhouse (later); every
  Golden Throne member also gets **one free Golden Outhouse slot** to put on
  any outhouse they're in (moved at most once every 7 days). An outhouse is
  premium while it has an active grant/sponsorship or a slot from a member
  who still has Golden Throne.
- **Granting** (User settings → SITE OWNER): People → someone → *Grant
  Golden Throne* (1 month, 1 year, forever or until a date, with a note) /
  *Revoke*; Outhouses → an outhouse → *Grant Golden Outhouse* / *Revoke*;
  the **Premium** page lists every entitlement (filters: people/outhouses,
  active/ended, search) and holds the owner's switches. Staff can only do
  this with the `grant_premium` permission, which is in no tier's preset.
  Everything goes in the safety log (and the outhouse's audit log).
- **Golden Throne**: a 2-colour gradient on your profile card and page and a
  gold supporter badge (and a subtle crown in member lists); other
  outhouses' custom emoji in any outhouse or DM; files up to
  `PREMIUM_UPLOAD_MB` in DMs and group DMs; a personal soundboard (up to
  `PREMIUM_PERSONAL_SOUNDS` sounds, same limits as outhouse sounds) usable in
  any voice channel, one of them as your entrance sound everywhere (outhouses
  can turn personal sounds off in Outhouse settings → Golden Outhouse); app
  themes Midnight blue, Forest, Royal purple and Gold throne (**High
  contrast is free for everyone**); longer messages; the free slot.
- **Golden Outhouse**: a vanity invite link `/invite/<name>` (3–32 of a–z,
  0–9 and single hyphens, case-insensitive; reserved words, the owner's
  blocked username words and existing invite codes are refused; Outhouse
  settings → Invites); files up to `PREMIUM_UPLOAD_MB` in its channels and
  threads; the gold badge in the rail, info panel, invite page and directory.
- **Free for everyone, always**: safety tools, reporting, blocking,
  two-factor, the image detector, teen protections, chat, voice and screen
  share at today's quality, raids and accessibility. Animated avatars,
  banners and outhouse pictures stay free too (they always were), but in
  lists they now show their first frame until hovered, and never move for
  people who ask for less motion.
- **The owner's switches** (SITE OWNER → Premium, saved in the database;
  the environment gives the defaults): message length for everyone and with
  Golden Throne, whether other outhouses' emoji need Golden Throne, and
  whether animated pictures need premium (if so, non-premium ones show their
  first frame; the files are kept).

| Variable | Default | |
|---|---|---|
| `PREMIUM_UPLOAD_MB` | `100` | Per-file limit in Golden Outhouses and Golden Throne DMs (25 MB otherwise) |
| `PREMIUM_PERSONAL_SOUNDS` | `10` | Personal soundboard sounds per Golden Throne member |
| `MESSAGE_CHARS` | `2000` | Message length for everyone |
| `PREMIUM_MESSAGE_CHARS` | `4000` | Message length with Golden Throne (bots, webhooks and feeds keep 4000) |
| `PREMIUM_EMOJI` | `true` | Other outhouses' emoji need Golden Throne (`false`: free) |
| `PREMIUM_ANIMATED` | `false` | Animated pictures need premium (`true`: first frame only without it) |

**When it ends** (a grant runs out or is revoked; a background task checks
every minute): animated pictures, if they're premium, show their first frame
(files kept); the theme goes back to Ember; personal sounds are kept but
locked; other outhouses' emoji stop working in new messages (old messages
still show them; emoji pictures are public by key); the free slot comes off.
An outhouse's vanity link pauses ("This link isn't active right now") and the
name is held for that outhouse for 30 days, then released; both are in its
audit log. Coming back within the 30 days resumes the link.

**Uploads of up to 100 MB and your reverse proxy.** The server takes the
premium size itself (bigger requests are refused with 413 before they're
read). A proxy in front may need its limits raised: Apache's
`LimitRequestBody` defaults to 1 GiB on 2.4.54+ (fine), but slow 100 MB
uploads can hit `ProxyTimeout` (300 is recommended); Caddy has no body
limit by default. Bigger files also mean the upload folder (and backups)
grow faster: keep an eye on disk space.

## Storage
Outhouse works like Discord here: **no storage quotas per outhouse or person,
nothing of anyone's is deleted to make room, and pictures keep their full
resolution.** What it adds is a way to see the disk filling up in time, and a
safety stop so a full disk never takes the whole server down.

**What grows**
- Uploaded files in `UPLOAD_DIR`: message attachments and voice messages,
  avatars, banners and outhouse pictures, emoji, stickers, soundboard and
  personal sounds, and files waiting to be sent (drafts).
- The Postgres database (messages, embeds, logs).
- Backups (`deploy/backup.sh`, in `~/outhouse-backups`, usually on the same
  disk): the newest 14 are kept.

**What's cached** (and can be thrown away at any time): the media proxy's
copies of pictures from other sites (`UPLOAD_DIR/.media-cache`, at most
`MEDIA_PROXY_CACHE_MB`, oldest first after `MEDIA_PROXY_MAX_AGE_DAYS`; not
backed up), and still frames of animated avatars (`<key>.still`, remade when
needed).

**What's cleaned up automatically**: files nobody sent go an hour after they
were added; a file goes once no message, avatar, emoji, sticker or sound uses
it any more (deleting a message, replacing an avatar); the media cache by age
and size; police hand-over packages after their link is used or expires.
Safety evidence stays until its report is closed (child-safety evidence until
it's released).

**Storing the same thing in less space** (nobody notices):
- GIFs from the GIF picker play as small looping MP4s, like Discord: the
  picker shows GIPHY's MP4 previews and a posted GIPHY link plays its MP4
  (`<video autoplay loop muted playsinline>`, the first frame as poster; with
  "reduce motion" on, the still shows until hovered or tapped). The message
  still stores the GIPHY link, and older messages with `.gif` links are shown
  as MP4 too. Measured on real GIPHY GIFs: 9.4 MB of `.gif` → 1.6 MB of MP4
  (83% less; the 200 px previews 4.9 MB → 0.8 MB). GIF files people upload
  themselves stay as they are.
- Uploaded JPEG and PNG photos lose their hidden metadata (EXIF: above all
  the GPS location, camera serial numbers, embedded thumbnails; in PNGs the
  EXIF and XMP chunks) and sideways phone photos are turned upright. JPEGs over 2 MB are
  re-encoded at quality 90 only when that makes them at least 30% smaller;
  the pixel size never changes and colour profiles are kept. This happens
  before the file is saved, scanned or hashed, so the stored file is what a
  report refers to. GIFs, WebP, animated pictures and other files are left as
  they are. Server status → Storage shows how much it saved.

**Seeing it**: User settings → SITE OWNER → Server status → **Storage**: the
disk (total, used, free), the database, everything uploaded (added up from
the database every 10 minutes, by kind), the media cache, the backups folder
(from backup.sh's status file), growth in the last 7 and 30 days and "at this
rate the disk is full in about N months". **Show biggest users of space**
lists the 10 outhouses and 10 people with the most stored (noted in the Safety
log, like other looks at people).

**Alerts**: when free space drops under 20% or 10 GB (warning), then 10% or
7 GB (very low), whichever comes first, and when uploads pause, the site
owner gets one alert per crossing: a push notification, the same ntfy /
webhook as `deploy/healthcheck.sh` (`ALERT_NTFY_URL`, `ALERT_WEBHOOK_URL`) and
an email (when email is set up). It's logged in the Safety log, re-arms once
space has recovered (with a small margin, so it doesn't flap) and sends an
"all clear". SITE OWNER pages show an amber or red banner meanwhile.

**Safety stop**: under 5 GB free, new uploads (files, voice messages,
avatars and banners, emoji, stickers, sounds) are refused with *"The server is
nearly out of space, so uploads are paused for now. Messages still work."*
(HTTP 507). Text chat, voice, reactions and everything else carry on, and
uploads start again by themselves once there's space. Safety evidence, police
hand-over packages and backups are never stopped. The media proxy stops
adding to its cache (pictures are passed straight through) and trims it to a
quarter. The check reads a cached disk reading (every 30 s, and straight
after big writes), so it costs nothing per request.

| Setting | Default | |
|---|---|---|
| `STORAGE_WARN_PCT` / `STORAGE_WARN_GB` | 20 / 10 | first alert (whichever comes first) |
| `STORAGE_CRIT_PCT` / `STORAGE_CRIT_GB` | 10 / 7 | second alert |
| `STORAGE_MIN_FREE_GB` | 5 | uploads pause below this |
| `MEDIA_PROXY_CACHE_MB` / `MEDIA_PROXY_MAX_AGE_DAYS` | 2048 / 30 | the media cache |

**Moving to the cloud later**: everything uploaded is a file named by its
random key in one folder, and the database already knows each file's size,
so the files could move to S3-compatible object storage (Backblaze B2,
Cloudflare R2, Wasabi, MinIO) behind the same `/files/...` links without
changing messages. That isn't built yet; until then a bigger disk (or moving
`UPLOAD_DIR` onto one) is the way to grow.

## Desktop app (Windows)
See [desktop/README.md](desktop/README.md): push to talk that works in game, notifications and a tray icon.

## Hosting it for real
See [deploy/README.md](deploy/README.md): one command sends Outhouse to an Ubuntu server and runs it at your domain with HTTPS, voice and everything.

## Testing on other devices at home (HTTPS)
`start.ps1` also runs Caddy, an HTTPS front door, because browsers only allow the microphone on HTTPS (or localhost).
1. Open these ports once (PowerShell **as Administrator**). `-Profile Any` matters: Windows often marks home Wi-Fi as "Public", and Private-only rules then do nothing.
   ```powershell
   New-NetFirewallRule -DisplayName "Outhouse voice UDP" -Direction Inbound -Protocol UDP -LocalPort 7882 -Action Allow -Profile Any
   New-NetFirewallRule -DisplayName "Outhouse voice TCP" -Direction Inbound -Protocol TCP -LocalPort 7880,7881,8443,8080 -Action Allow -Profile Any
   ```
2. On the other device open `https://<your-PC-IP>:8443` (start.ps1 prints it) and click past the certificate warning ("Advanced" → "Proceed"). Voice and the microphone then work.
3. To skip the warning for good on a device, install Caddy's certificate on it: `docker compose cp caddy:/data/caddy/pki/authorities/local/root.crt caddy-root.crt` and open that file on the device to trust it.

This is for home testing only; real hosting gets a proper certificate for outhouse.chat.

## Voice notes
- Voice uses LiveKit in Docker by default. The `--dev` keys in `.env.example` are fine on your own PC; set real keys before hosting publicly.
- If voice is choppy, click **Voice connected** in the voice panel to see the route (UDP or TCP), ping and packet loss. TCP means UDP 7882 is blocked. Loss over UDP usually comes from Docker Desktop's network forwarding on Windows: `.\start.ps1 -NativeVoice` downloads LiveKit for Windows once (into `tools\`) and runs it directly instead.
- Browsers only allow the microphone on `https://` sites or `localhost`, so other devices at home use `https://<your-PC-IP>:8443`.
- Push to talk works while the Outhouse window is focused; the desktop app will make it work in game.

## Webhooks
Create one in Outhouse settings → Webhooks & news feeds, then POST Discord-style JSON to it:
```powershell
$body = @{
  username = "Raid Bot"
  content  = "Raid in 30!"
  embeds   = @(@{ title = "Tonight"; color = 16737077; fields = @(@{ name = "Time"; value = "8pm"; inline = $true }) })
} | ConvertTo-Json -Depth 5
Invoke-RestMethod -Method Post -ContentType "application/json" -Body $body -Uri "http://localhost:8080/api/webhooks/ID/TOKEN"
```
Add `?wait=true` to get the message back. Note: services on the internet can only reach your webhook once Outhouse is hosted somewhere public (see the infrastructure doc).

## Checks
Every push to GitHub runs `.github/workflows/ci.yml`: builds and tests the
server, runs `ci/smoke.sh` (the whole API against a real Postgres, including a
live bot and raid reminders) and `ci/ui_test.py` (clicks through the site in
headless Chrome), and builds the Windows installer and Android APK. Security
jobs run `cargo audit`, check the vendored LiveKit client against npm, and
scan a test server with OWASP ZAP (`ci/zap.sh`, false positives explained in
`ci/zap-rules.tsv`). To check the live sites, see "Security checks" in
`deploy/README.md` (`deploy/security-scan.sh`).

## Next up (see the project docs for the full plan)
1. Battle.net character linking (pick your character when signing up for raids)
2. Loot notes
3. Mobile push notifications
