// Outhouse web client: plain JavaScript, no build step.
"use strict";

const AVATAR_COLOURS = ["#ff6b35", "#ffb347", "#fbbf24", "#f2917a", "#4ade80", "#a1a1aa"];
const TEXT = 0;
const VOICE = 2;
// A channel category (a header text and voice channels sit under).
const CATEGORY = 4;
const QUICK_REACTIONS = ["👍", "😂", "❤️", "🔥", "😮", "😢"];
const EMOJI = [
  "😀", "😂", "🤣", "😊", "😍", "😎", "🤔", "😮", "😢", "😭", "😡", "🥳",
  "👍", "👎", "👏", "🙌", "🙏", "💪", "👀", "🤝", "✅", "❌", "⚠️", "💯",
  "❤️", "🧡", "💛", "💚", "💙", "💜", "🔥", "✨", "🎉", "🏆", "🎯", "💀",
  "⚔️", "🛡️", "🏹", "🪄", "🐉", "💎", "🍺", "☕", "🍕", "🚽", "🧻", "📞",
];
const TIMEOUTS = [["5 minutes", 5], ["1 hour", 60], ["1 day", 1440], ["1 week", 10080]];

const state = {
  token: localStorage.getItem("outhouse_token"),
  me: null,
  guilds: [],
  guildId: null,
  channels: [],
  channelId: null,
  messages: [],
  members: [],
  roles: [],
  permList: [],
  P: {},
  myPerms: { guild: 0n, channels: {}, top: 0 },
  ws: null,
  heartbeat: null,
  reconnectDelay: 1000,
  replyTo: null,
  editingId: null,
  editDraft: "",
  pendingFiles: [],
  typing: new Map(), // channelId -> Map(userId -> {name, until})
  lastTypingSent: 0,
  unreadGuilds: new Set(),
  voiceStates: new Map(), // userId -> voice state, for the open outhouse
  sounds: [],
  voice: {
    room: null,
    channelId: null,
    guildId: null,
    connecting: false,
    muted: false,
    deafened: false,
    canSpeak: true,
    pttDown: false,
    speaking: new Set(),
    serverMuted: false,   // muted by a moderator
    serverDeafened: false,
    canStream: false,     // allowed to share their screen here
    sharing: false,       // sharing their screen right now
  },
};

// Voice preferences live in this browser only.
const prefs = {
  get(key, fallback) {
    try { const v = localStorage.getItem(`outhouse_${key}`); return v === null ? fallback : JSON.parse(v); } catch { return fallback; }
  },
  set(key, value) {
    try { localStorage.setItem(`outhouse_${key}`, JSON.stringify(value)); } catch { /* storage unavailable */ }
  },
};

const $ = (id) => document.getElementById(id);

// Your own mute / deafen are remembered between visits and applied when
// you join voice (like Discord's user panel).
state.voice.muted = !!prefs.get("self_muted", false);
state.voice.deafened = !!prefs.get("self_deafened", false);
function saveSelfVoice() {
  prefs.set("self_muted", !!state.voice.muted);
  prefs.set("self_deafened", !!state.voice.deafened);
}

// ---------- small helpers ----------

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") node.className = v;
    else if (k === "style") node.style.cssText = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else if (v === true) node.setAttribute(k, "");
    else if (v !== false && v != null) node.setAttribute(k, v);
  }
  for (const c of children.flat()) {
    if (c == null || c === false || c === "") continue;
    node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return node;
}

// append() and friends turn null into the text "null" (and false into
// "false"): leave out empty bits, like el() does, so `cond ? node : null`
// is always safe.
for (const proto of [Element.prototype, DocumentFragment.prototype]) {
  for (const name of ["append", "prepend", "replaceChildren", "before", "after"]) {
    const orig = proto[name];
    if (typeof orig !== "function") continue;
    proto[name] = function (...nodes) {
      return orig.apply(this, nodes.filter((n) => n != null && n !== false));
    };
  }
}

const big = (s) => BigInt(s || 0);
const idGt = (a, b) => big(a) > big(b);

function colourFor(id) {
  let h = 0;
  for (const ch of String(id)) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return AVATAR_COLOURS[h % AVATAR_COLOURS.length];
}

function hexColour(n) {
  return n ? "#" + Number(n).toString(16).padStart(6, "0") : null;
}

function initials(name) {
  return name.split(/\s+/).filter(Boolean).slice(0, 2).map((w) => [...w][0].toUpperCase()).join("");
}

// A picture if they've uploaded one, otherwise their first letter on a colour.
function avatarFor(id, name, size = 40, url) {
  const style = `width:${size}px;height:${size}px;flex-basis:${size}px`;
  const letter = () => {
    const node = el("div", { class: "avatar", style }, [...(name || "?").trim()][0]?.toUpperCase() || "?");
    node.style.background = colourFor(id);
    return node;
  };
  const src = url ?? memberById(id)?.avatar_url ?? (state.me && id === state.me.id ? state.me.avatar_url : null);
  if (!src) return letter();
  const img = el("img", { class: "avatar img", src, alt: "", style });
  img.addEventListener("error", () => img.replaceWith(letter()));
  return img;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.hidden = true), 3500);
}

function fmtSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

async function copy(text, what = "Copied") {
  try {
    await navigator.clipboard.writeText(text);
    toast(`${what} to clipboard.`);
  } catch {
    toast("Couldn't copy.");
  }
}

async function api(method, path, body) {
  const isForm = body instanceof FormData;
  const res = await fetch(path, {
    method,
    headers: {
      ...(body && !isForm ? { "Content-Type": "application/json" } : {}),
      ...(state.token ? { Authorization: `Bearer ${state.token}` } : {}),
    },
    body: body ? (isForm ? body : JSON.stringify(body)) : undefined,
  });
  if (res.status === 401 && state.token) {
    signOut(false);
    throw new Error("Your session expired. Sign in again.");
  }
  const data = res.status === 204 ? null : await res.json().catch(() => null);
  // Staff changed their username: nothing works until they pick a new one (names.js).
  if (res.status === 403 && data?.code === "must_choose_username") {
    if (typeof onMustChooseUsername === "function") onMustChooseUsername();
    const err = new Error(data.error);
    err.quiet = true;
    throw err;
  }
  if (!res.ok) throw new Error((data && data.error) || `Request failed (${res.status})`);
  return data;
}

const tryApi = (...args) => api(...args).catch((err) => { if (!err.quiet) toast(err.message); throw err; });

function timeLabel(iso) {
  const d = new Date(iso);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return d.toDateString() === today.toDateString() ? `Today at ${time}` : `${d.toLocaleDateString()} ${time}`;
}

// ---------- permissions ----------

function can(key, channelId) {
  const bit = state.P[key];
  if (bit == null) return false;
  const bits = channelId ? big(state.myPerms.channels[channelId]) : state.myPerms.guild;
  return (bits & bit) === bit;
}

const currentGuild = () => state.guilds.find((g) => g.id === state.guildId);
const isOwner = () => currentGuild()?.owner_id === state.me?.id;
const roleById = (id) => state.roles.find((r) => r.id === id);
const memberById = (id) => state.members.find((m) => m.id === id);

function memberTop(m) {
  if (!m) return 0;
  if (m.id === currentGuild()?.owner_id) return Infinity;
  return Math.max(0, ...m.role_ids.map((id) => roleById(id)?.position ?? 0));
}

function myTop() {
  return isOwner() ? Infinity : state.myPerms.top;
}

function canModerate(member, key) {
  return can(key) && member.id !== state.me.id && member.id !== currentGuild()?.owner_id && myTop() > memberTop(member);
}

function memberColour(userId) {
  const m = memberById(userId);
  if (!m) return null;
  const coloured = m.role_ids.map(roleById).filter((r) => r && r.color).sort((a, b) => b.position - a.position);
  return coloured.length ? hexColour(coloured[0].color) : null;
}

function isTimedOut(m) {
  return m.timeout_until && new Date(m.timeout_until) > new Date();
}

// ---------- context menus and popovers ----------

let openMenus = [];

function closeMenus(fromDepth = 0) {
  while (openMenus.length > fromDepth) openMenus.pop().remove();
}

function placeFixed(node, x, y) {
  document.body.append(node);
  const r = node.getBoundingClientRect();
  const left = Math.max(8, Math.min(x, window.innerWidth - r.width - 8));
  const top = Math.max(8, Math.min(y, window.innerHeight - r.height - 8));
  node.style.left = `${left}px`;
  node.style.top = `${top}px`;
}

// items: {label, onClick, danger, disabled, checked, swatch, submenu} | "sep" | {quick, onPick}
function openMenu(x, y, items, depth = 0) {
  closeMenus(depth);
  const menu = el("div", { class: "menu", role: "menu" });
  const visible = items.filter(Boolean);
  // Drop leading, trailing and doubled separators.
  const cleaned = visible.filter((it, i) => it !== "sep" || (i > 0 && i < visible.length - 1 && visible[i - 1] !== "sep"));
  for (const item of cleaned) {
    if (item === "sep") {
      menu.append(el("div", { class: "sep" }));
    } else if (item.custom) {
      menu.append(item.custom);
    } else if (item.quick) {
      menu.append(el("div", { class: "quick" },
        item.quick.map((e) => el("button", { title: e, onclick: () => { closeMenus(); item.onPick(e); } }, e))));
    } else {
      const btn = el("button", { role: "menuitem", class: item.danger ? "danger" : "", disabled: !!item.disabled },
        el("span", {},
          item.swatch ? el("span", { class: "swatch", style: `background:${item.swatch}` }) : null,
          item.label),
        item.submenu ? "›" : item.checked != null ? el("span", { class: `check${item.checked ? " on" : ""}` }, item.checked ? "✓" : "") : null,
      );
      if (item.submenu) {
        const openSub = () => {
          menu.querySelectorAll("button.open").forEach((b) => b.classList.remove("open"));
          btn.classList.add("open");
          const r = btn.getBoundingClientRect();
          const sub = openMenu(r.right + 4, r.top - 6, item.submenu, depth + 1);
          if (r.right + sub.offsetWidth + 8 > window.innerWidth) sub.style.left = `${Math.max(8, r.left - sub.offsetWidth - 4)}px`;
        };
        btn.addEventListener("mouseenter", openSub);
        btn.addEventListener("click", openSub);
      } else {
        btn.addEventListener("mouseenter", () => closeMenus(depth + 1));
        btn.addEventListener("click", () => {
          if (item.keepOpen) { item.onClick(); return; }
          closeMenus();
          item.onClick();
        });
      }
      menu.append(btn);
    }
  }
  placeFixed(menu, x, y);
  openMenus.push(menu);
  return menu;
}

let popover = null;
function closePopover() {
  if (popover) popover.remove();
  popover = null;
}

function openPopover(anchor, content, align = "above") {
  closePopover();
  closeMenus();
  popover = el("div", { class: "popover" }, content);
  const r = anchor.getBoundingClientRect();
  document.body.append(popover);
  const pr = popover.getBoundingClientRect();
  const x = Math.min(r.right - pr.width, window.innerWidth - pr.width - 8);
  const y = align === "above" ? r.top - pr.height - 8 : r.bottom + 8;
  placeFixed(popover, Math.max(8, x), Math.max(8, y));
  return popover;
}

document.addEventListener("mousedown", (e) => {
  if (openMenus.length && !openMenus.some((m) => m.contains(e.target))) closeMenus();
  if (popover && !popover.contains(e.target) && !e.target.closest("#gif-btn, #emoji-btn, .msg-actions, .menu, .vp-btn, .vp-status, #update-btn")) closePopover();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closeMenus();
    closePopover();
    document.querySelector(".lightbox")?.remove();
  }
});
window.addEventListener("resize", () => {
  closeMenus();
  // The soundboard's bottom sheet on phones survives the on-screen keyboard.
  // So does a profile card's (it has a message box).
  // And the time picker's (native date and time pickers can resize the page).
  if (!((popover?.classList.contains("sb-pop") || popover?.classList.contains("pc-sheet") || popover?.classList.contains("tt-sheet")) && window.innerWidth <= 760)) closePopover();
});
window.addEventListener("blur", () => closeMenus());

// Replace the browser's right-click menu inside the app (text boxes keep theirs).
document.addEventListener("contextmenu", (e) => {
  if ($("app").hidden) return;
  if (e.target.closest("input, textarea")) return;
  e.preventDefault();
  const target = e.target.closest("[data-menu]");
  if (!target) return;
  const handler = MENUS[target.dataset.menu];
  if (handler) handler(e, target);
});

// `forText`: custom emoji go in as :name: (the server swaps in the picture).
function emojiPicker(anchor, onPick, { forText = false } = {}) {
  const grid = el("div", { class: "emoji-grid" },
    EMOJI.map((e) => el("button", { title: e, onclick: () => { closePopover(); onPick(e); } }, e)));
  openPopover(anchor, typeof customEmojiTabs === "function" ? customEmojiTabs(grid, onPick, forText) : grid);
}

// Simple dialog returning the entered text (or null).
function ask(title, { placeholder = "", value = "", confirm = "OK", readOnly = false, body = null, allowEmpty = false } = {}) {
  return new Promise((resolve) => {
    const input = el("input", { placeholder, value, readonly: readOnly });
    const dialog = el("dialog", {},
      el("form", { method: "dialog" },
        el("h2", {}, title),
        body,
        input,
        el("div", { class: "row" },
          el("button", { type: "button", class: "ghost", onclick: () => dialog.close("") }, readOnly ? "Close" : "Cancel"),
          readOnly ? null : el("button", { type: "submit", class: "primary", value: "ok" }, confirm),
        ),
      ),
    );
    dialog.addEventListener("close", () => {
      const ok = dialog.returnValue === "ok";
      const v = input.value.trim();
      dialog.remove();
      resolve(!ok ? null : allowEmpty ? v : v || null);
    });
    document.body.append(dialog);
    dialog.showModal();
    input.focus();
    if (readOnly) input.select();
  });
}

function confirmBox(title, message, confirm = "Confirm") {
  return new Promise((resolve) => {
    const dialog = el("dialog", {},
      el("form", { method: "dialog" },
        el("h2", {}, title),
        el("p", { class: "muted", style: "margin:0" }, message),
        el("div", { class: "row" },
          el("button", { type: "button", class: "ghost", onclick: () => dialog.close("") }, "Cancel"),
          el("button", { type: "submit", class: "primary", value: "ok" }, confirm),
        ),
      ),
    );
    dialog.addEventListener("close", () => { dialog.remove(); resolve(dialog.returnValue === "ok"); });
    document.body.append(dialog);
    dialog.showModal();
  });
}

// ---------- auth ----------

let registering = false;

function showAuth() {
  $("app").hidden = true;
  $("auth").hidden = false;
  showAuthCard("auth-form");
}

// One card at a time on the sign-in screen: sign in / sign up, the
// two-factor code step, or "Forgot password?".
function showAuthCard(id) {
  for (const card of ["auth-form", "auth-2fa-form", "auth-forgot-form"]) {
    const node = $(card);
    if (node) node.hidden = card !== id;
  }
}

// How many days sign-in IP addresses are kept (the server's IP_RETENTION_DAYS).
let ipRetentionDaysCache = null;
function ipRetentionDays() {
  ipRetentionDaysCache ??= fetch("/api/auth/registration")
    .then((r) => r.json())
    .then((d) => Number(d.ip_retention_days) || 90)
    .catch(() => 90);
  return ipRetentionDaysCache;
}

function ipRetentionLine(days) {
  return `To keep Outhouse safe, sign-in IP addresses are kept for ${days} days and only the site owner can see them.`;
}

function setAuthMode(isRegister) {
  registering = isRegister;
  $("display-name-field").hidden = !isRegister;
  // New accounts give an email (password resets go there once confirmed).
  $("email-field").hidden = !isRegister;
  $("email-hint").hidden = !isRegister;
  $("email-field").querySelector("input").required = isRegister;
  $("auth-forgot").hidden = isRegister;
  // Sign-ups give a date of birth (only the age group is kept).
  $("birth-date-field").hidden = !isRegister;
  $("birth-date-hint").hidden = !isRegister;
  $("birth-date-field").querySelector("input").required = isRegister;
  // Sign-in IP addresses are kept for a while (only the site owner sees them).
  $("ip-hint").hidden = !isRegister;
  if (isRegister) ipRetentionDays().then((days) => { $("ip-days").textContent = String(days); });
  if (isRegister) {
    // Email isn't set up on this server yet: say the link comes later.
    fetch("/api/auth/registration").then((r) => r.json()).then((d) => {
      $("email-hint").textContent = d.email_available === false
        ? "For password resets and security notices only. Nobody else sees it. (This server can't send email yet, so the confirmation link comes later.)"
        : "For password resets and security notices only. Nobody else sees it. We'll send a link to confirm it.";
    }).catch(() => {});
  }
  $("auth-submit").textContent = isRegister ? "Create account" : "Sign in";
  $("auth-toggle").textContent = isRegister ? "Already have an account? Sign in" : "New here? Create an account";
  $("auth-subtitle").textContent = isRegister ? "Grab a spot out the back." : "Welcome back. Pull up a seat.";
  $("auth-error").textContent = "";
}

$("auth-toggle").addEventListener("click", () => setAuthMode(!registering));

$("auth-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const form = new FormData(e.target);
  const body = { username: form.get("username"), password: form.get("password") };
  if (registering) {
    body.email = form.get("email") || "";
    body.display_name = form.get("display_name") || null;
    body.birth_date = form.get("birth_date") || null;
    // Servers that only take sign-ups by invite (REGISTRATION=invite) check this.
    try { const invite = sessionStorage.getItem("outhouse_pending_invite"); if (invite) body.invite = invite; } catch { /* storage blocked */ }
  }
  $("auth-error").textContent = "";
  try {
    const res = await api("POST", registering ? "/api/auth/register" : "/api/auth/login", body);
    // Two-factor on: the code step comes next (the password was right).
    if (res.mfa_required) {
      e.target.reset();
      return showCodeStep(res);
    }
    finishSignIn(res);
    e.target.reset();
  } catch (err) {
    $("auth-error").textContent = err.message;
  }
});

function finishSignIn(res) {
  state.token = res.token;
  localStorage.setItem("outhouse_token", res.token);
  start();
}

// ---- two-factor: the code step ----

let codeTicket = null;
let usingRecoveryCode = false;

function setRecoveryMode(on) {
  usingRecoveryCode = on;
  const input = $("auth-2fa-code");
  input.value = "";
  input.inputMode = on ? "text" : "numeric";
  input.maxLength = on ? 14 : 7;
  input.autocomplete = on ? "off" : "one-time-code";
  $("auth-2fa-label").firstChild.textContent = on ? "Recovery code" : "Code";
  $("auth-2fa-text").textContent = on
    ? "Enter one of the recovery codes you saved when you set up two-factor (like k7m2p-x9q4t). Each one works once."
    : "Enter the 6-digit code from your authenticator app.";
  $("auth-2fa-switch").textContent = on ? "Use a code from my app instead" : "Use a recovery code instead";
  $("auth-2fa-error").textContent = "";
}

function showCodeStep(res) {
  codeTicket = res.ticket;
  setRecoveryMode(false);
  showAuthCard("auth-2fa-form");
  $("auth-2fa-code").focus();
}

$("auth-2fa-switch").addEventListener("click", () => { setRecoveryMode(!usingRecoveryCode); $("auth-2fa-code").focus(); });
$("auth-2fa-back").addEventListener("click", () => { codeTicket = null; showAuthCard("auth-form"); });
$("auth-2fa-trust").addEventListener("change", () => { $("auth-2fa-days").disabled = !$("auth-2fa-trust").checked; });

$("auth-2fa-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("auth-2fa-error").textContent = "";
  const btn = $("auth-2fa-submit");
  btn.disabled = true;
  try {
    const res = await api("POST", "/api/auth/login/2fa", {
      ticket: codeTicket,
      code: $("auth-2fa-code").value.trim(),
      trust_days: $("auth-2fa-trust").checked ? Number($("auth-2fa-days").value) : 0,
    });
    codeTicket = null;
    $("auth-2fa-code").value = "";
    showAuthCard("auth-form");
    finishSignIn(res);
  } catch (err) {
    $("auth-2fa-error").textContent = err.message;
    // An expired ticket or too many tries: back to the password.
    if (/sign in again/i.test(err.message)) {
      setTimeout(() => { codeTicket = null; showAuthCard("auth-form"); $("auth-error").textContent = err.message; }, 1500);
    }
  } finally {
    btn.disabled = false;
  }
});

// ---- forgot password ----

$("auth-forgot").addEventListener("click", () => {
  $("auth-forgot-done").hidden = true;
  $("auth-forgot-error").textContent = "";
  const typed = $("auth-form").querySelector("input[name=username]").value.trim();
  if (typed) $("auth-forgot-login").value = typed;
  showAuthCard("auth-forgot-form");
  $("auth-forgot-login").focus();
});
$("auth-forgot-back").addEventListener("click", () => showAuthCard("auth-form"));

$("auth-forgot-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("auth-forgot-error").textContent = "";
  const btn = $("auth-forgot-submit");
  btn.disabled = true;
  try {
    const res = await api("POST", "/api/auth/forgot", { login: $("auth-forgot-login").value.trim() });
    const done = $("auth-forgot-done");
    done.textContent = res.message;
    done.classList.toggle("warn", res.email_available === false);
    done.hidden = false;
  } catch (err) {
    $("auth-forgot-error").textContent = err.message;
  } finally {
    btn.disabled = false;
  }
});

async function signOut(callServer = true) {
  await leaveVoice(callServer).catch(() => {});
  if (callServer) await api("POST", "/api/auth/logout").catch(() => {});
  localStorage.removeItem("outhouse_token");
  state.token = null;
  if (state.ws) {
    state.ws.onclose = null;
    state.ws.close();
  }
  clearInterval(state.heartbeat);
  showAuth();
}

$("logout").addEventListener("click", () => signOut());
$("user-settings").addEventListener("click", () => openUserSettings());
$("me-mute").addEventListener("click", () => toggleMute());
$("me-deafen").addEventListener("click", () => toggleDeafen());

// ---------- gateway ----------

function connect() {
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(`${proto}://${location.host}/api/gateway`);
  state.ws = ws;
  ws.onopen = () => ws.send(JSON.stringify({ op: "IDENTIFY", d: { token: state.token } }));
  ws.onmessage = (e) => handleEvent(JSON.parse(e.data));
  ws.onclose = () => {
    $("conn-status").classList.remove("up");
    clearInterval(state.heartbeat);
    if (!state.token) return;
    setTimeout(connect, state.reconnectDelay);
    state.reconnectDelay = Math.min(state.reconnectDelay * 2, 30000);
  };
}

const findMessage = (id) => state.messages.find((m) => m.id === id);

