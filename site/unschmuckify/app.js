/* The page: the live checker on the first screen, the six domain tabs, and the catalog.
   Data: data.js (built by `unschmuckify-dev site build`). The checkers are the Rust crate compiled to
   WebAssembly, the same code as the command line: unschmuckify-text.wasm.gz (check, check-generated) at load,
   unschmuckify-code.wasm.gz (check-code) when the Code tab opens. Only those two files are fetched. */
(function () {
  "use strict";
  const D = window.UNSCH_DATA;
  const $ = (s, el) => (el || document).querySelector(s);
  const $$ = (s, el) => Array.from((el || document).querySelectorAll(s));
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const DOMAIN_LABEL = Object.fromEntries(D.domains.map(d => [d.key, d.label]));

  // ---------------------------------------------------------------- copy buttons
  for (const b of $$("[data-copy]")) {
    b.addEventListener("click", async () => {
      const t = $$(".ln", document.getElementById(b.dataset.copy)).map(l => l.textContent).join("\n");
      try { await navigator.clipboard.writeText(t); b.textContent = "Copied"; } catch (e) { b.textContent = "Select"; }
      setTimeout(() => { b.textContent = "Copy"; }, 1600);
    });
  }

  // ---------------------------------------------------------------- tabs with arrow keys (WAI-ARIA tabs pattern)
  function tablist(list, onSelect) {
    const tabs = $$('[role="tab"]', list);
    const select = (t, focus) => {
      for (const x of tabs) {
        const on = x === t;
        x.setAttribute("aria-selected", on ? "true" : "false");
        x.tabIndex = on ? 0 : -1;
      }
      if (focus) t.focus();
      onSelect(t);
    };
    tabs.forEach((t, i) => {
      t.addEventListener("click", () => select(t, false));
      t.addEventListener("keydown", e => {
        let j = null;
        if (e.key === "ArrowRight" || e.key === "ArrowDown") j = (i + 1) % tabs.length;
        else if (e.key === "ArrowLeft" || e.key === "ArrowUp") j = (i - 1 + tabs.length) % tabs.length;
        else if (e.key === "Home") j = 0;
        else if (e.key === "End") j = tabs.length - 1;
        if (j !== null) { e.preventDefault(); select(tabs[j], true); }
      });
    });
  }

  // ---------------------------------------------------------------- catalog lookup for rule names
  const NAME = {};
  for (const e of D.catalog) if (e.checked) NAME[e.domain + ":" + e.id] = e.name.replace(/<[^>]+>/g, "");
  const ruleName = (rid, doc) => {
    const r = rid.replace(/^prose:/, "");
    const dom = rid.startsWith("prose:") || doc === "reply" ? "writing" : doc === "code" ? "code" : "generated";
    return NAME[dom + ":" + r] || NAME["writing:" + r] || NAME["generated:" + r] || "";
  };

  // ---------------------------------------------------------------- the checkers, as WebAssembly
  // us_run(request JSON) -> {stdout, exit}; files are passed in, so the host imports report "not found".
  async function loadEngine(file) {
    const buf = new Uint8Array(await (await fetch(file)).arrayBuffer());
    let bytes = buf;
    if (buf[0] === 0x1f && buf[1] === 0x8b) {
      const stream = new Blob([buf]).stream().pipeThrough(new DecompressionStream("gzip"));
      bytes = new Uint8Array(await new Response(stream).arrayBuffer());
    }
    const none = () => -1n;
    const env = { host_read: none, host_stat: () => 0, host_list: none, host_cwd: none, host_stdin: none, host_env: none };
    const { instance } = await WebAssembly.instantiate(bytes, { env });
    const ex = instance.exports, enc = new TextEncoder(), dec = new TextDecoder();
    return (checker, args, files) => {
      const req = enc.encode(JSON.stringify({ checker, args, files, env: {}, cwd: "/" }));
      const p = ex.us_alloc(req.length);
      new Uint8Array(ex.memory.buffer).set(req, p);
      const r = ex.us_run(p, req.length);
      const rp = Number(r >> 32n), rl = Number(r & 0xffffffffn);
      const res = JSON.parse(dec.decode(new Uint8Array(ex.memory.buffer, rp, rl)));
      ex.us_free(rp, rl);
      return res;
    };
  }
  const engines = { text: null, code: null }, loading = {};
  function engine(name, file) {
    if (!loading[name]) {
      loading[name] = loadEngine(file).then(f => { engines[name] = f; refresh(); }, () => { loading[name] = null; });
    }
    return engines[name];
  }

  // A report as printed -> hits [line, severity, rule, match, hint] and the tallies.
  function parse(stdout) {
    const lines = stdout.replace(/\n$/, "").split("\n");
    const hits = [];
    for (const l of lines) {
      const m = l.match(/^.+?:(\d+): (FAIL|WARN) (\S+) "(.*)" -> (.*)$/);
      if (m) hits.push([Number(m[1]), m[2], m[3], m[4], m[5]]);
    }
    const last = lines[lines.length - 1] || "";
    const n = re => Number((last.match(re) || [0, 0])[1]);
    return { res: { hits }, rep: { lines, fails: n(/(\d+) fail/), warns: n(/(\d+) warn/) } };
  }

  // ---------------------------------------------------------------- the stage
  const stage = $("#stage"), docEl = $("#doc"), term = $("#term"), tip = $("#tip"), ed = $("#ed");
  const state = { doc: "reply", ver: "before", editing: false, text: { reply: {}, pr: {}, code: {} } };
  for (const k of ["reply", "pr", "code"]) { state.text[k].before = D.demo[k].before; state.text[k].after = D.demo[k].after; }

  // The command a person would type, and the run; until a .wasm has loaded, the output printed at build time.
  function run(text) {
    const d = D.demo[state.doc], name = d.name;
    let checker, args, eng, cmd;
    if (state.doc === "reply") {
      checker = "check"; args = [name]; eng = engine("text", "unschmuckify-text.wasm.gz");
      cmd = `skills/unschmuckify-writing/scripts/check ${name}`;
    } else if (state.doc === "pr") {
      checker = "check-generated"; args = ["--kind", d.kind, "--diff-lines", String(d.diff), name];
      eng = engine("text", "unschmuckify-text.wasm.gz");
      cmd = `skills/unschmuckify-generated/scripts/check-generated --kind ${d.kind} --diff-lines ${d.diff} ${name}`;
    } else {
      checker = "check-code"; args = [name]; eng = engine("code", "unschmuckify-code.wasm.gz");
      cmd = `skills/unschmuckify-code/scripts/check-code ${name}`;
    }
    const unchanged = text === d[state.ver];
    let stdout;
    if (eng) stdout = eng(checker, args, { [name]: text }).stdout;
    else stdout = unchanged ? d[state.ver === "before" ? "outBefore" : "outAfter"] + "\n" : `${checker}: loading the checker...\n`;
    return { ...parse(stdout), cmd };
  }

  // Place each hit in the source: its span on its line if found, else a mark on the line number.
  function place(text, hits) {
    const lines = text.split("\n");
    const starts = [];
    let pos = 0;
    for (const l of lines) { starts.push(pos); pos += l.length + 1; }
    const ranges = [], lineHits = {};
    hits.forEach((h, i) => {
      const line = h[0], ln0 = Math.max(0, Math.min(lines.length - 1, line - 1));
      let probe = (h[5] || h[3] || "").replace(/\.\.\.$/, "");
      probe = probe.replace(/^CODE$/, "");
      let at = -1;
      if (probe && probe.length > 1) {
        at = text.indexOf(probe, starts[ln0]);
        if (at < 0) at = text.toLowerCase().indexOf(probe.toLowerCase(), starts[ln0]);
        if (at >= 0 && line && at > starts[ln0] + lines[ln0].length + 2000) at = -1;
      }
      if (at >= 0) ranges.push([at, at + probe.length, i]);
      else (lineHits[ln0 + 1] = lineHits[ln0 + 1] || []).push(i);
    });
    return { lines, starts, ranges, lineHits };
  }

  function renderDoc(text, hits) {
    const { lines: all, starts, ranges, lineHits } = place(text, hits);
    const lines = all.length > 1 && all[all.length - 1] === "" ? all.slice(0, -1) : all;
    const sev = idx => idx.some(i => hits[i][1] === "FAIL") ? "f" : "w";
    let html = "";
    lines.forEach((line, li) => {
      const a = starts[li], b = a + line.length;
      const cuts = new Set([a, b]);
      for (const [s, e] of ranges) { if (s < b && e > a) { cuts.add(Math.max(s, a)); cuts.add(Math.min(e, b)); } }
      const pts = Array.from(cuts).sort((x, y) => x - y);
      let tx = "";
      for (let k = 0; k < pts.length - 1; k++) {
        const s = pts[k], e = pts[k + 1];
        const seg = text.slice(s, e);
        const on = ranges.filter(([rs, re]) => rs <= s && re >= e).map(r => r[2]);
        tx += on.length ? `<mark class="${sev(on)}" tabindex="0" data-h="${on.join(",")}">${esc(seg)}</mark>` : esc(seg);
      }
      const lh = lineHits[li + 1];
      const no = lh
        ? `<button type="button" class="no ${sev(lh)}" data-h="${lh.join(",")}" aria-label="Line ${li + 1}: ${lh.length} hit${lh.length > 1 ? "s" : ""} on the whole line">${li + 1}</button>`
        : `<span class="no">${li + 1}</span>`;
      html += `<div class="l">${no}<span class="tx">${tx || " "}</span></div>`;
    });
    docEl.innerHTML = html;
  }

  function renderTerm(cmd, rep, hits) {
    let k = 0;
    // hits are parsed from the printed lines, so the k-th hit line is hit k
    let out = `<span class="ln ps">$ ${esc(cmd)}</span>`;
    for (const line of rep.lines) {
      const cls = / FAIL /.test(line) && /:\d+: /.test(line) ? "f" : / WARN /.test(line) && /:\d+: /.test(line) ? "w" : line.startsWith("check") ? "v" : "";
      if (cls === "f" || cls === "w") {
        const hi = k++;
        out += `<button type="button" class="ln ${cls}" data-h="${hi}">${esc(line)}</button>`;
      } else out += `<span class="ln ${cls}">${esc(line)}</span>`;
    }
    term.innerHTML = out;
  }

  let current = { hits: [] };
  function refresh() {
    const text = state.editing ? ed.value : state.text[state.doc][state.ver];
    const { res, rep, cmd } = run(text);
    current = { hits: res.hits, text };
    $("#fname").textContent = D.demo[state.doc].name;
    const t = $("#tally");
    t.innerHTML = rep.fails || rep.warns
      ? `<b class="nf">${rep.fails} FAIL</b><b class="nw">${rep.warns} WARN</b>`
      : `<b class="np">PASS: 0 FAIL, 0 WARN</b>`;
    docEl.classList.toggle("mono", state.doc !== "reply");
    if (!state.editing) renderDoc(text, res.hits);
    renderTerm(cmd, rep, res.hits);
  }

  tablist($('.seg[role="tablist"]', stage), t => {
    if (state.editing) toggleEdit(false);
    state.doc = t.dataset.doc;
    $("#stage-body").setAttribute("aria-labelledby", t.id);
    hideTip();
    refresh();
  });
  for (const b of $$("[data-ver]", stage)) {
    b.addEventListener("click", () => {
      if (state.editing) toggleEdit(false);
      state.ver = b.dataset.ver;
      for (const x of $$("[data-ver]", stage)) x.setAttribute("aria-pressed", x === b ? "true" : "false");
      hideTip();
      refresh();
    });
  }
  function toggleEdit(on) {
    const btn = $("#edit");
    if (on) {
      ed.value = state.text[state.doc][state.ver];
      ed.hidden = false; docEl.hidden = true;
      btn.textContent = "Show the marks"; btn.setAttribute("aria-pressed", "true");
      state.editing = true;
      ed.focus();
    } else {
      if (state.editing) state.text[state.doc][state.ver] = ed.value;
      ed.hidden = true; docEl.hidden = false;
      btn.textContent = "Edit the text"; btn.setAttribute("aria-pressed", "false");
      state.editing = false;
    }
    hideTip();
    refresh();
  }
  $("#edit").addEventListener("click", () => toggleEdit(!state.editing));
  let timer = null;
  ed.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(refresh, 120); });

  // tooltips: hover, focus or tap a mark
  let pinned = null;
  function showTip(el) {
    const ids = el.dataset.h.split(",").map(Number);
    tip.innerHTML = ids.map(i => {
      const h = current.hits[i];
      if (!h) return "";
      const name = ruleName(h[2], state.doc);
      return `<div><span class="sv">${h[1]}</span><b>${esc(h[2])}${name ? ": " + esc(name) : ""}</b>${esc(h[4])}</div>`;
    }).join("");
    tip.hidden = false;
    for (const m of $$(".on", stage)) m.classList.remove("on");
    el.classList.add("on");
    const sr = stage.getBoundingClientRect(), r = el.getBoundingClientRect();
    const tw = tip.offsetWidth, th = tip.offsetHeight;
    let left = r.left - sr.left;
    left = Math.max(12, Math.min(left, sr.width - tw - 12));
    let top = r.bottom - sr.top + 8;
    if (top + th > sr.height - 8) top = r.top - sr.top - th - 8;
    tip.style.left = left + "px";
    tip.style.top = Math.max(8, top) + "px";
  }
  function hideTip() { tip.hidden = true; pinned = null; for (const m of $$(".on", stage)) m.classList.remove("on"); }
  docEl.addEventListener("mouseover", e => { const m = e.target.closest("[data-h]"); if (m && !pinned) showTip(m); });
  docEl.addEventListener("mouseout", e => { const m = e.target.closest("[data-h]"); if (m && !pinned) hideTip(); });
  docEl.addEventListener("focusin", e => { const m = e.target.closest("[data-h]"); if (m) showTip(m); });
  docEl.addEventListener("focusout", () => { if (!pinned) hideTip(); });
  docEl.addEventListener("click", e => {
    const m = e.target.closest("[data-h]");
    if (!m) return;
    if (pinned === m) { hideTip(); return; }
    showTip(m); pinned = m;
  });
  docEl.addEventListener("keydown", e => {
    const m = e.target.closest("mark[data-h]");
    if (m && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); showTip(m); pinned = m; }
  });
  document.addEventListener("keydown", e => { if (e.key === "Escape") hideTip(); });
  document.addEventListener("click", e => { if (pinned && !e.target.closest("[data-h]")) hideTip(); });
  docEl.addEventListener("scroll", () => { if (!tip.hidden) hideTip(); });
  term.addEventListener("click", e => {
    const b = e.target.closest("button[data-h]");
    if (!b || state.editing) return;
    const i = b.dataset.h;
    const m = $$("[data-h]", docEl).find(x => x.dataset.h.split(",").includes(i));
    if (m) { m.scrollIntoView({ block: "nearest", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" }); m.focus({ preventScroll: true }); showTip(m); pinned = m; }
  });

  refresh();

  // ---------------------------------------------------------------- domain tabs and pairs
  function outHtml(out) {
    return out.split("\n").map(l => {
      const c = /^check/.test(l) ? "v" : /: FAIL /.test(l) ? "f" : /: WARN /.test(l) ? "w" : "";
      return `<span class="ln ${c}">${esc(l)}</span>`;
    }).join("");
  }
  function verdictBadge(s) {
    if (s.verdict === "PASS" && !s.warn) return `<span class="vd PASS">PASS</span>`;
    if (s.verdict === "PASS") return `<span class="vd WARN">PASS, ${s.warn} WARN</span>`;
    return `<span class="vd FAIL">${s.fail} FAIL${s.warn ? ", " + s.warn + " WARN" : ""}</span>`;
  }
  function sideHtml(s, label, prose) {
    let body;
    if (s.preview) {
      body = `<div class="frame" data-frame><iframe src="${esc(s.preview)}" sandbox="" title="${esc(label + ": " + s.name + ", rendered")}" tabindex="-1"></iframe></div>
<details class="srcd"><summary>Source of ${esc(s.name)}</summary><pre class="code bad">${esc(s.text)}</pre></details>`;
    } else {
      body = `<pre class="code bad${prose ? " prose" : ""}">${esc(s.text.replace(/\n$/, ""))}</pre>`;
    }
    return `<div class="side"><div class="lab">${label} ${verdictBadge(s)} <code>${esc(s.name)}</code></div>${body}<pre class="out" data-box="output">${outHtml(s.out)}</pre></div>`;
  }
  const built = new Set();
  function buildPairs(key) {
    if (built.has(key)) return;
    built.add(key);
    const host = $(`.pairs[data-domain="${key}"]`);
    host.innerHTML = D.pairs[key].map(p => `<div class="pair"><h3>${esc(p.caption)}</h3><p class="src">${esc(p.source)}</p>
<div class="ba">${sideHtml(p.before, "Before", key === "writing")}${sideHtml(p.after, "After", key === "writing")}</div></div>`).join("");
    fitFrames(host);
  }
  function fitFrames(root) {
    for (const f of $$("[data-frame]", root)) {
      const ifr = $("iframe", f);
      const fit = () => { const s = f.clientWidth / 1000; ifr.style.transform = `scale(${s})`; f.style.height = Math.round(640 * s) + "px"; };
      fit();
      if (window.ResizeObserver) new ResizeObserver(fit).observe(f);
    }
  }
  tablist($('#domains [role="tablist"]'), t => {
    const key = t.id.replace("tab-", "");
    for (const p of $$("#domains .dpanel")) p.hidden = p.id !== "panel-" + key;
    buildPairs(key);
  });
  buildPairs("writing");

  // ---------------------------------------------------------------- catalog
  const SEVORD = { FAIL: 0, WARN: 1, manual: 2 };
  const C = D.catalog.map((e, i) => [e, i]).sort((a, b) => SEVORD[a[0].sev] - SEVORD[b[0].sev] || a[1] - b[1]).map(x => x[0]);
  const filt = { q: "", dom: new Set(), sev: new Set() };
  const fdom = $("#fdom"), fsev = $("#fsev");
  fdom.innerHTML = `<span class="lbl">Work</span>` + D.domains.map(d => `<button type="button" aria-pressed="false" data-dom="${d.key}">${esc(d.label)} <span>${d.habits}</span></button>`).join("");
  const sevCount = s => C.filter(e => e.sev === s).length;
  fsev.innerHTML = `<span class="lbl">Severity</span>` + ["FAIL", "WARN", "manual"].map(s => `<button type="button" aria-pressed="false" data-sev="${s}">${s} <span>${sevCount(s)}</span></button>`).join("");
  const PAGE = 40;
  let limit = PAGE;
  const strip = s => s.replace(/<[^>]+>/g, "");
  const hay = C.map(e => [e.id, strip(e.name), DOMAIN_LABEL[e.domain], ...e.bad.map(strip), ...(e.breaks || []).map(strip), ...e.fix.map(strip), ...e.why.map(strip)].join(" ").toLowerCase());
  function entryHtml(e) {
    const src = e.sources.length
      ? `<div><span class="k">Sources</span><ul>${e.sources.map(s => `<li>${s.url ? `<a href="${esc(s.url)}" rel="noopener">${esc(s.label || s.tag)}</a>` : esc(s.label || s.tag)}</li>`).join("")}</ul></div>` : "";
    return `<details><summary><span><span class="nm">${e.name}</span><code class="id">${esc(e.id)}</code></span>
<span class="meta">${esc(DOMAIN_LABEL[e.domain])} <span class="sev ${e.sev}">${e.sev}</span></span></summary>
<div class="cbody">${e.bad.map(b => `<div class="bad"><span class="k">Bad</span>${b}</div>`).join("")}
${(e.breaks || []).map(b => `<div><span class="k">Breaks</span>${b}</div>`).join("")}
${e.fix.map(f => `<div><span class="k">Fix</span>${f}</div>`).join("")}
${e.why.map(w => `<div><span class="k">Why</span>${w}</div>`).join("")}
${e.sevtext && e.sevtext !== e.sev ? `<div><span class="k">Checked</span>${esc(e.sevtext)}</div>` : ""}
${src}<div class="path">${esc(e.file)}</div></div></details>`;
  }
  function renderCatalog() {
    const q = filt.q.trim().toLowerCase();
    const words = q.split(/\s+/).filter(Boolean);
    const hits = C.filter((e, i) => (!filt.dom.size || filt.dom.has(e.domain)) && (!filt.sev.size || filt.sev.has(e.sev))
      && words.every(w => hay[i].includes(w)));
    $("#clist").innerHTML = hits.slice(0, limit).map(entryHtml).join("");
    $("#ccount").textContent = `${hits.length} of ${C.length} entries` + (hits.length > limit ? `, showing the first ${limit}` : "");
    $("#more").hidden = hits.length <= limit;
  }
  $("#q").addEventListener("input", e => { filt.q = e.target.value; limit = PAGE; renderCatalog(); });
  for (const [box, key, attr] of [[fdom, "dom", "dom"], [fsev, "sev", "sev"]]) {
    box.addEventListener("click", e => {
      const b = e.target.closest("button");
      if (!b) return;
      const v = b.dataset[attr], set = filt[key];
      if (set.has(v)) set.delete(v); else set.add(v);
      b.setAttribute("aria-pressed", set.has(v) ? "true" : "false");
      limit = PAGE;
      renderCatalog();
    });
  }
  $("#morebtn").addEventListener("click", () => { limit = Infinity; renderCatalog(); });
  renderCatalog();
})();
