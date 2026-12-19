// The status page's glue (design 50.5): read the board with this browser's
// device key, swap in the HTML the server renders, and count ages up. No
// decisions here: what is shown and what is stale is decided in Rust.
"use strict";
const KEY = "foremain.device", STALE = 3600, $ = (id) => document.getElementById(id);
function load(k) { try { return localStorage.getItem(k); } catch (_) { return null; } }
function age(s) {
  s = Math.max(0, s);
  if (s < 60) return s + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) return Math.floor(s / 3600) + "h" + String(Math.floor(s % 3600 / 60)).padStart(2, "0");
  return Math.floor(s / 86400) + "d" + Math.floor(s % 86400 / 3600) + "h";
}
let skew = 0;
function tick() {
  const now = Date.now() / 1000 + skew;
  for (const t of document.querySelectorAll("time[data-at]")) {
    const s = now - Number(t.dataset.at);
    t.textContent = age(Math.floor(s)) + " ago";
    if (t.hasAttribute("data-open")) t.classList.toggle("stale", s > STALE);
  }
}
function show(v) {
  if (v.error) { $("board").textContent = v.error; return; }
  skew = v.at - Date.now() / 1000;
  $("board").innerHTML = v.html;
  tick();
}
function live(on, text) { const l = $("live"); l.textContent = text; l.className = on ? "on" : "off"; }
async function stream(key) {
  const r = await fetch("/api/status/stream", { headers: { "X-Foremain-Device": key } });
  if (r.status === 401) { $("note").hidden = false; live(false, "not paired"); return false; }
  if (!r.ok || !r.body) throw new Error("HTTP " + r.status);
  live(true, "live");
  const rd = r.body.getReader(), dec = new TextDecoder();
  let buf = "";
  for (;;) {
    const { value, done } = await rd.read();
    if (done) return true;
    buf += dec.decode(value, { stream: true });
    let i;
    while ((i = buf.indexOf("\n\n")) >= 0) {
      const ev = buf.slice(0, i); buf = buf.slice(i + 2);
      const data = ev.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trimStart()).join("\n");
      if (data) show(JSON.parse(data));
    }
  }
}
async function ask(key, q) {
  const r = await fetch("/api/status/ask?q=" + encodeURIComponent(q), { headers: { "X-Foremain-Device": key } });
  const v = await r.json().catch(() => ({ error: "HTTP " + r.status }));
  if (v.error) $("answer").textContent = v.error; else $("answer").innerHTML = v.html;
}
async function run() {
  const key = load(KEY);
  if (!key) { $("note").hidden = false; live(false, "not paired"); return; }
  $("ask").hidden = false;
  $("ask").addEventListener("submit", (e) => {
    e.preventDefault();
    const q = $("q").value.trim();
    if (q) ask(key, q).catch((err) => { $("answer").textContent = err.message; });
  });
  for (;;) {
    try { if (!(await stream(key))) return; } catch (e) { live(false, "reconnecting (" + e.message + ")"); }
    await new Promise((r) => setTimeout(r, 5000));
  }
}
$("theme").addEventListener("click", () => {
  const d = document.documentElement, dark = matchMedia("(prefers-color-scheme: dark)").matches;
  const cur = d.dataset.theme || (dark ? "dark" : "light");
  d.dataset.theme = cur === "dark" ? "light" : "dark";
});
setInterval(tick, 15000);
run();