function handleEvent({ t, d }) {
  switch (t) {
    case "DRAFT_SCANNED":
      onDraftScanned(d);
      break;
    case "READY": {
      state.reconnectDelay = 1000;
      $("conn-status").classList.add("up");
      clearInterval(state.heartbeat);
      state.heartbeat = setInterval(() => state.ws.send(JSON.stringify({ op: "HEARTBEAT" })), 30000);
      state.me = d.user;
      state.guilds = d.guilds;
      api("GET", "/api/users/@me/site-owner").then((r) => { state.siteOwner = !!r?.site_owner; }).catch(() => { state.siteOwner = false; });
      renderMe();
      renderGuilds();
      loadUnread();
      onReady();
      const saved = localStorage.getItem("outhouse_guild");
      const pick = state.guilds.find((g) => g.id === (state.guildId || saved)) || state.guilds[0];
      if (state.home || (saved === "@home" && !state.guildId)) openHome(state.channelId);
      else if (pick) selectGuild(pick.id, state.channelId);
      else renderEmpty();
      break;
    }
    case "GUILD_CREATE":
      if (!state.guilds.some((g) => g.id === d.id)) state.guilds.push(d);
      renderGuilds();
      loadUnread();
      break;
    case "GUILD_DELETE": {
      const g = state.guilds.find((x) => x.id === d.guild_id);
      state.guilds = state.guilds.filter((x) => x.id !== d.guild_id);
      if (g && state.guildId === d.guild_id) {
        toast(`You're no longer in ${g.name}.`);
        state.guildId = null;
        if (state.guilds[0]) selectGuild(state.guilds[0].id);
        else openHome();
      }
      renderGuilds();
      loadUnread();
      break;
    }
    case "GUILD_REFRESH":
      if (d.guild_id === state.guildId) refreshGuild();
      loadUnread();
      break;
    case "CHANNEL_CREATE":
      if (d.guild_id === state.guildId && !state.channels.some((c) => c.id === d.id)) {
        state.channels.push(d);
        refreshGuild();
      }
      loadUnread();
      break;
    case "CHANNEL_DELETE":
      if (d.guild_id === state.guildId) {
        state.channels = state.channels.filter((c) => c.id !== d.id);
        if (state.channelId === d.id) {
          const first = state.channels.find((c) => c.kind === TEXT);
          if (first) selectChannel(first.id);
        }
        renderChannels();
      }
      loadUnread();
      break;
    case "MESSAGE_CREATE": {
      clearTyping(d.channel_id, d.author_id);
      const ch = state.channels.find((c) => c.id === d.channel_id);
      desktopNotifyMessage(d, ch);
      if (ch) ch.last_message_id = d.id;
      if (d.author_id === state.me.id && ch) ch.last_read_id = d.id;
      noteUnreadMessage(d);
      // While looking at older messages (from search or pins) new ones wait for "Jump to present".
      if (d.channel_id === state.channelId && !state.detached) {
        if (!findMessage(d.id)) {
          state.messages.push(d);
          renderMessages();
          if (document.hasFocus()) ackChannel();
        }
      }
      renderChannels();
      break;
    }
    case "MESSAGE_UPDATE": {
      const i = state.messages.findIndex((m) => m.id === d.id);
      if (i >= 0) {
        state.messages[i] = d;
        renderMessages();
      }
      onMessageChanged(d.channel_id);
      break;
    }
    case "MESSAGE_DELETE": {
      if (d.channel_id === state.channelId) {
        state.messages = state.messages.filter((m) => m.id !== d.id);
        renderMessages();
      }
      onMessageChanged(d.channel_id);
      // If that was the channel's newest message, the server has moved its
      // "newest" back; fetch it so the channel doesn't stay unread.
      state.goneIds.add(d.id);
      const gone = state.channels.find((c) => c.id === d.channel_id);
      if (gone?.last_message_id === d.id || state.unread.get(d.channel_id)?.last_message_id === d.id) loadUnread();
      break;
    }
    case "CHANNEL_ACK":
      onChannelAck(d);
      break;
    case "REACTION_ADD":
    case "REACTION_REMOVE": {
      const m = d.channel_id === state.channelId && findMessage(d.message_id);
      if (!m) break;
      let r = m.reactions.find((x) => x.emoji === d.emoji);
      if (t === "REACTION_ADD") {
        if (!r) m.reactions.push((r = { emoji: d.emoji, user_ids: [] }));
        if (!r.user_ids.includes(d.user_id)) r.user_ids.push(d.user_id);
      } else if (r) {
        r.user_ids = r.user_ids.filter((u) => u !== d.user_id);
        if (!r.user_ids.length) m.reactions = m.reactions.filter((x) => x !== r);
      }
      renderMessages();
      break;
    }
    case "TYPING_START":
      if (d.user_id !== state.me.id) {
        if (!state.typing.has(d.channel_id)) state.typing.set(d.channel_id, new Map());
        state.typing.get(d.channel_id).set(d.user_id, { name: d.display_name, until: Date.now() + 9000 });
        renderTyping();
      }
      break;
    case "MEMBER_JOIN":
      if (d.guild_id === state.guildId && !memberById(d.member.id)) {
        state.members.push(d.member);
        renderMembers();
        toast(`${d.member.display_name} wandered in.`);
      }
      break;
    case "MEMBER_LEAVE":
      if (d.guild_id === state.guildId) {
        state.members = state.members.filter((m) => m.id !== d.user_id);
        renderMembers();
      }
      break;
    case "PRESENCE_UPDATE": {
      const m = memberById(d.user_id);
      if (m && m.online !== d.online) {
        m.online = d.online;
        renderMembers();
      }
      break;
    }
    case "VOICE_STATE_UPDATE":
      if (d.user_id === state.me.id && typeof voiceSelfUpdate === "function") voiceSelfUpdate(d);
      if (d.guild_id === state.guildId) {
        const before = state.voiceStates.get(d.user_id);
        if (d.channel_id) state.voiceStates.set(d.user_id, d);
        else state.voiceStates.delete(d.user_id);
        if (state.voice.channelId && d.user_id !== state.me.id) {
          const joined = d.channel_id === state.voice.channelId && before?.channel_id !== state.voice.channelId;
          const left = before?.channel_id === state.voice.channelId && d.channel_id !== state.voice.channelId;
          if (joined) chime(660, 880);
          if (left) chime(880, 520);
        }
        renderChannels();
      }
      break;
    case "SOUNDBOARD_PLAY":
      if (d.channel_id === state.voice.channelId && !isLocallyMuted(d.user_id)) playSound(d.url, d.volume);
      break;
    case "VOICE_MOVE":
      if (typeof onVoiceMove === "function") onVoiceMove(d);
      break;
    case "VOICE_KICKED":
      if (typeof onVoiceKicked === "function") onVoiceKicked(d);
      break;
    case "ENTRANCE_SOUND":
      if (typeof onEntranceSound === "function") onEntranceSound(d);
      break;
    case "SOUNDS_CHANGED":
      if (d.guild_id === state.guildId) loadSounds();
      if (typeof onSoundsChanged === "function") onSoundsChanged(d);
      break;
    case "COMMANDS_CHANGED":
      if (d.guild_id === state.guildId) loadCommands();
      break;
    case "INVALID_SESSION":
      signOut(false);
      break;
  }
}

let ackTimer = null;
function ackChannel() {
  clearTimeout(ackTimer);
  ackTimer = setTimeout(() => {
    const ch = state.channels.find((c) => c.id === state.channelId);
    if (!ch) return;
    // Read up to the newest message shown. At the bottom, also cover the
    // channel's newest message even if it isn't shown to you (held for review,
    // from someone blocked) or the channel is empty, so it can't stay unread.
    let upto = state.messages[state.messages.length - 1]?.id;
    if (!state.detached && ch.last_message_id && (!upto || idGt(ch.last_message_id, upto))) upto = ch.last_message_id;
    if (!upto || (ch.last_read_id && !idGt(upto, ch.last_read_id))) return;
    ch.last_read_id = upto;
    noteChannelRead(ch.id, upto);
    api("POST", `/api/channels/${ch.id}/ack`, { message_id: upto }).catch(() => {});
    renderChannels();
  }, 400);
}
window.addEventListener("focus", ackChannel);

// ---------- rendering: rail, channels, members ----------

function renderMe() {
  $("me-name").textContent = state.me.display_name;
  const a = $("me-avatar");
  const url = state.me.avatar_url;
  a.textContent = url ? "" : [...state.me.display_name][0].toUpperCase();
  a.style.background = url ? `center / cover no-repeat url("${url}")` : colourFor(state.me.id);
  a.style.cursor = "pointer";
  a.onclick = (e) => openProfile(state.me.id, e.currentTarget);
  renderSelfVoiceButtons();
}

function renderGuilds() {
  $("guild-list").replaceChildren(
    ...state.guilds.map((g) =>
      el("button", {
        class: `guild${g.id === state.guildId ? " active" : ""}`,
        title: g.name,
        "aria-label": g.name,
        "data-menu": "guild",
        "data-id": g.id,
        onclick: () => selectGuild(g.id),
      }, initials(g.name), guildBadge(g.id)),
    ),
  );
}

function renderEmpty() {
  $("guild-name").textContent = "No outhouse yet";
  for (const id of ["channel-tree", "member-list"]) $(id).replaceChildren();
  $("invite-btn").hidden = true;
  $("channel-add").hidden = true;
  $("composer-input").disabled = true;
  $("channel-name").textContent = "—";
  $("messages").replaceChildren(
    el("div", { class: "empty" },
      el("p", {}, "You're not in any outhouses yet."),
      el("p", {}, "Build one with ", el("strong", {}, "+"), " or join a friend's with an invite code."),
    ),
  );
}

function isUnread(c) {
  return c.kind === TEXT && c.last_message_id && (!c.last_read_id || idGt(c.last_message_id, c.last_read_id));
}

// Channels in list order: by position (the server numbers them in list
// order), then ID.
const byPosition = (a, b) => (a.position - b.position) || (a.id.length - b.id.length) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

// The channel list as a tree, the way it's drawn: uncategorised text and
// voice channels, then each category with its text channels above its voice
// channels (Discord's rule). A category shows if you can see a channel in it,
// or can see it and manage channels (so empty ones show to people who can
// fill them). Channels whose category you can't see count as uncategorised.
function channelTree(channels = state.channels) {
  const cats = channels.filter((c) => c.kind === CATEGORY).sort(byPosition);
  const known = new Set(cats.map((c) => c.id));
  const groups = new Map();
  const group = (parent, kind) => {
    const key = `${parent || ""}:${kind}`;
    if (!groups.has(key)) groups.set(key, []);
    return groups.get(key);
  };
  for (const c of channels.filter((x) => x.kind === TEXT || x.kind === VOICE).sort(byPosition)) {
    group(known.has(c.parent_id) ? c.parent_id : null, c.kind).push(c);
  }
  const categories = cats
    .map((cat) => ({ cat, text: group(cat.id, TEXT), voice: group(cat.id, VOICE) }))
    .filter((t) => t.text.length || t.voice.length || (t.cat.id in (state.myPerms?.channels || {})
      ? can("view_channel", t.cat.id) && can("manage_channels", t.cat.id)
      : can("manage_channels"))); // just made, before its permissions are fetched
  return { text: group(null, TEXT), voice: group(null, VOICE), categories };
}

// Dragging channels around (desktop, Manage Channels, not while previewing a role).
const channelDragOk = () => can("manage_channels") && !state.preview && !(typeof isTouch === "function" && isTouch());

function channelRow(c, drag) {
  if (c.kind === VOICE) {
    const here = [...state.voiceStates.values()].filter((v) => v.channel_id === c.id);
    const mine = state.voice.channelId === c.id;
    return el("div", { class: "ch-item voice-item", "data-id": c.id, draggable: drag ? "true" : false },
      el("button", {
        class: `channel voice${mine ? " active" : ""}`,
        "data-menu": "channel",
        "data-id": c.id,
        title: can("connect", c.id) ? `Join ${c.name}` : "You can't join this channel",
        onclick: () => joinVoice(c.id),
      }, el("span", { class: "hash" }, "🔈"), c.name),
      ...here.map((v) => {
        const m = memberById(v.user_id);
        const speaking = mine && state.voice.speaking.has(v.user_id);
        const live = mine && v.user_id === state.me.id && state.voice.live;
        return el("div", { class: `voice-user${speaking ? " speaking" : ""}${live ? " live" : ""}`, "data-menu": "member", "data-id": v.user_id },
          avatarFor(v.user_id, m?.display_name, 22),
          el("span", { class: "vname" }, m?.display_name ?? "Someone"),
          typeof voiceUserIcons === "function" ? voiceUserIcons(v, mine)
            : v.deafened ? el("span", { class: "vicon", title: "Deafened" }, "🎧") : v.muted ? el("span", { class: "vicon", title: "Muted" }, "🔇") : null);
      }));
  }
  return el("div", { class: "ch-item", "data-id": c.id, draggable: drag ? "true" : false },
    el("button", {
      class: `channel text${c.id === state.channelId ? " active" : ""}${c.id !== state.channelId && isUnread(c) ? " unread" : ""}`,
      "data-menu": "channel",
      "data-id": c.id,
      onclick: () => selectChannel(c.id),
    }, el("span", { class: "hash" }, "#"), el("span", { class: "cname" }, c.name), channelBadge(c.id)));
}

// Collapsed categories still show the open channel, the voice channel
// you're in, and channels with unread messages or mentions (as Discord does).
function showsWhenCollapsed(c) {
  if (c.kind === VOICE) return state.voice.channelId === c.id;
  return c.id === state.channelId || isUnread(c) || (typeof channelMentions === "function" && channelMentions(c.id) > 0);
}

function renderChannels() {
  const tree = channelTree();
  const drag = channelDragOk();
  const manage = can("manage_channels");
  const groupBox = (parent, kind, list) =>
    el("div", { class: `ch-group ${kind === VOICE ? "voice-group" : "text-group"}`, "data-parent": parent || "", "data-kind": kind }, list.map((c) => channelRow(c, drag)));
  const nodes = [];
  if (!tree.categories.length) {
    // No categories: the classic look, "TEXT CHANNELS" and "VOICE".
    nodes.push(
      el("div", { class: "section-label" }, "TEXT CHANNELS",
        manage ? el("button", { id: "new-channel", class: "icon-btn small", title: "Create channel", "aria-label": "Create channel", onclick: () => createChannel(TEXT) }, "+") : null),
      groupBox(null, TEXT, tree.text),
      el("div", { class: "section-label" }, "VOICE"),
      groupBox(null, VOICE, tree.voice));
  } else {
    nodes.push(groupBox(null, TEXT, tree.text), groupBox(null, VOICE, tree.voice));
    for (const { cat, text, voice } of tree.categories) {
      const collapsed = !!cat.collapsed;
      const shown = (list) => (collapsed ? list.filter(showsWhenCollapsed) : list);
      nodes.push(el("div", { class: `ch-category${collapsed ? " collapsed" : ""}`, "data-id": cat.id },
        el("div", {
          class: "category-head",
          "data-menu": "category",
          "data-id": cat.id,
          draggable: drag ? "true" : false,
          role: "button",
          tabindex: "0",
          "aria-expanded": collapsed ? "false" : "true",
          title: collapsed ? "Expand" : "Collapse",
          onclick: (e) => { if (!e.target.closest(".cat-add")) toggleCategory(cat); },
          onkeydown: (e) => { if ((e.key === "Enter" || e.key === " ") && !e.target.closest(".cat-add")) { e.preventDefault(); toggleCategory(cat); } },
        },
        el("span", { class: "cat-caret", "aria-hidden": "true" }, "›"),
        el("span", { class: "cat-name" }, cat.name.toUpperCase()),
        can("manage_channels", cat.id) ? el("button", {
          class: "icon-btn small cat-add", type: "button", title: "Create channel", "aria-label": `Create a channel in ${cat.name}`,
          onclick: (e) => { e.stopPropagation(); createChannel(TEXT, cat.id); },
        }, "+") : null),
        groupBox(cat.id, TEXT, shown(text)),
        groupBox(cat.id, VOICE, shown(voice))));
    }
  }
  const box = $("channel-tree");
  box.classList.toggle("has-categories", tree.categories.length > 0);
  box.classList.toggle("can-drag", drag);
  box.replaceChildren(...nodes);
  renderVoicePanel();
  $("channel-add").hidden = !manage;
  $("invite-btn").hidden = !can("create_invite");
}

// Collapse or expand a category (yours alone; remembered on the server).
function toggleCategory(cat, collapsed = !cat.collapsed) {
  cat.collapsed = collapsed;
  renderChannels();
  api("PUT", `/api/channels/${cat.id}/collapse`, { collapsed }).catch(() => {});
}

function renderMembers() {
  const owner = currentGuild()?.owner_id;
  const hoisted = state.roles.filter((r) => r.hoist && r.id !== state.guildId).sort((a, b) => b.position - a.position);
  const groups = new Map(hoisted.map((r) => [r.id, []]));
  const rest = [];
  const offline = [];
  for (const m of state.members) {
    if (!m.online) { offline.push(m); continue; }
    const top = hoisted.find((r) => m.role_ids.includes(r.id));
    (top ? groups.get(top.id) : rest).push(m);
  }
  const row = (m) =>
    el("div", { class: `member${isTimedOut(m) ? " timed-out" : ""}${m.online ? "" : " offline"}`, "data-menu": "member", "data-id": m.id },
      el("div", { class: "avatar-wrap", onclick: (e) => openProfile(m.id, e.currentTarget) }, avatarFor(m.id, m.display_name, 32), m.online ? el("span", { class: "status-dot" }) : null),
      el("div", { class: "info" },
        el("div", { style: memberColour(m.id) ? `color:${memberColour(m.id)}` : "" },
          m.display_name, m.id === owner ? el("span", { class: "crown", title: "Owner" }, "👑") : null,
          m.bot ? el("span", { class: "bot-tag" }, "BOT") : null),
        isTimedOut(m) ? el("div", { class: "sub" }, "Timed out") : null,
      ),
    );
  const nodes = [];
  for (const r of hoisted) {
    const list = groups.get(r.id);
    if (!list.length) continue;
    nodes.push(el("div", { class: "member-group" }, `${r.name.toUpperCase()} — ${list.length}`), ...list.map(row));
  }
  if (rest.length) nodes.push(el("div", { class: "member-group" }, `ONLINE — ${rest.length}`), ...rest.map(row));
  if (offline.length) nodes.push(el("div", { class: "member-group" }, `GONE HOME — ${offline.length}`), ...offline.map(row));
  $("member-list").replaceChildren(...nodes);
}

// ---------- rendering: messages ----------

// Mentions are stored as <@userId> and <@&roleId> so renames don't break them.
function mentionLabel(kind, id) {
  if (kind === "role") return `@${roleById(id)?.name ?? "deleted-role"}`;
  const m = memberById(id);
  return `@${m ? m.display_name : "unknown-user"}`;
}

function mentionPill(kind, id) {
  const pill = el("span", { class: "mention" }, mentionLabel(kind, id));
  if (kind === "role") {
    const c = hexColour(roleById(id)?.color);
    if (c) { pill.style.color = c; pill.style.background = `${c}26`; }
  }
  return pill;
}

// Plain-text version (for reply previews and the edit box).
function plainMentions(text) {
  return text.replace(/<@(&?)(\d+)>/g, (_, amp, id) => mentionLabel(amp ? "role" : "user", id))
    .replace(/<:([a-z0-9_]{2,32}):\d+>/g, ":$1:");
}

// A custom emoji from an outhouse (falls back to :name: if it's been deleted).
function customEmoji(name, id) {
  const img = el("img", { class: "custom-emoji", src: `/emojis/${id}`, alt: `:${name}:`, title: `:${name}:`, loading: "lazy", draggable: "false" });
  img.addEventListener("error", () => img.replaceWith(`:${name}:`));
  return img;
}

// A reaction's emoji: plain text, or a picture for custom ones.
function emojiLabel(emoji) {
  const m = /^<:([a-z0-9_]{2,32}):(\d+)>$/.exec(emoji);
  return m ? customEmoji(m[1], m[2]) : emoji;
}

function renderText(text) {
  const out = [];
  const usernames = new Set(state.members.map((m) => m.username));
  const pattern = /(https?:\/\/[^\s<]+)|`([^`\n]+)`|<@(&?)(\d+)>|<:([a-z0-9_]{2,32}):(\d+)>|(@[\w.]+)|\*\*([^*\n](?:[^\n]*?[^*\n])??)\*\*/g;
  let last = 0;
  for (const m of text.matchAll(pattern)) {
    if (m.index > last) out.push(text.slice(last, m.index));
    if (m[1]) out.push(el("a", { href: m[1], target: "_blank", rel: "noopener noreferrer" }, m[1]));
    else if (m[5]) out.push(customEmoji(m[5], m[6]));
    else if (m[2]) out.push(el("code", {}, m[2]));
    else if (m[4]) out.push(mentionPill(m[3] ? "role" : "user", m[4]));
    // **bold** (bots love it), with mentions and links inside still working.
    else if (m[8]) out.push(el("strong", {}, renderText(m[8])));
    else {
      const name = m[7].slice(1).toLowerCase();
      out.push(name === "everyone" || name === "here" || usernames.has(name) ? el("span", { class: "mention" }, m[7]) : m[7]);
    }
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function mentionsMe(m) {
  if (m.system) return false; // join and leave lines never ping
  const c = m.content.toLowerCase();
  const myRoles = memberById(state.me.id)?.role_ids ?? [];
  return c.includes(`<@${state.me.id}>`) || myRoles.some((r) => c.includes(`<@&${r}>`)) ||
    c.includes(`@${state.me.username}`) || c.includes("@everyone") || c.includes("@here") ||
    (m.reply_to && m.reply_to.author_id === state.me.id && m.author_id !== state.me.id);
}

function openLightbox(src) {
  document.body.append(el("div", { class: "lightbox", onclick: (e) => e.currentTarget.remove() }, el("img", { src, alt: "" })));
}

function renderAttachments(m) {
  if (!m.attachments.length) return null;
  return el("div", { class: "attachments" }, m.attachments.map((a) => {
    if (a.content_type.startsWith("image/")) {
      return el("img", { src: a.url, alt: a.filename, loading: "lazy", onclick: () => openLightbox(a.url) });
    }
    if (a.content_type.startsWith("video/")) return el("video", { src: a.url, controls: true, preload: "metadata" });
    if (a.content_type.startsWith("audio/")) return el("audio", { src: a.url, controls: true, preload: "metadata" });
    return el("div", { class: "file-card" }, "📄",
      el("div", {}, el("a", { href: a.url, target: "_blank", rel: "noopener" }, a.filename), el("div", { class: "size" }, fmtSize(a.size))));
  }));
}

// Only web links (and paths on this site) go in an href: embeds come from
// bots, webhooks and feeds, so a javascript: link is never made clickable.
function safeHref(url) {
  const u = String(url ?? "").trim();
  return /^https?:\/\//i.test(u) || (/^\/(?![/\\])/.test(u)) ? u : null;
}

function renderRich(e) {
  const colour = e.color ? hexColour(e.color) : "var(--ember)";
  const linkOrText = (text, url, cls) => safeHref(url)
    ? el("a", { class: cls, href: safeHref(url), target: "_blank", rel: "noopener noreferrer" }, text)
    : el("span", { class: cls }, text);
  return el("div", { class: "embed rich", style: `border-left-color:${colour}` },
    el("div", { class: "rich-main" },
      e.author_name ? el("div", { class: "rich-author" },
        localMedia(e.author_icon_url) ? el("img", { src: e.author_icon_url, alt: "" }) : null,
        linkOrText(e.author_name, e.author_url, "")) : null,
      e.title ? linkOrText(e.title, e.url, "title") : null,
      e.description ? el("div", { class: "desc" }, renderText(e.description)) : null,
      e.fields?.length ? el("div", { class: "rich-fields" }, e.fields.map((f) =>
        el("div", { class: `rich-field${f.inline ? " inline" : ""}` }, el("div", { class: "fname" }, f.name), el("div", { class: "fvalue" }, renderText(f.value))))) : null,
      localMedia(e.image_url) ? el("img", { class: "rich-image", src: e.image_url, alt: "", loading: "lazy", onclick: () => openLightbox(e.image_url) }) : null,
      e.footer || e.timestamp ? el("div", { class: "rich-footer" },
        [e.footer, e.timestamp ? new Date(e.timestamp).toLocaleString() : null].filter(Boolean).join(" • ")) : null,
    ),
    localMedia(e.thumbnail_url) ? el("img", { class: "rich-thumb", src: e.thumbnail_url, alt: "", loading: "lazy" }) : null,
  );
}

// Pictures and videos in embeds come from this server only: it rewrites
// remote addresses to its media proxy (/api/media/...). Anything else is
// left out rather than loaded from another site.
const localMedia = (url) => (typeof url === "string" && /^\/(?![/\\])/.test(url) ? url : null);

// The video ID in a YouTube link (watch?v=, youtu.be/, shorts/).
function youTubeId(url) {
  try {
    const u = new URL(url);
    const host = u.hostname.toLowerCase().replace(/^(www|m|music)\./, "");
    let id = null;
    if (host === "youtu.be") id = u.pathname.slice(1);
    else if (host === "youtube.com" || host === "youtube-nocookie.com") {
      id = u.pathname === "/watch" ? u.searchParams.get("v") : (u.pathname.match(/^\/(?:shorts|embed|live)\/([\w-]{11})/) || [])[1];
    }
    return /^[\w-]{11}$/.test(id || "") ? id : null;
  } catch { return null; }
}

// A YouTube card: our copy of the picture and a Play button. Nothing loads
// from YouTube until it's clicked; then its privacy-enhanced player
// (youtube-nocookie.com) goes in its place.
function clickToLoad(e, id) {
  const thumb = localMedia(e.image_url);
  const frame = el("div", { class: "ctl-frame" },
    thumb ? el("img", { src: thumb, alt: "", loading: "lazy" }) : null,
    el("button", { type: "button", class: "ctl-play", "aria-label": `Play ${e.title || "video"} (loads from YouTube)`, onclick: (ev) => {
      ev.stopPropagation();
      const start = (() => { try { const t = new URL(e.url).searchParams.get("t"); return t && /^\d+s?$/.test(t) ? `&start=${parseInt(t, 10)}` : ""; } catch { return ""; } })();
      frame.replaceChildren(el("iframe", {
        src: `https://www.youtube-nocookie.com/embed/${id}?autoplay=1&rel=0${start}`,
        title: e.title || "YouTube video", allow: "autoplay; encrypted-media; picture-in-picture; fullscreen",
        allowfullscreen: true, referrerpolicy: "strict-origin-when-cross-origin",
      }));
      frame.classList.add("playing");
    } }, el("span", { class: "ctl-icon", "aria-hidden": "true" }, "▶"), el("span", {}, "Play"), el("span", { class: "ctl-note" }, "loads from YouTube")));
  return el("div", { class: "embed video-card" },
    el("div", { class: "site" }, e.site_name || "YouTube"),
    e.title && safeHref(e.url) ? el("a", { class: "title", href: safeHref(e.url), target: "_blank", rel: "noopener noreferrer" }, e.title) : null,
    frame,
    el("div", { class: "ctl-hint muted small" }, "Playing it connects you to YouTube (youtube-nocookie.com)."));
}

