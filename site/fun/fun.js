// The fun page's deck: draws faces recorded from `foremain fun deal` (deck.js, written by
// site/tools/fun/deck.py) and redraws them line for line the way deck.py checked they print.
// Like `foremain fun`, a deck is dealt from a shuffled order and no card repeats until it runs out.
(function () {
  "use strict";
  var deck = window.FUN_DECK;
  if (!deck || !deck.length) return;
  var CLS = { d: "di", t: "f3 bo", a: "f6", s: "f5", f: "di it" };
  // The default deck holds what the page shows by default: every tier but spicy and scorching.
  var QUIET = { classic: 1, "deep-cut": 1, unusual: 1, mild: 1, custom: 1 };
  var LOUD = { spicy: 1, scorching: 1 };
  var flip = document.getElementById("flip");
  var stack = document.querySelector(".deck-stack");
  var tally = document.getElementById("tally");
  var reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var which = "all", order = [], shown = 0, current = -1;

  function esc(s) { return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;"); }
  function cols(s) {
    var n = 0;
    for (var ch of s) {
      var c = ch.codePointAt(0);
      if (c >= 0x300 && c <= 0x36f) continue;
      n += (c >= 0x1100 && c <= 0x115f) || (c >= 0x2e80 && c <= 0xa4cf) || (c >= 0xac00 && c <= 0xd7a3) ||
        (c >= 0xf900 && c <= 0xfaff) || (c >= 0xfe30 && c <= 0xfe4f) || (c >= 0xff00 && c <= 0xff60) ||
        (c >= 0xffe0 && c <= 0xffe6) || (c >= 0x1f300 && c <= 0x1faff) || (c >= 0x20000 && c <= 0x3fffd) ? 2 : 1;
    }
    return n;
  }
  function span(code, s) { return s ? '<span class="' + CLS[code] + '">' + esc(s) + "</span>" : ""; }
  function lines(c) {
    var out = [];
    c.r.forEach(function (r) {
      var code = r[0], rest = r.slice(1), cut = rest.indexOf("\u0002");
      var text = cut < 0 ? rest : rest.slice(0, cut);
      var pad = cut < 0 ? c.w - cols(text) : Number(rest.slice(cut + 1));
      out.push([code, text, pad]);
    });
    return out;
  }
  function faceHtml(c) {
    var edge = span("d", "·" + "┈".repeat(c.w + 2) + "·"), out = [edge];
    lines(c).forEach(function (l) {
      out.push(span("d", "┊ ") + (l[0] === "p" ? esc(l[1]) : span(l[0], l[1])) + " ".repeat(l[2]) + span("d", " ┊"));
    });
    out.push(edge, span("f", "  " + c.c));
    return out.join("\n");
  }
  function faceText(c) {
    var edge = "·" + "┈".repeat(c.w + 2) + "·", out = [edge];
    lines(c).forEach(function (l) { out.push("┊ " + l[1] + " ".repeat(l[2]) + " ┊"); });
    out.push(edge, "  " + c.c);
    return out.join("\n");
  }
  function inDeck(c) {
    if (which === "mind") return c.k === "mind" && QUIET[c.t];
    if (which === "custom") return c.k === "custom";
    if (which === "loud") return !!LOUD[c.t];
    return !!QUIET[c.t];
  }
  function shuffle() {
    order = [];
    for (var i = 0; i < deck.length; i++) if (inDeck(deck[i])) order.push(i);
    for (var j = order.length - 1; j > 0; j--) {
      var k = Math.floor(Math.random() * (j + 1)), t = order[j];
      order[j] = order[k]; order[k] = t;
    }
  }
  function say() {
    var c = deck[current], n = 0;
    for (var i = 0; i < deck.length; i++) if (inDeck(deck[i])) n++;
    var tier = c.k === "custom" ? "agent life" : c.t;
    tally.innerHTML = "Card <b>" + shown + "</b> of <b>" + n.toLocaleString("en") + "</b> · <b>" + order.length.toLocaleString("en") +
      "</b> before a repeat · tier <b>" + tier + "</b>";
  }
  function show(i, how) {
    current = i;
    var put = function () {
      flip.innerHTML = '<pre id="face" class="face">' + faceHtml(deck[i]) + "</pre>";
      stack.dataset.tier = deck[i].t;
      history.replaceState(null, "", "#card-" + i);
      say();
    };
    if (reduce || !how) { put(); return; }
    if (how === "riffle") {
      flip.classList.remove("riffle"); void flip.offsetWidth; flip.classList.add("riffle"); put(); return;
    }
    flip.classList.remove("in"); flip.classList.add("out");
    setTimeout(function () {
      put(); flip.classList.remove("out"); void flip.offsetWidth; flip.classList.add("in");
    }, 160);
  }
  function draw(how) {
    if (!order.length) shuffle();
    shown++;
    show(order.pop(), how || "flip");
  }

  document.getElementById("draw").addEventListener("click", function () { draw(); });
  document.getElementById("shuffle").addEventListener("click", function () { shuffle(); shown = 0; draw("riffle"); });
  document.getElementById("copycard").addEventListener("click", function (e) {
    var b = e.currentTarget, text = faceText(deck[current]) + "\n" + location.href;
    if (navigator.clipboard) navigator.clipboard.writeText(text).then(function () {
      b.textContent = "Copied, with its link"; setTimeout(function () { b.textContent = "Copy this card"; }, 1800);
    });
  });
  var pickers = document.querySelectorAll(".decks [data-deck]");
  pickers.forEach(function (b) {
    b.addEventListener("click", function () {
      // Spicy only toggles: a second click goes back to the default deck.
      which = b.dataset.deck === "loud" && which === "loud" ? "all" : b.dataset.deck;
      pickers.forEach(function (o) {
        var on = o.dataset.deck === which;
        o.classList.toggle("on", on); o.setAttribute("aria-pressed", on ? "true" : "false");
      });
      shuffle(); shown = 0; draw("riffle");
    });
  });
  document.addEventListener("keydown", function (e) {
    if (e.key !== " " || e.target.closest("button, a, input, textarea, select")) return;
    var r = flip.getBoundingClientRect();
    if (r.bottom < 0 || r.top > window.innerHeight) return;
    e.preventDefault(); draw();
  });
  // A wall card goes into the terminal at the top.
  var byFace = {};
  deck.forEach(function (c, i) { byFace[faceText(c)] = i; });
  document.querySelectorAll(".tile").forEach(function (t) {
    t.tabIndex = 0;
    var go = function () {
      var i = byFace[t.querySelector("pre").textContent];
      if (i === undefined) return;
      shown++; show(i, "flip");
      document.querySelector(".deal").scrollIntoView({ behavior: reduce ? "auto" : "smooth" });
    };
    t.addEventListener("click", go);
    t.addEventListener("keydown", function (e) { if (e.key === "Enter") go(); });
  });

  document.getElementById("n-all").textContent = deck.length.toLocaleString("en");
  document.getElementById("n-loud").textContent = deck.filter(function (c) { return LOUD[c.t]; }).length;
  shuffle();
  var m = /^#card-(\d+)$/.exec(location.hash);
  var start = m ? Number(m[1]) : byFace[document.getElementById("face").textContent];
  if (start >= 0 && start < deck.length) {
    shown = 1; current = start;
    var at = order.indexOf(start);
    if (at >= 0) order.splice(at, 1);
    if (m) show(start);
  }
})();
