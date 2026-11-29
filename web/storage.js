// Disk space (crates/server/src/storage.rs), for the site owner:
// User settings → SITE OWNER → Server status → Storage, and a red/amber
// banner on every SITE OWNER page while the disk is low. Outhouse has no
// storage quotas and never deletes anyone's files to make room: this is
// about seeing it coming.
// Loaded after admin-extras.js and safety.js (drawServerStatus,
// drawSiteOwnerTab, openSafetyConsole, fmtSize, relTime, el, api, tryApi).

const ST_KINDS = {
  message: "Files in messages",
  profile: "Avatars, banners & outhouse pictures",
  emoji: "Emoji",
  sticker: "Stickers",
  sound: "Soundboards",
  personal_sound: "Personal sounds",
  draft: "Waiting to be sent",
  evidence: "Kept as safety evidence",
};

// Sizes up to terabytes (fmtSize stops at MB).
function stSize(bytes) {
  const b = Number(bytes) || 0;
  if (b >= 1024 ** 4) return `${(b / 1024 ** 4).toFixed(2)} TB`;
  if (b >= 1024 ** 3) return `${(b / 1024 ** 3).toFixed(1)} GB`;
  return fmtSize(b);
}

function stBanner(b) {
  if (!b) return null;
  const cls = b.level === "warn" ? "warn" : "bad";
  return el("div", { class: `st-banner ${cls}`, role: "alert" },
    el("strong", {}, b.level === "warn" ? "⚠ " : "⛔ ", b.title),
    el("span", {}, b.message));
}

function stMonths(m) {
  if (m == null) return null;
  if (m < 1) return "less than a month";
  if (m >= 24) return `about ${Math.round(m / 12)} years`;
  return `about ${Math.round(m)} month${Math.round(m) === 1 ? "" : "s"}`;
}

async function drawStorageSection(main) {
  const s = await api("GET", "/api/safety/storage").catch(() => null);
  if (!s || !main.isConnected) return null;
  if (state.safety) state.safety.storage = s.banner || null;
  const item = (label, value, cls = "", extra = null) => el("div", { class: `status-item ${cls}` },
    el("div", { class: "status-label" }, label), el("div", { class: "status-value" }, value), extra);
  const d = s.disk;
  const levelCls = { ok: "good", warn: "warn", crit: "bad", stop: "bad" }[s.level] || "";
  const bar = d ? el("div", { class: `st-bar ${levelCls}`, role: "img", "aria-label": `${Math.round(100 - d.free_pct)}% of the disk used` },
    el("div", { class: "st-bar-used", style: `width:${Math.min(100, Math.max(0, 100 - d.free_pct)).toFixed(1)}%` })) : null;
  const u = s.uploads || {};
  const kinds = (u.by_kind || []).filter((k) => k.bytes > 0);
  const g = s.growth || {};
  const months = stMonths(g.months_until_full);
  const mc = s.media_cache || {};
  const bk = s.backups;
  const ph = s.photos || {};
  const t = s.thresholds || {};
  const saved = Math.max(0, (ph.bytes_before || 0) - (ph.bytes_after || 0));
  const topBox = el("div", { class: "st-top" });
  const section = el("section", { class: "st-section", "data-level": s.level },
    el("h3", {}, "Storage"),
    stBanner(s.banner),
    d ? el("div", { class: "st-disk" },
      el("div", { class: "st-disk-line" },
        el("strong", {}, `${stSize(d.used_bytes)} used of ${stSize(d.total_bytes)}`),
        el("span", { class: "muted" }, ` · ${stSize(d.free_bytes)} free (${d.free_pct}%)`)),
      bar) : el("p", { class: "muted small" }, "Couldn't read the disk."),
    el("div", { class: "status-grid st-grid" },
      item("Uploaded files", `${stSize(u.bytes || 0)} in ${(u.files || 0).toLocaleString()} file${u.files === 1 ? "" : "s"}`, "",
        kinds.length ? el("div", { class: "st-kinds muted small" }, kinds.map((k) => el("div", {}, `${ST_KINDS[k.kind] || k.kind}: ${stSize(k.bytes)}`)),
          u.dm_bytes ? el("div", {}, `(${stSize(u.dm_bytes)} of it in DMs)`) : null) : null),
      item("Database", s.database_bytes != null ? stSize(s.database_bytes) : "?"),
      item("Media proxy cache", `${stSize(mc.bytes || 0)} of ${stSize(mc.limit_bytes || 0)}${mc.paused ? " · not growing (disk low)" : ""}`, mc.paused ? "warn" : "",
        el("div", { class: "muted small" }, `Pictures from other sites; older than ${mc.max_age_days || 30} days or over the limit go first.`)),
      item("Backups", bk ? (bk.dir_bytes != null ? `${stSize(bk.dir_bytes)} in the backups folder${bk.kept ? ` (${bk.kept} kept)` : ""}` : `Last one ${bk.last_size || "?"}`) : "Not visible here",
        bk ? "" : "unknown",
        el("div", { class: "muted small" }, bk ? (bk.last_time ? `Last backup ${relTime(bk.last_time)}. Usually on the same disk.` : "") : "backup.sh hasn't left a status file the server can read.")),
      item("Growth", `+${stSize(g.added_7d || 0)} in 7 days · +${stSize(g.added_30d || 0)} in 30 days`, "",
        el("div", { class: "muted small" }, months ? `At this rate the disk is full in ${months}.` : "Not growing at the moment.")),
      item("Photo clean-up", ph.photos ? `${ph.photos} photo${ph.photos === 1 ? "" : "s"} · ${stSize(saved)} saved` : "No photos since the server started", "",
        el("div", { class: "muted small" }, ph.photos
          ? `Location (GPS) removed from ${ph.gps_removed}, ${ph.rotated} turned upright, ${ph.reencoded} large one${ph.reencoded === 1 ? "" : "s"} stored smaller. Since the server started.`
          : "Uploaded photos lose their hidden details (like GPS) and are stored upright, without visible change.")),
      item("Safety stop", s.uploads_paused ? "Uploads are paused" : "Uploads are on", s.uploads_paused ? "bad" : "good",
        el("div", { class: "muted small" }, `New uploads pause below ${t.min_free_gb} GB free; messages and voice keep working. Alerts below ${t.warn_pct}% / ${t.warn_gb} GB and ${t.crit_pct}% / ${t.crit_gb} GB free.`))),
    el("div", { class: "st-actions" },
      el("button", { type: "button", class: "ghost st-top-btn", onclick: async (e) => {
        const btn = e.currentTarget;
        btn.disabled = true;
        const top = await tryApi("GET", "/api/safety/storage/top").catch(() => null);
        btn.disabled = false;
        if (top) { btn.remove(); topBox.replaceChildren(stTopLists(top)); }
      } }, "Show biggest users of space"),
      el("span", { class: "muted small" }, "Opening the list is noted in the Safety log.")),
    topBox,
    el("p", { class: "muted small", style: "margin:0" },
      "No limits per outhouse or person, and nothing is deleted to make room. Drafts nobody sent go after an hour, files no message uses any more are removed, and the media cache cleans itself up."));
  return section;
}