function renderEmbeds(m) {
  if (!m.embeds.length) return null;
  return m.embeds.map((e) => {
    if (e.kind === "rich") return renderRich(e);
    if (e.kind === "image") {
      const src = localMedia(e.image_url);
      return src ? el("div", { class: "embed-image" }, el("img", { src, alt: "", loading: "lazy", onclick: () => openLightbox(src) })) : null;
    }
    if (e.kind === "gifv") {
      // A GIPHY GIF: its MP4, looping and muted, the first frame as poster.
      const src = localMedia(e.image_url);
      if (!src) return null;
      const v = loopingVideo(src, localMedia(e.thumbnail_url), { label: "GIF" });
      if (prefersLessMotion()) v.addEventListener("click", () => (v.paused ? v.play().catch(() => {}) : v.pause()));
      return el("div", { class: "embed-image embed-gifv" }, v, el("span", { class: "gifv-tag", "aria-hidden": "true" }, "GIF"));
    }
    if (e.kind === "video") {
      const src = localMedia(e.image_url);
      return src ? el("div", { class: "embed-image" }, el("video", { src, controls: true, preload: "metadata", playsinline: true })) : null;
    }
    const yt = youTubeId(e.url);
    if (yt) return clickToLoad(e, yt);
    return el("div", { class: "embed" },
      e.site_name ? el("div", { class: "site" }, e.site_name) : null,
      e.title && safeHref(e.url) ? el("a", { class: "title", href: safeHref(e.url), target: "_blank", rel: "noopener noreferrer" }, e.title)
        : e.title ? el("span", { class: "title" }, e.title) : null,
      e.description ? el("div", { class: "desc" }, e.description) : null,
      localMedia(e.image_url) ? el("img", { src: e.image_url, alt: "", loading: "lazy", onclick: () => openLightbox(e.image_url) }) : null,
    );
  });
}

function renderReactions(m) {
  if (!m.reactions.length) return null;
  return el("div", { class: "reactions" },
    m.reactions.map((r) => {
      const mine = r.user_ids.includes(state.me.id);
      const names = r.user_ids.map((id) => memberById(id)?.display_name || "someone").join(", ");
      return el("button", { class: `reaction${mine ? " me" : ""}`, title: names, onclick: () => toggleReaction(m, r.emoji) },
        emojiLabel(r.emoji), el("span", { class: "count" }, r.user_ids.length));
    }),
    can("add_reactions", state.channelId)
      ? el("button", { class: "reaction", title: "Add reaction", onclick: (e) => emojiPicker(e.currentTarget, (emoji) => toggleReaction(m, emoji)) }, "＋")
      : null,
  );
}

function messageActions(m) {
  // Join and leave lines aren't the member's to edit or delete.
  const mine = m.author_id === state.me.id && !m.system;
  const bar = el("div", { class: "msg-actions" },
    can("add_reactions", state.channelId)
      ? el("button", { title: "Add reaction", onclick: (e) => emojiPicker(e.currentTarget, (emoji) => toggleReaction(m, emoji)) }, "😀")
      : null,
    can("send_messages", state.channelId) ? el("button", { title: "Reply", onclick: () => startReply(m) }, "↩") : null,
    can("send_messages", state.channelId) && !m.thread_id && !m.system ? el("button", { class: "thread-btn", title: m.thread ? "Open thread" : "Start a thread", onclick: () => startThread(m) }, "🧵") : null,
    mine ? el("button", { title: "Edit", onclick: () => startEdit(m.id) }, "✎") : null,
    can("manage_messages", state.channelId)
      ? el("button", { class: `pin${m.pinned_at ? " on" : ""}`, title: m.pinned_at ? "Unpin" : "Pin", onclick: () => togglePin(m) }, "📌")
      : null,
    mine || can("manage_messages", state.channelId)
      ? el("button", { class: "danger", title: "Delete", onclick: (e) => deleteMessage(m, e.shiftKey) }, "🗑")
      : null,
    el("button", { title: "More", onclick: (e) => { const r = e.currentTarget.getBoundingClientRect(); MENUS.message({ clientX: r.left, clientY: r.bottom + 4 }, e.currentTarget.closest(".msg")); } }, "⋯"),
  );
  return bar;
}

// Members' names follow nickname changes live; webhook posts keep the name they were sent with.
const authorName = (m) => (m.author_bot ? null : memberById(m.author_id)?.display_name) ?? m.author_display_name;

// Opening a channel should land on the newest messages. Pictures, link
// cards and raid cards finish loading after the first draw and push the
// bottom further down, so stay pinned to the bottom for a few seconds
// unless the person scrolls themselves.
// When there are unread messages it lands on the "New messages" line instead.
let pinnedUntil = 0;
let pinTarget = null; // null = the bottom, otherwise a function returning a scrollTop
function pinScroll() {
  const box = $("messages");
  if (performance.now() >= pinnedUntil) return;
  const top = pinTarget ? pinTarget() : null;
  box.scrollTop = top == null ? box.scrollHeight : top;
}
function pinToBottom(ms = 3000, target = null) {
  pinnedUntil = performance.now() + ms;
  pinTarget = target;
  pinScroll();
  requestAnimationFrame(pinScroll);
  for (const t of [50, 150, 400, 800, 1500, 2500]) setTimeout(pinScroll, t);
}
const isPinnedToBottom = () => performance.now() < pinnedUntil;
// Phones and tablets: don't pop the on-screen keyboard just because a channel opened.
const touchFirst = () => window.__OUTHOUSE_PLATFORM__ === "android" || matchMedia("(pointer: coarse)").matches;
{
  const box = $("messages");
  const unpin = () => { pinnedUntil = 0; };
  box.addEventListener("wheel", unpin, { passive: true });
  box.addEventListener("touchstart", unpin, { passive: true });
  box.addEventListener("keydown", unpin);
  box.addEventListener("mousedown", (e) => { if (e.target === box) unpin(); }); // dragging the scrollbar
  // Something inside finished loading (picture, video poster): keep the bottom in view.
  box.addEventListener("load", pinScroll, true);
  if ("ResizeObserver" in window) new ResizeObserver(pinScroll).observe(box);
}

function renderMessages() {
  const box = $("messages");
  const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 150;
  const nodes = [];
  let prev = null;
  const marker = state.unreadMarker?.channelId === state.channelId ? state.unreadMarker.after : null;
  let markerShown = false;
  for (const m of state.messages) {
    if (marker && !markerShown && !m.ephemeral && idGt(m.id, marker) && m.author_id !== state.me?.id) {
      nodes.push(el("div", { class: "new-divider", id: "new-divider", role: "separator" }, el("span", {}, "New messages")));
      markerShown = true;
      prev = null; // start a fresh group under the line
    }
    // Join and leave lines (joinmsg.js): a one-liner, and the next message starts a new group.
    if (m.system && typeof renderSystemMessage === "function") {
      nodes.push(renderSystemMessage(m));
      prev = null;
      continue;
    }
    const grouped = prev && !m.reply_to && !m.ephemeral && !prev.ephemeral && !m.interaction && !m.event && !prev.event && !m.poll && !prev.poll && !m.lfg && !prev.lfg && !prev.thread && prev.author_id === m.author_id && prev.author_display_name === m.author_display_name &&
      new Date(m.created_at) - new Date(prev.created_at) < 5 * 60 * 1000;
    const colour = memberColour(m.author_id);
    const imageOnly = m.embeds.length === 1 && ["image", "gifv"].includes(m.embeds[0].kind) && m.content.trim() === m.embeds[0].url;
    const jumbo = /^(\s*<:[a-z0-9_]{2,32}:\d+>\s*){1,10}$/.test(m.content);
    const editing = state.editingId === m.id;
    // Bot buttons and menus, ephemeral replies and automod's "Filtered" cover (components.js).
    const hidden = typeof isFilteredHidden === "function" && isFilteredHidden(m);

    const body = el("div", { class: "msg-body" },
      grouped ? null : el("div", { class: "msg-meta" },
        el("span", { class: "msg-author", style: colour ? `color:${colour}` : "", onclick: (e) => openProfile(m.author_id, e.currentTarget) }, authorName(m)),
        m.author_bot ? el("span", { class: "bot-tag" }, "BOT") : null,
        el("time", { class: "msg-time", datetime: m.created_at, title: new Date(m.created_at).toLocaleString() }, timeLabel(m.created_at))),
      hidden ? filteredCover(m) : editing ? editBox(m) : (m.content && !imageOnly
        ? el("p", { class: `msg-text${jumbo ? " jumbo" : ""}` }, renderText(m.content), m.edited_at ? el("span", { class: "edited", title: new Date(m.edited_at).toLocaleString() }, "(edited)") : null)
        : null),
      m.event ? renderEventCard(m) : null,
      m.poll && !hidden ? renderPollCard(m) : null,
      hidden ? null : renderAttachments(m),
      hidden ? null : renderEmbeds(m),
      !hidden && typeof renderComponents === "function" ? renderComponents(m) : null,
      typeof filteredNote === "function" ? filteredNote(m) : null,
      m.ephemeral ? ephemeralNote(m) : null,
      renderReactions(m),
      m.thread ? threadLink(m.thread) : null,
    );

    const article = el("article", {
      class: `msg${grouped ? "" : " first"}${state.replyTo?.id === m.id ? " highlight" : ""}${mentionsMe(m) ? " mentions-me" : ""}${state.flashId === m.id ? " flash" : ""}${m.pinned_at ? " pinned" : ""}${m.ephemeral ? " ephemeral" : ""}`,
      "data-menu": m.ephemeral ? null : "message",
      "data-id": m.id,
      id: `msg-${m.id}`,
    }, grouped ? el("div", { class: "gutter" }) : messageAvatar(m), body, editing || m.ephemeral ? null : messageActions(m));

    if (m.interaction) {
      nodes.push(el("div", { class: "reply-ref interaction-ref" },
        "↱ ", el("strong", {}, memberById(m.interaction.user_id)?.display_name ?? m.interaction.display_name),
        " used ", el("code", {}, `/${m.interaction.command}`)));
    }
    if (m.reply_to) {
      nodes.push(el("div", { class: "reply-ref", onclick: () => jumpTo(m.reply_to.id) },
        "↱ ", el("strong", {}, m.reply_to.author_display_name), " ", plainTimeTags(plainMentions(m.reply_to.content)).replace(/\*\*(.+?)\*\*/g, "$1") || "(attachment)"));
    }
    nodes.push(article);
    prev = m;
  }
  if (!nodes.length) {
    const ch = state.channels.find((c) => c.id === state.channelId);
    const dm = ch && ch.kind !== TEXT && ch.kind !== VOICE;
    nodes.push(el("div", { class: "empty" }, el("p", {}, dm ? `This is the start of your chat with ${ch.name}.` : `This is the start of #${ch ? ch.name : "channel"}.`), el("p", {}, "Say g'day.")));
  }
  if (nodes.length && state.historyStart === state.channelId && state.messages.length) {
    nodes.unshift(el("div", { class: "history-start" }, "You've reached the start. Nothing older down the long drop."));
  }
  box.replaceChildren(...nodes);
  if (renderMessages.forceBottom || (nearBottom && isPinnedToBottom())) pinToBottom();
  else if (nearBottom) box.scrollTop = box.scrollHeight;
  renderMessages.forceBottom = false;
  const editing = box.querySelector(".edit-box textarea");
  if (editing && document.activeElement !== editing) {
    editing.focus();
    editing.setSelectionRange(editing.value.length, editing.value.length);
  }
}

function messageAvatar(m) {
  // Real people and bots follow their current picture; webhook posts keep the one they were sent with.
  const live = memberById(m.author_id)?.avatar_url;
  const node = avatarFor(m.author_id, authorName(m), 40, (m.author_bot && !memberById(m.author_id) ? m.author_avatar_url : live ?? m.author_avatar_url) || undefined);
  node.style.cursor = "pointer";
  node.addEventListener("click", (e) => openProfile(m.author_id, e.currentTarget));
  return node;
}

function jumpTo(id) {
  const node = $(`msg-${id}`);
  if (!node) return jumpToMessage(state.channelId, id);
  node.scrollIntoView({ behavior: "smooth", block: "center" });
  node.classList.add("highlight");
  setTimeout(() => node.classList.remove("highlight"), 1500);
}

function renderTyping() {
  const now = Date.now();
  const map = state.typing.get(state.channelId);
  const names = [];
  if (map) for (const [uid, t] of map) (t.until > now ? names.push(t.name) : map.delete(uid));
  const text = !names.length ? "" :
    names.length === 1 ? `${names[0]} is scribbling on the wall…` :
    names.length <= 3 ? `${names.join(", ")} are scribbling on the wall…` : "Several people are scribbling…";
  $("typing").textContent = text;
}
setInterval(renderTyping, 1000);

function clearTyping(channelId, userId) {
  state.typing.get(channelId)?.delete(userId);
  renderTyping();
}

// ---------- mentions while typing ----------

const mentionInput = $("composer-input");

// Readable text like "@Raiders" in the box maps to a stored token.
function mentionCandidates() {
  const list = [];
  if (can("mention_everyone", state.channelId)) {
    list.push({ text: "@everyone", token: "@everyone", label: "@everyone", sub: "Everyone in the outhouse" });
    list.push({ text: "@here", token: "@here", label: "@here", sub: "Everyone online" });
  }
  for (const r of state.roles) {
    if (r.id === state.guildId) continue;
    list.push({ text: `@${r.name}`, token: `<@&${r.id}>`, label: `@${r.name}`, sub: "Role", colour: hexColour(r.color) });
  }
  for (const m of state.members) {
    list.push({ text: `@${m.display_name}`, token: `<@${m.id}>`, label: m.display_name, sub: `@${m.username}`, userId: m.id });
  }
  return list;
}

// Swap readable mentions for tokens (longest names first so "@Raid Leaders"
// isn't caught by "@Raid").
function encodeMentions(text) {
  const cands = mentionCandidates().filter((c) => c.token !== c.text).sort((a, b) => b.text.length - a.text.length);
  let out = text;
  for (const c of cands) {
    const escaped = c.text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    out = out.replace(new RegExp(`${escaped}(?![\\w])`, "g"), c.token);
  }
  return out;
}

let mentionState = null; // { start, items, index, box }

function closeMentions() {
  mentionState?.box.remove();
  mentionState = null;
}

function updateMentions() {
  const caret = mentionInput.selectionStart ?? mentionInput.value.length;
  const before = mentionInput.value.slice(0, caret);
  const match = before.match(/(^|\s)@([^\s@]{0,32})$/);
  if (!match || !state.guildId) return closeMentions();
  const query = match[2].toLowerCase();
  const items = mentionCandidates()
    .filter((c) => c.label.toLowerCase().replace(/^@/, "").includes(query) || c.sub.toLowerCase().includes(query))
    .slice(0, 8);
  if (!items.length) return closeMentions();
  const start = caret - match[2].length - 1;
  const index = mentionState && mentionState.start === start ? Math.min(mentionState.index, items.length - 1) : 0;
  mentionState?.box.remove();
  const box = el("div", { class: "mention-list", role: "listbox" },
    el("div", { class: "mention-title" }, "MENTION"),
    items.map((c, i) => el("button", {
      type: "button",
      class: i === index ? "active" : "",
      onmousedown: (e) => { e.preventDefault(); pickMention(c); },
    },
      c.userId ? avatarFor(c.userId, c.label, 24) : el("span", { class: "mention-icon", style: c.colour ? `color:${c.colour}` : "" }, "@"),
      el("span", { class: "label", style: c.colour ? `color:${c.colour}` : "" }, c.label),
      el("span", { class: "sub" }, c.sub))),
  );
  $("composer-wrap").append(box);
  mentionState = { start, items, index, box };
}

function pickMention(c) {
  const caret = mentionInput.selectionStart ?? mentionInput.value.length;
  const text = `${c.text} `;
  mentionInput.value = mentionInput.value.slice(0, mentionState.start) + text + mentionInput.value.slice(caret);
  const pos = mentionState.start + text.length;
  mentionInput.setSelectionRange(pos, pos);
  closeMentions();
  mentionInput.focus();
  autosize();
}

mentionInput.addEventListener("keydown", (e) => {
  if (!mentionState) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    e.stopImmediatePropagation();
    const n = mentionState.items.length;
    mentionState.index = (mentionState.index + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    [...mentionState.box.querySelectorAll("button")].forEach((b, i) => b.classList.toggle("active", i === mentionState.index));
  } else if (e.key === "Enter" || e.key === "Tab") {
    e.preventDefault();
    e.stopImmediatePropagation();
    pickMention(mentionState.items[mentionState.index]);
  } else if (e.key === "Escape") {
    e.stopImmediatePropagation();
    closeMentions();
  }
});
mentionInput.addEventListener("input", updateMentions);
mentionInput.addEventListener("click", updateMentions);
mentionInput.addEventListener("blur", () => setTimeout(closeMentions, 150));

// ---------- message actions ----------

async function toggleReaction(m, emoji) {
  const mine = m.reactions.find((r) => r.emoji === emoji)?.user_ids.includes(state.me.id);
  const path = `/api/channels/${m.channel_id}/messages/${m.id}/reactions/${encodeURIComponent(emoji)}`;
  await tryApi(mine ? "DELETE" : "PUT", path).catch(() => {});
}

function startReply(m) {
  state.replyTo = { id: m.id, name: m.author_display_name };
  $("reply-name").textContent = m.author_display_name;
  $("reply-bar").hidden = false;
  $("composer-input").focus();
  renderMessages();
}

function cancelReply() {
  state.replyTo = null;
  $("reply-bar").hidden = true;
  renderMessages();
}
$("reply-cancel").addEventListener("click", cancelReply);

function startEdit(id) {
  state.editingId = id;
  state.editDraft = plainMentions(findMessage(id)?.content ?? "");
  renderMessages();
}

function editBox(m) {
  const ta = el("textarea", {}, state.editDraft);
  ta.addEventListener("input", () => (state.editDraft = ta.value));
  const finish = async (save) => {
    const content = encodeMentions(ta.value.trim());
    state.editingId = null;
    renderMessages();
    if (save && content !== m.content) {
      if (!content && !m.attachments.length) return deleteMessage(m);
      await tryApi("PATCH", `/api/channels/${m.channel_id}/messages/${m.id}`, { content }).catch(() => {});
    }
    $("composer-input").focus();
  };
  ta.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); finish(true); }
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); finish(false); }
  });
  return el("div", { class: "edit-box" }, ta, el("div", { class: "edit-hint" }, "Enter to save · Esc to cancel"));
}

async function deleteMessage(m, skipConfirm = false) {
  if (!skipConfirm && !(await confirmBox("Delete message?", "This can't be undone. (Tip: hold Shift to skip this.)", "Delete"))) return;
  await tryApi("DELETE", `/api/channels/${m.channel_id}/messages/${m.id}`).catch(() => {});
}

// ---------- composer: text, uploads, GIFs ----------

const input = $("composer-input");

