//! Every page of the nav is loaded in headless Chrome at 1440 and 390 px, light
//! and dark, and must not scroll sideways, put an element past the right edge,
//! lay out a step flow (`ol.flow`) on more than one row (or one column), or
//! with more than six steps, or let any element's content overflow its own
//! box without scrolling inside it (text running out of a card into the next,
//! a capture cut off at its edge). The landing page and the audit page get the full check: in
//! the light and the dark scheme, at 1440, 1280 and 390 px wide, each must
//! - never scroll sideways, and keep every element's right edge inside the
//!   page (an element cut off by a clipping ancestor counts; one inside a box
//!   that scrolls on its own, or hidden from screen readers as decoration,
//!   does not);
//! - show every command box (`data-box="command"`) whole, and every output
//!   box (`data-box="output"`) whole at 1440 px (narrower, it may scroll
//!   inside its own box);
//! - mark every `<pre>` as one or the other (decoration under
//!   `aria-hidden="true"` is exempt, unless it carries `data-contrast`: a
//!   capture hidden from screen readers behind its own label is still checked);
//! - give every piece of visible text a contrast of 4.5:1 with what is behind
//!   it (3:1 for large text);
//! - actually be in the scheme asked for (the body's background is light in
//!   the light run and dark in the dark run).
//!
//! `site/` is served on 127.0.0.1 from a thread here; the page is loaded in
//! an iframe of each width inside a small harness page, and Chrome's
//! `--dump-dom` returns the harness's findings.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;

