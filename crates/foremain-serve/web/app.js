// foremAIn phone page glue (design 11.2): fetch /api/state, render it, send
// the actions design 11.1 allows, register Web Push. No decision logic lives
// here. Every value from the server is placed with textContent, never HTML.
"use strict";

const KEY = "foremain.device", CACHE = "foremain.state", POLL_MS = 5000;
let online = false;

const $ = (id) => document.getElementById(id);
function store(k, v) { try { v === null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch (_) {} }
function load(k) { try { return localStorage.getItem(k); } catch (_) { return null; } }
function el(tag, text, cls) {
  const e = document.createElement(tag);
  if (text !== undefined && text !== null) e.textContent = String(text);
  if (cls) e.className = cls;
  return e;
}
function ago(secs) {
  if (secs < 90) return Math.max(0, Math.round(secs)) + "s ago";
  if (secs < 5400) return Math.round(secs / 60) + "m ago";
  return secs < 129600 ? Math.round(secs / 3600) + "h ago" : Math.round(secs / 86400) + "d ago";
}

function headers(write) {
  const h = { "X-Foremain-Device": load(KEY) || "" };
  if (write) Object.assign(h, { "Content-Type": "application/json", "X-Foremain-Nonce": crypto.randomUUID(), "X-Foremain-Time": String(Math.floor(Date.now() / 1000)) });
  return h;
}
async function call(path, body) {
  const init = body === undefined ? { headers: headers(false) } : { method: "POST", headers: headers(true), body: JSON.stringify(body) };
  const r = await fetch(path, Object.assign(init, { credentials: "omit" }));
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw Object.assign(new Error(v.error || r.statusText), { status: r.status });
  return v;
}

async function pairFromHash() {
  const m = location.hash.match(/^#pair=([0-9a-f]{32})$/);
  if (!m) return;
  history.replaceState(null, "", "/");
  try {
    const v = await call("/api/pair", { code: m[1] });
    store(KEY, v.key);
    banner("Paired as " + v.name, false);
  } catch (e) { banner("Pairing failed: " + e.message, true); }
}

function banner(text, warn) { const b = $("banner"); b.textContent = text; b.className = warn ? "offline" : ""; }
let failed = false; function failure(text) { failed = true; banner(text, true); } // stays until the next action, not the next refresh

function act(button, fn) {
  button.addEventListener("click", async () => {
    button.disabled = true;
    failed = false; try { await fn(); await refresh(); } catch (e) { failure(e.message); }
    button.disabled = !online;
  });
  button.disabled = !online;
  return button;
}

function renderAsks(asks, skipped) {
  const s = $("asks");
  s.replaceChildren();
  $("asks-count").textContent = asks.length ? "(" + asks.length + ")" : "";
  if (!asks.length) s.append(el("p", "Nothing needs you right now.", "meta"));
  for (const a of asks) {
    const c = el("div", null, "card"), path = "/api/asks/" + encodeURIComponent(a.id);
    c.id = "ask-" + a.id;
    c.append(el("h2", a.title), el("div", [a.session || a.session_id, a.harness, a.machine, a.remote && "via bus " + a.remote.bus].filter(Boolean).join(" · "), "meta"));
    if (a.why) c.append(el("p", a.why, "why"));
    if (a.if_silent) c.append(el("p", "If silent: " + a.if_silent, "meta"));
    const opts = el("div", null, "options");
    (a.options || []).forEach((o, i) => {
      const b = el("button", o.name, o.recommended ? "rec" : "");
      if (o.consequence) b.title = o.consequence;
      opts.append(act(b, () => call(path + "/answer", { text: String(i + 1) })));
    });
    const row = el("div", null, "row"), input = el("input");
    input.placeholder = "typed answer";
    input.maxLength = 1000;
    row.append(input, act(el("button", "Answer"), () => {
      if (!input.value.trim()) throw new Error("type an answer first");
      return call(path + "/answer", { text: input.value });
    }), act(el("button", "Dismiss"), () => call(path + "/dismiss", { reason: "dismissed from phone" })));
    c.append(opts, row);
    s.append(c);
  }
  for (const k of skipped) s.append(el("p", "Not read: " + k, "warn"));
  const m = location.hash.match(/^#ask=(.+)$/), target = m && $("ask-" + decodeURIComponent(m[1]));
  if (target) { show("asks"); target.classList.add("focus"); target.scrollIntoView(); history.replaceState(null, "", "/"); }
}

function renderSessions(rows, now) {
  const s = $("session-list");
  s.replaceChildren();
  if (!rows.length) { s.append(el("p", "No sessions.", "meta")); return; }
  for (const r of rows) {
    const c = el("div", null, "card");
    c.append(el("h2", r.label || r.session_id), el("div", [r.state, r.harness, r.machine, r.active ? ago(now - r.active) : ""].filter(Boolean).join(" · "), "meta"));
    if (r.waiting_for) c.append(el("p", "Waiting: " + r.waiting_for, "warn"));
    if (r.repo || r.cwd) c.append(el("div", r.repo || r.cwd, "meta"));
    if (r.last_said) c.append(el("p", r.last_said, "why"));
    s.append(c);
  }
}

// Start a session from a brief saved on the computer (design 42.5): names only, from this device's grant.
function fill(id, names) { const sel = $(id), keep = sel.value; sel.replaceChildren(...names.map((n) => el("option", n))); if (names.includes(keep)) sel.value = keep; }
function renderDrive(d, device) {
  const g = d && device && (d.phones || {})["phone:" + device.id], briefs = (d && d.briefs) || [], f = $("drive");
  f.hidden = !g || !briefs.length;
  if (f.hidden) return;
  fill("drive-brief", briefs); fill("drive-repo", g.repos || []); fill("drive-harness", g.harnesses || []); fill("drive-account", g.accounts || []);
  f.querySelector("button").disabled = !online;
}

function renderBus(bus) {
  const ol = $("bus-lines"), lines = (bus && bus.lines) || [];
  ol.replaceChildren();
  if (!lines.length) ol.append(el("li", bus && bus.error ? bus.error : "No recent messages.", "meta"));
  for (const l of lines) {
    const li = el("li", null, l.level === "warn" ? "warn" : "");
    li.append(el("span", (l.ts || "").replace("T", " ").slice(0, 16) + " " + (l.from || "") + ": ", "meta"), document.createTextNode(l.msg || ""));
    ol.append(li);
  }
  $("post").querySelector("button").disabled = !online;
}

function renderStatus(status, loops) {
  const dl = el("dl");
  for (const [k, v] of Object.entries(status || {})) dl.append(el("dt", k), el("dd", typeof v === "string" ? v : JSON.stringify(v)));
  dl.append(el("dt", "loops"), el("dd", loops && loops.built ? "" : "designed, not built"));
  $("status-list").replaceChildren(dl);
  $("notify").disabled = !online;
}

function render(v, fetchedAt) {
  const now = v.now || Math.floor(Date.now() / 1000);
  renderAsks(v.asks || [], v.asks_skipped || []);
  renderSessions(v.sessions || [], now);
  renderDrive(v.drive, v.device);
  renderBus(v.bus);
  renderStatus(v.status, v.loops);
  if (online) { if (!failed) banner((v.device ? v.device.name + " · " : "") + "updated " + new Date(fetchedAt).toLocaleTimeString(), false); }
  else banner("Offline: showing the state from " + ago((Date.now() - fetchedAt) / 1000) + "; actions are off", true);
}

async function refresh() {
  if (!load(KEY)) { $("pair").hidden = false; return; }
  $("pair").hidden = true;
  try {
    const v = await call("/api/state");
    online = true;
    store(CACHE, JSON.stringify({ at: Date.now(), v }));
    render(v, Date.now());
  } catch (e) {
    if (e.status === 401) { store(KEY, null); $("pair").hidden = false; banner("This phone is not paired (or was revoked).", true); return; }
    online = false;
    const c = JSON.parse(load(CACHE) || "null");
    if (c) render(c.v, c.at); else banner("Offline, and no saved state yet.", true);
  }
}

// Web Push (design 11.4). iOS offers PushManager only to a page added to the
// home screen, so its absence is reported with that fix.
async function notifications() {
  const info = await call("/api/push");
  if (!info.enabled) throw new Error(info.why);
  if (!("PushManager" in window)) throw new Error("No Web Push in this browser; on an iPhone (iOS 16.4+), add this page to the home screen and open it from there");
  if (await Notification.requestPermission() !== "granted") throw new Error("Notifications were not allowed for this page");
  const key = Uint8Array.from(atob(info.key.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
  const reg = await navigator.serviceWorker.ready;
  const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  await call("/api/push/subscribe", sub.toJSON());
  banner("Notifications on: a new ask will reach this phone", false);
}

function show(tab) {
  for (const o of document.querySelectorAll("nav button")) o.classList.toggle("on", o.dataset.tab === tab);
  for (const id of ["asks", "sessions", "bus", "status"]) $(id).hidden = id !== tab;
}

document.addEventListener("DOMContentLoaded", async () => {
  for (const b of document.querySelectorAll("nav button")) b.addEventListener("click", () => show(b.dataset.tab));
  $("post").addEventListener("submit", async (e) => {
    e.preventDefault(); failed = false;
    try {
      await call("/api/bus", { level: $("post-level").value, msg: $("post-msg").value, to: $("post-to").value || null });
      $("post-msg").value = "";
      await refresh();
    } catch (err) { failure(err.message); }
  });
  $("drive").addEventListener("submit", (e) => { e.preventDefault(); failed = false; const v = (id) => $("drive-" + id).value;
    call("/api/drive/start", { brief: v("brief"), repo: v("repo"), harness: v("harness"), account: v("account") }).then((r) => { banner(r.ok, false); return refresh(); }).catch((err) => failure(err.message)); });
  $("notify").addEventListener("click", () => { failed = false; notifications().catch((e) => failure(e.message)); });
  window.addEventListener("hashchange", refresh);
  if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js").catch(() => {});
  await pairFromHash();
  await refresh();
  setInterval(refresh, POLL_MS);
});