function autosize() {
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, 200)}px`;
}

input.addEventListener("input", () => {
  autosize();
  if (input.value && Date.now() - state.lastTypingSent > 8000 && state.channelId) {
    state.lastTypingSent = Date.now();
    api("POST", `/api/channels/${state.channelId}/typing`).catch(() => {});
  }
});

input.addEventListener("keydown", (e) => {
  if (mentionState) return; // the mention list is handling keys
  if (e.key === "Enter" && !e.shiftKey) {
    e.preventDefault();
    $("composer").requestSubmit();
  } else if (e.key === "ArrowUp" && !input.value) {
    const mine = [...state.messages].reverse().find((m) => m.author_id === state.me.id && !m.system);
    if (mine) { e.preventDefault(); startEdit(mine.id); }
  } else if (e.key === "Escape" && state.replyTo) {
    cancelReply();
  }
});

input.addEventListener("paste", (e) => {
  const files = [...(e.clipboardData?.files || [])];
  if (files.length) { e.preventDefault(); addFiles(files); }
});

function addFiles(files) {
  if (!state.channelId) return;
  if (!can("attach_files", state.channelId)) return toast("You can't upload files here.");
  for (const f of files) {
    // 25 MB, or more in a Golden Outhouse / your DMs with Golden Throne (premium.js).
    if (typeof uploadTooBig === "function" ? uploadTooBig(f) : f.size > 25 * 1024 * 1024 && (toast(`${f.name} is over 25 MB.`), true)) continue;
    if (state.pendingFiles.length >= 10) { toast("Up to 10 files at a time."); break; }
    state.pendingFiles.push(f);
    startDraft(f, state.channelId, null, () => renderPendingFiles());
  }
  renderPendingFiles();
  input.focus();
}

// ---------- drafts: files go up as soon as they're added ----------
// Each file added to a message box is uploaded straight away (POST
// /api/channels/{id}/drafts), so the server's image detector can check a
// picture before it's sent: the card says "Checking…" and then, if it was
// flagged, "Will be held for review" (sending it is still allowed; it's
// held from the moment it's sent). Sending passes the drafts' IDs instead
// of the files. A file whose upload failed is sent the old way, in the
// message itself. Previews come from the file on this device: drafts are
// never served back.
const drafts = new Map();      // File -> draft
const draftsById = new Map();  // draft ID -> draft
// Scan results that arrived before their upload's reply did (a fast scan can
// finish while the reply is still on its way): applied when the reply lands.
const earlyDraftStates = new Map(); // draft ID -> state

// Asks the server for a draft's state while it's still being checked, in
// case the live "done" message was missed (reconnects, sleeping tabs).
function pollDraft(d) {
  clearTimeout(d.poll);
  if (!d.id || d.removed || d.sent || d.state !== "checking") return;
  d.poll = setTimeout(async () => {
    if (!d.id || d.removed || d.sent || d.state !== "checking") return;
    try {
      const r = await api("GET", `/api/drafts/${d.id}`);
      if (r?.state && r.state !== d.state && d.state === "checking") { d.state = r.state; draftChanged(d); }
    } catch { /* gone or offline: the send path handles it */ }
    pollDraft(d);
  }, 2500);
}

function draftChanged(d) {
  d.onChange?.();
  const waiters = d.waiters.splice(0);
  for (const w of waiters) w();
}

function startDraft(file, channelId, threadId, onChange) {
  const d = { file, channelId, threadId, id: null, state: "uploading", progress: 0, xhr: null, sent: false, removed: false, onChange, waiters: [] };
  drafts.set(file, d);
  const form = new FormData();
  form.append("file", file, file.name);
  if (threadId) form.append("thread_id", threadId);
  const xhr = new XMLHttpRequest();
  d.xhr = xhr;
  xhr.open("POST", `/api/channels/${channelId}/drafts`);
  if (state.token) xhr.setRequestHeader("Authorization", `Bearer ${state.token}`);
  xhr.upload.onprogress = (e) => {
    if (!e.lengthComputable) return;
    d.progress = e.loaded / e.total;
    d.onChange?.();
  };
  xhr.onload = () => {
    d.xhr = null;
    let body = null;
    try { body = JSON.parse(xhr.responseText); } catch { body = null; }
    if (xhr.status === 200 && body?.draft_id) {
      d.id = body.draft_id;
      draftsById.set(d.id, d);
      // A scan result may have beaten the reply here.
      if (d.state === "uploading") d.state = earlyDraftStates.get(d.id) || body.state || "clean";
      earlyDraftStates.delete(d.id);
      if (d.removed) return discardDraft(d);
      pollDraft(d);
    } else {
      // Sent with the message instead (the old way). Say why if it's
      // something the person can do something about.
      d.state = "failed";
      if (!d.removed && [400, 403, 429, 507].includes(xhr.status) && body?.error) toast(body.error);
    }
    draftChanged(d);
  };
  xhr.onerror = xhr.onabort = () => { d.xhr = null; d.state = "failed"; draftChanged(d); };
  xhr.send(form);
  return d;
}

function discardDraft(d) {
  d.removed = true;
  if (d.xhr) { d.xhr.abort(); return; }
  if (d.id) {
    draftsById.delete(d.id);
    api("DELETE", `/api/drafts/${d.id}`).catch(() => {});
  }
}

function onDraftScanned(ev) {
  const d = draftsById.get(ev.draft_id);
  if (!d) {
    earlyDraftStates.set(ev.draft_id, ev.state);
    setTimeout(() => earlyDraftStates.delete(ev.draft_id), 60000);
    return;
  }
  if (d.state === "failed") return;
  d.state = ev.state;
  draftChanged(d);
}

// Before sending: every upload finished, and pictures still being checked
// given up to ~3 seconds (then sent anyway: held as "Checking…" where that
// applies). `label(text)` shows what it's waiting for on the send button.
async function settleDrafts(files, label) {
  const ds = files.map((f) => drafts.get(f)).filter(Boolean);
  const until = (pred, ms) => new Promise((resolve) => {
    let timer = null;
    const check = () => {
      if (pred()) { clearTimeout(timer); resolve(); return; }
      for (const d of ds) if (!d.waiters.includes(check)) d.waiters.push(check);
    };
    if (ms) timer = setTimeout(() => { for (const d of ds) d.waiters = d.waiters.filter((w) => w !== check); resolve(); }, ms);
    check();
  });
  try {
    if (ds.some((d) => d.state === "uploading")) {
      label("Uploading…");
      await until(() => ds.every((d) => d.state !== "uploading"));
    }
    if (ds.some((d) => d.state === "checking")) {
      label("Checking pictures…");
      await until(() => ds.every((d) => d.state !== "checking"), 3000);
    }
  } finally {
    label(null);
  }
  const drafted = [];
  const direct = [];
  for (const f of files) {
    const d = drafts.get(f);
    if (d?.id && d.state !== "failed") drafted.push(d);
    else direct.push(f);
  }
  return { drafted, direct };
}

// Sent: the drafts are the message's files now (not deleted with the cards).
function draftsSent(drafted) {
  for (const d of drafted) { d.sent = true; draftsById.delete(d.id); }
}

// The server says a draft is gone (expired, say): next time, send the files.
function draftsFailed(drafted, err) {
  if (!/gone|expired/i.test(err?.message || "")) return;
  for (const d of drafted) { draftsById.delete(d.id); d.id = null; d.state = "failed"; }
}

// Shows `text` (or the normal icon, with null) on a send button.
function sendButtonLabel(btn) {
  let icon = null;
  return (text) => {
    if (!btn) return;
    if (text) {
      if (!icon) icon = [...btn.childNodes];
      btn.classList.add("send-waiting");
      btn.replaceChildren(el("span", { class: "mc-spinner", "aria-hidden": "true" }), el("span", {}, text));
    } else if (icon) {
      btn.classList.remove("send-waiting");
      btn.replaceChildren(...icon);
      icon = null;
    }
  };
}

const PF_RING = 2 * Math.PI * 15;

// What a pending file's card shows about its draft.
function draftBadge(f) {
  const d = drafts.get(f);
  if (!d) return null;
  if (d.state === "uploading") {
    const done = Math.max(0.04, Math.min(1, d.progress || 0));
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 36 36");
    svg.setAttribute("class", "pf-ring");
    for (const [cls, dash] of [["pf-ring-track", null], ["pf-ring-bar", done]]) {
      const c = document.createElementNS(ns, "circle");
      c.setAttribute("cx", "18"); c.setAttribute("cy", "18"); c.setAttribute("r", "15");
      c.setAttribute("class", cls);
      if (dash != null) c.setAttribute("stroke-dasharray", `${(PF_RING * dash).toFixed(1)} ${PF_RING.toFixed(1)}`);
      svg.append(c);
    }
    return el("div", { class: "pf-status pf-uploading", role: "status", "aria-label": `Uploading ${Math.round(done * 100)}%` }, svg);
  }
  if (d.state === "checking") {
    return el("div", { class: "pf-badge pf-checking", role: "status" }, el("span", { class: "mc-spinner", "aria-hidden": "true" }), "Checking…");
  }
  if (d.state === "held") return el("div", { class: "pf-badge pf-held", role: "status" }, "Will be held for review");
  if (d.state === "blur") return el("div", { class: "pf-badge pf-held", role: "status" }, "Will be blurred");
  return null;
}

// Cards for files waiting to be sent: a thumbnail for pictures (and the first
// frame of videos), an icon and name for anything else, and a ✕ to remove.
// Each composer gets its own drawer so preview URLs are freed (and drafts
// deleted) when files go. `draw.redraw()` draws the last list again (a
// draft's upload or check moved on).
function pendingFileDrawer() {
  const urls = new Map();
  const shown = new Set();
  let last = null;
  function draw(box, files, onRemove) {
    last = [box, files, onRemove];
    for (const [f, u] of urls) if (!files.includes(f)) { URL.revokeObjectURL(u); urls.delete(f); }
    for (const f of [...shown]) {
      if (files.includes(f)) continue;
      shown.delete(f);
      const d = drafts.get(f);
      if (d && !d.sent) discardDraft(d);
      drafts.delete(f);
    }
    for (const f of files) shown.add(f);
    box.hidden = !files.length;
    box.replaceChildren(...files.map((f, i) => {
      const isImage = f.type.startsWith("image/");
      const isVideo = f.type.startsWith("video/");
      let thumb;
      if (isImage || isVideo) {
        if (!urls.has(f)) urls.set(f, URL.createObjectURL(f));
        thumb = isImage
          ? el("img", { src: urls.get(f), alt: "", draggable: "false" })
          : el("video", { src: urls.get(f), muted: true, preload: "metadata", playsinline: true });
      } else {
        const ext = (f.name.split(".").pop() || "").slice(0, 4).toUpperCase();
        thumb = el("div", { class: "pf-icon" }, el("span", {}, "📄"), ext ? el("small", {}, ext) : null);
      }
      const d = drafts.get(f);
      return el("div", { class: `pending-file${isImage || isVideo ? " media" : ""}${d ? ` draft-${d.state}` : ""}`, title: `${f.name} · ${fmtSize(f.size)}` },
        thumb,
        draftBadge(f),
        el("div", { class: "pf-name" }, f.name),
        el("button", { type: "button", class: "pf-remove", "aria-label": `Remove ${f.name}`, onclick: () => onRemove(i) }, "✕"));
    }));
  }
  draw.redraw = () => { if (last) draw(...last); };
  return draw;
}
const drawMainPendingFiles = pendingFileDrawer();

function renderPendingFiles() {
  drawMainPendingFiles($("pending-files"), state.pendingFiles, (i) => { state.pendingFiles.splice(i, 1); renderPendingFiles(); });
}

$("attach-btn").addEventListener("click", () => $("file-input").click());
$("file-input").addEventListener("change", (e) => { addFiles([...e.target.files]); e.target.value = ""; });

let dragDepth = 0;
window.addEventListener("dragenter", (e) => {
  if ($("app").hidden || !state.channelId || !e.dataTransfer?.types.includes("Files")) return;
  dragDepth++;
  $("drop-overlay").hidden = false;
});
window.addEventListener("dragleave", () => { if (--dragDepth <= 0) { dragDepth = 0; $("drop-overlay").hidden = true; } });
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => {
  e.preventDefault();
  dragDepth = 0;
  $("drop-overlay").hidden = true;
  if (e.dataTransfer?.files.length) addFiles([...e.dataTransfer.files]);
});

let sendingFiles = false;

async function sendMessage(content) {
  content = encodeMentions(content);
  const channelId = state.channelId;
  const replyId = state.replyTo?.id;
  const files = [...state.pendingFiles];
  let msg;
  if (files.length) {
    if (sendingFiles) throw new Error("Still sending the last one…");
    sendingFiles = true;
    let drafted = [];
    try {
      const settled = await settleDrafts(files, sendButtonLabel($("composer").querySelector("button.send")));
      drafted = settled.drafted;
      const draftIds = drafted.map((d) => d.id);
      if (!settled.direct.length) {
        msg = await api("POST", `/api/channels/${channelId}/messages`, { content, reply_to_id: replyId || null, draft_ids: draftIds });
      } else {
        const form = new FormData();
        form.append("content", content);
        if (replyId) form.append("reply_to_id", replyId);
        if (draftIds.length) form.append("draft_ids", draftIds.join(","));
        for (const f of settled.direct) form.append("files", f, f.name);
        toast(`Uploading ${settled.direct.length} file${settled.direct.length > 1 ? "s" : ""}…`);
        msg = await api("POST", `/api/channels/${channelId}/messages/upload`, form);
      }
    } catch (err) {
      draftsFailed(drafted, err);
      throw err;
    } finally {
      sendingFiles = false;
    }
    draftsSent(drafted);
  } else {
    msg = await api("POST", `/api/channels/${channelId}/messages`, { content, reply_to_id: replyId || null });
  }
  // Files added while it was sending stay for the next message.
  state.pendingFiles = state.pendingFiles.filter((f) => !files.includes(f));
  renderPendingFiles();
  if (state.replyTo) cancelReply();
  if (channelId === state.channelId && !findMessage(msg.id)) {
    state.messages.push(msg);
    renderMessages.forceBottom = true;
    renderMessages();
  }
}

$("composer").addEventListener("submit", async (e) => {
  e.preventDefault();
  const content = input.value.trim();
  if ((!content && !state.pendingFiles.length) || !state.channelId) return;
  const command = !state.pendingFiles.length && matchCommand(content);
  input.value = "";
  autosize();
  try {
    if (command) await runCommand(command, content);
    else await sendMessage(content);
  } catch (err) {
    input.value = content;
    autosize();
    toast(err.message);
  }
});

$("emoji-btn").addEventListener("click", (e) => {
  if (popover) return closePopover();
  emojiPicker(e.currentTarget, (emoji) => {
    const pos = input.selectionStart ?? input.value.length;
    input.value = input.value.slice(0, pos) + emoji + input.value.slice(pos);
    input.focus();
    input.setSelectionRange(pos + emoji.length, pos + emoji.length);
  }, { forText: true });
});

// GIFs play as small looping MP4s (like Discord): a fraction of a .gif's
// size. People who ask for less motion see the first frame until they
// hover or focus it (or tap, on a posted GIF).
const prefersLessMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

function loopingVideo(src, poster, { label = "GIF", cls = "", onclick = null, width = 0, height = 0 } = {}) {
  const still = prefersLessMotion();
  const v = el("video", { class: `gifv ${cls}`.trim(), src, poster: poster || undefined, loop: true, muted: true, playsinline: true,
    autoplay: !still, preload: still ? "none" : "auto", disablepictureinpicture: true, "aria-label": label, title: label,
    tabindex: onclick ? "0" : undefined, width: width || undefined, height: height || undefined, onclick });
  v.muted = true; // the attribute alone isn't enough for autoplay everywhere
  if (still) {
    const play = () => v.play().catch(() => {});
    const stop = () => { v.pause(); v.currentTime = 0; };
    v.addEventListener("mouseenter", play);
    v.addEventListener("focus", play);
    v.addEventListener("mouseleave", stop);
    v.addEventListener("blur", stop);
  }
  return v;
}

function gifPreview(g, pick) {
  const onKey = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pick(); } };
  if (g.preview_mp4) {
    const v = loopingVideo(g.preview_mp4, g.still_url, { label: g.title || "GIF", cls: "gif-pick", onclick: pick, width: g.width, height: g.height });
    v.addEventListener("keydown", onKey);
    return v;
  }
  const src = prefersLessMotion() && g.still_url ? g.still_url : (g.preview_webp || g.preview_url);
  return el("img", { class: "gif-pick", src, alt: g.title, title: g.title, loading: "lazy", tabindex: "0", onclick: pick, onkeydown: onKey });
}

$("gif-btn").addEventListener("click", (e) => {
  if (popover) return closePopover();
  if (!state.channelId) return;
  const grid = el("div", { class: "gif-grid" }, el("p", { class: "muted" }, "Loading…"));
  const search = el("input", { placeholder: "Search GIFs", "aria-label": "Search GIFs" });
  let timer = null;
  const load = async (q) => {
    try {
      const gifs = await api("GET", `/api/gifs${q ? `?q=${encodeURIComponent(q)}` : ""}`);
      const send = (g) => { closePopover(); sendMessage(g.url).catch((err) => toast(err.message)); };
      grid.replaceChildren(...(gifs.length ? gifs.map((g) => gifPreview(g, () => send(g))) : [el("p", { class: "muted" }, "No GIFs found.")]));
    } catch (err) {
      grid.replaceChildren(el("p", { class: "muted" }, err.message));
    }
  };
  search.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(() => load(search.value.trim()), 350); });
  openPopover(e.currentTarget, el("div", { class: "gif-panel" }, search, grid, el("div", { class: "gif-credit" }, "Powered by GIPHY")));
  search.focus();
  load("");
});

// ---------- voice ----------

const LK = () => window.LivekitClient;

// A short two-note blip when someone joins or leaves your channel.
let chimeCtx = null;
function chime(from, to) {
  if (state.voice.deafened || !prefs.get("voice_chimes", true)) return;
  try {
    chimeCtx = chimeCtx || new AudioContext();
    const osc = chimeCtx.createOscillator();
    const gain = chimeCtx.createGain();
    const t = chimeCtx.currentTime;
    osc.frequency.setValueAtTime(from, t);
    osc.frequency.linearRampToValueAtTime(to, t + 0.12);
    gain.gain.setValueAtTime(0.0001, t);
    gain.gain.exponentialRampToValueAtTime(0.08, t + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.25);
    osc.connect(gain).connect(chimeCtx.destination);
    osc.start(t);
    osc.stop(t + 0.3);
  } catch { /* audio not available */ }
}

const userVolume = (userId) => prefs.get(`vol_${userId}`, 1);
// "Mute for me": only you stop hearing them (and their soundboard clips).
const isLocallyMuted = (userId) => prefs.get(`lmute_${userId}`, false);
const isDeafened = () => state.voice.deafened || state.voice.serverDeafened;

function applyVolume(participant) {
  if (!participant || participant.isLocal) return;
  const off = isDeafened() || isLocallyMuted(participant.identity);
  const volume = off ? 0 : userVolume(participant.identity) * outputVolume();
  try {
    participant.setVolume(volume);
    // Screen share sound has its own volume in LiveKit.
    const { Track } = LK();
    participant.setVolume(volume, Track.Source.ScreenShareAudio);
  } catch { /* participant gone */ }
}

function applyAllVolumes() {
  state.voice.room?.remoteParticipants.forEach(applyVolume);
}

function volumeSlider(m) {
  const value = el("span", { class: "vol-value" }, `${Math.round(userVolume(m.id) * 100)}%`);
  const slider = el("input", { type: "range", min: 0, max: 200, step: 5, value: Math.round(userVolume(m.id) * 100), "aria-label": `Volume for ${m.display_name}` });
  slider.addEventListener("input", () => {
    prefs.set(`vol_${m.id}`, slider.value / 100);
    value.textContent = `${slider.value}%`;
    applyVolume(state.voice.room?.remoteParticipants.get(m.id));
  });
  slider.addEventListener("dblclick", () => { slider.value = 100; slider.dispatchEvent(new Event("input")); });
  return el("div", { class: "menu-slider", title: "Double-click to reset to 100%" }, el("div", { class: "row" }, el("span", {}, "User volume"), value), slider);
}

// ---- Microphone pipeline ----
// mic → gain (input volume) → one track that we publish. Changing the mic,
// noise suppression or the volume only rewires the input side, so the
// published track never changes and push to talk stays instant.
const micPipe = { ctx: null, room: null, stream: null, src: null, gain: null, gate: null, gateOpen: false, dest: null, pub: null, ready: null };
const inputVolume = () => prefs.get("input_volume", 1);
// Voice activity sensitivity, in dB (Discord-style: -80 picks up everything, 0 nothing).
const vadDb = () => prefs.get("vad_db", -50);
const dbToRms = (db) => 10 ** (db / 20);
const levelPct = (rms) => Math.max(0, Math.min(100, ((20 * Math.log10(rms || 1e-6)) + 80) / 80 * 100));
const syncVadMarker = () => document.documentElement.style.setProperty("--vad-pos", `${levelPct(dbToRms(vadDb()))}%`);
syncVadMarker();

// The noise gate runs on the audio thread, so it reacts instantly even while
// Outhouse is a background tab (timers there slow down to once a second).
const GATE_CODE = `
class OuthouseGate extends AudioWorkletProcessor {
  constructor() {
    super();
    this.threshold = 0.003; this.enabled = true; this.g = 0; this.quiet = 1e9; this.frames = 0;
    this.port.onmessage = (e) => Object.assign(this, e.data);
  }
  process(inputs, outputs) {
    const inp = inputs[0], out = outputs[0];
    if (!inp || !inp.length) return true;
    const first = inp[0];
    let sum = 0;
    for (let i = 0; i < first.length; i++) sum += first[i] * first[i];
    const rms = Math.sqrt(sum / first.length);
    this.quiet = rms > this.threshold ? 0 : this.quiet + first.length;
    const open = !this.enabled || this.quiet < 0.35 * sampleRate; // stay open through short pauses
    const target = open ? 1 : 0;
    const attack = 1 / (0.005 * sampleRate), release = 1 / (0.06 * sampleRate);
    let g = this.g;
    for (let c = 0; c < out.length; c++) {
      const src = inp[c] || first, dst = out[c];
      g = this.g;
      for (let n = 0; n < dst.length; n++) {
        g = target > g ? Math.min(target, g + attack) : Math.max(target, g - release);
        dst[n] = src[n] * g;
      }
    }
    this.g = g;
    this.frames += first.length;
    if (this.frames >= sampleRate * 0.05) { this.frames = 0; this.port.postMessage({ open }); }
    return true;
  }
}
registerProcessor("outhouse-gate", OuthouseGate);`;
const gateModules = new WeakMap();
async function makeGate(ctx, onState) {
  if (!gateModules.has(ctx)) {
    const url = URL.createObjectURL(new Blob([GATE_CODE], { type: "application/javascript" }));
    gateModules.set(ctx, ctx.audioWorklet.addModule(url));
  }
  await gateModules.get(ctx);
  const node = new AudioWorkletNode(ctx, "outhouse-gate");
  if (onState) node.port.onmessage = (e) => onState(e.data.open);
  configureGate(node);
  return node;
}
// Push to talk doesn't use the gate: holding the button sends everything.
function configureGate(node, forceOpen = false) {
  node?.port.postMessage({ threshold: dbToRms(vadDb()), enabled: !forceOpen && !usingPtt() });
}
const outputVolume = () => prefs.get("output_volume", 1);

// (Re)opens the microphone with the current settings and plugs it in.
async function refreshMicInput() {
  if (!micPipe.gain) return;
  const stream = await navigator.mediaDevices.getUserMedia({ audio: micOptions() });
  micPipe.src?.disconnect();
  micPipe.stream?.getTracks().forEach((t) => t.stop());
  micPipe.stream = stream;
  micPipe.src = micPipe.ctx.createMediaStreamSource(stream);
  micPipe.src.connect(micPipe.gain);
}

async function buildMic(room) {
  micPipe.ctx = micPipe.ctx || new AudioContext();
  await micPipe.ctx.resume().catch(() => {});
  micPipe.gain = micPipe.ctx.createGain();
  micPipe.gain.gain.value = inputVolume();
  micPipe.dest = micPipe.ctx.createMediaStreamDestination();
  micPipe.gate = await makeGate(micPipe.ctx, (open) => { micPipe.gateOpen = open; });
  micPipe.gain.connect(micPipe.gate).connect(micPipe.dest);
  micPipe.room = room;
  await refreshMicInput();
  const { Track } = LK();
  micPipe.pub = await room.localParticipant.publishTrack(micPipe.dest.stream.getAudioTracks()[0], {
    source: Track.Source.Microphone, name: "microphone",
  });
}

function teardownMic() {
  micPipe.src?.disconnect();
  micPipe.gain?.disconnect();
  micPipe.gate?.disconnect();
  micPipe.stream?.getTracks().forEach((t) => t.stop());
  Object.assign(micPipe, { room: null, stream: null, src: null, gain: null, gate: null, gateOpen: false, dest: null, pub: null, ready: null });
}

const wantMic = () => {
  const v = state.voice;
  return !v.muted && !v.deafened && !v.serverMuted && !v.serverDeafened && (!usingPtt() || v.pttDown);
};

async function setMic(on) {
  const room = state.voice.room;
  if (!room || !state.voice.canSpeak) return;
  try {
    // LiveKit drops the mic track if a moderator's server mute took away the
    // right to publish it; start a fresh one when it's needed again.
    if (micPipe.room === room && micPipe.pub && !room.localParticipant.trackPublications.has(micPipe.pub.trackSid)) teardownMic();
    if (on && micPipe.room !== room) {
      micPipe.ready = micPipe.ready || buildMic(room).catch((err) => { teardownMic(); throw err; });
      await micPipe.ready;
    }
    const track = micPipe.pub?.track;
    if (!track || state.voice.room !== room) return;
    // Check again: push to talk may have been released while the mic was starting.
    if (wantMic()) await track.unmute(); else await track.mute();
  } catch (err) {
    toast(`Microphone problem: ${err.message}`);
  }
}

function micOptions() {
  const deviceId = prefs.get("input_device", "");
  return {
    echoCancellation: true,
    noiseSuppression: prefs.get("noise_suppression", true),
    autoGainControl: true,
    ...(deviceId ? { deviceId } : {}),
  };
}

const usingPtt = () => prefs.get("voice_mode", "vad") === "ptt";

async function syncMic() {
  await setMic(wantMic());
}

async function pushVoiceState() {
  if (!state.voice.room) return;
  api("POST", "/api/voice/state", { muted: state.voice.muted, deafened: state.voice.deafened, streaming: !!state.voice.sharing }).catch(() => {});
}

// `moved`: a moderator moved you, maybe to an outhouse you're not looking at
// ({ guildId, name }); the server has already checked you can join.
async function joinVoice(channelId, moved = null) {
  if (state.voice.channelId === channelId || state.voice.connecting) return;
  if (!LK()) return toast("The voice library didn't load. Check your internet connection and refresh.");
  if (!moved && !can("connect", channelId)) return toast("You can't join this voice channel.");
  await leaveVoice(true);
  state.voice.connecting = true;
  renderVoicePanel();
  let res;
  try {
    res = await api("POST", `/api/channels/${channelId}/voice/join`);
  } catch (err) {
    state.voice.connecting = false;
    renderVoicePanel();
    return toast(err.message);
  }
  const { Room, RoomEvent } = LK();
  const output = prefs.get("output_device", "");
  const room = new Room({
    adaptiveStream: true,
    dynacast: true,
    audioCaptureDefaults: micOptions(),
    // Plays voices through Web Audio, so volumes can go above 100%.
    webAudioMix: true,
    // DTX stops sending during silence, which can clip the start of words.
    publishDefaults: { dtx: false, red: true },
    ...(output ? { audioOutput: { deviceId: output } } : {}),
  });
  room
    .on(RoomEvent.TrackSubscribed, (track, _pub, participant) => {
      if (track.kind === "video") { if (typeof renderScreens === "function") renderScreens(); return; }
      if (track.kind !== "audio") return;
      const audio = track.attach();
      audio.dataset.identity = participant.identity;
      $("voice-audio").append(audio);
      applyVolume(participant);
    })
    .on(RoomEvent.TrackUnsubscribed, (track) => {
      track.detach().forEach((e) => e.remove());
      // The publication still holds the track at this point; redraw just after.
      if (track.kind === "video" && typeof renderScreens === "function") setTimeout(renderScreens, 0);
    })
    .on(RoomEvent.TrackUnpublished, () => { if (typeof renderScreens === "function") setTimeout(renderScreens, 0); })
    .on(RoomEvent.ParticipantDisconnected, () => { if (typeof renderScreens === "function") setTimeout(renderScreens, 0); })
    .on(RoomEvent.LocalTrackPublished, () => { if (typeof onLocalTracksChanged === "function") onLocalTracksChanged(); })
    .on(RoomEvent.LocalTrackUnpublished, () => { if (typeof onLocalTracksChanged === "function") onLocalTracksChanged(); })
    .on(RoomEvent.ParticipantConnected, applyVolume)
    .on(RoomEvent.MediaDevicesError, (err) => toast(`Microphone problem: ${err.message}`))
    .on(RoomEvent.Disconnected, () => {
      if (state.voice.room === room) {
        toast("Disconnected from voice.");
        leaveVoice(true);
      }
    });

  try {
    await room.connect(res.url, res.token);
  } catch (err) {
    state.voice.connecting = false;
    renderVoicePanel();
    api("POST", "/api/voice/leave").catch(() => {});
    return toast(`Couldn't reach the voice server (${err.message}). Is LiveKit running? docker compose up -d livekit`);
  }
  const ch = state.channels.find((c) => c.id === channelId);
  // Browsers only allow microphones on https:// or localhost.
  const micAllowed = window.isSecureContext && !!navigator.mediaDevices?.getUserMedia;
  Object.assign(state.voice, {
    room, channelId, guildId: moved?.guildId ?? state.guildId, connecting: false, canSpeak: res.can_speak && micAllowed,
    listenOnly: res.can_speak && !micAllowed,
    channelName: moved?.name ?? ch?.name ?? "Voice", speaking: new Set(),
    serverMuted: !!res.server_muted, serverDeafened: !!res.server_deafened, canStream: !!res.can_stream, sharing: false,
  });
  if (!state.voice.canSpeak) state.voice.muted = true;
  if (state.voice.listenOnly) {
    toast("Listening only: browsers block the microphone on http:// addresses. Use localhost on the Outhouse PC, or HTTPS once it's hosted.");
  }
  try { await room.startAudio(); } catch { /* needs a click; the join click usually counts */ }
  await syncMic();
  if (state.voice.muted || state.voice.deafened) pushVoiceState();
  applyAllVolumes();
  startSpeakingMeter();
  syncDesktopPtt();
  chime(520, 780);
  renderChannels();
}