const HARNESS: &str = r#"<!doctype html><meta charset="utf-8"><title>check</title>
<body style="margin:0"><pre id="result">pending</pre><script>
const widths = [1440, 1280, 390], pages = ['/index.html', '/audit/index.html'], edge = __EDGE__, out = [];
const jobs = pages.flatMap(p => widths.map(w => [p, w, 'full'])).concat(edge.flatMap(p => [1440, 390].map(w => [p, w, 'edge'])));
function rgba(c) {
  const m = /rgba?\(([^)]*)\)/.exec(c || '');
  if (!m) return null;
  const p = m[1].split(/[\s,\/]+/).filter(Boolean).map(Number);
  return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
}
function lin(v) { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }
function lum(c) { return 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]); }
function over(top, base) { const a = top[3]; return [0, 1, 2].map(i => top[i] * a + base[i] * (1 - a)).concat([1]); }
function backdrop(el, win) {
  const layers = [];
  for (let e = el; e; e = e.parentElement) {
    const c = rgba(win.getComputedStyle(e).backgroundColor);
    if (c && c[3] > 0) { layers.push(c); if (c[3] >= 1) break; }
  }
  let base = rgba(win.getComputedStyle(win.document.documentElement).backgroundColor);
  if (!base || base[3] < 1) base = win.matchMedia('(prefers-color-scheme: dark)').matches ? [18, 18, 18, 1] : [255, 255, 255, 1];
  for (let i = layers.length - 1; i >= 0; i--) base = over(layers[i], base);
  return base;
}
function measure(doc, w, mode) {
  const win = doc.defaultView, bad = [];
  const label = el => el.textContent.trim().replace(/\s+/g, ' ').slice(0, 70);
  const root = doc.documentElement;
  if (root.scrollWidth > root.clientWidth + 1)
    bad.push('the page scrolls sideways at ' + w + ' px (' + root.scrollWidth + ' > ' + root.clientWidth + ')');
  const edge = root.clientWidth;
  for (const el of doc.body.querySelectorAll('*')) {
    if (el.closest('[aria-hidden="true"]') || el.closest('script,style,noscript')) continue;
    const r = el.getBoundingClientRect();
    if (!r.width || r.right <= edge + 1 || win.getComputedStyle(el).visibility === 'hidden') continue;
    let scrolls = false;
    for (let a = el.parentElement; a && a !== doc.body; a = a.parentElement) {
      const o = win.getComputedStyle(a).overflowX;
      if (o === 'auto' || o === 'scroll') { scrolls = true; break; }
    }
    if (!scrolls) { bad.push('past the right edge (' + Math.round(r.right) + ' > ' + edge + '): <' + el.tagName.toLowerCase() + (el.className ? ' class="' + el.className + '"' : '') + '> "' + label(el) + '"'); break; }
  }
  for (const fl of doc.querySelectorAll('ol.flow')) {
    const items = [...fl.children].filter(li => li.getClientRects().length);
    if (items.length > 6) bad.push('a flow of ' + items.length + ' steps (at most six): "' + label(fl) + '"');
    const tops = new Set(items.map(li => Math.round(li.getBoundingClientRect().top)));
    const lefts = new Set(items.map(li => Math.round(li.getBoundingClientRect().left)));
    if (tops.size > 1 && lefts.size > 1) bad.push('a flow wraps onto ' + tops.size + ' rows at ' + w + ' px: "' + label(fl) + '"');
  }
  // Content that overflows its own box: a block whose content is wider than
  // its box and does not scroll on its own (text running out of a card, a
  // capture cut at its edge). Decoration hidden from screen readers and SVG
  // internals are exempt; so is text cut on purpose with an ellipsis.
  for (const el of doc.body.querySelectorAll('*')) {
    if (el.closest('[aria-hidden="true"]') || el.closest('script,style,noscript,svg')) continue;
    const cs = win.getComputedStyle(el);
    if (cs.display === 'inline' || cs.display === 'none' || cs.visibility === 'hidden' || el.clientWidth < 3) continue;
    // a visually hidden element (a stacked table's head, clipped to 1 px) is read by screen readers, not seen
    let hidden = false;
    for (let a = el; a && a !== doc.body; a = a.parentElement) {
      const r = a.getBoundingClientRect();
      if (r.width < 3 || r.height < 3) { hidden = true; break; }
    }
    if (hidden) continue;
    if (cs.overflowX === 'auto' || cs.overflowX === 'scroll' || cs.textOverflow === 'ellipsis') continue;
    if (el.scrollWidth <= el.clientWidth + 1) continue;
    let inner = null;
    for (const d of el.querySelectorAll('*')) {
      if (d.closest('[aria-hidden="true"]')) continue;
      let scrolls = false;
      for (let a = d.parentElement; a && a !== el; a = a.parentElement) {
        const o = win.getComputedStyle(a).overflowX;
        if (o === 'auto' || o === 'scroll') { scrolls = true; break; }
      }
      if (scrolls) continue;
      if (d.getBoundingClientRect().right > el.getBoundingClientRect().right - parseFloat(cs.paddingRight) + 1 && d.textContent.trim()) inner = d;
    }
    if (!inner && el.textContent.trim() && el.children.length === 0) inner = el;
    if (inner) { bad.push('content overflows its box at ' + w + ' px: <' + el.tagName.toLowerCase() + (el.className ? ' class="' + el.className + '"' : '') + '> holds "' + label(inner) + '"'); }
  }
  if (mode === 'edge') return { bad, paper: -1, checked: -1 };
  const seen = new Set();
  for (const el of doc.querySelectorAll('pre, [data-box]')) {
    if (el.closest('[aria-hidden="true"]:not([data-contrast])')) continue;
    const box = el.closest('[data-box]');
    if (!box) { bad.push('a <pre> with no data-box mark: "' + label(el) + '"'); continue; }
    if (seen.has(box)) continue;
    seen.add(box);
    const kind = box.dataset.box;
    if (kind !== 'command' && kind !== 'output') { bad.push('data-box="' + kind + '" is not command or output'); continue; }
    if (kind === 'output' && w < 1440) continue;
    for (const e of [box, ...box.querySelectorAll('pre')]) {
      if (e.offsetParent === null) continue;
      if (e.scrollWidth > e.clientWidth + 1) {
        bad.push(kind + ' box cut off (' + e.scrollWidth + ' > ' + e.clientWidth + '): "' + label(box) + '"');
        break;
      }
    }
  }
  let checked = 0;
  for (const el of doc.body.querySelectorAll('*')) {
    if (el.closest('[aria-hidden="true"]:not([data-contrast])') || el.closest('script,style,noscript')) continue;
    const own = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
    if (!own) continue;
    const cs = win.getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none' || !el.getClientRects().length) continue;
    const fg = rgba(cs.color);
    if (!fg) { bad.push('unreadable colour ' + cs.color + ': "' + label(el) + '"'); continue; }
    const bg = backdrop(el, win);
    let op = 1;
    for (let e = el; e; e = e.parentElement) op *= Number(win.getComputedStyle(e).opacity);
    const text = over([fg[0], fg[1], fg[2], fg[3] * op], bg);
    const l1 = lum(text), l2 = lum(bg);
    const ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    const size = parseFloat(cs.fontSize), weight = Number(cs.fontWeight) || 400;
    const need = size >= 24 || (size >= 18.66 && weight >= 700) ? 3 : 4.5;
    checked++;
    if (ratio < need) bad.push('contrast ' + ratio.toFixed(2) + ' < ' + need + ' (' + cs.color + ' on rgb(' + bg.slice(0, 3).map(Math.round).join(', ') + ')): "' + label(el) + '"');
  }
  const paper = lum(backdrop(doc.body, win));
  return { bad, paper, checked };
}
function run(i) {
  if (i >= jobs.length) {
    const lines = [];
    for (const r of out) {
      lines.push(['R', r.width, r.paper, r.checked].join('\t'));
      for (const b of r.bad) lines.push(['B', r.width, (r.page + ': ' + b).replace(/[\t\n]/g, ' ')].join('\t'));
    }
    document.getElementById('result').textContent = lines.join('\n');
    return;
  }
  const [page, w, mode] = jobs[i], f = document.createElement('iframe');
  f.style.cssText = 'border:0;display:block;width:' + w + 'px;height:1000px';
  f.onload = () => setTimeout(() => {
    try { const r = measure(f.contentDocument, w, mode); r.width = w; r.page = page; out.push(r); }
    catch (e) { out.push({ width: w, page, bad: ['could not read the page: ' + e], paper: -1, checked: 0 }); }
    f.remove(); run(i + 1);
  }, mode === 'edge' ? 600 : 1500);
  f.src = page;
  document.body.appendChild(f);
}
run(0);
</script>"#;

