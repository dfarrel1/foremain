// The inchworm. Four inches, each in a different file: the segment that pinches lights the defect under it,
// the defect is struck and repaired, and the worm moves a few units. Then the run: with the small defects
// fixed, it straightens and races through CI, the tests, the deployment and on into development and
// management. Drawn by timeline.js (../assets/viz.js): stateless seek, so it scrubs, prints its last frame
// and steps under reduced motion. Two layouts from one scene: wide (800 wide) and phone (400 wide).
(function () {
  "use strict";
  const NS = "http://www.w3.org/2000/svg"; // no-personal: allow (the SVG namespace URI)
  const svg = document.getElementById("worm-stage");
  if (!svg || !window.Viz) return;

  // The four places, as file, what was wrong, and the code around it. The line marked "-" is the defect,
  // the line marked "+" its repair; the "+" line has its place from the start, so nothing shifts.
  const SITES = [
    { file: "tests/bus_watch.rs", what: "the same test fails the same way every run", lines: [
      ["", "fn open_request_stays_pinned() {"],
      ["", "    let bus = fixture_bus();"],
      ["-", "    sleep(Duration::from_secs(5));"],
      ["+", "    bus.wait_until(|b| b.has_open())?;"],
      ["", "    assert_eq!(bus.open().len(), 1);"]] },
    { file: "src/config.rs", what: "a value read from the wrong place", lines: [
      ["", "pub fn state_dir() -> PathBuf {"],
      ["-", "    home().join(\".cache/foremain\")"],
      ["+", "    xdg_state_home().join(\"foremain\")"],
      ["", "}"],
      ["", "// every reader calls state_dir()"]] },
    { file: "src/worktree.rs", what: "a name built in eight copies", lines: [
      ["", "// one rule for a worktree's name"],
      ["", "let dir = parent.join("],
      ["-", "    format!(\"{repo}-wt-{track}\"));"],
      ["+", "    worktree_name(&repo, &track));"],
      ["", "pub fn worktree_name(repo, track) -> String"]] },
    { file: "ops/submit.sh", what: "a failed job resubmitted unchanged", lines: [
      ["", "key=$(sha256sum job.sh | cut -c1-16)"],
      ["", "# a key in the failure ledger is refused"],
      ["-", "submit job.sh"],
      ["+", "refuse_if_failed \"$key\" && submit job.sh"],
      ["", "# a rerun names what changed"]] },
  ];
  const STAGES = ["CI", "tests", "deploy", "develop", "manage"];

  function wide() {
    const W = 800, H = 452, L = {};
    Object.assign(L, { W, H, mode: "wide", fs: 14, mono: 14 });
    L.chips = SITES.map((s, i) => ({ x: 16 + i * 194, y: 14, w: 186, h: 32 }));
    L.card = { x: 16, y: 62, w: W - 32, h: 300 };
    L.ground = 186;                       // the line the worm walks on, inside the card
    L.codeX = 48; L.code0 = 222; L.codeDy = 31;
    L.worm0 = 270; L.len = 230; L.thick = 15; L.stride = 26;
    L.pipeY = 438; L.pipe = STAGES.map((s, i) => ({ x: 120 + i * 140, label: s }));
    L.runFrom = 40; L.runTo = W - 40;
    return L;
  }
  function phone() {
    const W = 400, L = {};
    Object.assign(L, { W, mode: "phone", fs: 13, mono: 13 });
    L.chips = SITES.map((s, i) => ({ x: 8 + (i % 2) * 196, y: 10 + Math.floor(i / 2) * 38, w: 188, h: 30 }));
    L.card = { x: 8, y: 96, w: W - 16, h: 288 };
    L.ground = 214;
    L.codeX = 36; L.code0 = 248; L.codeDy = 29;
    L.worm0 = 150; L.len = 156; L.thick = 11; L.stride = 18;
    L.pipeY = 456; L.pipe = STAGES.map((s, i) => ({ x: 44 + i * 78, label: s }));
    L.runFrom = 16; L.runTo = W - 24;
    L.H = 470;
    return L;
  }

  const el = (tag, a, parent, text) => {
    const e = document.createElementNS(NS, tag);
    for (const k in (a || {})) e.setAttribute(k, a[k]);
    if (text != null) e.textContent = text;
    (parent || svg).append(e); return e;
  };
  let L, E;

  // ---- the worm's body ------------------------------------------------------------------------------
  // Its centre line runs from the rear (xr) to the front (xf) on the ground; when the span is shorter than
  // the body, the middle rises in an arch whose length stays the body's length.
  const N = 15;
  function centre(xr, xf, ground, len) {
    const d = Math.max(4, xf - xr), K = 40;
    const bump = t => Math.pow(Math.sin(Math.PI * t), 0.7);
    const pts = h => Array.from({ length: K + 1 }, (_, k) => [xr + d * k / K, ground - h * bump(k / K)]);
    const arc = p => p.reduce((s, q, k) => (k ? s + Math.hypot(q[0] - p[k - 1][0], q[1] - p[k - 1][1]) : 0), 0);
    let lo = 0, hi = len, h = 0;
    if (d < len - 0.5) { for (let i = 0; i < 22; i++) { h = (lo + hi) / 2; if (arc(pts(h)) < len) lo = h; else hi = h; } }
    const p = pts(h);
    // resample N centres at equal distances along the line
    const cum = [0]; for (let k = 1; k < p.length; k++) cum.push(cum[k - 1] + Math.hypot(p[k][0] - p[k - 1][0], p[k][1] - p[k - 1][1]));
    const total = cum[cum.length - 1], out = [];
    for (let i = 0; i < N; i++) {
      const s = total * i / (N - 1); let k = 1; while (k < cum.length - 1 && cum[k] < s) k++;
      const f = (s - cum[k - 1]) / ((cum[k] - cum[k - 1]) || 1);
      out.push([p[k - 1][0] + (p[k][0] - p[k - 1][0]) * f, p[k - 1][1] + (p[k][1] - p[k - 1][1]) * f]);
    }
    return { pts: out, h };
  }

  function buildWorm(parent) {
    const g = el("g", {}, parent);
    const W = { g, legs: [], rings: [] };
    W.legsG = el("g", {}, g);
    for (let i = 0; i < 10; i++) W.legs.push(el("path", { class: "leg", fill: "none", "stroke-linecap": "round", "stroke-linejoin": "round", "data-lint": "nohead" }, W.legsG));
    W.outline = el("path", { class: "body-out", fill: "none", "stroke-linecap": "round", "stroke-linejoin": "round", "data-lint": "nohead" }, g);
    W.fill = el("path", { class: "body-in", fill: "none", "stroke-linecap": "round", "stroke-linejoin": "round", "data-lint": "nohead" }, g);
    W.glow = el("path", { class: "body-glow", fill: "none", "stroke-linecap": "round", "stroke-linejoin": "round", "data-lint": "nohead" }, g);
    W.back = el("path", { class: "body-back", fill: "none", "stroke-linecap": "round", "data-lint": "nohead" }, g);
    W.side = el("path", { class: "body-side", fill: "none", "stroke-dasharray": "1 5", "stroke-linecap": "round", "data-lint": "nohead" }, g);
    for (let i = 0; i < N; i++) W.rings.push(el("path", { class: "ring", fill: "none", "data-lint": "nohead" }, g));
    W.head = el("ellipse", { class: "head" }, g);
    W.face = el("path", { class: "face", fill: "none", "stroke-linecap": "round", "data-lint": "nohead" }, g);
    W.eye = el("circle", { class: "eye" }, g);
    return W;
  }

  const path = pts => {
    const f = v => v.toFixed(1);
    let d = `M ${f(pts[0][0])} ${f(pts[0][1])}`;
    for (let i = 0; i < pts.length - 1; i++) {
      const p0 = pts[i - 1] || pts[i], p1 = pts[i], p2 = pts[i + 1], p3 = pts[i + 2] || p2;
      d += ` C ${f(p1[0] + (p2[0] - p0[0]) / 6)} ${f(p1[1] + (p2[1] - p0[1]) / 6)} ${f(p2[0] - (p3[0] - p1[0]) / 6)} ${f(p2[1] - (p3[1] - p1[1]) / 6)} ${f(p2[0])} ${f(p2[1])}`;
    }
    return d;
  };
  // segments 0..3 carry the clasping prolegs; 11..13 the jointed true legs; 14 is the head
  function drawWorm(W, xr, xf, ground, len, thick, pinch, good, H, opacity) {
    const raw = centre(xr, xf, ground, len).pts;
    // lift the tube so it rests on the ground: the centre line sits half a body above it
    const r = thick / 2;
    const n = raw.map((p, i) => {
      const a = raw[Math.max(0, i - 1)], b = raw[Math.min(N - 1, i + 1)];
      const ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
      return { x: p[0] + Math.sin(ang) * r, y: p[1] - Math.cos(ang) * r, ang };
    });
    const pts = n.map(q => [q.x, q.y]);
    const body = path(pts.slice(0, N - 1));
    H.attrs(W.outline, { d: body, "stroke-width": thick + 3 });
    H.attrs(W.fill, { d: body, "stroke-width": thick });
    // the clasping rear lights amber over the defect, then green once it is fixed
    H.attrs(W.glow, { d: path(pts.slice(0, 5)), "stroke-width": thick });
    W.glow.style.stroke = H.mix("--warn-bg", "--good-bg", good);
    W.outline.style.stroke = "";
    H.fade(W.glow, pinch);
    // the darker stripe along the back, and the spiracle line along the side
    const off = (k, d) => n.slice(0, N - 1).map(q => [q.x - Math.sin(q.ang) * d * k, q.y + Math.cos(q.ang) * d * k]);
    H.attrs(W.back, { d: path(off(-1, r * 0.55)), "stroke-width": Math.max(1.2, thick * 0.18) });
    H.attrs(W.side, { d: path(off(1, r * 0.25)), "stroke-width": Math.max(1.4, thick * 0.16) });
    // a ring across the tube at each segment boundary
    n.forEach((q, i) => {
      if (i === 0 || i >= N - 1) { H.fade(W.rings[i], 0); return; }
      const px = Math.sin(q.ang), py = -Math.cos(q.ang), k = r * 0.92;
      H.attrs(W.rings[i], { d: `M ${(q.x - px * k).toFixed(1)} ${(q.y - py * k).toFixed(1)} L ${(q.x + px * k).toFixed(1)} ${(q.y + py * k).toFixed(1)}` });
      H.fade(W.rings[i], 1);
    });
    // the head: rounder than the body, tipped down toward the ground, with an eye and the mouthparts
    const hq = n[N - 1], hp = n[N - 2];
    const ha = Math.atan2(hq.y - hp.y, hq.x - hp.x) + 0.35;
    const hr = r * 1.05, hx = hq.x + Math.cos(ha) * hr * 0.35, hy = hq.y + Math.sin(ha) * hr * 0.35;
    H.attrs(W.head, { cx: hx, cy: hy, rx: hr * 1.08, ry: hr * 0.98, transform: `rotate(${(ha * 180 / Math.PI).toFixed(1)} ${hx.toFixed(1)} ${hy.toFixed(1)})` });
    H.attrs(W.eye, { cx: hx + Math.cos(ha - 0.9) * hr * 0.45, cy: hy + Math.sin(ha - 0.9) * hr * 0.45, r: Math.max(1.1, hr * 0.17) });
    const mx = hx + Math.cos(ha + 0.5) * hr, my = hy + Math.sin(ha + 0.5) * hr;
    H.attrs(W.face, { d: `M ${mx.toFixed(1)} ${my.toFixed(1)} l ${(Math.cos(ha + 1.2) * hr * 0.45).toFixed(1)} ${(Math.sin(ha + 1.2) * hr * 0.45).toFixed(1)}` });
    // legs: prolegs on 0 and 3 (two-toed clasps), true legs on 11, 12, 13 (two joints each), one pair drawn
    const legs = [[0, "pro"], [1, "pro"], [3, "pro"], [4, "pro"], [11, "true"], [12, "true"], [13, "true"]];
    legs.forEach(([si, kind], k) => {
      const q = n[si], bx = q.x - Math.sin(q.ang) * -r * 0.85, by = q.y + Math.cos(q.ang) * r * 0.85;
      const reach = ground - by, planted = reach < r * 1.2;
      const fy = planted ? ground : by + r * 0.9;
      let d;
      if (kind === "pro") {
        if (si === 1 || si === 4) { H.fade(W.legs[k], 0); return; }
        d = `M ${(bx - 2).toFixed(1)} ${by.toFixed(1)} L ${(bx - 3).toFixed(1)} ${fy.toFixed(1)} M ${(bx - 6).toFixed(1)} ${fy.toFixed(1)} L ${(bx + 2).toFixed(1)} ${fy.toFixed(1)}`;
      } else {
        const kx = bx + (planted ? 3 : 5), ky = (by + fy) / 2;
        d = `M ${bx.toFixed(1)} ${by.toFixed(1)} L ${kx.toFixed(1)} ${ky.toFixed(1)} L ${(kx - 2).toFixed(1)} ${fy.toFixed(1)}`;
      }
      H.attrs(W.legs[k], { d, "stroke-width": Math.max(1.6, thick * (kind === "pro" ? 0.24 : 0.13)) });
      H.fade(W.legs[k], 1);
      W.legs[k].style.stroke = kind === "pro" ? H.mix(H.mix("--accent", "--warn", pinch), "--good", good * pinch) : "";
    });
    for (let k = legs.length; k < W.legs.length; k++) H.fade(W.legs[k], 0);
    H.fade(W.g, opacity);
  }

  // ---- the scene ------------------------------------------------------------------------------------------
  function build() {
    L = matchMedia("(max-width: 620px)").matches ? phone() : wide();
    svg.textContent = "";
    svg.setAttribute("viewBox", `0 0 ${L.W} ${L.H}`);
    E = {};
    const fs = L.fs;
    // where in the codebase: one chip per file, ticked once fixed
    E.chips = L.chips.map((c, i) => {
      const g = el("g", {});
      const box = el("rect", { x: c.x, y: c.y, width: c.w, height: c.h, rx: 6, class: "bx" }, g);
      el("text", { x: c.x + 10, y: c.y + c.h / 2 + 5, class: "t mono", "font-size": L.mode === "wide" ? 14 : 13 }, g, SITES[i].file);
      const tick = el("path", { d: `M ${c.x + c.w - 22} ${c.y + c.h / 2} l 5 5 l 9 -10`, class: "lna", "stroke-width": 2.5, "data-lint": "nohead" }, g);
      return { g, box, tick };
    });
    // the file the worm is in
    const C = L.card;
    E.card = el("g", {});
    el("rect", { x: C.x, y: C.y, width: C.w, height: C.h, rx: 10, class: "bxp" }, E.card);
    E.file = el("text", { x: C.x + 14, y: C.y + 24, class: "t b mono", "font-size": fs }, E.card, "");
    E.what = el("text", L.mode === "wide" ? { x: C.x + C.w - 14, y: C.y + 24, "text-anchor": "end", class: "tq", "font-size": fs } : { x: C.x + 14, y: C.y + 44, class: "tq", "font-size": fs }, E.card, "");
    el("line", { x1: C.x + 1, x2: C.x + C.w - 1, y1: L.ground, y2: L.ground, class: "ground", "data-lint": "nohead" }, E.card);
    // the pinch: a band from the clasping feet down to the line it fixes
    E.beam = el("rect", { class: "beam" }, E.card);
    E.rows = [];
    for (let k = 0; k < 5; k++) {
      const y = L.code0 + k * L.codeDy;
      const band = el("rect", { x: C.x + 8, y: y - L.mono - 5, width: C.w - 16, height: L.mono + 16, rx: 4, class: "rowband" }, E.card);
      const sign = el("text", { x: L.codeX - 12, y, class: "tq mono", "font-size": L.mono }, E.card, "");
      const txt = el("text", { x: L.codeX + 4, y, class: "t mono", "font-size": L.mono, "xml:space": "preserve", style: "white-space:pre" }, E.card, "");
      const strike = el("line", { y1: y - L.mono * 0.32, y2: y - L.mono * 0.32, class: "lnc", "stroke-width": 1.6, "data-lint": "strike" }, E.card);
      E.rows.push({ band, sign, txt, strike, y });
    }
    // the delivery flow below
    E.pipe = el("g", {});
    el("line", { x1: L.runFrom, x2: L.runTo, y1: L.pipeY, y2: L.pipeY, class: "ln", "stroke-width": 2, "data-lint": "nohead" }, E.pipe);
    E.stages = L.pipe.map(p => {
      const w = L.mode === "wide" ? 96 : 64, h = 30;
      const box = el("rect", { x: p.x - w / 2, y: L.pipeY - h - 34, width: w, height: h, rx: 6, class: "bxd" }, E.pipe);
      const t = el("text", { x: p.x, y: L.pipeY - 34 - h / 2 + 5, "text-anchor": "middle", class: "tq b", "font-size": fs }, E.pipe, p.label);
      return { box, t, x: p.x };
    });
    // motion trails for the run
    E.trails = [0, 1, 2, 3].map(() => el("line", { class: "trail", "stroke-linecap": "round", "data-lint": "nohead" }));
    E.worm = buildWorm(svg);
  }

  // ---- render -------------------------------------------------------------------------------------------
  function render(s, t, H) {
    const site = SITES[Math.max(0, Math.min(3, Math.round(s.site)))];
    E.chips.forEach((c, i) => {
      const on = Math.max(0, 1 - Math.abs(s.site - i));
      c.box.style.stroke = H.mix("--line", "--accent", on); c.box.style.strokeWidth = 1.25 + on * 1.5;
      H.fade(c.tick, s["fixed" + i]);
    });
    H.fade(E.card, s.card);
    E.file.textContent = site.file; E.what.textContent = site.what;
    E.file.style.opacity = E.what.style.opacity = s.swap;
    site.lines.forEach(([mark, code], k) => {
      const R = E.rows[k];
      R.sign.textContent = mark === "+" ? (s.repair > 0 ? "+" : "") : mark === "-" ? (s.hl > 0.5 ? "-" : "") : "";
      R.txt.textContent = code;
      let op = s.swap, cls = "t mono", band = "rowband";
      if (mark === "-") { cls = s.hl > 0.5 ? "tc mono" : "t mono"; band = s.hl > 0 ? "rowband bad" : "rowband"; }
      if (mark === "+") { op = s.swap * s.repair; cls = "tg mono"; band = s.repair > 0 ? "rowband fixed" : "rowband"; }
      R.txt.setAttribute("class", cls); R.sign.setAttribute("class", mark === "+" ? "tg mono b" : "tc mono b");
      R.band.setAttribute("class", band);
      R.band.style.opacity = mark === "-" ? s.hl * (1 - 0.35 * s.repair) : mark === "+" ? s.repair : 0;
      R.txt.style.opacity = op; R.sign.style.opacity = op;
      const ind = code.length - code.trimStart().length, cw = L.mono * 0.6;
      const x0 = L.codeX + 4 + ind * cw;
      const w = mark === "-" ? Math.min(code.trim().length * cw, L.card.x + L.card.w - 20 - x0) : 0;
      H.attrs(R.strike, { x1: x0, x2: x0 + w * s.strike });
      H.fade(R.strike, mark === "-" && s.strike > 0 ? s.swap : 0);
    });
    // the pinch beam from the rear feet to the defect row
    const defRow = site.lines.findIndex(l => l[0] === "-");
    const xr = L.worm0 + s.xr * L.len, xf = L.worm0 + s.xf * L.len;
    const by = L.ground + 2, bh = Math.max(0, E.rows[defRow].y - L.mono - 5 - by);
    H.attrs(E.beam, { x: xr - 10, y: by, width: 22, height: bh * s.beam });
    E.beam.style.opacity = L.mode === "wide" ? s.beam * 0.9 * s.card : 0;
    E.beam.setAttribute("class", s.repair > 0.5 ? "beam fixed" : "beam");
    // the stages flash green as the worm passes
    const runX = L.runFrom + (L.runTo - L.runFrom) * s.run;
    E.stages.forEach(st => {
      const passed = s.run > 0 && L.runFrom + L.len + (L.runTo - L.runFrom - L.len) * s.run >= st.x - 10;
      st.box.setAttribute("class", passed ? "bxg" : s.pipe > 0.5 ? "bx" : "bxd");
      st.t.setAttribute("class", passed ? "tg b" : "tq b");
    });
    H.fade(E.pipe, s.pipe);
    // the worm: in the file while it inches; on the delivery line once it runs
    if (s.mode < 0.5) {
      drawWorm(E.worm, xr, xf, L.ground, L.len, L.thick, s.pinch, s.good, H, s.wormO);
    } else {
      const ground = L.pipeY, xf2 = L.runFrom + L.len + (L.runTo - L.runFrom - L.len) * s.run;
      drawWorm(E.worm, xf2 - L.len, xf2, ground, L.len, L.thick, 0, 0, H, s.wormO);
    }
    // trails while it runs fast
    E.trails.forEach((tr, k) => {
      const len = (40 + 30 * k) * s.speed, y = L.pipeY - L.thick * (0.3 + 0.35 * k);
      const x2 = L.runFrom + (L.runTo - L.runFrom - L.len) * s.run - 6 * k;
      H.attrs(tr, { x1: x2 - len, x2, y1: y, y2: y });
      H.fade(tr, s.mode > 0.5 ? s.speed * (1 - k * 0.2) : 0);
    });
  }

  // ---- the timeline ---------------------------------------------------------------------------------------
  const state = { site: 0, card: 0, swap: 1, hl: 0, strike: 0, repair: 0, beam: 0, pinch: 0, good: 0,
    xr: 0, xf: 0, mode: 0, run: 0, speed: 0, pipe: 0, wormO: 0 };
  [0, 1, 2, 3].forEach(i => (state["fixed" + i] = 0));
  build();
  state.xf = 1;                         // flat at the start; positions are in body lengths
  const tl = Viz.timeline({ svg, state, render, hold: 2200 });
  const stride = () => 0.11, len = () => 1;
  let t = 0;
  tl.chapter(0, "An inchworm moves by pinching: its rear legs catch up to its front legs, then its front reaches ahead. This one crawls through a codebase.");
  tl.tween(0, 0.6, { card: 1, pipe: 1 }, "smooth").tween(0.4, 0.6, { wormO: 1 }, "out");
  t = 1.6;
  const WHAT = [
    "First place: a test that fails the same way on every run, because it sleeps and hopes. The pinch lands on the sleep; it becomes a wait on the condition itself.",
    "Second place: a value read from the wrong place. Every caller now reads the one state directory.",
    "Third place: a worktree name built by hand in eight copies. One function now builds it, and every copy calls it.",
    "Fourth place: a failed job submitted again, unchanged. Its key is in the failure ledger, so the resubmission is refused until something changes.",
  ];
  SITES.forEach((s, i) => {
    const t0 = t;
    tl.chapter(t0, WHAT[i]);
    const base = i * stride();
    let a = t0 + 0.2;
    if (i > 0) {
      // finish the last inch: the front reaches ahead, flat again, one stride further on
      const pb = (i - 1) * stride();
      tl.tween(t0, 0.3, { beam: 0 }, "linear");
      tl.tween(t0, 0.9, { xf: [pb + len(), pb + len() + stride()], xr: [pb + len() * 0.55, pb + stride()] }, "inOut");
      tl.tween(t0 + 0.6, 0.3, { pinch: 0, good: 0 }, "linear");
      // then the next file: its text replaces the last, the worm keeps its place
      tl.tween(t0 + 0.9, 0.3, { swap: 0 }, "linear");
      tl.set(t0 + 1.2, { hl: 0, strike: 0, repair: 0 });
      tl.tween(t0 + 1.0, 0.6, { site: i }, "smooth");
      tl.tween(t0 + 1.3, 0.3, { swap: 1 }, "linear");
      a = t0 + 1.7;
    }
    // the rear comes forward and the body arches; the pinch lands over the defect
    tl.tween(a, 1.0, { xr: [base, base + len() * 0.55] }, "inOut");
    tl.tween(a + 0.9, 0.35, { pinch: 1 }, "out").tween(a + 1.0, 0.4, { beam: 1, hl: 1 }, "out");
    tl.tween(a + 1.5, 0.4, { strike: 1 }, "inOut");
    tl.tween(a + 2.0, 0.4, { repair: 1, good: 1 }, "out");
    tl.tween(a + 2.3, 0.2, { ["fixed" + i]: 1 }, "linear");
    t = a + 3.1;
  });
  // the last inch completes as the turn begins
  // the turn
  const tt = t;
  tl.chapter(tt, "Each defect was small, and each one was fixed where it sat. Together they were what kept the work slow and sent it round the same failures.");
  { const pb = 3 * stride(); tl.tween(tt, 0.9, { xf: [pb + len(), pb + len() + stride()], xr: [pb + len() * 0.55, pb + stride()] }, "inOut"); }
  tl.tween(tt, 0.5, { pinch: 0, good: 0, beam: 0 }, "linear");
  tl.tween(tt + 1.1, 0.5, { card: 0.25 }, "linear");
  tl.tween(tt + 1.1, 0.4, { wormO: 0 }, "linear");
  tl.set(tt + 1.5, { mode: 1, run: 0 });
  tl.tween(tt + 1.5, 0.4, { wormO: 1 }, "linear");
  // the run
  const tr = tt + 2.6;
  tl.chapter(tr, "Now it runs: through CI, the tests and the deployment, and on into everyday development and management, without stopping.");
  tl.tween(tr, 0.15, { speed: 1 }, "linear");
  tl.tween(tr, 1.3, { run: 1 }, "in");
  tl.tween(tr + 1.3, 0.4, { speed: 0 }, "out");
  // the calm end
  const te = tr + 2.4;
  tl.chapter(te, "Small fixes first, at the places that slowed everything down; then the whole flow runs at full speed.");
  tl.tween(te, 0.6, { card: 1 }, "smooth");

  matchMedia("(max-width: 620px)").addEventListener("change", () => { build(); tl.seek(tl.t); });
})();