async function leaveVoice(callServer = true) {
  const room = state.voice.room;
  if (!room && !state.voice.channelId) return;
  state.voice.room = null;
  state.voice.channelId = null;
  state.voice.speaking = new Set();
  state.voice.sharing = false;
  if (typeof clearScreens === "function") clearScreens();
  stopSpeakingMeter();
  teardownMic();
  if (desktop) desktopInvoke("set_ptt", { code: null });
  if (room) {
    try { await room.disconnect(); } catch { /* already gone */ }
  }
  $("voice-audio").replaceChildren();
  // A moderator's mute only lasts while you're in their voice channel; your
  // own mute goes back to what you chose (not "can't speak in that channel").
  Object.assign(state.voice, { serverMuted: false, serverDeafened: false, listenOnly: false, canSpeak: true, pttDown: false });
  state.voice.muted = !!prefs.get("self_muted", false);
  state.voice.deafened = !!prefs.get("self_deafened", false);
  renderSelfVoiceButtons();
  if (callServer) api("POST", "/api/voice/leave").catch(() => {});
  chime(780, 440);
  renderChannels();
}

// Works in voice or out of it (then it's remembered for when you join).
// Deafen also mutes; undeafen puts your own mute back how it was, and
// unmuting while deafened undeafens you too.
async function toggleMute() {
  const v = state.voice;
  if (v.room) {
    if (v.listenOnly) return toast("Your browser blocks the microphone on this http:// address, so you can listen but not talk.");
    if (!v.canSpeak) return toast("You don't have permission to speak here.");
    if (v.serverMuted || v.serverDeafened) return toast("A moderator has muted you in this outhouse.");
  }
  if (v.deafened) {
    v.deafened = false;
    v.muted = false;
  } else {
    v.muted = !v.muted;
  }
  saveSelfVoice();
  if (v.room) {
    await syncMic();
    applyAllVolumes();
    pushVoiceState();
  }
  renderVoicePanel();
}

async function toggleDeafen() {
  const v = state.voice;
  if (v.room && v.serverDeafened) return toast("A moderator has deafened you in this outhouse.");
  v.deafened = !v.deafened;
  saveSelfVoice();
  if (v.room) {
    await syncMic();
    applyAllVolumes();
    pushVoiceState();
  }
  renderVoicePanel();
}

// Mic and headphones in the user bar (always there, in voice or not).
const SELF_VOICE_ICONS = {
  mic: '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><path d="M12 19v3"/>',
  headphones: '<path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z"/>',
};
function selfVoiceSvg(name, off) {
  return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${SELF_VOICE_ICONS[name]}${off ? '<path class="slash" d="M3 3l18 18"/>' : ""}</svg>`;
}

function renderSelfVoiceButtons() {
  const mute = $("me-mute"), deafen = $("me-deafen");
  if (!mute || !deafen) return;
  const v = state.voice;
  const inRoom = !!v.room;
  const forcedMute = inRoom && (v.serverMuted || v.serverDeafened);
  const forcedDeaf = inRoom && v.serverDeafened;
  const micOff = v.muted || v.deafened || forcedMute;
  const earsOff = v.deafened || forcedDeaf;
  const set = (btn, icon, off, forced, title) => {
    btn.className = `icon-btn me-vbtn${off ? " off" : ""}${forced ? " forced" : ""}`;
    btn.innerHTML = selfVoiceSvg(icon, off);
    btn.title = title;
    btn.setAttribute("aria-label", title);
    btn.setAttribute("aria-pressed", off ? "true" : "false");
    btn.setAttribute("aria-disabled", forced ? "true" : "false");
  };
  set(mute, "mic", micOff, forcedMute, forcedMute ? "Muted by a moderator" : micOff ? "Unmute" : "Mute");
  set(deafen, "headphones", earsOff, forcedDeaf, forcedDeaf ? "Deafened by a moderator" : earsOff ? "Undeafen" : "Deafen");
}

// Push-to-talk (works while Outhouse is the focused window; the desktop app
// will make it work while you're in game).
function isTyping(e) {
  return e.target.closest?.("input, textarea, select, [contenteditable]");
}
// A quiet click when push to talk opens/closes your mic. Only you hear it.
function pttBlip(down) {
  const v = state.voice;
  if (!prefs.get("ptt_sounds", true) || v.muted || v.deafened || v.serverMuted || v.serverDeafened || !v.canSpeak) return;
  try {
    chimeCtx = chimeCtx || new AudioContext();
    const osc = chimeCtx.createOscillator();
    const gain = chimeCtx.createGain();
    const t = chimeCtx.currentTime;
    osc.type = "sine";
    osc.frequency.setValueAtTime(down ? 620 : 520, t);
    osc.frequency.linearRampToValueAtTime(down ? 820 : 400, t + 0.05);
    gain.gain.setValueAtTime(0.0001, t);
    gain.gain.exponentialRampToValueAtTime(0.09 * Math.min(outputVolume(), 1.5), t + 0.008);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.07);
    osc.connect(gain).connect(chimeCtx.destination);
    osc.start(t);
    osc.stop(t + 0.08);
  } catch { /* audio not available */ }
}

function setPtt(down) {
  if (state.voice.pttDown === down) return;
  state.voice.pttDown = down;
  pttBlip(down);
  syncMic();
  renderVoicePanel();
}

document.addEventListener("keydown", (e) => {
  if (!state.voice.room || !usingPtt() || e.repeat || isTyping(e)) return;
  if (e.code === prefs.get("ptt_key", "Backquote")) {
    e.preventDefault();
    setPtt(true);
  }
});
document.addEventListener("keyup", (e) => {
  if (!state.voice.room || !usingPtt()) return;
  if (e.code === prefs.get("ptt_key", "Backquote")) setPtt(false);
});
// Mouse buttons can be the push-to-talk key too: middle, back (4) and forward (5).
const MOUSE_CODES = { 1: "MouseMiddle", 3: "Mouse4", 4: "Mouse5" };
document.addEventListener("mousedown", (e) => {
  if (!state.voice.room || !usingPtt()) return;
  if (MOUSE_CODES[e.button] && MOUSE_CODES[e.button] === prefs.get("ptt_key", "Backquote")) {
    e.preventDefault();
    setPtt(true);
  }
});
document.addEventListener("mouseup", (e) => {
  const code = MOUSE_CODES[e.button];
  if (!code || code !== prefs.get("ptt_key", "Backquote")) return;
  e.preventDefault(); // stop the back/forward buttons from leaving the page
  if (state.voice.room && usingPtt()) setPtt(false);
});
// Middle-click would otherwise start auto-scroll or open links.
document.addEventListener("auxclick", (e) => {
  if (MOUSE_CODES[e.button] === prefs.get("ptt_key", "Backquote")) e.preventDefault();
});
window.addEventListener("blur", () => {
  if (state.voice.pttDown) { state.voice.pttDown = false; syncMic(); renderVoicePanel(); }
});

function renderVoicePanel() {
  const panel = $("voice-panel");
  const v = state.voice;
  renderSelfVoiceButtons();
  if (!v.room && !v.connecting) { panel.hidden = true; return; }
  panel.hidden = false;
  const status = v.connecting ? "Connecting…" : v.listenOnly ? "Listening only" : v.serverMuted || v.serverDeafened ? "Muted by a moderator" : usingPtt() ? (v.pttDown ? "Talking" : `Push to talk: ${keyLabel(prefs.get("ptt_key", "Backquote"))}`) : "Voice connected";
  const forcedMute = v.serverMuted || v.serverDeafened;
  const shareBtn = typeof screenShareButton === "function" ? screenShareButton() : null;
  // (replaceChildren would show a null as the text "null")
  panel.replaceChildren(...[
    el("div", { class: "vp-top" },
      el("div", { class: "vp-info" },
        v.connecting
          ? el("div", { class: "vp-status connecting" }, status)
          : el("button", { class: `vp-status${forcedMute ? " forced" : ""}`, title: "Connection details", onclick: (e) => openVoiceStats(e.currentTarget) }, status),
        el("div", { class: "vp-channel" }, v.connecting ? "" : `${v.channelName}${v.guildId !== state.guildId ? ` · ${state.guilds.find((g) => g.id === v.guildId)?.name ?? ""}` : ""}`)),
      el("button", { class: "icon-btn danger", title: "Leave voice", "aria-label": "Leave voice", onclick: () => leaveVoice(true) }, "📞")),
    // Mute and deafen live in the user bar now (renderSelfVoiceButtons).
    v.connecting ? null : el("div", { class: `vp-buttons${shareBtn ? " three" : " two"}` },
      shareBtn,
      soundboardButton(),
      el("button", { class: "vp-btn", title: "Voice settings", onclick: (e) => openVoiceSettings(e.currentTarget) }, "⚙")),
    v.connecting ? null : touchPttButton(),
  ].filter(Boolean));
}

// ---- Speaking indicator ----
// Measured in this browser from the actual audio, so the ring lights up as
// soon as someone talks (the server's version is smoothed and arrives late).
const SPEAK_THRESHOLD = 0.012; // loudness (RMS) that counts as talking
const SPEAK_HOLD_MS = 250;     // keep the ring on through short gaps between words
const meter = { ctx: null, timer: null, taps: new Map() };

function voiceTracks(room) {
  const { Track } = LK();
  const out = new Map();
  const mic = room.localParticipant.getTrackPublication(Track.Source.Microphone);
  if (mic?.track && !mic.isMuted && !state.voice.muted) out.set(room.localParticipant.identity, mic.track.mediaStreamTrack);
  for (const p of room.remoteParticipants.values()) {
    for (const pub of p.audioTrackPublications.values()) {
      if (pub.track && !pub.isMuted && pub.source === Track.Source.Microphone) out.set(p.identity, pub.track.mediaStreamTrack);
    }
  }
  return out;
}

function startSpeakingMeter() {
  stopSpeakingMeter();
  try {
    meter.ctx = meter.ctx || new AudioContext();
    meter.ctx.resume().catch(() => {});
  } catch { return; }
  meter.timer = setInterval(meterTick, 50);
}

function stopSpeakingMeter() {
  clearInterval(meter.timer);
  meter.timer = null;
  for (const tap of meter.taps.values()) tap.source.disconnect();
  meter.taps.clear();
}

function meterTick() {
  const room = state.voice.room;
  if (!room) return;
  const tracks = voiceTracks(room);
  for (const [id, tap] of meter.taps) {
    if (tracks.get(id) !== tap.mst) { tap.source.disconnect(); meter.taps.delete(id); }
  }
  const now = performance.now();
  const speaking = new Set();
  for (const [id, mst] of tracks) {
    let tap = meter.taps.get(id);
    if (!tap) {
      if (!mst || mst.readyState !== "live") continue;
      const source = meter.ctx.createMediaStreamSource(new MediaStream([mst]));
      const analyser = meter.ctx.createAnalyser();
      analyser.fftSize = 512;
      source.connect(analyser);
      tap = { mst, source, analyser, buf: new Float32Array(analyser.fftSize), loudAt: 0 };
      meter.taps.set(id, tap);
    }
    tap.analyser.getFloatTimeDomainData(tap.buf);
    let sum = 0;
    for (const x of tap.buf) sum += x * x;
    if (Math.sqrt(sum / tap.buf.length) > SPEAK_THRESHOLD) tap.loudAt = now;
    if (now - tap.loudAt < SPEAK_HOLD_MS) speaking.add(id);
  }
  // A faint ring on yourself whenever your mic is actually sending.
  const mic = micPipe.pub;
  const live = !!mic && !mic.isMuted && (usingPtt() || micPipe.gateOpen);
  if (live !== state.voice.live) {
    state.voice.live = live;
    document.querySelector(`#channel-tree .voice-user[data-id="${state.me.id}"]`)?.classList.toggle("live", live);
  }
  const prev = state.voice.speaking;
  if (speaking.size === prev.size && [...speaking].every((id) => prev.has(id))) return;
  state.voice.speaking = speaking;
  // Flip the class in place; redrawing the whole sidebar 20 times a second would be wasteful.
  document.querySelectorAll("#channel-tree .voice-user").forEach((row) => {
    row.classList.toggle("speaking", speaking.has(row.dataset.id));
  });
}

// ---- Connection details (click "Voice connected") ----
async function voiceStats() {
  const room = state.voice.room;
  if (!room) return null;
  const { Track } = LK();
  const reports = [];
  for (const p of room.remoteParticipants.values()) {
    for (const pub of p.audioTrackPublications.values()) {
      if (pub.track?.receiver) reports.push(await pub.track.receiver.getStats());
    }
  }
  const mic = room.localParticipant.getTrackPublication(Track.Source.Microphone);
  if (mic?.track?.sender) reports.push(await mic.track.sender.getStats());

  const out = { protocol: null, rtt: null, lost: 0, received: 0, concealed: 0, samples: 0, jitter: 0, sendLoss: null };
  for (const report of reports) {
    const byId = new Map();
    report.forEach((s) => byId.set(s.id, s));
    let pair = null;
    report.forEach((s) => {
      if (s.type === "transport" && s.selectedCandidatePairId) pair = byId.get(s.selectedCandidatePairId);
    });
    if (!pair) report.forEach((s) => { if (s.type === "candidate-pair" && s.nominated && s.state === "succeeded") pair = s; });
    if (pair) {
      if (pair.currentRoundTripTime != null) out.rtt = Math.max(out.rtt ?? 0, pair.currentRoundTripTime);
      const local = byId.get(pair.localCandidateId);
      if (local) out.protocol = local.relayProtocol || local.protocol;
    }
    report.forEach((s) => {
      if (s.type === "inbound-rtp" && s.kind === "audio") {
        out.lost += s.packetsLost ?? 0;
        out.received += s.packetsReceived ?? 0;
        out.concealed += s.concealedSamples ?? 0;
        out.samples += s.totalSamplesReceived ?? 0;
        out.jitter = Math.max(out.jitter, s.jitter ?? 0);
      }
      if (s.type === "remote-inbound-rtp" && s.kind === "audio" && s.fractionLost != null) {
        out.sendLoss = Math.max(out.sendLoss ?? 0, s.fractionLost);
      }
    });
  }
  return out;
}

function openVoiceStats(anchor) {
  const body = el("div", { class: "vstats" }, "Measuring…");
  const pop = openPopover(anchor, body, "above");
  const pct = (a, b) => (b > 0 ? `${((a / b) * 100).toFixed(1)}%` : "–");
  const row = (label, value, bad) => el("div", { class: `vstats-row${bad ? " bad" : ""}` }, el("span", {}, label), el("span", {}, value));
  const draw = async () => {
    if (!pop.isConnected) return clearInterval(timer);
    const s = await voiceStats();
    if (!s) return;
    const lossIn = s.received + s.lost > 0 ? s.lost / (s.received + s.lost) : 0;
    const repaired = s.samples > 0 ? s.concealed / s.samples : 0;
    const tcp = s.protocol && s.protocol !== "udp";
    body.replaceChildren(
      el("div", { class: "vstats-title" }, "Voice connection"),
      row("Route", s.protocol ? s.protocol.toUpperCase() : "Not connected yet", tcp || !s.protocol),
      row("Ping", s.rtt != null ? `${Math.round(s.rtt * 1000)} ms` : "–", s.rtt > 0.15),
      row("Packets lost (incoming)", pct(s.lost, s.received + s.lost), lossIn > 0.02),
      row("Packets lost (your mic)", s.sendLoss != null ? `${(s.sendLoss * 100).toFixed(1)}%` : "–", s.sendLoss > 0.02),
      row("Audio patched over", pct(s.concealed, s.samples), repaired > 0.03),
      row("Jitter", `${Math.round(s.jitter * 1000)} ms`, s.jitter > 0.03),
      tcp ? el("p", { class: "vstats-hint" }, "Voice is going over TCP because UDP port 7882 isn't getting through. TCP stutters whenever a packet is late. Check the firewall rule for UDP 7882.") : null,
      !tcp && (lossIn > 0.02 || repaired > 0.03) ? el("p", { class: "vstats-hint" }, "Audio is being lost on the way. On Windows, Docker's network forwarding is a common cause: try .\\start.ps1 -NativeVoice.") : null,
    );
  };
  const timer = setInterval(draw, 1000);
  draw();
}

function keyLabel(code) {
  if (code === "MouseMiddle") return "Middle mouse";
  if (code === "Mouse4") return "Mouse 4 (back)";
  if (code === "Mouse5") return "Mouse 5 (forward)";
  return code.replace(/^Key/, "").replace(/^Digit/, "").replace("Backquote", "`").replace("Space", "Space");
}

