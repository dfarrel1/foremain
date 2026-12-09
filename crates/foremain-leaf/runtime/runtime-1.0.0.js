
/* foreleaf runtime 1.0.0 (docs/foreleaf.md 2.1, 2.3). Draws the declared
   controls, reports each use as an event to the viewer, and offers "copy
   your answers" when the page is opened from disk. It decides nothing: the
   receiver validates every event. A released runtime never changes. */
(() => {
  'use strict';
  const doc = document;
  const el = (tag, attrs, text) => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) e.setAttribute(k, v);
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const man = JSON.parse((doc.getElementById('leaf-manifest') || {}).textContent || '{}');
  const controls = man.controls || [];
  const values = {};
  const sent = [];
  const framed = window.parent !== window;
  const hex = (n) => {
    const b = new Uint8Array(n);
    crypto.getRandomValues(b);
    return Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
  };
  let viewer = 'v:' + hex(9);
  const uuid = () => {
    const h = hex(16).split('');
    h[12] = '4';
    h[16] = '89ab'[parseInt(h[16], 16) & 3];
    const s = h.join('');
    return s.slice(0, 8) + '-' + s.slice(8, 12) + '-' + s.slice(12, 16) + '-' + s.slice(16, 20) + '-' + s.slice(20);
  };
  const statusFor = {};

  const style = el('style');
  style.textContent = [
    '[data-leaf-control]{margin:1rem 0}',
    '[data-leaf-control][hidden]{display:none}',
    '.leaf-label{font-weight:600;margin-bottom:.5rem}',
    '.leaf-row{display:flex;flex-wrap:wrap;gap:.5rem}',
    '.leaf-btn{font:inherit;min-height:44px;min-width:44px;padding:.5rem 1rem;border:1px solid #888;border-radius:8px;background:#f4f4f4;color:#111}',
    '.leaf-btn[aria-checked=true],.leaf-btn[aria-pressed=true]{background:#1f4fd1;border-color:#1f4fd1;color:#fff}',
    '.leaf-submit{background:#111;color:#fff;border-color:#111}',
    '.leaf-input{font:inherit;width:100%;box-sizing:border-box;min-height:44px;padding:.5rem;border:1px solid #888;border-radius:8px}',
    'textarea.leaf-input{min-height:6rem}',
    '.leaf-rank{list-style:decimal;padding-left:1.5rem}',
    '.leaf-rank li{display:flex;align-items:center;gap:.5rem;margin:.25rem 0}',
    '.leaf-rank li span{flex:1}',
    '.leaf-status{display:block;margin-top:.5rem;min-height:1.2em}',
    '.leaf-copy{margin-top:1rem}',
    '@media (prefers-color-scheme:dark){.leaf-btn{background:#2a2a2a;color:#eee}.leaf-submit{background:#eee;color:#111}.leaf-input{background:#1b1b1b;color:#eee}}',
  ].join('\n');
  doc.head.appendChild(style);

  const slot = (id) => doc.querySelector('[data-leaf-control="' + CSS.escape(id) + '"]');
  const visible = (c) => !c.show_if || Object.entries(c.show_if).every(([k, v]) =>
    Array.isArray(v) ? v.includes(values[k]) : values[k] === v);
  const refresh = () => {
    for (const c of controls) {
      const s = slot(c.id);
      if (s) s.hidden = !visible(c);
    }
  };
  const emit = (c, value) => {
    const ev = { control: c.id, kind: c.kind, value, viewer, id: uuid(), at: new Date().toISOString().replace(/\.\d+Z$/, 'Z') };
    sent.push(ev);
    if (framed) window.parent.postMessage({ leaf: 'event', event: ev }, '*');
    return ev;
  };
  const set = (c, v, quiet) => {
    values[c.id] = v;
    refresh();
    if (!quiet) emit(c, v);
  };
  const label = (c, box) => {
    if (c.label) box.appendChild(el('div', { class: 'leaf-label', id: 'leaf-l-' + c.id }, c.label));
  };
  const pressButtons = (c, box, multi) => {
    const row = el('div', { class: 'leaf-row', role: multi ? 'group' : 'radiogroup' });
    if (c.label) row.setAttribute('aria-labelledby', 'leaf-l-' + c.id);
    const picked = new Set();
    for (const o of c.options || []) {
      const b = el('button', { type: 'button', class: 'leaf-btn', role: multi ? 'checkbox' : 'radio', 'aria-checked': 'false' }, o);
      b.addEventListener('click', () => {
        if (multi) {
          if (picked.has(o)) picked.delete(o); else picked.add(o);
          set(c, (c.options || []).filter((x) => picked.has(x)));
        } else {
          picked.clear();
          picked.add(o);
          set(c, o);
        }
        for (const x of row.children) x.setAttribute('aria-checked', String(picked.has(x.textContent)));
      });
      row.appendChild(b);
    }
    box.appendChild(row);
  };
  const rank = (c, box) => {
    const order = (c.options || []).slice();
    values[c.id] = order.slice();
    const list = el('ol', { class: 'leaf-rank' });
    const draw = () => {
      list.textContent = '';
      order.forEach((o, i) => {
        const li = el('li');
        li.appendChild(el('span', {}, o));
        for (const [txt, d, name] of [['↑', -1, 'up'], ['↓', 1, 'down']]) {
          const b = el('button', { type: 'button', class: 'leaf-btn', 'aria-label': 'Move ' + o + ' ' + name }, txt);
          b.disabled = i + d < 0 || i + d >= order.length;
          b.addEventListener('click', () => {
            [order[i], order[i + d]] = [order[i + d], order[i]];
            draw();
            set(c, order.slice());
          });
          li.appendChild(b);
        }
        list.appendChild(li);
      });
    };
    draw();
    box.appendChild(list);
  };
  const input = (c, box, type) => {
    const attrs = { class: 'leaf-input', 'aria-label': c.label || c.id };
    if (type !== 'textarea') attrs.type = type;
    if (c.max_length) attrs.maxlength = String(c.max_length);
    if (c.min !== undefined) attrs.min = String(c.min);
    if (c.max !== undefined) attrs.max = String(c.max);
    const i = el(type === 'textarea' ? 'textarea' : 'input', attrs);
    const read = () => (type === 'number' || type === 'range') ? (i.value === '' ? undefined : Number(i.value)) : i.value;
    i.addEventListener('input', () => { values[c.id] = read(); });
    i.addEventListener('change', () => { const v = read(); if (v !== undefined) set(c, v); });
    box.appendChild(i);
  };
  const filter = (c, box) => {
    const i = el('input', { type: 'search', class: 'leaf-input', 'aria-label': c.label || 'Filter' });
    i.addEventListener('input', () => {
      const q = i.value.toLowerCase();
      for (const r of doc.querySelectorAll('[data-leaf-row]')) r.hidden = q !== '' && !r.textContent.toLowerCase().includes(q);
    });
    box.appendChild(i);
  };
  const copyBox = () => {
    let box = doc.querySelector('.leaf-copy');
    if (box) return box;
    box = el('div', { class: 'leaf-copy' });
    const b = el('button', { type: 'button', class: 'leaf-btn' }, 'Copy your answers');
    const area = el('textarea', { class: 'leaf-input', readonly: '', 'aria-label': 'Your answers' });
    b.addEventListener('click', async () => {
      const text = sent.map((e) => JSON.stringify(e)).join('\n') + '\n';
      area.value = text;
      try { await navigator.clipboard.writeText(text); b.textContent = 'Copied'; } catch (e) { area.select(); }
    });
    box.appendChild(b);
    box.appendChild(area);
    doc.body.appendChild(box);
    return box;
  };
  const submit = (c, box) => {
    const b = el('button', { type: 'button', class: 'leaf-btn leaf-submit' }, c.label || 'Send');
    const status = el('span', { class: 'leaf-status', role: 'status' });
    b.addEventListener('click', () => {
      const v = {};
      for (const id of c.controls || []) {
        const sub = controls.find((x) => x.id === id);
        if (sub && visible(sub) && values[id] !== undefined && values[id] !== '') v[id] = values[id];
      }
      const ev = emit(c, v);
      if (framed) {
        statusFor[ev.id] = status;
        status.textContent = 'Sending…';
      } else {
        status.textContent = 'Opened from a file: copy your answers and give them to the agent.';
        copyBox();
      }
    });
    box.appendChild(b);
    box.appendChild(status);
  };

  for (const c of controls) {
    const box = slot(c.id);
    if (!box) continue;
    box.textContent = '';
    if (c.kind !== 'submit' && c.kind !== 'button') label(c, box);
    switch (c.kind) {
      case 'choice': pressButtons(c, box, false); break;
      case 'multi': pressButtons(c, box, true); break;
      case 'rank': rank(c, box); break;
      case 'text': input(c, box, 'textarea'); break;
      case 'number': input(c, box, 'number'); break;
      case 'date': input(c, box, 'date'); break;
      case 'range': input(c, box, 'range'); break;
      case 'filter': filter(c, box); break;
      case 'toggle': {
        const b = el('button', { type: 'button', class: 'leaf-btn', role: 'switch', 'aria-checked': 'false' }, c.label || c.id);
        b.addEventListener('click', () => {
          const on = values[c.id] !== true;
          b.setAttribute('aria-checked', String(on));
          set(c, on);
        });
        box.appendChild(b);
        break;
      }
      case 'button': {
        const b = el('button', { type: 'button', class: 'leaf-btn' }, c.label || c.id);
        b.addEventListener('click', () => emit(c, true));
        box.appendChild(b);
        break;
      }
      case 'submit': submit(c, box); break;
      default: break;
    }
  }
  refresh();

  window.addEventListener('message', (m) => {
    if (m.source !== window.parent || !m.data) return;
    const d = m.data;
    if (d.leaf === 'ready' && typeof d.viewer === 'string' && /^v:[A-Za-z0-9_-]{1,64}$/.test(d.viewer)) viewer = d.viewer;
    if (d.leaf === 'result' && statusFor[d.id]) {
      const s = statusFor[d.id];
      if (d.stored) s.textContent = 'Sent.';
      else if (d.retrying) s.textContent = 'Not sent yet: retrying.';
      else {
        s.textContent = 'Not sent' + (d.error ? ': ' + d.error : '') + '. Copy your answers and give them to the agent.';
        copyBox();
      }
    }
  });
})();