function stTopLists(top) {
  const list = (title, rows, kind) => el("div", { class: "st-top-list" },
    el("h4", {}, title),
    rows.length ? el("ol", {}, rows.map((r) => el("li", {},
      el("span", { class: "st-top-name" }, kind === "people" ? `@${r.name}` : r.name),
      el("span", { class: "st-top-size" }, stSize(r.bytes)),
      el("span", { class: "muted small" }, `${r.files} file${r.files === 1 ? "" : "s"}`)))) : el("p", { class: "muted small" }, "Nothing stored yet."));
  return el("div", { class: "st-top-grid" }, list("Outhouses", top.outhouses || [], "outhouses"), list("People", top.people || [], "people"));
}

// Server status: Storage right under the main grid.
if (typeof drawServerStatus === "function") {
  const stBaseDrawServerStatus = drawServerStatus;
  drawServerStatus = async function (main) {
    await stBaseDrawServerStatus(main);
    const section = await drawStorageSection(main);
    if (!section || !main.isConnected) return;
    main.querySelector(".st-section")?.remove();
    const grid = main.querySelector(".status-grid");
    if (grid) grid.after(section); else main.append(section);
  };
}

// The banner on every SITE OWNER page while the disk is low.
if (typeof drawSiteOwnerTab === "function") {
  const stBaseDrawSiteOwnerTab = drawSiteOwnerTab;
  drawSiteOwnerTab = function (page, key, ctx) {
    const out = stBaseDrawSiteOwnerTab(page, key, ctx);
    const b = state.safety?.owner ? state.safety.storage : null;
    if (b && key !== "status") {
      // After the page has drawn (some pages redraw themselves).
      Promise.resolve(out).finally(() => {
        if (!page.isConnected || page.querySelector(".st-banner-wrap")) return;
        page.prepend(el("div", { class: "st-banner-wrap" }, stBanner(b),
          el("button", { type: "button", class: "ghost small-btn", onclick: () => ctx.draw("status") }, "Open Server status")));
      });
    }
    return out;
  };
}

// A storage alert's notification (or ?site=status) opens Server status.
(() => {
  const q = new URLSearchParams(location.search);
  if (q.get("site") !== "status") return;
  q.delete("site");
  const rest = q.toString();
  history.replaceState(null, "", location.pathname + (rest ? `?${rest}` : ""));
  const open = () => (state.safety?.owner && typeof openSafetyConsole === "function" ? openSafetyConsole("status") : null);
  let tries = 0;
  const wait = setInterval(() => { if (state.safety?.owner || ++tries > 40) { clearInterval(wait); open(); } }, 250);
})();
if (typeof openTarget === "function") {
  const stBaseOpenTarget = openTarget;
  openTarget = function (target) {
    if (target?.channel_id === "storage" && typeof openSafetyConsole === "function") return openSafetyConsole("status");
    return stBaseOpenTarget(target);
  };
}