// The voice controls, shared by the ⚙ popover and User settings → Voice & audio.
async function voiceSettingsControls() {
  const L = LK();
  let inputs = [], outputs = [];
  if (navigator.mediaDevices) try {
    inputs = await L.Room.getLocalDevices("audioinput");
    outputs = await L.Room.getLocalDevices("audiooutput");
  } catch { /* permission not granted yet */ }
  const devSelect = (list, key, kind) => {
    const sel = el("select", { class: "select" },
      el("option", { value: "" }, "System default"),
      list.map((d) => el("option", { value: d.deviceId, selected: d.deviceId === prefs.get(key, "") }, d.label || "Unnamed device")));
    sel.addEventListener("change", async () => {
      prefs.set(key, sel.value);
      try {
        if (kind === "audioinput") await refreshMicInput();
        else if (state.voice.room) await state.voice.room.switchActiveDevice(kind, sel.value || "default");
      } catch (err) { toast(err.message); }
      if (kind === "audioinput" && micTest.stream) restartMicTest?.();
    });
    return sel;
  };
  const mode = el("select", { class: "select" },
    el("option", { value: "vad", selected: !usingPtt() }, "Voice activity"),
    el("option", { value: "ptt", selected: usingPtt() }, "Push to talk"));
  const keyBtn = el("button", { type: "button", class: "ghost" }, `Key: ${keyLabel(prefs.get("ptt_key", "Backquote"))}`);
  keyBtn.addEventListener("click", () => {
    keyBtn.textContent = "Press a key or mouse button… (Esc to cancel)";
    const finish = (code) => {
      if (code) prefs.set("ptt_key", code);
      keyBtn.textContent = `Key: ${keyLabel(prefs.get("ptt_key", "Backquote"))}`;
      document.removeEventListener("keydown", grabKey, true);
      document.removeEventListener("mousedown", grabMouse, true);
      renderVoicePanel();
      syncDesktopPtt();
    };
    const grabKey = (e) => {
      e.preventDefault();
      e.stopPropagation();
      finish(e.code === "Escape" ? null : e.code);
    };
    // Left and right click stay free for clicking around.
    const grabMouse = (e) => {
      const code = MOUSE_CODES[e.button];
      if (!code) return;
      e.preventDefault();
      e.stopPropagation();
      finish(code);
    };
    document.addEventListener("keydown", grabKey, true);
    document.addEventListener("mousedown", grabMouse, true);
  });
  const pttRow = el("label", { class: "field", hidden: !usingPtt() }, "Push-to-talk key", keyBtn);
  const dbValue = el("span", { class: "vol-value" }, `${vadDb()} dB`);
  const dbSlider = el("input", { type: "range", min: -80, max: 0, step: 1, value: vadDb(), "aria-label": "Voice activity sensitivity" });
  dbSlider.addEventListener("input", () => {
    prefs.set("vad_db", Number(dbSlider.value));
    dbValue.textContent = `${dbSlider.value} dB`;
    syncVadMarker();
    configureGate(micPipe.gate);
    configureGate(micTest.gate, !micTest.gated);
  });
  const vadRow = el("div", { class: "field", hidden: usingPtt() },
    el("span", {}, "Sensitivity"),
    el("div", { class: "vol-row db-row" }, el("span", { class: "muted small" }, "Picks up more"), dbSlider, dbValue),
    el("span", { class: "muted small", style: "font-weight:400" }, "Your mic only sends when you're louder than this. Drag right if background noise gets through, left if your words get cut off."));
  mode.addEventListener("change", () => {
    prefs.set("voice_mode", mode.value);
    pttRow.hidden = mode.value !== "ptt";
    vadRow.hidden = mode.value === "ptt";
    syncDesktopPtt();
    configureGate(micPipe.gate);
    configureGate(micTest.gate, !micTest.gated);
    state.voice.pttDown = false;
    syncMic();
    renderVoicePanel();
  });
  const check = (key, label, fallback, after) => {
    const box = el("input", { type: "checkbox", checked: prefs.get(key, fallback) });
    box.addEventListener("change", () => { prefs.set(key, box.checked); after?.(); });
    return el("label", { class: "check-row" }, box, label);
  };
  const volume = (label, key, onInput) => {
    const value = el("span", { class: "vol-value" }, `${Math.round(prefs.get(key, 1) * 100)}%`);
    const slider = el("input", { type: "range", min: 0, max: 200, step: 5, value: Math.round(prefs.get(key, 1) * 100), "aria-label": label });
    slider.addEventListener("input", () => {
      prefs.set(key, slider.value / 100);
      value.textContent = `${slider.value}%`;
      onInput();
    });
    slider.addEventListener("dblclick", () => { slider.value = 100; slider.dispatchEvent(new Event("input")); });
    return el("div", { class: "vol-row", title: "Double-click to reset to 100%" }, el("span", {}, label), slider, value);
  };
  return {
    devices: [
      el("label", { class: "field" }, "Microphone", devSelect(inputs, "input_device", "audioinput")),
      volume("Input volume", "input_volume", () => {
        if (micPipe.gain) micPipe.gain.gain.value = inputVolume();
        if (micTest.inGain) micTest.inGain.gain.value = inputVolume();
      }),
      el("label", { class: "field" }, "Speakers / headset", devSelect(outputs, "output_device", "audiooutput")),
      volume("Output volume", "output_volume", () => {
        applyAllVolumes();
        if (micTest.outGain) micTest.outGain.gain.value = outputVolume();
      }),
      soundboardVolumeRow(),
    ],
    mode: [el("label", { class: "field" }, "Input mode", mode), pttRow, vadRow],
    checks: [
      check("noise_suppression", "Noise suppression", true, () => { refreshMicInput().catch((err) => toast(err.message)); restartMicTest?.(); }),
      check("voice_chimes", "Join and leave sounds", true),
      check("ptt_sounds", "Push-to-talk click (only you hear it)", true),
    ],
  };
}

// "Soundboard volume" slider + mute, shared with the soundboard popover.
function soundboardVolumeRow() {
  const pct = () => Math.round(soundboardLevel() * 100);
  const value = el("span", { class: "vol-value" }, `${pct()}%`);
  const slider = el("input", { type: "range", min: 0, max: 200, step: 5, value: pct(), "aria-label": "Soundboard volume", class: "sb-level" });
  const mute = el("input", { type: "checkbox", checked: soundboardMuted(), "aria-label": "Mute the soundboard", class: "sb-level-mute" });
  slider.addEventListener("input", () => { setSoundboardLevel(slider.value / 100); value.textContent = `${slider.value}%`; });
  slider.addEventListener("dblclick", () => { slider.value = 100; slider.dispatchEvent(new Event("input")); });
  mute.addEventListener("change", () => setSoundboardMuted(mute.checked));
  const row = el("div", { class: "sb-level-wrap" },
    el("div", { class: "vol-row", title: "Double-click to reset to 100%" }, el("span", {}, "Soundboard volume"), slider, value),
    el("label", { class: "check-row" }, mute, "Mute the soundboard (previews still play for you)"),
    el("p", { class: "muted small", style: "margin:0" }, "Separate from Output volume, so you can turn voices up and sounds down (or the other way round)."));
  const sync = () => {
    if (!row.isConnected) return window.removeEventListener("outhouse:soundboard-volume", sync);
    if (document.activeElement !== slider) { slider.value = pct(); value.textContent = `${pct()}%`; }
    mute.checked = soundboardMuted();
  };
  window.addEventListener("outhouse:soundboard-volume", sync);
  return row;
}

async function openVoiceSettings(anchor) {
  const c = await voiceSettingsControls();
  openPopover(anchor, el("div", { class: "voice-settings" },
    el("h3", {}, "Voice settings"),
    ...c.devices, ...c.mode, ...c.checks,
    el("p", { class: "muted small", style: "margin:0" }, globalPtt ? "Push to talk works in other apps and games too." : "In the browser, push to talk only works while this tab is focused. The Outhouse desktop app makes it work in game."),
    el("button", { type: "button", class: "ghost", onclick: () => { closePopover(); openUserSettings("voice"); } }, "All settings…"),
  ));
}

// ---------- desktop app ----------
// When Outhouse runs inside the Windows app, these hooks add push to talk that
// works in game, notifications and opening links in your browser. In a normal
// browser `desktop` is null and none of this does anything.
const desktop = !!window.__OUTHOUSE_DESKTOP__;
// Push to talk that works in other apps: the Windows app only.
const globalPtt = desktop && window.__OUTHOUSE_PLATFORM__ !== "android";
// The app answers on this address (it never leaves your PC).
const BRIDGE = "http://outhouse.localhost";
const desktopStatus = { text: "", ok: true };
async function desktopCall(path, params = {}) {
  if (!desktop) return null;
  try {
    const res = await fetch(`${BRIDGE}/${path}?${new URLSearchParams(params)}`);
    const text = await res.text();
    if (!res.ok) throw new Error(text || `error ${res.status}`);
    return text;
  } catch (err) {
    desktopStatus.ok = false;
    desktopStatus.text = `Can't reach the desktop app: ${err.message}`;
    document.querySelectorAll(".desktop-status").forEach((n) => { n.textContent = desktopStatus.text; n.classList.add("bad"); });
    return null;
  }
}
// Kept for the calls below.
const desktopInvoke = (cmd, args) => {
  if (cmd === "set_ptt") return desktopCall("ptt", { code: args.code ?? "" });
  if (cmd === "notify") return desktopCall("notify", args);
  if (cmd === "open_external") return desktopCall("open", args);
  return Promise.resolve(null);
};

// Tell the app which key to watch: only while in voice with push to talk on.
async function syncDesktopPtt() {
  if (!globalPtt) return;
  const watching = state.voice.room && state.voice.canSpeak && usingPtt();
  const key = prefs.get("ptt_key", "Backquote");
  const ok = await desktopCall("ptt", { code: watching ? key : "" });
  if (ok === null) return;
  desktopStatus.ok = true;
  desktopStatus.text = watching
    ? `Desktop app: listening for ${keyLabel(key)} in other apps and games.`
    : usingPtt() ? "Desktop app: connected. It listens for your key while you're in voice." : "Desktop app: connected.";
  document.querySelectorAll(".desktop-status").forEach((n) => { n.textContent = desktopStatus.text; n.classList.remove("bad"); });
}

// Called by the app when your key goes down/up while another window is focused.
window.outhouseDesktopPtt = (down) => {
  if (!state.voice.room || !usingPtt()) return;
  setPtt(down);
};

function mentionsMe(m) {
  if (m.author_id === state.me.id || m.system) return false;
  if (m.reply_to?.author_id === state.me.id) return true;
  if (m.content.includes(`<@${state.me.id}>`) || /(^|\s)@(everyone|here)\b/.test(m.content)) return true;
  const myRoles = memberById(state.me.id)?.role_ids ?? [];
  return myRoles.some((id) => m.content.includes(`<@&${id}>`));
}

function desktopNotifyMessage(m, ch) {
  if (!desktop || document.hasFocus() || !mentionsMe(m)) return;
  const where = ch ? ` in #${ch.name}` : "";
  const text = plainTimeTags(plainMentions(m.content)).trim() || (m.attachments?.length ? "Sent an attachment" : "");
  desktopInvoke("notify", { title: `${m.author_display_name}${where}`, body: text.slice(0, 200) });
}

if (desktop) {
  // Links to other sites open in your normal browser, not inside the app.
  document.addEventListener("click", (e) => {
    const a = e.target.closest?.("a[href]");
    if (!a || a.target !== "_blank") return;
    e.preventDefault();
    desktopInvoke("open_external", { url: a.href });
  }, true);
  window.open = (url) => { desktopInvoke("open_external", { url: new URL(url, location.href).href }); return null; };
}

// ---------- user settings ----------

// User settings. The site owner also gets a SITE OWNER section here (Server
// status, Reports, the Outhouses directory, …; drawn by safety.js).
async function openUserSettings(tab = "account", opts = {}) {
  stopMicTest();
  const { dialog, nav, main } = settingsShell("User settings");
  dialog.classList.add("user-settings");
  dialog.addEventListener("close", stopMicTest);
  const pages = [
    ["account", "My account"],
    ["look", "Profile & picture"],
    ["profile", "Outhouse nicknames"],
    ["voice", "Voice & audio"],
    typeof drawNotificationsPage === "function" ? ["notifications", "Notifications"] : null,
    typeof drawPrivacyPage === "function" ? ["privacy", "Privacy & friends"] : null,
    typeof drawFoldersPage === "function" ? ["folders", "Folders"] : null,
    typeof drawWidgetsPage === "function" ? ["widgets", "Sidebar widgets"] : null,
  ].filter(Boolean);
  // The site owner, or site staff (safety.js decides which pages they get).
  const owner = typeof siteOwnerTabs === "function" && (state.siteOwner || state.safety?.owner || !!state.safety?.staff);
  const ownerTabs = owner ? siteOwnerTabs() : [];
  if (owner) dialog.classList.add("safety-console");
  let drawing = 0;
  const draw = (active, extra = {}) => {
    const mine = ++drawing;
    stopMicTest();
    const ownerKey = ownerTabs.some(([id]) => id === active) || (typeof isSiteOwnerTab === "function" && isSiteOwnerTab(active));
    const navActive = ownerKey && typeof siteOwnerNavKey === "function" ? siteOwnerNavKey(active) : active;
    nav.replaceChildren(
      el("h3", {}, "USER SETTINGS"),
      ...pages.map(([id, label]) => el("button", { class: navActive === id ? "active" : "", "data-tab": id, onclick: () => draw(id) }, label)),
      ownerTabs.length ? el("h3", { class: "so-head" }, typeof siteSectionTitle === "function" ? siteSectionTitle() : "SITE OWNER") : null,
      ...ownerTabs.map(([id, label]) => el("button", { class: `so-tab${navActive === id ? " active" : ""}`, "data-tab": id, onclick: () => draw(id) }, label)),
      el("div", { style: "flex:1" }),
      el("button", { onclick: () => { dialog.close(); signOut(); } }, "Sign out"),
    );
    const page = settingsPage(main);
    dialog.dataset.tab = active;
    dialog.dataset.view = ownerKey ? (extra.reportId ? "detail" : ["open", "review", "closed"].includes(active) ? "list" : active) : active;
    if (ownerKey && owner) return drawSiteOwnerTab(page, active, { ...extra, stillMine: () => mine === drawing, draw, dialog });
    if (active === "look") return drawProfileLook(page);
    if (active === "profile") return drawProfiles(page);
    if (active === "voice") return drawVoicePage(page);
    if (active === "notifications") return drawNotificationsPage(page);
    if (active === "privacy") return drawPrivacyPage(page);
    if (active === "folders") return drawFoldersPage(page);
    if (active === "widgets") return drawWidgetsPage(page);
    return drawAccount(page);
  };
  dialog._draw = draw;
  dialog.addEventListener("safety-refresh", () => { if (dialog.dataset.view === "list") draw(dialog.dataset.tab || "open"); });
  draw(tab, opts);
  return dialog;
}

function drawAccount(main) {
  const name = el("input", { type: "text", maxlength: 32, value: state.me.display_name });
  const saveName = el("button", { class: "primary", onclick: async () => {
    const user = await tryApi("PATCH", "/api/users/@me", { display_name: name.value }).catch(() => null);
    if (!user) return;
    state.me = user;
    renderMe();
    toast("Name saved.");
  } }, "Save");

  const current = el("input", { type: "password", autocomplete: "current-password" });
  const next = el("input", { type: "password", autocomplete: "new-password", minlength: 8 });
  const again = el("input", { type: "password", autocomplete: "new-password" });
  const savePw = el("button", { class: "ghost", onclick: async () => {
    if (next.value.length < 8) return toast("New passwords need at least 8 characters.");
    if (next.value !== again.value) return toast("The two new passwords don't match.");
    const ok = await tryApi("PATCH", "/api/users/@me", { current_password: current.value, new_password: next.value }).then(() => true, () => false);
    if (!ok) return;
    current.value = next.value = again.value = "";
    toast("Password changed. Any other devices signed in as you have been signed out.");
  } }, "Change password");

  main.append(
    el("h2", {}, "My account"),
    el("label", { class: "field" }, "Display name",
      el("div", { class: "inline-row" }, name, saveName)),
    el("p", { class: "muted small", style: "margin:-6px 0 0" }, "What everyone sees, unless you set a nickname in an outhouse."),
    el("label", { class: "field" }, "Username", el("input", { type: "text", value: state.me.username, disabled: true })),
    el("p", { class: "muted small", style: "margin:-6px 0 0" }, "Used to sign in. It can't be changed (Outhouse staff only change one that breaks the rules). Change your display name above, or your nickname in each outhouse."),
    el("h3", { style: "margin:12px 0 0" }, "Password"),
    el("label", { class: "field" }, "Current password", current),
    el("label", { class: "field" }, "New password", next),
    el("label", { class: "field" }, "New password again", again),
    el("div", {}, savePw),
  );
}

async function drawProfiles(main) {
  main.append(el("h2", {}, "Outhouse nicknames"),
    el("p", { class: "muted", style: "margin:0" }, "Use a different name in each outhouse. Leave it blank to use your display name."));
  if (!state.guilds.length) return main.append(el("p", { class: "muted" }, "You're not in any outhouses yet."));
  for (const g of state.guilds) {
    const members = await api("GET", `/api/guilds/${g.id}/members`).catch(() => []);
    const mine = members.find((m) => m.id === state.me.id);
    const nick = mine && mine.display_name !== state.me.display_name ? mine.display_name : "";
    const input = el("input", { type: "text", maxlength: 32, value: nick, placeholder: state.me.display_name });
    const save = el("button", { class: "primary", onclick: async () => {
      const member = await tryApi("PUT", `/api/guilds/${g.id}/nickname`, { nickname: input.value }).catch(() => null);
      if (!member) return;
      toast(input.value.trim() ? `You're now "${member.display_name}" in ${g.name}.` : `Nickname cleared in ${g.name}.`);
      if (g.id === state.guildId) refreshGuild();
    } }, "Save");
    main.append(el("label", { class: "field" }, g.name, el("div", { class: "inline-row" }, input, save)));
  }
}

// ---- mic test (Voice & audio page) ----
const micTest = { stream: null, ctx: null, raf: 0, audio: null, inGain: null, outGain: null, gate: null, gated: true, open: false };
let restartMicTest = null; // set while the Voice & audio page is open
function stopMicTest() {
  cancelAnimationFrame(micTest.raf);
  if (micTest.audio) { micTest.audio.pause(); micTest.audio.srcObject = null; micTest.audio = null; }
  micTest.stream?.getTracks().forEach((t) => t.stop());
  micTest.ctx?.close().catch(() => {});
  micTest.stream = micTest.ctx = micTest.inGain = micTest.outGain = micTest.gate = null;
}

async function drawVoicePage(main) {
  const c = await voiceSettingsControls();
  if (globalPtt) setTimeout(syncDesktopPtt, 0);
  const bar = el("div", { class: "mic-bar" });
  const meter = el("div", { class: "mic-meter" }, bar, el("div", { class: "vad-line", title: "Sensitivity" }));
  const testBtn = el("button", { class: "ghost" }, "Test my mic");
  const playback = el("input", { type: "checkbox", checked: prefs.get("mic_test_playback", true) });
  playback.addEventListener("change", () => {
    prefs.set("mic_test_playback", playback.checked);
    restartMicTest();
  });
  restartMicTest = () => { if (micTest.stream && testBtn.isConnected) { testBtn.click(); testBtn.click(); } };
  testBtn.addEventListener("click", async () => {
    if (micTest.stream) { stopMicTest(); testBtn.textContent = "Test my mic"; bar.style.width = "0"; return; }
    if (!navigator.mediaDevices?.getUserMedia) return toast("This browser only allows the microphone on https:// or localhost.");
    try {
      // Echo cancellation would try to cancel the playback itself, so it's off for the test.
      const audio = playback.checked ? { ...micOptions(), echoCancellation: false } : micOptions();
      micTest.stream = await navigator.mediaDevices.getUserMedia({ audio });
    } catch (err) { return toast(`Microphone problem: ${err.message}`); }
    micTest.ctx = new AudioContext();
    const analyser = micTest.ctx.createAnalyser();
    analyser.fftSize = 512;
    const source = micTest.ctx.createMediaStreamSource(micTest.stream);
    micTest.inGain = micTest.ctx.createGain();
    micTest.inGain.gain.value = inputVolume();
    source.connect(micTest.inGain).connect(analyser);
    if (playback.checked) {
      // Play it back through the chosen speakers/headset, a moment late so it's easy to tell apart.
      const delay = micTest.ctx.createDelay(1);
      delay.delayTime.value = 0.25;
      const out = micTest.ctx.createMediaStreamDestination();
      micTest.outGain = micTest.ctx.createGain();
      micTest.outGain.gain.value = outputVolume();
      // Through the same gate as a call, so you hear exactly what others would.
      micTest.gate = await makeGate(micTest.ctx, (open) => { micTest.open = open; });
      micTest.inGain.connect(micTest.gate).connect(delay).connect(micTest.outGain).connect(out);
      micTest.audio = new Audio();
      micTest.audio.srcObject = out.stream;
      const sink = prefs.get("output_device", "");
      if (sink && micTest.audio.setSinkId) await micTest.audio.setSinkId(sink).catch(() => {});
      micTest.audio.play().catch(() => {});
    }
    const buf = new Float32Array(analyser.fftSize);
    testBtn.textContent = "Stop test";
    const tick = () => {
      if (!micTest.stream || !bar.isConnected) return stopMicTest();
      analyser.getFloatTimeDomainData(buf);
      let sum = 0;
      for (const x of buf) sum += x * x;
      const rms = Math.sqrt(sum / buf.length);
      bar.style.width = `${levelPct(rms)}%`;
      // Green while your mic would be sending.
      bar.classList.toggle("talking", usingPtt() ? rms > SPEAK_THRESHOLD : rms > dbToRms(vadDb()));
      micTest.raf = requestAnimationFrame(tick);
    };
    tick();
  });

  // (append would show a null as the text "null")
  main.append(...[
    el("h2", {}, "Voice & audio"),
    ...c.devices,
    el("div", { class: "field-like" }, el("div", { class: "inline-row" }, testBtn, meter)),
    el("label", { class: "check-row" }, playback, "Play back what my mic hears (use headphones, or speakers will echo)"),
    el("p", { class: "muted small", style: "margin:-6px 0 0" }, "Talk and watch the bar. In voice activity mode the line is your sensitivity: the bar turns green when you're above it and your mic would be sending. With playback on you hear exactly what others would, a moment later, through the speakers/headset chosen above."),
    ...c.mode,
    globalPtt ? el("p", { class: `small desktop-status${desktopStatus.ok ? "" : " bad"}`, style: "margin:-6px 0 0" }, desktopStatus.text || "Desktop app: checking…") : null,
    el("p", { class: "muted small", style: "margin:-6px 0 0" }, `Push to talk works with a keyboard key or the middle / side mouse buttons. ${globalPtt ? "In the desktop app it works while you're in game too." : "In the browser it only works while this tab is focused; the Outhouse desktop app makes it work in game."}`),
    ...c.checks,
    typeof entranceSoundSection === "function" ? await entranceSoundSection() : null,
  ].filter(Boolean));
}

// ---------- soundboard ----------

async function loadSounds() {
  const id = state.guildId;
  const sounds = await api("GET", `/api/guilds/${id}/sounds`).catch(() => []);
  if (state.guildId === id) state.sounds = sounds;
}

// Soundboard volume (0–200%, default 100%) is its own setting, separate
// from Output volume (which is only for voices). Older versions kept a
// 0–100% "soundboard_volume" that defaulted to 70% and was multiplied by
// Output volume; it's carried over once, relative to that old default.
const SB_LEVEL_KEY = "soundboard_level";
function soundboardLevel() {
  let v = prefs.get(SB_LEVEL_KEY, null);
  if (v == null) {
    const old = prefs.get("soundboard_volume", null);
    v = typeof old === "number" ? Math.min(2, Math.round((old / 0.7) * 20) / 20) : 1;
    prefs.set(SB_LEVEL_KEY, v);
  }
  return Math.max(0, Math.min(2, Number(v) || 0));
}
const soundboardMuted = () => !!prefs.get("soundboard_muted", false);
// Both the Voice & audio page and the soundboard popover change these, and
// each keeps itself in step with the other.
function setSoundboardLevel(v) {
  prefs.set(SB_LEVEL_KEY, Math.max(0, Math.min(2, v)));
  window.dispatchEvent(new Event("outhouse:soundboard-volume"));
}
function setSoundboardMuted(muted) {
  prefs.set("soundboard_muted", !!muted);
  window.dispatchEvent(new Event("outhouse:soundboard-volume"));
}
// Clips are mastered far louder than voices, so 100% on the slider plays
// them at this fraction of their file level (people can still go to 200%).
const CLIP_TRIM = 0.4;
// How loud a clip plays: its own volume (built-ins are mastered at 0.8)
// times Soundboard volume, trimmed. Output volume doesn't come into it.
const soundboardGain = (clipVolume = 1) => Math.max(0, clipVolume * soundboardLevel() * CLIP_TRIM);

