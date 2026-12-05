// The history page's 3D scene: every component placed in time (left to right) and in its area (the six
// lanes around the time axis), the borrowed practices before 2026 on a log scale, and the 29 November
// moment foremAIn was named. Labels are HTML laid over the canvas, so they always face the reader and keep
// the page's type; where two would collide the one with less work behind it waits for hover. A click on a
// node or its label opens its line in the panel and in the list below. Colours come from the design
// system's tokens. Phones and reduced motion get the grid below instead (history.css).
const D = JSON.parse(document.getElementById('scene-data').textContent);
const stage = document.getElementById('stage');
const canvas = document.getElementById('gl');
const layer = document.getElementById('labels');
const panel = document.getElementById('panel');

// ---------- time axis: before 2026 logarithmic, late November and December drawn wider ----------
const DAY0 = Date.UTC(2026, 0, 1);
const dayOf = s => (Date.UTC(+s.slice(0, 4), +s.slice(5, 7) - 1, s.length > 7 ? +s.slice(8, 10) : 1) - DAY0) / 864e5;
function tx(y) {
  if (y < 2026) { const t = 2026 - y; return -6 - 34 * Math.log(1 + t) / Math.log(23); }
  const d = (y - 2026) * 365;
  // January to October at one pace, November wider, and the week from 29 November, when most of the
  // components appeared, widest of all
  return d <= 304 ? d * 75 / 304 : d <= 333 ? 75 + (d - 304) * 30 / 29 : 105 + (d - 333) * 45 / 7;
}
const yearOf = s => 2026 + dayOf(s) / 365;
const XMIN = tx(2004), XMAX = tx(2026 + 340 / 365);
const MON = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

// ---------- graph ----------
const nodes = D.nodes.map(n => ({ ...n, kind: 'node', x: tx(yearOf(n.born)) }));
const hub = { ...D.hub, kind: 'hub', fam: -1, commits: 0, x: tx(yearOf(D.hub.born)) };
const srcs = D.sources.map(s => ({ ...s, kind: 'src', x: tx(s.year) }));
const byId = Object.fromEntries([...nodes, hub, ...srcs].map(n => [n.id, n]));
const edges = [];
for (const s of srcs) for (const f of s.feeds) edges.push({ a: s, b: byId[f], type: 'borrow' });
for (const e of D.builds) edges.push({ a: byId[e.from], b: byId[e.to], type: 'build' });
for (const n of nodes) if (n.adopted) edges.push({ a: n, b: hub, type: 'adopt' });
const radius = n => n.kind === 'hub' ? 1.9 : n.kind === 'src' ? 0.55 : 0.32 + 0.23 * Math.log2(1 + n.commits);

const LANE = [[27, 4], [18, -6], [9.5, 6], [-9.5, -6], [-19, 6], [-29, -4]];
{
  const lanes = {};
  for (const n of [...nodes].sort((p, q) => p.x - q.x)) {
    const L = lanes[n.fam] || (lanes[n.fam] = []);
    let k = 0; while (L.some(m => Math.abs(m.x - n.x) < 4.2 && m.k === k)) k++;
    n.k = k; L.push(n);
    const sgn = k % 2 ? 1 : -1, step = Math.ceil(k / 2);
    n.p = [n.x, LANE[n.fam][0] + sgn * step * 3.4, LANE[n.fam][1] + sgn * step * 4.5];
  }
  hub.p = [hub.x, 0, 0];
  srcs.forEach((s, i) => { const [y, z] = LANE[byId[s.feeds[0]].fam]; s.p = [s.x, y * 1.45 + ((i % 3) - 1) * 1.8, z * 1.6 + (i % 2 ? 2 : -2)]; });
}

// ---------- colours from the tokens, resolved inside the stage (which is always in the dark scheme) ----------
function token(name) {
  const probe = document.createElement('span'); probe.style.color = `var(${name})`; stage.appendChild(probe);
  const c = getComputedStyle(probe).color; probe.remove(); return c;
}

