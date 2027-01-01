/* The board: what was asked, who works on it, what was sent back and why, what waits for the person.
   Everything on it comes from the record, one line for each thing that happened. Board.html feeds it the record of
   this folder; the start page feeds it the record of one real run. */
function Board(root, options) {
  var events = [], drawn = {}, shot = options.shot, live = options.live;

  function el(tag, cls, words) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (words !== undefined) e.textContent = words;
    return e;
  }
  function count(n, one, many) { return n + " " + (n === 1 ? one : many); }

  function wishes() {
    var all = [], on = {}, pages = {}, back = 0, said = 0, wentBack = {};
    events.forEach(function (e) {
      if (e.kind === "said") said = e.t;
      if (e.kind === "back") back = e.n;
      if (e.kind === "page") {    /* which wishes stand on this page; going back brings those of an earlier one */
        if (back) {
          var then = pages[back] || {};
          Object.keys(on).forEach(function (k) { if (then[k] !== on[k]) wentBack[on[k]] = true; });
          Object.keys(then).forEach(function (k) { delete wentBack[then[k]]; });
          on = Object.assign({}, then);
          back = 0;
        } else all.forEach(function (w, i) { if (w.rules ? !w.kept : w.piece === e.what && !w.closed) { on[w.rules ? "rules " + i : w.piece] = i; w.kept = true; delete wentBack[i]; } });
        pages[e.n] = Object.assign({}, on);
      }
      if (e.kind === "wish") {
        all.forEach(function (w) { if (w.piece === e.piece) w.closed = true; });
        all.push({ piece: e.piece, words: e.words, two: e.versions === "two", t: e.t, handed: [], good: {}, helper: all.filter(function (x) { return !x.rules; }).length + 1 });
      }
      if (e.kind === "rules") {    /* several changes for one message are one wish */
        var r = all.filter(function (x) { return x.rules && x.said === said; })[0];
        if (!r) all.push(r = { piece: "", words: "", rules: true, said: said, changes: [], t: e.t, handed: [], good: {}, helper: 0 });
        r.changes = r.changes.concat(e.changes || []);
      }
      var w = all.filter(function (x) { return x.piece === e.piece && !x.closed; })[0];
      if (!w) return;
      if (e.kind === "handed") { w.handed.push(e); w.good[e.name] = e.wrong.length ? null : e; }
      if (e.kind === "end") w.says = e.says;
      if (e.kind === "choose" && w.two) w.choose = true;
      if (e.kind === "pick") { w.pick = e.side; w.choose = false; }
    });
    all.forEach(function (w, i) {
      var last = w.handed[w.handed.length - 1];
      w.back = w.handed.filter(function (h) { return h.wrong.length; });
      if (w.rules) w.state = "done";
      else if (w.two) w.state = w.pick ? "done" : w.choose ? "you" : last && last.wrong.length ? "back" : "work";
      else w.state = !last ? "work" : last.wrong.length ? "back" : "done";
      if (w.says !== undefined && (w.state === "work" || w.state === "back")) w.state = "stuck";
      w.later = !!w.closed && w.state === "done" && on[w.piece] !== i;
      if (w.state === "done" && wentBack[i]) w.state = "off";
    });
    return all;
  }

  /* the findings of the check, gathered: colors as swatches, the rest in words */
  function findings(wrong) {
    var box = el("span", "why"), colors = [], rest = [], small = null;
    wrong.forEach(function (w) {
      var c = w.match(/^color (.+) is not/), s = w.match(/^letters of (\d+), and the smallest allowed is (\d+)/);
      if (c) colors.push(c[1]);
      else if (s) { if (!small || +s[1] < +small[1]) small = s; }
      else rest.push(w);
    });
    var parts = [];
    if (colors.length) parts.push(count(colors.length, "color that is", "colors that are") + " not the bakery's");
    if (small) parts.push("letters of size " + small[1] + ", and the smallest allowed is " + small[2]);
    parts = parts.concat(rest);
    box.appendChild(el("span", "", parts.join("; ") + "."));
    if (colors.length) {
      var row = el("span", "swatches");
      colors.forEach(function (c) { var i = el("i"); i.style.background = c; i.title = c; row.appendChild(i); });
      box.appendChild(row);
    }
    return box;
  }

  function figure(name, kind, words, cls) {
    var f = el("figure", cls || "");
    f.appendChild(shot(name, kind, words));
    f.appendChild(el("figcaption", "", words));
    return f;
  }

  function wishRow(w) {
    var li = el("li", "wish " + w.state);
    if (w.rules) {
      li.appendChild(el("p", "rules", "You changed the design rules" + (w.changes.length ? ":" : ".")));
      w.changes.forEach(function (c) {
        var m = c.match(/^(\S+) (#\w+) (#\w+)$/), p = el("p", "change", m ? m[1] : c);
        if (m) [m[2], m[3]].forEach(function (x, i) { var s = el("i"); s.style.background = x; s.title = x; if (i) p.appendChild(el("span", "", "is now")); p.appendChild(s); });
        li.appendChild(p);
      });
      var f = el("p", "state");
      f.appendChild(el("b", "", w.state === "off" ? "Taken back" : "Done"));
      f.appendChild(el("span", "", w.state === "off" ? "You went back to an earlier page." : "The whole page follows."));
      li.appendChild(f);
      return li;
    }
    li.appendChild(el("q", "", w.words));
    var s = el("p", "state");
    s.appendChild(el("b", "", { work: "Helper " + w.helper + " is at work", back: "Sent back", you: "Waits for you", done: "Done", off: "Taken back", stuck: "Still open" }[w.state]));
    if (w.state === "off") s.appendChild(el("span", "", "You went back to an earlier page. This piece is kept."));
    else if (w.later) s.appendChild(el("span", "", "A later wish changed it again."));
    else if (w.state === "done" && w.pick) s.appendChild(el("span", "", "You chose the " + (w.pick === "A" ? "left" : "right") + " one. It is on your page."));
    else if (w.state === "done") s.appendChild(el("span", "", "It is on your page."));
    else if (w.state === "you") s.appendChild(el("span", "", "Two are ready. You choose."));
    else if (w.state === "back") s.appendChild(el("span", "", "Helper " + w.helper + " is mending it."));
    else if (w.state === "stuck") s.appendChild(el("span", "", w.says || "The helper stopped before it was done."));
    li.appendChild(s);
    if (w.state === "work" || w.state === "back") li.appendChild(el("div", "moving"));
    if (w.back.length) {
      var d = el("div", "caught"), first = w.back[0], fixed = w.good[first.name];
      var p = el("p", "");
      p.appendChild(el("b", "", "foremAIn sent this back" + (w.back.length > 1 ? " " + w.back.length + " times" : "") + " before you saw it: "));
      p.appendChild(findings(first.wrong));
      d.appendChild(p);
      li.appendChild(d);
      if (w.two) return li;    /* the two to choose from are shown large, above */
      var pair = el("div", "pair");
      pair.appendChild(figure("seen-" + first.name + "-" + first.n, "small", "Came in, sent back", "no"));
      if (fixed) pair.appendChild(figure("seen-" + fixed.name + "-" + fixed.n, "small", "Mended"));
      d.appendChild(pair);
    }
    return li;
  }

  function choice(w) {
    var s = el("section", "choice");
    s.appendChild(el("h2", "", "Which one?"));
    if (!options.pick) s.appendChild(el("q", "", w.words));
    var pair = el("div", "pair");
    ["A", "B"].forEach(function (side) {
      var words = side === "A" ? "The left one" : "The right one", h = w.good[w.piece + "-" + side];
      if (!h) return;
      var f = figure("seen-" + h.name + "-" + h.n, "piece", words);
      if (options.pick) {
        var b = el("button", "take", words);
        b.type = "button";
        b.onclick = function () { options.pick(side); };
        f.replaceChild(b, f.lastChild);
      }
      pair.appendChild(f);
    });
    s.appendChild(pair);
    if (!options.pick) s.appendChild(el("p", "tell", "Tell Claude: \u201cthe left one\u201d or \u201cthe right one\u201d."));
    return s;
  }

  /* a part is drawn again only when what it shows has changed, so nothing on the board flickers */
  function part(name, key, make) {
    if (drawn[name] && drawn[name].key === key) return;
    var place = root.querySelector("[data-part=" + name + "]");
    if (!place) return;
    place.textContent = "";
    var e = make();
    if (e) place.appendChild(e);
    drawn[name] = { key: key };
  }

  function draw() {
    var all = wishes(), asked = all.length, done = 0, off = 0, working = 0, you = null, stuck = 0, page = 0;
    all.forEach(function (w) {
      if (w.state === "done") done++;
      if (w.state === "off") off++;
      if (w.state === "work" || w.state === "back") working++;
      if (w.state === "stuck") stuck++;
      if (w.state === "you" && !you) you = w;
    });
    events.forEach(function (e) { if (e.kind === "page") page = +e.n; });
    var now = !all.length ? "Ready for your wishes." : working ? count(working, "helper is", "helpers are") + " at work." :
      you ? "Your turn: choose one." : stuck ? count(stuck, "wish is", "wishes are") + " still open." : "Nothing is open.";
    part("now", now + all.length + " " + done + " " + off, function () {
      var p = el("div", "now" + (you && !working ? " you" : ""));
      p.appendChild(el("p", "says", now));
      if (all.length) p.appendChild(el("p", "sum", "Asked " + asked + " \u00b7 Done " + done + (off ? " \u00b7 Taken back " + off : "") + " \u00b7 Open " + (asked - done - off)));
      return p;
    });
    part("choice", you ? you.piece + you.t : "", function () { return you ? choice(you) : null; });
    var list = root.querySelector("[data-part=wishes] ol");
    if (!list || !drawn.rows || drawn.count > all.length) {
      var place = root.querySelector("[data-part=wishes]");
      place.textContent = "";
      list = el("ol", "wishes");
      place.appendChild(list);
      drawn.rows = [];
    }
    drawn.count = all.length;
    place = root.querySelector("[data-part=wishes]");
    place.hidden = !all.length;
    all.forEach(function (w, i) {
      var key = JSON.stringify([w.state, w.says, w.pick, w.handed.length, w.words, w.later, w.changes]);
      if (drawn.rows[i] === key) return;
      var row = wishRow(w);
      if (list.children[i]) list.replaceChild(row, list.children[i]);
      else list.appendChild(row);
      drawn.rows[i] = key;
    });
    part("page", String(page), function () { return page ? figure("index", "page", "Your page now", "whole") : null; });
    if (live) live(all, you);
  }

  draw();
  return {
    set: function (list) { if (list.length !== events.length) { events = list.slice(); draw(); } },
    clear: function () { events = []; drawn = {}; draw(); }
  };
}