function playSound(url, volume = 1, preview = false) {
  if (!preview && (isDeafened() || soundboardMuted())) return;
  const gain = soundboardGain(volume);
  state.voice.lastSoundGain = gain;
  playClip(url, gain);
}

// Plays a short clip on your own speakers at `gain` (above 1 = louder than
// the file, through Web Audio; only for our own files, since other sites'
// audio would come out silent that way).
let clipCtx = null;
function playClip(url, gain) {
  const audio = new Audio(url);
  const out = prefs.get("output_device", "");
  let boosted = false;
  let sameOrigin = false;
  try { sameOrigin = new URL(url, location.href).origin === location.origin; } catch { /* bad URL */ }
  if (gain > 1 && sameOrigin && window.AudioContext) {
    try {
      clipCtx = clipCtx || new AudioContext();
      clipCtx.resume().catch(() => {});
      if (out && clipCtx.setSinkId && clipCtx.sinkId !== out) clipCtx.setSinkId(out).catch(() => {});
      const node = clipCtx.createGain();
      node.gain.value = gain;
      clipCtx.createMediaElementSource(audio).connect(node).connect(clipCtx.destination);
      boosted = true;
    } catch { /* fall back to plain playback */ }
  }
  if (!boosted) {
    audio.volume = Math.max(0, Math.min(1, gain));
    if (out && audio.setSinkId) audio.setSinkId(out).catch(() => {});
  }
  audio.play().catch(() => {});
}

// The soundboard popover itself is in soundboard.js.

// ---------- navigation ----------

async function refreshGuild() {
  const id = state.guildId;
  if (!id) return;
  const [channels, members, roles, perms, voice] = await Promise.all([
    api("GET", `/api/guilds/${id}/channels`),
    api("GET", `/api/guilds/${id}/members`),
    api("GET", `/api/guilds/${id}/roles`),
    api("GET", `/api/guilds/${id}/permissions`),
    api("GET", `/api/guilds/${id}/voice`).catch(() => []),
  ]);
  if (state.guildId !== id) return;
  state.voiceStates = new Map(voice.map((v) => [v.user_id, v]));
  loadSounds();
  state.channels = channels;
  state.members = members;
  state.roles = roles;
  state.myPerms = { guild: big(perms.guild), channels: perms.channels, top: perms.top_position };
  renderChannels();
  renderMembers();
  if (state.channelId && !channels.some((c) => c.id === state.channelId)) {
    const first = channels.find((c) => c.kind === TEXT);
    if (first) selectChannel(first.id);
    else state.channelId = null;
  } else {
    updateComposer();
    renderMessages();
  }
}

async function selectGuild(id, preferChannel) {
  state.guildId = id;
  state.unreadGuilds.delete(id);
  localStorage.setItem("outhouse_guild", id);
  const guild = currentGuild();
  $("guild-name").textContent = guild.name;
  renderGuilds();
  state.channelId = null;
  state.messages = [];
  await refreshGuild();
  if (state.guildId !== id) return;
  loadCommands();
  const saved = localStorage.getItem(`outhouse_channel_${id}`);
  const pick = state.channels.find((c) => c.id === (preferChannel || saved) && c.kind === TEXT) || state.channels.find((c) => c.kind === TEXT);
  if (pick) selectChannel(pick.id);
  else $("messages").replaceChildren(el("div", { class: "empty" }, el("p", {}, "No channels you can see yet.")));
}

function updateComposer() {
  const ch = state.channels.find((c) => c.id === state.channelId);
  const canSend = ch && can("send_messages", ch.id);
  input.disabled = !canSend;
  const dm = ch && ch.kind !== TEXT && ch.kind !== VOICE;
  input.placeholder = !ch ? "Write on the wall…" : !canSend ? "You can't post in this channel." : dm ? `Message ${ch.kind === 1 ? "@" : ""}${ch.name}` : `Write on the wall in #${ch.name}`;
  $("attach-btn").hidden = !(ch && can("attach_files", ch.id));
}

async function selectChannel(id, opts = {}) {
  if (state.channelId !== id) {
    state.pendingFiles = [];
    renderPendingFiles();
    if (state.replyTo) { state.replyTo = null; $("reply-bar").hidden = true; }
    state.editingId = null;
  }
  state.channelId = id;
  localStorage.setItem(`outhouse_channel_${state.guildId}`, id);
  onChannelChanged();
  const ch = state.channels.find((c) => c.id === id);
  $("channel-name").textContent = ch.name;
  updateComposer();
  renderChannels();
  renderTyping();
  // Where you got up to: open there (with a "New messages" line) so nothing gets missed.
  const lastRead = ch.last_read_id;
  const unread = !opts.toPresent && lastRead && ch.last_message_id && idGt(ch.last_message_id, lastRead);
  state.unreadMarker = unread ? { channelId: id, after: lastRead } : null;
  let messages = await api("GET", `/api/channels/${id}/messages?limit=75`).catch((err) => { toast(err.message); return []; });
  if (state.channelId !== id) return;
  let detached = false;
  if (unread && messages.length >= 75 && idGt(messages[0].id, lastRead)) {
    // More unread than one page: load around where you stopped reading instead.
    const around = await api("GET", `/api/channels/${id}/messages?around=${lastRead}&limit=75`).catch(() => null);
    if (state.channelId !== id) return;
    if (around?.length) { messages = around; detached = true; }
  }
  state.messages = messages;
  state.historyStart = !detached && messages.length < 75 ? id : null;
  if (typeof setDetached === "function") setDetached(detached);
  const firstNew = unread ? messages.find((m) => idGt(m.id, lastRead) && m.author_id !== state.me?.id) : null;
  if (firstNew) {
    renderMessages();
    const box = $("messages");
    // Put the line near the top, with a little of what you'd already read above it.
    pinToBottom(3000, () => { const d = $("new-divider"); return d ? Math.max(0, d.offsetTop - box.offsetTop - 80) : null; });
  } else {
    renderMessages.forceBottom = true;
    renderMessages();
  }
  ackChannel();
  if (!input.disabled && !touchFirst()) input.focus();
}

// ---------- right-click menus ----------

const MENUS = {
  message(e, node) {
    const m = findMessage(node.dataset.id);
    if (!m) return;
    const mine = m.author_id === state.me.id && !m.system;
    const selection = window.getSelection()?.toString();
    const link = e.target?.closest?.("a");
    const img = e.target?.closest?.("img");
    openMenu(e.clientX, e.clientY, [
      can("add_reactions", state.channelId) ? { quick: QUICK_REACTIONS, onPick: (emoji) => toggleReaction(m, emoji) } : null,
      can("add_reactions", state.channelId) ? { label: "Add reaction…", onClick: () => emojiPicker(node.querySelector(".msg-body"), (emoji) => toggleReaction(m, emoji)) } : null,
      can("send_messages", state.channelId) ? { label: "Reply", onClick: () => startReply(m) } : null,
      m.thread ? { label: "Open thread", onClick: () => openThread(m.thread) } : can("send_messages", state.channelId) && !m.system ? { label: "Start a thread", onClick: () => startThread(m) } : null,
      mine ? { label: "Edit message", onClick: () => startEdit(m.id) } : null,
      can("manage_messages", state.channelId) ? { label: m.pinned_at ? "Unpin message" : "Pin message", onClick: () => togglePin(m) } : null,
      "sep",
      selection ? { label: "Copy selection", onClick: () => copy(selection, "Selection copied") } : null,
      m.content ? { label: "Copy text", onClick: () => copy(plainMentions(m.content), "Message copied") } : null,
      link ? { label: "Copy link", onClick: () => copy(link.href, "Link copied") } : null,
      link ? { label: "Open link", onClick: () => window.open(link.href, "_blank", "noopener") } : null,
      img ? { label: "Open image", onClick: () => window.open(img.src, "_blank", "noopener") } : null,
      "sep",
      { label: "Copy message ID", onClick: () => copy(m.id, "ID copied") },
      mine || can("manage_messages", state.channelId) ? "sep" : null,
      mine || can("manage_messages", state.channelId) ? { label: "Delete message", danger: true, onClick: () => deleteMessage(m) } : null,
    ]);
  },

  channel(e, node) {
    const c = state.channels.find((x) => x.id === node.dataset.id);
    if (!c) return;
    openMenu(e.clientX, e.clientY, [
      c.kind === VOICE ? (state.voice.channelId === c.id
        ? { label: "Leave voice", onClick: () => leaveVoice(true) }
        : { label: "Join voice", disabled: !can("connect", c.id), onClick: () => joinVoice(c.id) }) : null,
      c.kind === TEXT ? { label: "Mark as read", disabled: !isUnread(c) && !channelMentions(c.id), onClick: () => { if (c.last_message_id) { c.last_read_id = c.last_message_id; noteChannelRead(c.id, c.last_message_id); api("POST", `/api/channels/${c.id}/ack`, { message_id: c.last_message_id }).catch(() => {}); renderChannels(); } } } : null,
      can("create_invite") ? { label: "Invite people", onClick: invitePeople } : null,
      ...(c.kind === TEXT && typeof notifyMenuItems === "function" ? notifyMenuItems("channel", c) : []),
      "sep",
      can("manage_roles") ? { label: "Edit permissions", onClick: () => openChannelPermissions(c) } : null,
      c.kind === TEXT && can("manage_webhooks", c.id) ? { label: "Webhooks & news feeds", onClick: () => openSettings("integrations") } : null,
      ...(typeof channelMoveItems === "function" ? channelMoveItems(c) : []),
      can("manage_channels", c.id) ? { label: "Delete channel", danger: true, onClick: () => deleteChannel(c) } : null,
      "sep",
      { label: "Copy channel ID", onClick: () => copy(c.id, "ID copied") },
    ]);
  },

  guild(e, node) {
    const g = state.guilds.find((x) => x.id === node.dataset.id);
    if (!g) return;
    const here = g.id === state.guildId;
    const owner = g.owner_id === state.me.id;
    openMenu(e.clientX, e.clientY, [
      !here ? { label: "Open", onClick: () => selectGuild(g.id) } : null,
      here && can("create_invite") ? { label: "Invite people", onClick: invitePeople } : null,
      here && can("manage_channels") ? { label: "Create text channel", onClick: () => createChannel(TEXT) } : null,
      here && can("manage_channels") ? { label: "Create voice channel", onClick: () => createChannel(VOICE) } : null,
      here && can("manage_channels") && typeof createCategory === "function" ? { label: "Create category", onClick: () => createCategory() } : null,
      here && (can("manage_roles") || can("ban_members") || can("manage_webhooks") || can("manage_guild") || can("view_audit_log")) ? { label: "Outhouse settings", onClick: () => openSettings(can("manage_guild") ? "overview" : can("manage_roles") ? "roles" : can("manage_webhooks") ? "integrations" : can("manage_guild") ? "emoji" : can("ban_members") ? "bans" : "audit") } : null,
      here && can("manage_guild") ? { label: "Custom emoji", onClick: () => openSettings("emoji") } : null,
      ...(typeof notifyMenuItems === "function" ? ["sep", ...notifyMenuItems("guild", g)] : []),
      "sep",
      { label: "Copy outhouse ID", onClick: () => copy(g.id, "ID copied") },
      "sep",
      owner ? { label: "Delete outhouse", danger: true, onClick: () => deleteGuild(g) } : { label: "Leave outhouse", danger: true, onClick: () => leaveGuild(g) },
    ]);
  },

  member(e, node) {
    const m = memberById(node.dataset.id);
    if (!m) return;
    const assignable = state.roles.filter((r) => r.id !== state.guildId && myTop() > r.position).sort((a, b) => b.position - a.position);
    const items = [
      { label: "View profile", onClick: () => openFullProfile(m.id) },
      { label: "Mention", onClick: () => { input.value += `@${m.display_name} `; input.focus(); autosize(); } },
      "sep",
    ];
    if (m.id !== state.me.id && state.voice.room && state.voiceStates.get(m.id)?.channel_id === state.voice.channelId) {
      items.unshift({ custom: volumeSlider(m), label: "volume" },
        { label: "Mute for me", checked: isLocallyMuted(m.id), onClick: () => toggleLocalMute(m) }, "sep");
    }
    if (typeof voiceModerationItems === "function") items.push(...voiceModerationItems(m));
    if (typeof nicknameMenuItems === "function") items.push(...nicknameMenuItems(m));
    if (can("manage_roles") && assignable.length) {
      items.push({
        label: "Roles",
        submenu: assignable.map((r) => ({
          label: r.name,
          swatch: hexColour(r.color) || "#a1a1aa",
          checked: m.role_ids.includes(r.id),
          keepOpen: false,
          onClick: () => tryApi(m.role_ids.includes(r.id) ? "DELETE" : "PUT", `/api/guilds/${state.guildId}/members/${m.id}/roles/${r.id}`).catch(() => {}),
        })),
      });
    }
    if (canModerate(m, "timeout_members")) {
      items.push({
        label: isTimedOut(m) ? "Timed out…" : "Time out",
        submenu: [
          ...TIMEOUTS.map(([label, minutes]) => ({ label, onClick: () => timeoutMember(m, minutes, label) })),
          isTimedOut(m) ? "sep" : null,
          isTimedOut(m) ? { label: "Remove timeout", onClick: () => timeoutMember(m, 0) } : null,
        ],
      });
    }
    items.push("sep");
    if (canModerate(m, "kick_members")) items.push({ label: `Kick ${m.display_name}`, danger: true, onClick: () => kickMember(m) });
    if (canModerate(m, "ban_members")) items.push({ label: `Ban ${m.display_name}`, danger: true, onClick: () => banMember(m) });
    items.push("sep", { label: "Copy user ID", onClick: () => copy(m.id, "ID copied") });
    openMenu(e.clientX, e.clientY, items);
  },
};

// ---------- outhouse / channel / member actions ----------

async function invitePeople() {
  if (typeof openInviteDialog === "function") return openInviteDialog();
  const res = await tryApi("POST", `/api/guilds/${state.guildId}/invites`).catch(() => null);
  if (res) await ask("Invite code (lasts 7 days)", { value: res.code, readOnly: true });
}

// `parentId`: start with that category picked. With categories, the dialog
// has a Category picker and "Sync permissions with the category" (ticked,
// like Discord: the new channel gets a copy of the category's permissions).
async function createChannel(kind = TEXT, parentId = null) {
  const voice = kind === VOICE;
  const cats = channelTree().categories.map((t) => t.cat).filter((c) => can("manage_channels", c.id));
  let picker = null;
  let sync = null;
  let body = null;
  if (cats.length) {
    picker = el("select", { class: "cc-category", "aria-label": "Category" },
      el("option", { value: "" }, "No category"),
      cats.map((c) => el("option", { value: c.id, selected: c.id === parentId }, c.name.toUpperCase())));
    sync = el("input", { type: "checkbox", class: "cc-sync-box", checked: true });
    const syncRow = el("label", { class: "cc-sync" }, sync, el("span", {}, "Sync permissions with the category"));
    const paint = () => { syncRow.hidden = !picker.value; };
    picker.addEventListener("change", paint);
    paint();
    body = el("div", { class: "cc-fields" }, el("label", { class: "field cc-field" }, el("span", {}, "Category"), picker), syncRow);
  }
  const name = await ask(voice ? "New voice channel" : "New text channel", { placeholder: voice ? "Raid comms" : "raid-signups", confirm: "Create", body });
  if (!name) return;
  const parent = picker?.value || null;
  const c = await tryApi("POST", `/api/guilds/${state.guildId}/channels`, { name, kind, parent_id: parent, sync_permissions: !!(parent && sync?.checked) }).catch(() => null);
  if (c) {
    if (!state.channels.some((x) => x.id === c.id)) state.channels.push(c);
    await refreshGuild();
    if (!voice) selectChannel(c.id);
  }
}

async function deleteChannel(c) {
  if (await confirmBox(`Delete #${c.name}?`, "All of its messages go with it. This can't be undone.", "Delete channel")) {
    await tryApi("DELETE", `/api/channels/${c.id}`).catch(() => {});
  }
}

async function leaveGuild(g) {
  if (await confirmBox(`Leave ${g.name}?`, "You'll need a new invite to get back in.", "Leave")) {
    await tryApi("POST", `/api/guilds/${g.id}/leave`).catch(() => {});
  }
}

async function deleteGuild(g) {
  const typed = await ask(`Delete ${g.name}?`, {
    placeholder: g.name,
    confirm: "Delete forever",
    body: el("p", { class: "muted", style: "margin:0" }, "Every channel and message will be gone for good. Type the outhouse's name to confirm."),
  });
  if (typed === g.name) await tryApi("DELETE", `/api/guilds/${g.id}`).catch(() => {});
  else if (typed) toast("The name didn't match, so nothing was deleted.");
}

async function timeoutMember(m, minutes, label) {
  await tryApi("POST", `/api/guilds/${state.guildId}/members/${m.id}/timeout`, { minutes }).catch(() => {});
  toast(minutes ? `${m.display_name} is timed out for ${label}.` : `${m.display_name}'s timeout is over.`);
}

async function kickMember(m) {
  if (await confirmBox(`Kick ${m.display_name}?`, "They can come back with a new invite.", "Kick")) {
    await tryApi("DELETE", `/api/guilds/${state.guildId}/members/${m.id}`).catch(() => {});
  }
}

async function banMember(m) {
  const reason = await ask(`Ban ${m.display_name}?`, {
    placeholder: "Reason (optional)",
    confirm: "Ban",
    allowEmpty: true,
    body: el("p", { class: "muted", style: "margin:0" }, "They'll be removed and can't rejoin until unbanned."),
  });
  if (reason === null) return;
  await tryApi("PUT", `/api/guilds/${state.guildId}/bans/${m.id}`, { reason: reason || null }).catch(() => {});
}

// ---------- settings: roles and bans ----------

// Each settings page draws into its own fresh box, so a page that's still
// loading (or that adds to what's there) can never end up under another one.
function settingsPage(main) {
  const page = el("div", { class: "settings-page" });
  main.replaceChildren(page);
  main.scrollTop = 0;
  return page;
}

function settingsShell(title, navItems, renderMain) {
  const nav = el("nav", { class: "settings-nav" });
  const main = el("section", { class: "settings-main" });
  const dialog = el("dialog", { class: "settings" }, nav, main,
    el("button", { class: "icon-btn close-x", "aria-label": "Close", onclick: () => dialog.close() }, "✕"));
  dialog.addEventListener("close", () => dialog.remove());
  document.body.append(dialog);
  dialog.showModal();
  return { dialog, nav, main, title };
}

async function openSettings(tab = "roles", selectedRoleId = null) {
  // Whole-server things live in User settings → SITE OWNER now.
  if ((tab === "status" || tab === "reports") && typeof openSafetyConsole === "function") return openSafetyConsole(tab === "status" ? "status" : "open");
  const shell = settingsShell("Outhouse settings");
  const { nav, main } = shell;
  let drawing = 0;
  // The role picked on the Roles tab, remembered while settings are open.
  let lastRoleId = selectedRoleId;
  const draw = async (activeTab, roleId) => {
    const mine = ++drawing;
    // Mark the tab straight away; the page follows once the roles are in.
    nav.querySelectorAll("button.active").forEach((b) => b.classList.remove("active"));
    const roles = await api("GET", `/api/guilds/${state.guildId}/roles`);
    if (mine !== drawing) return; // another tab was picked meanwhile
    state.roles = roles;
    nav.replaceChildren(el("h3", {}, currentGuild().name.toUpperCase()));
    if (can("manage_guild") && typeof drawGuildOverview === "function") {
      nav.append(el("button", { class: activeTab === "overview" ? "active" : "", "data-tab": "overview", onclick: () => draw("overview") }, "Overview"));
    }
    if (can("manage_roles")) {
      nav.append(el("button", { class: activeTab === "roles" ? "active" : "", "data-tab": "roles", onclick: () => draw("roles", lastRoleId) }, "Roles"));
    }
    if (can("manage_webhooks") || can("manage_guild")) nav.append(el("h3", {}, "APPS"));
    if (can("manage_webhooks")) {
      nav.append(el("button", { class: activeTab === "integrations" ? "active" : "", onclick: () => draw("integrations") }, "Webhooks & news feeds"));
    }
    if (can("manage_guild")) {
      nav.append(el("button", { class: activeTab === "bots" ? "active" : "", onclick: () => draw("bots") }, "Bots"));
      nav.append(el("button", { class: activeTab === "emoji" ? "active" : "", onclick: () => draw("emoji") }, "Emoji"));
      if (typeof drawStickerSettings === "function") nav.append(el("button", { class: activeTab === "stickers" ? "active" : "", onclick: () => draw("stickers") }, "Stickers"));
    }
    if (can("manage_guild") && typeof drawBadgeSettings === "function") {
      nav.append(el("button", { class: activeTab === "badges" ? "active" : "", onclick: () => draw("badges") }, "Badges"));
    }
    if (can("manage_guild") && typeof drawRaidSettings === "function") {
      nav.append(el("h3", {}, "RAIDS"), el("button", { class: activeTab === "raids" ? "active" : "", onclick: () => draw("raids") }, "Raids"));
    }
    const canAudit = (can("view_audit_log") || can("manage_guild")) && typeof drawAuditLog === "function";
    const canAutomod = can("manage_guild") && typeof drawAutomodDefaults === "function";
    if (can("ban_members") || canAudit || canAutomod) nav.append(el("h3", {}, "MODERATION"));
    if (canAutomod) {
      nav.append(el("button", { class: activeTab === "automod" ? "active" : "", onclick: () => draw("automod") }, "Automod"));
    }
    if (can("ban_members")) {
      nav.append(el("button", { class: activeTab === "bans" ? "active" : "", onclick: () => draw("bans") }, "Bans"));
    }
    if (can("manage_guild") && typeof drawInviteSettings === "function") {
      nav.append(el("button", { class: activeTab === "invites" ? "active" : "", onclick: () => draw("invites") }, "Invites"));
    }
    if (canAudit) {
      nav.append(el("button", { class: activeTab === "audit" ? "active" : "", onclick: () => draw("audit") }, "Audit log"));
    }
    // The site owner's settings for this outhouse only (the rest is in User settings → SITE OWNER).
    if (state.siteOwner && typeof drawDetectorGuildSettings === "function") {
      nav.append(el("h3", {}, "SITE OWNER · THIS OUTHOUSE"), el("button", { class: activeTab === "detector" ? "active" : "", "data-tab": "detector", onclick: () => draw("detector") }, "Image detector"));
    }
    const page = settingsPage(main);
    if (activeTab === "bans") return drawBans(page);
    if (activeTab === "audit") return drawAuditLog(page);
    if (activeTab === "automod") return drawAutomodDefaults(page);
    if (activeTab === "invites") return drawInviteSettings(page);
    if (activeTab === "badges") return drawBadgeSettings(page);
    if (activeTab === "raids") return drawRaidSettings(page);
    if (activeTab === "detector") return drawDetectorGuildSettings(page);
    if (activeTab === "integrations") return drawIntegrations(page);
    if (activeTab === "bots") return drawBots(page);
    if (activeTab === "emoji") return drawEmojiSettings(page);
    if (activeTab === "stickers") return drawStickerSettings(page);
    if (activeTab === "overview" && typeof drawGuildOverview === "function") return drawGuildOverview(page);
    const role = roles.find((r) => r.id === roleId) || roles.find((r) => r.id === lastRoleId) || roles.find((r) => r.id !== state.guildId) || roles[0];
    if (role) {
      lastRoleId = role.id;
      drawRolesTab(page, roles, role, (id) => draw("roles", id));
    }
  };
  draw(tab, selectedRoleId);
}

