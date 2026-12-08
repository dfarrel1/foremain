// sitenav: marks the section in view (aria-current="location", drawn as the underline) and, when the
// section row scrolls sideways on a phone, keeps that link in sight. The nav works without it.
(function () {
  "use strict";
  var nav = document.querySelector(".sitenav");
  if (!nav) return;
  var row = nav.querySelector(".sitenav__links");
  var links = Array.prototype.slice.call(nav.querySelectorAll('.sitenav__sections a[href^="#"]'));
  var pairs = links.map(function (a) {
    return { a: a, el: document.getElementById(decodeURIComponent(a.hash.slice(1))) };
  }).filter(function (p) { return p.el; });
  if (!pairs.length) return;
  var reduce = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var current = null, queued = false;

  function pick() {
    var top = nav.getBoundingClientRect().bottom;
    var line = top + Math.min(200, (window.innerHeight - top) * 0.3);
    var doc = document.documentElement;
    if (window.innerHeight + window.scrollY >= doc.scrollHeight - 2) return pairs[pairs.length - 1];
    var hit = null;
    for (var i = 0; i < pairs.length; i++) {
      if (pairs[i].el.getBoundingClientRect().top <= line) hit = pairs[i];
    }
    return hit;
  }

  function reveal(a) {
    if (!row || row.scrollWidth <= row.clientWidth + 1) return;
    var r = a.getBoundingClientRect(), box = row.getBoundingClientRect();
    if (r.left >= box.left + 16 && r.right <= box.right - 32) return;
    var left = row.scrollLeft + (r.left - box.left) - 16;
    if (row.scrollTo) row.scrollTo({ left: left, behavior: reduce ? "auto" : "smooth" });
    else row.scrollLeft = left;
  }

  function update() {
    queued = false;
    var p = pick();
    if (p === current) return;
    if (current) current.a.removeAttribute("aria-current");
    current = p;
    if (p) { p.a.setAttribute("aria-current", "location"); reveal(p.a); }
  }

  function queue() { if (!queued) { queued = true; window.requestAnimationFrame(update); } }
  window.addEventListener("scroll", queue, { passive: true });
  window.addEventListener("resize", queue);
  window.addEventListener("hashchange", queue);
  update();
})();
