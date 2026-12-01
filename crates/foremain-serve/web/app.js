// foremAIn phone page glue (design 11.2): fetch /api/state, render it, send
// the actions design 11.1 allows. No decision logic lives here. Every value
// from the server is placed with textContent, never parsed as HTML.
"use strict";

const KEY = "foremain.device";
const CACHE = "foremain.state";
const POLL_MS = 5000;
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
  if (secs < 129600) return Math.round(secs / 3600) + "h ago";
  return Math.round(secs / 86400) + "d ago";
}

function headers(write) {
  const h = { "X-Foremain-Device": load(KEY) || "" };
  if (write) {
    h["Content-Type"] = "application/json";
    h["X-Foremain-Nonce"] = crypto.randomUUID();
    h["X-Foremain-Time"] = String(Math.floor(Date.now() / 1000));
  }
  return h;
}

async function write(path, body) {
  const r = await fetch(path, { method: "POST", headers: headers(true), body: JSON.stringify(body), credentials: "omit" });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(v.error || r.statusText);
  return v;
}

async function pairFromHash() {
  const m = location.hash.match(/^#pair=([0-9a-f]{32})$/);
  if (!m) return;
  history.replaceState(null, "", "/");
  try {
    const v = await write("/api/pair", { code: m[1] });
    store(KEY, v.key);
    banner("Paired as " + v.name, false);
  } catch (e) {
    banner("Pairing failed: " + e.message, true);
  }
}

function banner(text, warn) {
  const b = $("banner");
  b.textContent = text;
  b.className = warn ? "offline" : "";
}

function act(button, fn) {
  button.addEventListener("click", async () => {
    button.disabled = true;
    try { await fn(); await refresh(); } catch (e) { banner(e.message, true); }
    button.disabled = !online;
  });
  button.disabled = !online;
  return button;
}

function renderAsks(asks) {
  const s = $("asks");
  s.replaceChildren();
  $("asks-count").textContent = asks.length ? "(" + asks.length + ")" : "";
  if (!asks.length) { s.append(el("p", "Nothing needs you right now.", "meta")); return; }
  for (const a of asks) {
    const c = el("div", null, "card");
    c.append(el("h2", a.title));
    c.append(el("div", [a.session || a.session_id, a.harness, a.machine].filter(Boolean).join(" · "), "meta"));
    if (a.why) c.append(el("p", a.why, "why"));
    if (a.if_silent) c.append(el("p", "If silent: " + a.if_silent, "meta"));
    const opts = el("div", null, "options");
    (a.options || []).forEach((o, i) => {
      const b = el("button", o.name, o.recommended ? "rec" : "");
      if (o.consequence) b.title = o.consequence;
      opts.append(act(b, () => write("/api/asks/" + encodeURIComponent(a.id) + "/answer", { text: String(i + 1) })));
    });
    c.append(opts);
    const row = el("div", null, "row");
    const input = el("input");
    input.placeholder = "typed answer";
    input.maxLength = 1000;
    row.append(input);
    row.append(act(el("button", "Answer"), () => {
      if (!input.value.trim()) throw new Error("type an answer first");
      return write("/api/asks/" + encodeURIComponent(a.id) + "/answer", { text: input.value });
    }));
    row.append(act(el("button", "Dismiss"), () => write("/api/asks/" + encodeURIComponent(a.id) + "/dismiss", { reason: "dismissed from phone" })));
    c.append(row);
    s.append(c);
  }
}

function renderSessions(rows, now) {
  const s = $("sessions");
  s.replaceChildren();
  if (!rows.length) { s.append(el("p", "No sessions.", "meta")); return; }
  for (const r of rows) {
    const c = el("div", null, "card");
    c.append(el("h2", r.label || r.session_id));
    c.append(el("div", [r.state, r.harness, r.machine, r.active ? ago(now - r.active) : ""].filter(Boolean).join(" · "), "meta"));
    if (r.waiting_for) c.append(el("p", "Waiting: " + r.waiting_for, "warn"));
    if (r.repo || r.cwd) c.append(el("div", r.repo || r.cwd, "meta"));
    if (r.last_said) c.append(el("p", r.last_said, "why"));
    s.append(c);
  }
}

function renderBus(bus) {
  const ol = $("bus-lines");
  ol.replaceChildren();
  const lines = (bus && bus.lines) || [];
  if (!lines.length) ol.append(el("li", bus && bus.error ? bus.error : "No recent messages.", "meta"));
  for (const l of lines) {
    const li = el("li", null, l.level === "warn" ? "warn" : "");
    li.append(el("span", (l.ts || "").replace("T", " ").slice(0, 16) + " " + (l.from || "") + ": ", "meta"));
    li.append(document.createTextNode(l.msg || ""));
    ol.append(li);
  }
  $("post").querySelector("button").disabled = !online;
}

function renderStatus(status, loops) {
  const s = $("status");
  s.replaceChildren();
  const dl = el("dl");
  for (const [k, v] of Object.entries(status || {})) {
    dl.append(el("dt", k));
    dl.append(el("dd", typeof v === "string" ? v : JSON.stringify(v)));
  }
  dl.append(el("dt", "loops"));
  dl.append(el("dd", loops && loops.built ? "" : "designed, not built"));
  s.append(dl);
}

function render(v, fetchedAt) {
  const now = v.now || Math.floor(Date.now() / 1000);
  renderAsks(v.asks || []);
  renderSessions(v.sessions || [], now);
  renderBus(v.bus);
  renderStatus(v.status, v.loops);
  if (online) banner((v.device ? v.device.name + " · " : "") + "updated " + new Date(fetchedAt).toLocaleTimeString(), false);
  else banner("Offline: showing the state from " + ago((Date.now() - fetchedAt) / 1000) + "; actions are off", true);
}

async function refresh() {
  if (!load(KEY)) { $("pair").hidden = false; return; }
  $("pair").hidden = true;
  try {
    const r = await fetch("/api/state", { headers: headers(false), credentials: "omit" });
    if (r.status === 401) { store(KEY, null); $("pair").hidden = false; banner("This phone is not paired (or was revoked).", true); return; }
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    const v = await r.json();
    online = true;
    store(CACHE, JSON.stringify({ at: Date.now(), v }));
    render(v, Date.now());
  } catch (_) {
    online = false;
    const c = JSON.parse(load(CACHE) || "null");
    if (c) render(c.v, c.at); else banner("Offline, and no saved state yet.", true);
  }
}

function tabs() {
  for (const b of document.querySelectorAll("nav button")) {
    b.addEventListener("click", () => {
      for (const o of document.querySelectorAll("nav button")) o.classList.toggle("on", o === b);
      for (const id of ["asks", "sessions", "bus", "status"]) $(id).hidden = id !== b.dataset.tab;
    });
  }
}

document.addEventListener("DOMContentLoaded", async () => {
  tabs();
  $("post").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      await write("/api/bus", { level: $("post-level").value, msg: $("post-msg").value, to: $("post-to").value || null });
      $("post-msg").value = "";
      await refresh();
    } catch (err) { banner(err.message, true); }
  });
  if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js").catch(() => {});
  await pairFromHash();
  await refresh();
  setInterval(refresh, POLL_MS);
});