// Outhouse settings → Roles: pick the role from a dropdown, then edit it.
function drawRolesTab(page, roles, role, redraw) {
  const everyoneId = state.guildId;
  // Most senior first, @everyone last.
  const ordered = [...roles.filter((r) => r.id !== everyoneId).sort((a, b) => b.position - a.position || (a.id < b.id ? -1 : 1)),
    ...roles.filter((r) => r.id === everyoneId)];
  const count = (r) => (r.id === everyoneId ? state.members.length : state.members.filter((m) => m.role_ids.includes(r.id)).length);
  const colourOf = (r) => (r.id === everyoneId ? "#a1a1aa" : hexColour(r.color) || "#a1a1aa");
  const picker = el("select", { class: "select role-picker", id: "role-picker", "aria-label": "Role to edit", onchange: () => redraw(picker.value) },
    ordered.map((r) => el("option", { value: r.id, selected: r.id === role.id },
      `${r.id === everyoneId ? "@everyone (everybody)" : r.name} · ${count(r)} member${count(r) === 1 ? "" : "s"}`)));
  // Native selects can't colour a dot per option everywhere: the swatch beside it shows the picked one.
  const swatch = el("span", { class: "role-picker-swatch", style: `background:${colourOf(role)}` });
  const isEveryone = role.id === everyoneId;
  const idx = ordered.indexOf(role);
  const above = !isEveryone && idx > 0 ? ordered[idx - 1] : null;
  const below = !isEveryone && ordered[idx + 1] && ordered[idx + 1].id !== everyoneId ? ordered[idx + 1] : null;
  const mine = myTop();
  const canMoveUp = above && mine > above.position && mine > role.position;
  const canMoveDown = below && mine > role.position;
  const patchPos = (r, position) => tryApi("PATCH", `/api/guilds/${state.guildId}/roles/${r.id}`, { position });
  const move = async (other, up) => {
    // Swap places (if they share a number, step past it).
    const mineTo = other.position === role.position ? role.position + (up ? 1 : -1) : other.position;
    const otherTo = role.position;
    const ok = await patchPos(role, Math.max(1, mineTo)).then(() => true, () => false);
    if (ok && other.position !== role.position) await patchPos(other, otherTo).catch(() => {});
    redraw(role.id);
  };
  const editor = el("div", { class: "role-editor" });
  page.append(
    el("h2", {}, "Roles"),
    el("p", { class: "muted", style: "margin:0" }, "Roles give people permissions and a colour. Higher roles win when they disagree; you can edit roles below your own top role."),
    el("div", { class: "role-bar" },
      el("div", { class: "role-picker-wrap" }, swatch, picker),
      el("button", { class: "ghost", type: "button", id: "create-role", onclick: async () => {
        const name = await ask("New role", { placeholder: "Raider", confirm: "Create" });
        if (!name) return;
        const r = await tryApi("POST", `/api/guilds/${state.guildId}/roles`, { name }).catch(() => null);
        if (r) redraw(r.id);
      } }, "＋ Create role")),
    el("div", { class: "role-tools" },
      isEveryone ? null : el("button", { class: "ghost small-btn", type: "button", disabled: !canMoveUp, title: "Rank this role higher", onclick: () => move(above, true) }, "↑ Move up"),
      isEveryone ? null : el("button", { class: "ghost small-btn", type: "button", disabled: !canMoveDown, title: "Rank this role lower", onclick: () => move(below, false) }, "↓ Move down"),
      typeof startRolePreview === "function" ? el("button", { class: "ghost small-btn view-as", type: "button", onclick: () => startRolePreview([role.id]) },
        `👁 View outhouse as ${isEveryone ? "@everyone" : role.name}`) : null),
    editor,
  );
  drawRole(editor, role, (id) => redraw(id));
}

// A ✕ / ✓ switch (or ✕ / inherit / ✓ when `inherit` is true).
function triSwitch(initial, { inherit = true, onChange, disabled = false }) {
  const wrap = el("div", { class: "tri" });
  let current = initial;
  const make = (value, cls, label, title) => {
    const b = el("button", { type: "button", class: cls, title, disabled }, label);
    b.addEventListener("click", () => { current = value; paint(); onChange(value); });
    return [value, b];
  };
  const buttons = [
    make("deny", "deny", "✕", "Off"),
    inherit ? make("inherit", "inherit", "/", "Inherit") : null,
    make("allow", "allow", "✓", "On"),
  ].filter(Boolean);
  const paint = () => buttons.forEach(([v, b]) => b.classList.toggle("on", v === current));
  buttons.forEach(([, b]) => wrap.append(b));
  paint();
  return wrap;
}

function drawRole(main, role, redraw) {
  const isEveryone = role.id === state.guildId;
  const editable = isEveryone || myTop() > role.position;
  const everyoneBits = big(state.roles.find((r) => r.id === state.guildId)?.permissions);
  let allow = big(role.permissions);
  let deny = big(role.deny_permissions);
  const name = el("input", { type: "text", value: role.name, disabled: isEveryone || !editable, maxlength: 32 });
  const colour = el("input", { type: "color", value: hexColour(role.color) || "#a1a1aa", disabled: isEveryone || !editable });
  let hoist = role.hoist;
  const hoistBtn = el("button", { type: "button", class: `toggle${hoist ? " on" : ""}`, disabled: isEveryone || !editable, "aria-label": "Show separately", onclick: () => { hoist = !hoist; hoistBtn.classList.toggle("on", hoist); } });

  const rows = state.permList.map((p) => {
    const bit = big(p.bit);
    const initial = (allow & bit) ? "allow" : (deny & bit) ? "deny" : isEveryone ? "deny" : "inherit";
    const inheritedOn = (everyoneBits & bit) === bit;
    const hint = el("span", { class: "inherit-hint" });
    const paintHint = (value) => {
      hint.textContent = !isEveryone && value === "inherit" ? (inheritedOn ? " · on from @everyone" : " · off from @everyone") : "";
    };
    paintHint(initial);
    const sw = triSwitch(initial, {
      inherit: !isEveryone,
      disabled: !editable,
      onChange: (value) => {
        allow &= ~bit;
        deny &= ~bit;
        if (value === "allow") allow |= bit;
        if (value === "deny" && !isEveryone) deny |= bit;
        paintHint(value);
      },
    });
    return el("div", { class: "perm-row" }, el("div", {}, el("div", { class: "name" }, p.name, hint), el("div", { class: "desc" }, p.description)), sw);
  });

  main.replaceChildren(
    el("h2", {}, isEveryone ? "@everyone" : `Edit role: ${role.name}`),
    el("p", { class: "muted", style: "margin:0" }, isEveryone
      ? "The starting point for everyone in the outhouse. ✓ on, ✕ off."
      : "✓ turns a permission on, ✕ turns it off, / keeps whatever @everyone (or a lower role) has. If someone's roles disagree, the higher role wins."),
    !editable ? el("p", { class: "error" }, "This role is ranked the same as your top role or higher, so you can't edit it.") : null,
    isEveryone ? null : el("label", { class: "field" }, "Role name", name),
    isEveryone ? null : el("div", { style: "display:flex;gap:24px;align-items:center" },
      el("label", { class: "field" }, "Colour", colour),
      el("div", { class: "perm-row", style: "border:0;flex:1" }, el("div", {}, el("div", { class: "name" }, "Show separately"), el("div", { class: "desc" }, "Group members with this role in the member list.")), hoistBtn)),
    el("h3", { style: "margin:8px 0 0" }, "Permissions"),
    ...rows,
    editable ? el("div", { class: "settings-actions" },
      isEveryone ? el("span") : el("button", { class: "danger-btn", onclick: async () => {
        if (await confirmBox(`Delete ${role.name}?`, "Members with it go back to their other roles' permissions.", "Delete role")) {
          await tryApi("DELETE", `/api/guilds/${state.guildId}/roles/${role.id}`).catch(() => {});
          redraw(null);
        }
      } }, "Delete role"),
      el("button", { class: "primary", onclick: async () => {
        const body = { permissions: allow.toString(), hoist };
        if (!isEveryone) {
          body.name = name.value;
          body.color = parseInt(colour.value.slice(1), 16);
          body.deny_permissions = deny.toString();
        }
        const saved = await tryApi("PATCH", `/api/guilds/${state.guildId}/roles/${role.id}`, body).catch(() => null);
        if (saved) { toast("Role saved."); redraw(saved.id); }
      } }, "Save changes"),
    ) : null,
  );
}

async function drawBans(main) {
  const bans = await tryApi("GET", `/api/guilds/${state.guildId}/bans`).catch(() => []);
  main.replaceChildren(
    el("h2", {}, "Bans"),
    bans.length ? null : el("p", { class: "muted" }, "Nobody's banned. Lovely."),
    ...bans.map((b) => el("div", { class: "ban-row" },
      el("div", {}, el("div", { style: "font-weight:600" }, b.display_name, " ", el("span", { class: "muted" }, `@${b.username}`)), b.reason ? el("div", { class: "muted" }, b.reason) : null),
      el("button", { class: "ghost", onclick: async () => {
        await tryApi("DELETE", `/api/guilds/${state.guildId}/bans/${b.id}`).catch(() => {});
        drawBans(main);
      } }, "Unban"))),
  );
}

// ---------- settings: webhooks and news feeds ----------

const FEED_PRESETS = [
  ["Wowhead: all news", "https://www.wowhead.com/news/rss/all"],
  ["Wowhead: Retail", "https://www.wowhead.com/news/rss/retail"],
  ["Wowhead: Classic", "https://www.wowhead.com/news/rss/classic-series"],
];

function channelPicker(selected) {
  const textChannels = state.channels.filter((c) => c.kind === TEXT && can("manage_webhooks", c.id));
  return el("select", { class: "select" }, textChannels.map((c) => el("option", { value: c.id, selected: c.id === selected }, `#${c.name}`)));
}

const channelName = (id) => `#${state.channels.find((c) => c.id === id)?.name ?? "deleted-channel"}`;

function relTime(iso) {
  if (!iso) return "not yet";
  const mins = Math.round((Date.now() - new Date(iso)) / 60000);
  return mins < 1 ? "just now" : mins < 60 ? `${mins} min ago` : `${Math.round(mins / 60)} h ago`;
}

async function drawIntegrations(main) {
  const [hooks, feeds] = await Promise.all([
    tryApi("GET", `/api/guilds/${state.guildId}/webhooks`).catch(() => []),
    tryApi("GET", `/api/guilds/${state.guildId}/feeds`).catch(() => []),
  ]);
  const redraw = () => drawIntegrations(main);

  // Webhooks
  const hookName = el("input", { type: "text", placeholder: "Raider.IO alerts", maxlength: 32 });
  const hookChannel = channelPicker(state.channelId);
  const hookRows = hooks.map((h) => {
    const url = `${location.origin}/api/webhooks/${h.id}/${h.token}`;
    return el("div", { class: "int-row" },
      el("div", { class: "int-info" }, el("div", { class: "name" }, h.name), el("div", { class: "muted small" }, `Posts in ${channelName(h.channel_id)}`)),
      el("button", { class: "ghost", onclick: () => copy(url, "Webhook URL copied") }, "Copy URL"),
      el("button", { class: "danger-btn", onclick: async () => {
        if (await confirmBox(`Delete ${h.name}?`, "Anything using its URL will stop working.", "Delete")) {
          await tryApi("DELETE", `/api/webhooks/${h.id}`).catch(() => {});
          redraw();
        }
      } }, "Delete"));
  });

  // Feeds
  const feedUrl = el("input", { type: "text", placeholder: "https://example.com/feed.xml" });
  const preset = el("select", { class: "select", onchange: () => { if (preset.value) feedUrl.value = preset.value; } },
    el("option", { value: "" }, "Pick a preset…"), FEED_PRESETS.map(([label, url]) => el("option", { value: url }, label)));
  const feedChannel = channelPicker(state.channelId);
  const include = el("input", { type: "text", placeholder: "e.g. raid, patch notes" });
  const exclude = el("input", { type: "text", placeholder: "e.g. PTR, sponsored" });
  const addFeedBtn = el("button", { class: "primary" }, "Follow feed");
  addFeedBtn.addEventListener("click", async () => {
    if (!feedUrl.value.trim()) return toast("Enter a feed address or pick a preset.");
    addFeedBtn.disabled = true;
    addFeedBtn.textContent = "Checking feed…";
    const ok = await tryApi("POST", `/api/channels/${feedChannel.value}/feeds`, {
      url: feedUrl.value.trim(), include_keywords: include.value, exclude_keywords: exclude.value,
    }).catch(() => null);
    if (ok) { toast(`Following ${ok.title}. The newest post is on its way.`); redraw(); }
    else { addFeedBtn.disabled = false; addFeedBtn.textContent = "Follow feed"; }
  });
  const feedRows = feeds.map((f) => el("div", { class: "int-row" },
    el("div", { class: "int-info" },
      el("div", { class: "name" }, f.title),
      el("div", { class: "muted small" }, `${channelName(f.channel_id)} · checked ${relTime(f.last_checked_at)}`,
        f.include_keywords ? ` · only: ${f.include_keywords}` : "", f.exclude_keywords ? ` · skip: ${f.exclude_keywords}` : ""),
      f.last_error ? el("div", { class: "error small" }, f.last_error) : null),
    el("button", { class: "ghost", onclick: async () => {
      const res = await tryApi("POST", `/api/feeds/${f.id}/check`).catch(() => null);
      if (res) { toast(res.last_error ? "Check failed." : "Checked. Anything new has been posted."); redraw(); }
    } }, "Check now"),
    el("button", { class: "danger-btn", onclick: async () => {
      if (await confirmBox(`Stop following ${f.title}?`, "Posts already in the channel stay.", "Unfollow")) {
        await tryApi("DELETE", `/api/feeds/${f.id}`).catch(() => {});
        redraw();
      }
    } }, "Unfollow")));

  main.replaceChildren(
    el("h2", {}, "News feeds"),
    el("p", { class: "muted", style: "margin:0" }, "Follow an RSS or Atom feed and new posts appear in a channel (checked every 10 minutes). Filters match words in the title or summary; separate several with commas."),
    ...(feedRows.length ? feedRows : [el("p", { class: "muted" }, "No feeds yet.")]),
    el("div", { class: "int-form" },
      el("label", { class: "field" }, "Preset", preset),
      el("label", { class: "field" }, "Feed address", feedUrl),
      el("label", { class: "field" }, "Post in", feedChannel),
      el("label", { class: "field" }, "Only posts mentioning (optional)", include),
      el("label", { class: "field" }, "Skip posts mentioning (optional)", exclude),
      el("div", {}, addFeedBtn)),
    el("h2", { style: "margin-top:16px" }, "Webhooks"),
    el("p", { class: "muted", style: "margin:0" }, "A webhook URL lets another app post into a channel. It uses Discord's format, so anything with a \"Discord webhook\" option works: paste the Outhouse URL there instead. Keep URLs private: anyone with one can post."),
    ...(hookRows.length ? hookRows : [el("p", { class: "muted" }, "No webhooks yet.")]),
    el("div", { class: "int-form" },
      el("label", { class: "field" }, "Name", hookName),
      el("label", { class: "field" }, "Post in", hookChannel),
      el("div", {}, el("button", { class: "primary", onclick: async () => {
        const name = hookName.value.trim();
        if (!name) return toast("Give the webhook a name.");
        const h = await tryApi("POST", `/api/channels/${hookChannel.value}/webhooks`, { name }).catch(() => null);
        if (h) {
          await copy(`${location.origin}/api/webhooks/${h.id}/${h.token}`, "Webhook created and its URL copied");
          redraw();
        }
      } }, "Create webhook"))),
  );
}

// ---------- settings: channel permissions ----------

async function openChannelPermissions(channel) {
  const label = channel.kind === CATEGORY ? channel.name.toUpperCase() : `#${channel.name}`;
  const { nav, main } = settingsShell(label);
  const draw = async (targetId) => {
    const overwrites = await tryApi("GET", `/api/channels/${channel.id}/permissions`).catch(() => null);
    if (!overwrites) return;
    const roles = state.roles.slice().sort((a, b) => b.position - a.position);
    const targets = [];
    const everyone = roles.find((r) => r.id === state.guildId);
    targets.push({ id: everyone.id, kind: "role", label: "@everyone" });
    for (const o of overwrites) {
      if (o.target_id === state.guildId) continue;
      const label = o.kind === "role" ? roleById(o.target_id)?.name : memberById(o.target_id)?.display_name;
      targets.push({ id: o.target_id, kind: o.kind, label: label || "(gone)" });
    }
    const current = targets.find((t) => t.id === targetId) || targets[0];

    nav.replaceChildren(el("h3", {}, label.toUpperCase()), el("h3", {}, "ROLES & MEMBERS"),
      ...targets.map((t) => el("button", { class: t.id === current.id ? "active" : "", onclick: () => draw(t.id) }, t.kind === "member" ? "👤 " : "", t.label)));
    const missingRoles = roles.filter((r) => !targets.some((t) => t.id === r.id));
    if (missingRoles.length) {
      nav.append(el("button", { onclick: (e) => {
        const r = e.currentTarget.getBoundingClientRect();
        openMenu(r.left, r.bottom, missingRoles.map((role) => ({ label: role.name, swatch: hexColour(role.color) || "#a1a1aa", onClick: async () => {
          await tryApi("PUT", `/api/channels/${channel.id}/permissions/${role.id}`, { kind: "role", allow: "0", deny: "0" }).catch(() => {});
          draw(role.id);
        } })));
      } }, "＋ Add a role"));
    }
    const missingMembers = state.members.filter((m) => !targets.some((t) => t.id === m.id));
    if (missingMembers.length) {
      nav.append(el("button", { onclick: (e) => {
        const r = e.currentTarget.getBoundingClientRect();
        openMenu(r.left, r.bottom, missingMembers.map((m) => ({ label: m.display_name, onClick: async () => {
          await tryApi("PUT", `/api/channels/${channel.id}/permissions/${m.id}`, { kind: "member", allow: "0", deny: "0" }).catch(() => {});
          draw(m.id);
        } })));
      } }, "＋ Add a member"));
    }

    const existing = overwrites.find((o) => o.target_id === current.id);
    let allow = big(existing?.allow);
    let deny = big(existing?.deny);
    const rows = state.permList.filter((p) => p.channel).map((p) => {
      const bit = big(p.bit);
      const tri = el("div", { class: "tri" });
      const setState = (s) => {
        allow &= ~bit;
        deny &= ~bit;
        if (s === "allow") allow |= bit;
        if (s === "deny") deny |= bit;
        paint();
      };
      const buttons = {
        deny: el("button", { type: "button", class: "deny", title: "Deny", onclick: () => setState("deny") }, "✕"),
        inherit: el("button", { type: "button", class: "inherit", title: "Inherit", onclick: () => setState("inherit") }, "/"),
        allow: el("button", { type: "button", class: "allow", title: "Allow", onclick: () => setState("allow") }, "✓"),
      };
      const paint = () => {
        const s = (allow & bit) ? "allow" : (deny & bit) ? "deny" : "inherit";
        for (const [k, b] of Object.entries(buttons)) b.classList.toggle("on", k === s);
      };
      tri.append(buttons.deny, buttons.inherit, buttons.allow);
      paint();
      return el("div", { class: "perm-row" }, el("div", {}, el("div", { class: "name" }, p.name), el("div", { class: "desc" }, p.description)), tri);
    });

    main.replaceChildren(
      el("h2", {}, `${label}: ${current.label}`),
      el("p", { class: "muted", style: "margin:0" }, channel.kind === CATEGORY
        ? "✕ takes a permission away, ✓ grants it, / uses the role's normal setting. A category's permissions decide who sees the category; channels get a copy when you sync them."
        : "✕ takes a permission away in this channel, ✓ grants it, / uses the role's normal setting. Tip: to make a private channel, deny View channels for @everyone and allow it for a role."),
      ...rows,
      el("div", { class: "settings-actions" },
        current.id === state.guildId && !existing ? el("span") : el("button", { class: "danger-btn", onclick: async () => {
          await tryApi("DELETE", `/api/channels/${channel.id}/permissions/${current.id}`).catch(() => {});
          draw(null);
        } }, current.id === state.guildId ? "Reset" : "Remove"),
        el("button", { class: "primary", onclick: async () => {
          const ok = await tryApi("PUT", `/api/channels/${channel.id}/permissions/${current.id}`, { kind: current.kind, allow: allow.toString(), deny: deny.toString() }).catch(() => null);
          if (ok) toast("Channel permissions saved.");
        } }, "Save changes"),
      ),
    );
  };
  draw(null);
}

// ---------- buttons in the sidebar ----------

$("new-guild").addEventListener("click", async () => {
  const name = await ask("Build a new outhouse", { placeholder: "The Workshop", confirm: "Build it" });
  if (!name) return;
  const g = await tryApi("POST", "/api/guilds", { name }).catch(() => null);
  if (g) {
    if (!state.guilds.some((x) => x.id === g.id)) state.guilds.push(g);
    selectGuild(g.id);
  }
});

$("join-guild").addEventListener("click", async () => {
  const typed = await ask("Join an outhouse", { placeholder: "Invite link or code", confirm: "Join" });
  const code = typed && (typeof inviteCodeFrom === "function" ? inviteCodeFrom(typed) : typed);
  if (!code) return;
  const g = await tryApi("POST", `/api/invites/${encodeURIComponent(code)}`).catch(() => null);
  if (g) {
    if (!state.guilds.some((x) => x.id === g.id)) state.guilds.push(g);
    selectGuild(g.id);
  }
});

$("invite-btn").addEventListener("click", () => invitePeople());
$("channel-add").addEventListener("click", (e) => {
  const r = e.currentTarget.getBoundingClientRect();
  openMenu(r.left, r.bottom + 6, createMenuItems());
});
$("guild-name").addEventListener("click", (e) => {
  if (!state.guildId) return;
  const r = e.currentTarget.getBoundingClientRect();
  MENUS.guild({ clientX: r.left, clientY: r.bottom + 6 }, { dataset: { id: state.guildId } });
});
$("guild-name").style.cursor = "pointer";
$("guild-name").title = "Outhouse menu";

// ---------- start ----------

async function start() {
  $("auth").hidden = true;
  $("app").hidden = false;
  try {
    state.permList = await api("GET", "/api/permissions");
    state.P = Object.fromEntries(state.permList.map((p) => [p.key, big(p.bit)]));
  } catch (err) {
    toast(err.message);
  }
  // A staff-forced username change: they pick a new one first (names.js connects after).
  if (typeof checkMustChooseUsername === "function" && await checkMustChooseUsername()) return;
  connect();
}

setAuthMode(false);
// Wait for features.js and chat-extras.js before anything can call into them.
function boot() {
  if (state.token) start();
  else showAuth();
}
if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot);
else boot();
