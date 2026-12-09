// foreleaf viewer (docs/foreleaf.md 2.4, leaf.viewer.v1): frames the page
// with scripts and no same origin, hands it a viewer id ("ready"), takes
// each "event" it posts, delivers it to the inbox and answers "result".
// An event that cannot be delivered is retried for 10 minutes.
(() => {
  'use strict';
  const frame = document.querySelector('iframe');
  const base = location.pathname.replace(/\/+$/, '');
  const key = 'leaf-viewer:' + base;
  const rand = () => {
    const b = new Uint8Array(12);
    crypto.getRandomValues(b);
    return btoa(String.fromCharCode(...b)).replace(/\+/g, '-').replace(/\//g, '_');
  };
  let viewer = null;
  try { viewer = localStorage.getItem(key); } catch (e) { /* storage off: a new id per visit */ }
  if (!viewer) {
    viewer = 'v:' + rand();
    try { localStorage.setItem(key, viewer); } catch (e) { /* kept for this visit only */ }
  }
  const post = (m) => frame.contentWindow && frame.contentWindow.postMessage(m, '*');
  frame.addEventListener('load', () => post({ leaf: 'ready', viewer }));
  const deliver = async (ev, first) => {
    let res = null;
    let body = {};
    try {
      res = await fetch(base + '/events', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(ev),
      });
      body = await res.json().catch(() => ({}));
    } catch (e) { res = null; }
    if (res && res.ok) return post({ leaf: 'result', id: ev.id, stored: true, seq: body.seq });
    if (res && res.status < 500) {
      return post({ leaf: 'result', id: ev.id, stored: false, error: (body.code || res.status) + ' ' + (body.message || '') });
    }
    const retrying = Date.now() - first < 600000;
    post({ leaf: 'result', id: ev.id, stored: false, retrying });
    if (retrying) setTimeout(() => deliver(ev, first), 3000);
  };
  window.addEventListener('message', (m) => {
    if (m.source !== frame.contentWindow || !m.data || m.data.leaf !== 'event') return;
    deliver(m.data.event, Date.now());
  });
})();