fn find_chrome() -> Option<PathBuf> {
    if let Ok(c) = std::env::var("CHROME")
        && !c.is_empty()
    {
        return Some(PathBuf::from(c));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome",
    ] {
        for dir in std::env::split_paths(&path) {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let mac = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    mac.exists().then(|| mac.to_path_buf())
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        Some("webp") => "image/webp",
        Some("jpg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

fn serve(mut s: TcpStream, site: &Path) {
    let mut first = String::new();
    let mut r = BufReader::new(match s.try_clone() {
        Ok(c) => c,
        Err(_) => return,
    });
    if r.read_line(&mut first).is_err() {
        return;
    }
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).map_or(true, |n| n == 0) || l == "\r\n" || l == "\n" {
            break;
        }
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    let (status, body, ctype) = if path == "/__check__.html" {
        ("200 OK", harness().into_bytes(), "text/html; charset=utf-8")
    } else {
        let rel = path.trim_start_matches('/');
        let rel = if rel.is_empty() { "index.html" } else { rel };
        if rel.split('/').any(|c| c == "..") {
            ("403 Forbidden", Vec::new(), "text/plain")
        } else if rel.ends_with(".mp4") || rel.ends_with(".webm") {
            // a video keeps a request open, which holds Chrome's virtual clock; the checks need no video
            ("404 Not Found", Vec::new(), "text/plain")
        } else {
            match std::fs::read(site.join(rel)) {
                Ok(b) => ("200 OK", b, content_type(rel)),
                Err(_) => ("404 Not Found", Vec::new(), "text/plain"),
            }
        }
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(&body);
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// The harness's lines: `R <width> <paper luminance> <checked>` per width,
/// `B <width> <finding>` per finding.
fn parse(scheme: &str, text: &str) -> (Vec<String>, Vec<(u32, f64, u32)>) {
    let mut bad = Vec::new();
    let mut runs = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.splitn(4, '\t').collect();
        match f.as_slice() {
            ["R", w, paper, checked] => runs.push((
                w.parse().unwrap_or(0),
                paper.parse().unwrap_or(-1.0),
                checked
                    .parse::<i64>()
                    .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX)),
            )),
            ["B", w, rest @ ..] => bad.push(format!("{scheme} @{w}: {}", rest.join("\t"))),
            _ => {}
        }
    }
    (bad, runs)
}

/// Every other page of the nav, checked for sideways scroll and the right
/// edge only, at 1440 and 390 px.
fn edge_pages() -> Vec<String> {
    crate::nav::PAGES
        .iter()
        .filter(|p| !p.path.contains('#') && p.path != "index.html" && p.path != "audit/index.html")
        .map(|p| format!("/{}", p.path))
        .collect()
}

fn harness() -> String {
    let list: Vec<String> = edge_pages().iter().map(|p| format!("'{p}'")).collect();
    HARNESS.replace("__EDGE__", &format!("[{}]", list.join(", ")))
}

pub fn check(site: &Path) -> Result<(), String> {
    let Some(chrome) = find_chrome() else {
        if std::env::var_os("CI").is_some() {
            return Err("no Chrome found (set CHROME)".into());
        }
        println!("browser: skipped, no Chrome found (set CHROME to run it)");
        return Ok(());
    };
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let dir = site.to_path_buf();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let d = dir.clone();
            std::thread::spawn(move || serve(s, &d));
        }
    });
    let mut failures = Vec::new();
    for (scheme, flag) in [
        ("light", "preferredColorScheme=1"),
        ("dark", "preferredColorScheme=0"),
    ] {
        let prof = std::env::temp_dir().join(format!(
            "foremain-site-chrome-{}-{scheme}",
            std::process::id()
        ));
        let mut cmd = Command::new(&chrome);
        cmd.args([
            "--headless",
            "--disable-gpu",
            "--no-sandbox",
            "--no-first-run",
            "--hide-scrollbars",
            "--force-prefers-reduced-motion",
            &format!("--blink-settings={flag}"),
            &format!("--user-data-dir={}", prof.display()),
            "--window-size=1500,1100",
            "--virtual-time-budget=90000",
            "--dump-dom",
            &format!("http://127.0.0.1:{port}/__check__.html"),
        ]);
        if scheme == "dark" {
            cmd.arg("--force-dark-mode");
        }
        let o = cmd
            .output()
            .map_err(|e| format!("{}: {e}", chrome.display()))?;
        let _ = std::fs::remove_dir_all(&prof);
        let dom = String::from_utf8_lossy(&o.stdout);
        let Some(raw) = dom
            .split("<pre id=\"result\">")
            .nth(1)
            .and_then(|r| r.split("</pre>").next())
        else {
            failures.push(format!("{scheme}: Chrome returned no result"));
            continue;
        };
        let raw = unescape(raw);
        let (bad, runs) = parse(scheme, &raw);
        let edge_runs = runs.iter().filter(|r| r.2 == u32::MAX).count();
        if runs.len() - edge_runs != 6 || edge_runs != 2 * edge_pages().len() {
            failures.push(format!(
                "{scheme}: expected two pages at three widths and {} more at two, got {}: {raw}",
                edge_pages().len(),
                runs.len()
            ));
        }
        for (w, paper, checked) in runs.iter().filter(|r| r.2 != u32::MAX) {
            let in_scheme = if scheme == "light" {
                *paper > 0.6
            } else {
                (0.0..0.2).contains(paper)
            };
            if !in_scheme {
                failures.push(format!(
                    "{scheme} @{w}: the page is not in the {scheme} scheme (background luminance {paper:.2})"
                ));
            }
            if *checked < 50 {
                failures.push(format!(
                    "{scheme} @{w}: only {checked} text elements checked"
                ));
            }
            println!(
                "browser: {scheme} @{w}: {checked} text elements checked, background luminance {paper:.2}"
            );
        }
        failures.extend(bad);
    }
    if failures.is_empty() {
        println!(
            "browser: every page, light and dark, at 1440 and 390 px: no sideways scroll, nothing past the right edge, every flow on one row or one column, no content past its own box; home and audit also at 1280 px: every box fits, every text passes contrast"
        );
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