// ---------- the panel and the list below share one line per component ----------
const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
let api = { select() {} };
function open(id) {
  const n = byId[id]; if (!n) return;
  let body;
  if (n.kind === 'node') {
    const d = document.getElementById('n-' + id);
    d.open = true;
    body = d.querySelector('p').innerHTML;
  } else if (n.kind === 'hub') {
    body = `foremAIn was named on 29 November 2026, when the tools before it were rebuilt as one workspace for any coding agent. ${nodes.filter(m => m.adopted).length} of the components on this map came into it that day or after.`;
  } else {
    const users = n.feeds.map(f => esc(byId[f].name)).join(', ');
    body = `${esc(n.who)}, ${Math.floor(n.year)}. Borrowed by ${users}. <a href="${n.url}">${esc(n.name)}</a>.`;
  }
  panel.innerHTML = `<button type="button" class="x" aria-label="Close">×</button><h3>${esc(n.kind === 'hub' ? '29 November 2026: foremAIn named' : n.name)}</h3><p>${body}</p>` +
    (n.kind === 'node' ? `<p class="to"><a href="#n-${id}">In the list below</a></p>` : '');
  panel.hidden = false;
  panel.querySelector('.x').addEventListener('click', close);
  api.select(n);
}
function close() { panel.hidden = true; api.select(null); }
addEventListener('keydown', e => { if (e.key === 'Escape' && !panel.hidden) close(); });

// ---------- 3D ----------
async function three() {
  const THREE = await import('./vendor/three/three.module.min.js');
  const ACCENT = new THREE.Color(token('--accent')), LINK = new THREE.Color(token('--link')), LINE = new THREE.Color(token('--line'));
  const INK = new THREE.Color(token('--ink')), QUIET = new THREE.Color(token('--quiet'));
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true });
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(36, 1, 0.5, 2000);
  // framed on 2026, where the components are; the borrowed practices reach back to the left, and a phone
  // starts on November and December, where most of them are
  const target = new THREE.Vector3(62, -1, 0);
  const orbit = { r: 150, th: -0.1, ph: 1.18 };
  const placeCam = () => {
    camera.position.set(target.x + orbit.r * Math.sin(orbit.ph) * Math.sin(orbit.th), target.y + orbit.r * Math.cos(orbit.ph), target.z + orbit.r * Math.sin(orbit.ph) * Math.cos(orbit.th));
    camera.lookAt(target);
  };
  function resize() {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    renderer.setSize(w, h, false); camera.aspect = w / h;
    const phone = w < 700, half = phone ? 44 : 92;
    target.x = phone ? 122 : 62;
    orbit.r = half / (Math.tan(18 * Math.PI / 180) * camera.aspect);
    camera.updateProjectionMatrix(); placeCam();
  }
  const tex = draw => { const c = document.createElement('canvas'); c.width = c.height = 128; draw(c.getContext('2d'), 128); const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t; };
  const glowT = tex((g, s) => { const gr = g.createRadialGradient(s / 2, s / 2, 0, s / 2, s / 2, s / 2); gr.addColorStop(0, 'white'); gr.addColorStop(0.2, 'rgb(255 255 255 / .5)'); gr.addColorStop(0.5, 'rgb(255 255 255 / .1)'); gr.addColorStop(1, 'transparent'); g.fillStyle = gr; g.fillRect(0, 0, s, s); });
  const ringT = tex((g, s) => { g.strokeStyle = 'white'; g.lineWidth = s * 0.045; g.beginPath(); g.arc(s / 2, s / 2, s * 0.42, 0, Math.PI * 2); g.stroke(); });

  // stars and the ribbon of time
  { const g = new THREE.BufferGeometry(), N = 1200, p = new Float32Array(N * 3);
    for (let i = 0; i < N; i++) { const v = new THREE.Vector3().randomDirection().multiplyScalar(500 + Math.random() * 500); p.set([v.x + 40, v.y, v.z], i * 3); }
    g.setAttribute('position', new THREE.BufferAttribute(p, 3));
    scene.add(new THREE.Points(g, new THREE.PointsMaterial({ color: QUIET, size: 1.2, sizeAttenuation: false, transparent: true, opacity: 0.45 }))); }
  const uni = { time: { value: 0 } };
  { const L = XMAX - XMIN + 8, g = new THREE.PlaneGeometry(L, 2.6, 600, 1); g.translate(XMIN - 2 + L / 2, 0, 0);
    const m = new THREE.ShaderMaterial({ uniforms: { ...uni, a: { value: ACCENT }, b: { value: LINK } }, transparent: true, depthWrite: false, side: THREE.DoubleSide, blending: THREE.AdditiveBlending,
      vertexShader: 'varying vec2 vP; uniform float time; void main(){ vec3 p = position; float a = p.x*0.02 + 1.2; float yy = p.y; p.y = yy*cos(a) + sin(p.x*0.06+time*0.2)*0.6; p.z = yy*sin(a); vP = vec2(position.x, yy); gl_Position = projectionMatrix*modelViewMatrix*vec4(p,1.0); }',
      fragmentShader: 'varying vec2 vP; uniform float time; uniform vec3 a; uniform vec3 b; void main(){ float edge = 1.0 - smoothstep(0.6, 1.3, abs(vP.y)); float s = fract((vP.x - time*2.2)/7.0); float stripe = smoothstep(0.0,0.05,s)*(1.0-smoothstep(0.05,0.6,s)); float logseg = step(vP.x, -6.0); gl_FragColor = vec4(mix(a, b, logseg*0.6), edge*(0.16 + 0.42*stripe)*(1.0 - 0.45*logseg)); }' });
    scene.add(new THREE.Mesh(g, m)); }

  // the 29 November plane: the moment foremAIn was named
  { const g = new THREE.PlaneGeometry(76, 72); const m = new THREE.MeshBasicMaterial({ color: ACCENT, transparent: true, opacity: 0.07, side: THREE.DoubleSide, depthWrite: false });
    const plane = new THREE.Mesh(g, m); plane.rotation.y = Math.PI / 2; plane.position.set(hub.x, 0, 0); scene.add(plane);
    const ring = new THREE.Mesh(new THREE.TorusGeometry(34, 0.09, 6, 160), new THREE.MeshBasicMaterial({ color: ACCENT, transparent: true, opacity: 0.55 }));
    ring.rotation.y = Math.PI / 2; ring.position.set(hub.x, 0, 0); scene.add(ring); }

  // nodes
  const pick = [], items = [];
  for (const n of [...srcs, ...nodes, hub]) {
    const g = new THREE.Group(); g.position.set(...n.p);
    const r = radius(n), col = n.kind === 'src' ? LINK : n.kind === 'hub' ? INK : ACCENT;
    const core = new THREE.Mesh(n.kind === 'src' ? new THREE.OctahedronGeometry(r) : new THREE.SphereGeometry(r, 28, 18), new THREE.MeshBasicMaterial({ color: col, transparent: true }));
    const glow = new THREE.Sprite(new THREE.SpriteMaterial({ map: glowT, color: n.kind === 'src' ? LINK : ACCENT, blending: THREE.AdditiveBlending, transparent: true, depthWrite: false, opacity: 0.85 }));
    glow.scale.setScalar(r * (n.kind === 'hub' ? 9 : 7)); g.add(glow, core);
    const mats = [core.material, glow.material];
    if (n.borrowed || n.kind === 'hub') { const ring = new THREE.Sprite(new THREE.SpriteMaterial({ map: ringT, color: n.kind === 'hub' ? ACCENT : LINK, transparent: true, depthWrite: false })); ring.scale.setScalar(r * 3.1); g.add(ring); mats.push(ring.material); }
    const hit = new THREE.Mesh(new THREE.SphereGeometry(Math.max(r * 1.3, 1.4), 8, 6), new THREE.MeshBasicMaterial({ visible: false }));
    hit.userData.n = n; g.add(hit); pick.push(hit);
    scene.add(g); items.push({ n, mats });
  }

  // edges, with a pulse running forward in time
  const eVert = 'varying float vU; void main(){ vU = uv.x; gl_Position = projectionMatrix*modelViewMatrix*vec4(position,1.0); }';
  const eFrag = 'varying float vU; uniform vec3 color; uniform float time; uniform float alpha; uniform float dim; uniform float phase; void main(){ float p = fract(vU*1.6 - time*0.16 + phase); float pulse = smoothstep(0.0,0.04,p)*(1.0-smoothstep(0.04,0.42,p)); gl_FragColor = vec4(color*(0.55+1.5*pulse), alpha*(0.28+0.72*pulse)*dim); }';
  const v3 = p => new THREE.Vector3(...p);
  for (const e of edges) {
    const A = v3(e.a.p), B = v3(e.b.p), mid = A.clone().add(B).multiplyScalar(0.5), out = new THREE.Vector3(0, mid.y, mid.z), len = A.distanceTo(B);
    const ctrl = e.type === 'adopt' ? mid.clone().add(out.multiplyScalar(-0.35)) : e.type === 'borrow' ? mid.clone().add(out.normalize().multiplyScalar(Math.min(12, len * 0.12)))
      : mid.clone().add((out.lengthSq() > 0.01 ? out.normalize() : new THREE.Vector3(0, 1, 0)).multiplyScalar(Math.min(6, len * 0.2)));
    const geo = new THREE.TubeGeometry(new THREE.QuadraticBezierCurve3(A, ctrl, B), 64, e.type === 'build' ? 0.06 : 0.08, 5, false);
    e.mat = new THREE.ShaderMaterial({ vertexShader: eVert, fragmentShader: eFrag, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
      uniforms: { color: { value: e.type === 'borrow' ? LINK : e.type === 'adopt' ? ACCENT : LINE }, time: uni.time, alpha: { value: e.type === 'build' ? 0.55 : 0.8 }, dim: { value: 1 }, phase: { value: Math.random() } } });
    scene.add(new THREE.Mesh(geo, e.mat));
  }

  // labels: HTML over the canvas, placed by projection each frame
  const labels = [];
  const addLabel = (n, text, cls, prio) => {
    const el = document.createElement(n ? 'button' : 'span');
    el.className = 'lbl ' + cls; el.textContent = text;
    if (n) { el.type = 'button'; el.addEventListener('click', () => open(n.id)); el.addEventListener('pointerenter', () => { hover = n; }); el.addEventListener('pointerleave', () => { if (hover === n) hover = null; }); }
    layer.appendChild(el);
    const L = { el, n, p: new THREE.Vector3(...(n ? n.p : [0, 0, 0])), prio, w: 0, h: 0 };
    labels.push(L); return L;
  };
  addLabel(hub, '29 Nov 2026 · foremAIn named', 'hub', 1e9);
  for (const n of nodes) addLabel(n, n.name, n.adopted ? 'carried' : '', 1000 + n.commits);
  for (const s of srcs) addLabel(s, `${s.name} · ${Math.floor(s.year)}`, 'src', 10);
  D.families.forEach((f, i) => { const x0 = Math.min(...nodes.filter(n => n.fam === i).map(n => n.x)); const L = addLabel(null, f, 'lane', 5e8); L.p.set(x0 - 2, LANE[i][0], LANE[i][1]); });
  for (const [y, l] of [[2004, '2004'], [2015, '2015'], [2025, '2025'], ...[0, 2, 4, 6, 8, 10].map(m => [2026 + [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304][m] / 365, MON[m] + ' 2026']), [2026 + 334 / 365, '1 Dec'], [2026 + 337 / 365, '4 Dec']]) {
    const L = addLabel(null, l, 'tick', 4e8); L.p.set(tx(y), -3.2, 0);
  }
  for (const L of labels) { L.w = L.el.offsetWidth; L.h = L.el.offsetHeight; }
  const order = [...labels].sort((a, b) => b.prio - a.prio);
  let hover = null, selected = null;
  const v = new THREE.Vector3();
  // Each label tries its spots in turn: a component's to the right of its node, then the left, above and
  // below; the first spot clear of the labels already placed wins. Placed in order of the work behind them.
  function placeLabels() {
    const W = canvas.clientWidth, H = canvas.clientHeight, taken = [];
    const clear = bx => !taken.some(t => bx[0] < t[2] && bx[2] > t[0] && bx[1] < t[3] && bx[3] > t[1]);
    const fits = bx => bx[0] > 0 && bx[2] < W && bx[1] > 0 && bx[3] < H;
    for (const L of order) {
      v.copy(L.p).project(camera);
      const x = (v.x + 1) / 2 * W, y = (1 - v.y) / 2 * H, w = L.w, h = L.h;
      let spots;
      if (L.el.classList.contains('lane')) spots = [[x - w - 6, y - h / 2]];
      else if (L.n && L.n.kind === 'hub') spots = [[Math.min(Math.max(x - w / 2, 4), W - w - 4), y - h - 14]];
      else if (L.n) spots = [[x + 8, y - h / 2], [x - w - 8, y - h / 2], [x - w / 2, y - h - 8], [x - w / 2, y + 8]];
      else spots = [[x - w / 2, y - h / 2]];
      const forced = L.n && (L.n === hover || L.n === selected);
      let at = null;
      if (v.z < 1) for (const [sx, sy] of spots) { const bx = [sx - 2, sy - 1, sx + w + 2, sy + h + 1]; if (fits(bx) && (clear(bx) || forced)) { at = [sx, sy, bx]; break; } }
      if (at) { taken.push(at[2]); L.el.style.transform = `translate(${Math.round(at[0])}px, ${Math.round(at[1])}px)`; }
      L.el.classList.toggle('off', !at);
      L.el.classList.toggle('on', !!forced);
    }
  }

  // interaction: drag to turn, wheel to zoom, click a node
  const ray = new THREE.Raycaster(), mouse = new THREE.Vector2();
  let drag = null, moved = 0;
  canvas.addEventListener('pointerdown', ev => { drag = { x: ev.clientX, y: ev.clientY, th: orbit.th, ph: orbit.ph }; moved = 0; try { canvas.setPointerCapture(ev.pointerId); } catch { /* capture is optional */ } });
  canvas.addEventListener('pointermove', ev => {
    if (drag) { const dx = ev.clientX - drag.x, dy = ev.clientY - drag.y; moved = Math.max(moved, Math.abs(dx) + Math.abs(dy)); orbit.th = drag.th - dx * 0.006; orbit.ph = Math.min(2.9, Math.max(0.25, drag.ph - dy * 0.006)); placeCam(); }
    const r = canvas.getBoundingClientRect(); mouse.set((ev.clientX - r.left) / r.width * 2 - 1, -(ev.clientY - r.top) / r.height * 2 + 1);
    ray.setFromCamera(mouse, camera);
    const hit = ray.intersectObjects(pick, false)[0]; hover = hit ? hit.object.userData.n : null;
    canvas.style.cursor = drag ? 'grabbing' : hover ? 'pointer' : 'grab';
  });
  canvas.addEventListener('pointerup', () => { if (drag && moved < 5) { if (hover) open(hover.id); else if (!panel.hidden) close(); } drag = null; });
  canvas.addEventListener('wheel', ev => { if (!ev.ctrlKey && !ev.metaKey) return; ev.preventDefault(); orbit.r = Math.min(320, Math.max(40, orbit.r * (1 + ev.deltaY * 0.001))); placeCam(); }, { passive: false });
  document.getElementById('zin').addEventListener('click', () => { orbit.r = Math.max(40, orbit.r * 0.8); placeCam(); });
  document.getElementById('zout').addEventListener('click', () => { orbit.r = Math.min(320, orbit.r * 1.25); placeCam(); });
  api.select = n => {
    selected = n;
    const near = new Set();
    for (const e of edges) { const on = !n || e.a === n || e.b === n; e.mat.uniforms.dim.value = on ? (n ? 1.8 : 1) : 0.12; if (n && on) { near.add(e.a); near.add(e.b); } }
    for (const it of items) { const on = !n || it.n === n || near.has(it.n); it.mats.forEach(m => { m.opacity = on ? 1 : 0.15; }); }
  };

  addEventListener('resize', resize); resize();
  const clock = new THREE.Clock();
  (function frame() {
    uni.time.value = clock.getElapsedTime();
    renderer.render(scene, camera); placeLabels();
    requestAnimationFrame(frame);
  })();
  stage.classList.add('live');
}

const hasGL = () => { try { const c = document.createElement('canvas'); return !!(c.getContext('webgl2') || c.getContext('webgl')); } catch { return false; } };
if (!matchMedia('(prefers-reduced-motion: reduce)').matches && hasGL()) three().catch(() => stage.classList.add('off'));
else stage.classList.add('off');
if (location.hash.startsWith('#n-')) { const d = document.getElementById(location.hash.slice(1)); if (d) d.open = true; }
addEventListener('hashchange', () => { const d = document.getElementById(location.hash.slice(1)); if (d && d.tagName === 'DETAILS') d.open = true; });
