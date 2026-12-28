//! The shared nav: one list of the site's pages in four groups, written into
//! every page as a header (between `<!-- nav:start -->` and `<!-- nav:end -->`)
//! and a footer (between `<!-- foot:start -->` and `<!-- foot:end -->`).
//!
//! The header is the wordmark, the page's sections, and one menu per
//! group whose entries carry a one-line hook; on a phone one button opens the
//! same groups full screen. The footer has the next page in the same group and
//! a sitemap of every page. `nav --write` writes both blocks into each page;
//! `check` fails when an HTML page under `site/` is not in [`PAGES`], an entry
//! names a page that does not exist, a page's blocks differ from what
//! `nav --write` writes, or a link in them does not resolve.

use std::fs;
use std::path::{Path, PathBuf};

/// The groups, in header order: (key, title).
pub const GROUPS: &[(&str, &str)] = &[
    ("tool", "The tool"),
    ("doctrine", "The doctrine"),
    ("modules", "Take-out modules"),
    ("story", "The story"),
];

/// One entry: its link under `site/` (a page, or a page and an anchor), its
/// label, its group, the entry it sits under, and its one-line hook.
pub struct Page {
    pub path: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub parent: Option<&'static str>,
    pub hook: &'static str,
    /// Whether the home page's showcase has a tile for it.
    pub tile: bool,
}

const fn p(
    group: &'static str,
    path: &'static str,
    label: &'static str,
    hook: &'static str,
) -> Page {
    Page {
        path,
        label,
        group,
        parent: None,
        hook,
        tile: true,
    }
}

const fn sub(
    parent: &'static str,
    path: &'static str,
    label: &'static str,
    hook: &'static str,
) -> Page {
    Page {
        path,
        label,
        group: "",
        parent: Some(parent),
        hook,
        tile: false,
    }
}

/// A page under another that still gets its own tile on the home page.
const fn sub_tile(
    parent: &'static str,
    path: &'static str,
    label: &'static str,
    hook: &'static str,
) -> Page {
    Page {
        tile: true,
        ..sub(parent, path, label, hook)
    }
}

/// Every entry of the site, in order within its group. A new page is added
/// here, then `nav --write` puts it in every page's header and footer.
pub const PAGES: &[Page] = &[
    p(
        "",
        "index.html",
        "Home",
        "Guards, tracks and an agent bus for coding agents",
    ),
    p(
        "tool",
        "audit/index.html",
        "Audit",
        "Where a week of agent time went, from your own records",
    ),
    p(
        "tool",
        "index.html#top",
        "Top and sessions",
        "Every session on every computer in one terminal view",
    ),
    p(
        "tool",
        "bus/index.html",
        "Bus",
        "Agents on every computer post, read and answer each other",
    ),
    p(
        "tool",
        "observability/index.html",
        "Observability",
        "Where the tokens and hours go, on a store you run",
    ),
    p(
        "tool",
        "setup/index.html",
        "Set up",
        "Machines, accounts, tokens and secrets, with the least access",
    ),
    p(
        "doctrine",
        "inchworm/index.html",
        "Inchworm",
        "Probe in seconds before a slow run",
    ),
    sub_tile(
        "inchworm/index.html",
        "inchworm/why/index.html",
        "Why the middle is hard",
        "The research behind the doctrine",
    ),
    p(
        "modules",
        "fun/index.html",
        "Fun pack",
        "A card now and then, to break up the scroll",
    ),
    p(
        "modules",
        "lite/index.html",
        "foremAIn-lite",
        "The writing and figure skills, on their own",
    ),
    p(
        "modules",
        "unschmuckify/index.html",
        "Unschmuckify",
        "Six checks that stop shoddy agent work",
    ),
    p(
        "modules",
        "skills/index.html",
        "Skills",
        "Practices an agent loads when the work calls for them",
    ),
    sub(
        "skills/index.html",
        "skills/visualization/index.html",
        "visualization",
        "Figures measured before they are drawn",
    ),
    sub(
        "skills/index.html",
        "skills/design-work/index.html",
        "design-work",
        "Documents people can read cold",
    ),
    sub(
        "skills/index.html",
        "skills/merge-train/index.html",
        "merge-train",
        "Many agents' pull requests, no conflict pile-up",
    ),
    sub(
        "skills/index.html",
        "skills/closeout/index.html",
        "closeout",
        "A checked verdict at the end of a session",
    ),
    sub(
        "skills/index.html",
        "skills/team-lead/index.html",
        "team-lead",
        "Proof before team",
    ),
    sub(
        "skills/index.html",
        "skills/reviewer/index.html",
        "reviewer",
        "A read-only second look before the pull request",
    ),
    sub(
        "skills/index.html",
        "skills/memory/index.html",
        "memory",
        "One fact per file, an index that loads whole",
    ),
    sub(
        "skills/index.html",
        "skills/handoff/index.html",
        "handoff and coldstart",
        "Resume work after a break by itself",
    ),
    p(
        "story",
        "history/index.html",
        "History",
        "What was built when, and where each idea came from",
    ),
    p(
        "story",
        "wip/index.html",
        "Work in progress",
        "What is proven so far, and at what scale",
    ),
    Page {
        tile: false,
        ..p(
            "story",
            "security/index.html",
            "Security evidence",
            "Each security and privacy control, its status and its test",
        )
    },
    Page {
        tile: false,
        ..p(
            "story",
            "design/index.html",
            "Design system",
            "The colours, type and components every page is built from",
        )
    },
];

pub const GITHUB: &str = "https://github.com/dfarrel1/foremain";
pub const HEAD: &str = "nav";
pub const FOOT: &str = "foot";

/// Each page's sections for the header's first group: (page, [(section id, label)]), in page order,
/// at most six, short labels. A page not listed has no section links. `check` fails when an id is
/// not on its page.
pub const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "index.html",
        &[
            ("what", "What it is"),
            ("differs", "How it differs"),
            ("bus", "The bus"),
            ("install", "Install"),
        ],
    ),
    (
        "audit/index.html",
        &[
            ("findings", "Findings"),
            ("habits", "Habits"),
            ("cast", "The cast"),
            ("how", "How it counts"),
            ("private", "Private"),
            ("output", "Sample week"),
        ],
    ),
    (
        "bus/index.html",
        &[
            ("anatomy", "Anatomy"),
            ("mechanics", "Mechanics"),
            ("try", "Try it"),
            ("watch", "Watch"),
            ("delivery", "Delivery"),
            ("install", "Install"),
        ],
    ),
    (
        "fun/index.html",
        &[
            ("wall", "The wall"),
            ("work", "While you work"),
            ("make", "Make your own"),
            ("control", "The knobs"),
        ],
    ),
    (
        "inchworm/index.html",
        &[
            ("paradox", "The paradox"),
            ("doctrine", "The doctrine"),
            ("machinery", "Machinery"),
            ("skill", "Three cases"),
            ("decides", "How it decides"),
            ("use", "Use it"),
        ],
    ),
    (
        "inchworm/why/index.html",
        &[
            ("domain", "The domain"),
            ("feel", "By feel"),
            ("cases", "Cases"),
            ("ends", "The two ends"),
            ("open", "Unsolved"),
            ("refs", "Sources"),
        ],
    ),
    (
        "lite/index.html",
        &[
            ("check", "Checks"),
            ("decks", "Decks"),
            ("gallery", "Gallery"),
            ("install", "Install"),
        ],
    ),
    (
        "observability/index.html",
        &[
            ("anatomy", "Anatomy"),
            ("mechanics", "Mechanics"),
            ("queries", "Queries"),
            ("try", "Try it"),
            ("store", "The store"),
        ],
    ),
    (
        "setup/index.html",
        &[
            ("first-day", "First day"),
            ("risk", "Risk"),
            ("areas", "Areas"),
            ("services", "Services"),
        ],
    ),
    (
        "skills/index.html",
        &[("all", "All eight"), ("install", "Install")],
    ),
    (
        "skills/closeout/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/design-work/index.html",
        &[
            ("mechanics", "How it works"),
            ("made", "Made with it"),
            ("see", "Before and after"),
            ("get", "Get it"),
        ],
    ),
    (
        "skills/handoff/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/memory/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/merge-train/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/reviewer/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/team-lead/index.html",
        &[("mechanics", "How it works"), ("get", "Get it")],
    ),
    (
        "skills/visualization/index.html",
        &[
            ("mechanics", "How it works"),
            ("made", "Made with it"),
            ("see", "Critique log"),
            ("get", "Get it"),
        ],
    ),
    (
        "unschmuckify/index.html",
        &[
            ("domains", "Domains"),
            ("more", "More"),
            ("what", "One pass"),
            ("foremain", "In foremAIn"),
            ("install", "Install"),
        ],
    ),
];

/// The GitHub mark (Octicons mark-github, MIT).
const GH_MARK: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M8 0c4.42 0 8 3.58 8 8a8.01 8.01 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82a7.6 7.6 0 0 0-4 0C3.49 1.13 2.82 1.35 2.82 1.35c-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A8 8 0 0 1 0 8c0-4.42 3.58-8 8-8Z\"/></svg>";

fn sections(from: &str) -> &'static [(&'static str, &'static str)] {
    SECTIONS
        .iter()
        .find(|(p, _)| *p == from)
        .map_or(&[], |(_, s)| s)
}
pub const SHOW: &str = "showcase";

/// The picture of an entry's tile: `assets/tiles/<slug>.jpg`, a real
/// screenshot, figure or frame from that page.
pub fn tile_image(e: &Page) -> String {
    let slug = e
        .path
        .trim_start_matches("index.html#")
        .trim_end_matches("/index.html")
        .replace('/', "-");
    format!("assets/tiles/{slug}.jpg")
}

/// The dark-scheme picture of an entry's tile: `assets/tiles/<slug>-dark.jpg`.
pub fn tile_image_dark(e: &Page) -> String {
    tile_image(e).replace(".jpg", "-dark.jpg")
}

/// The home page's showcase: one tile per page, in the nav's groups.
pub fn render_showcase() -> String {
    let mut s = String::from("\n");
    for (key, title) in GROUPS {
        let tiles: Vec<&Page> = PAGES
            .iter()
            .filter(|e| e.tile && e.path != "index.html" && group_of(e) == *key)
            .collect();
        if tiles.is_empty() {
            continue;
        }
        s.push_str(&format!(
            "<h3 class=\"fm-tg\">{title}</h3>\n<ul class=\"fm-tiles\">\n"
        ));
        for e in tiles {
            s.push_str(&format!(
                "<li><a href=\"{}\"><picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"{}\"><img src=\"{}\" alt=\"\" width=\"600\" height=\"375\" loading=\"lazy\"></picture><b>{}</b><span>{}</span></a></li>\n",
                e.path,
                tile_image_dark(e),
                tile_image(e),
                e.label,
                e.hook
            ));
        }
        s.push_str("</ul>\n");
    }
    s
}

/// The file part of an entry's link.
fn file(path: &str) -> &str {
    path.split('#').next().unwrap_or(path)
}

/// Whether an entry is a page of its own (not an anchor on another page).
fn is_page(e: &Page) -> bool {
    !e.path.contains('#')
}

/// An entry's group: its own, or its parent's.
fn group_of(e: &Page) -> &'static str {
    match e.parent {
        Some(par) => PAGES.iter().find(|q| q.path == par).map_or("", |q| q.group),
        None => e.group,
    }
}

/// `to` (a path under `site/`) as a link from the page at `from`.
pub fn href(from: &str, to: &str) -> String {
    let depth = from.matches('/').count();
    format!("{}{to}", "../".repeat(depth))
}

fn current(from: &str, e: &Page) -> &'static str {
    if is_page(e) && e.path == from {
        " aria-current=\"page\""
    } else {
        ""
    }
}

fn top_level(group: &str) -> impl Iterator<Item = &'static Page> + '_ {
    PAGES
        .iter()
        .filter(move |e| e.parent.is_none() && e.group == group)
}

fn children(parent: &str) -> impl Iterator<Item = &'static Page> + '_ {
    PAGES.iter().filter(move |e| e.parent == Some(parent))
}

fn home_current(from: &str) -> &'static str {
    if from == "index.html" {
        " aria-current=\"page\""
    } else {
        ""
    }
}

/// The compact lockup (the name with the inchworm on it) from the brand
/// folder, light or dark with the page's colour scheme: both are written and
/// `assets/nav.css` shows one, so a dark-only page (`html.dark-only`) gets the
/// dark one whatever the reader's setting. Every header and
/// footer draws the name and logo through this one function.
fn lockup(from: &str, class: &str) -> String {
    format!(
        "<img class=\"{class} fm-l\" src=\"{}\" alt=\"foremAIn\" width=\"471\" height=\"179\"><img class=\"{class} fm-d\" src=\"{}\" alt=\"foremAIn\" width=\"471\" height=\"179\">",
        href(from, "assets/brand/lockup-light.svg"),
        href(from, "assets/brand/lockup-dark.svg")
    )
}

/// The header for the page at `from` (a path under `site/`): the sitenav (`assets/sitenav.css`,
/// `assets/sitenav.js`): the wordmark, this page's sections, a hairline, the four group menus, GitHub.
pub fn render(from: &str) -> String {
    let me = PAGES.iter().find(|e| e.path == from);
    let my_group = me.map_or("", group_of);
    let mut s = format!(
        "\n<link rel=\"stylesheet\" href=\"{}\">\n<link rel=\"stylesheet\" href=\"{}\">\n<script src=\"{}\" defer></script>\n\
         <header class=\"sitenav\">\n<div class=\"sitenav__bar\">\n<a class=\"sitenav__brand\" href=\"{}\"{}>{}</a>\n",
        href(from, "assets/sitenav.css"),
        href(from, "assets/nav.css"),
        href(from, "assets/sitenav.js"),
        href(from, "index.html"),
        home_current(from),
        lockup(from, "fm-mark")
    );
    let secs = sections(from);
    if !secs.is_empty() {
        s.push_str("<div class=\"sitenav__links\"><nav class=\"sitenav__sections\" aria-label=\"On this page\">");
        for (id, label) in secs {
            s.push_str(&format!(
                "<a class=\"sitenav__link\" href=\"#{id}\">{label}</a>"
            ));
        }
        s.push_str("</nav></div>\n");
    }
    s.push_str(
        "<input type=\"checkbox\" id=\"fm-open\" class=\"fm-toggle\" aria-label=\"Open the menu of pages\">\
         <label for=\"fm-open\" class=\"fm-menu\"><span class=\"fm-o\">Menu</span><span class=\"fm-c\">Close</span></label>\n\
         <nav class=\"sitenav__site fm-groups\" aria-label=\"foremAIn pages\">\n",
    );
    for (key, title) in GROUPS {
        let entries: Vec<&Page> = top_level(key).collect();
        if entries.is_empty() {
            continue;
        }
        let here = if *key == my_group { " fm-in" } else { "" };
        s.push_str(&format!(
            "<div class=\"fm-g{here}\"><button type=\"button\" class=\"fm-gb\">{title}</button><ul class=\"fm-p\">\n"
        ));
        for e in entries {
            s.push_str(&format!(
                "<li><a href=\"{}\"{}><b>{}</b><span>{}</span></a>",
                href(from, e.path),
                current(from, e),
                e.label,
                e.hook
            ));
            let kids: Vec<&Page> = children(e.path).collect();
            if !kids.is_empty() {
                s.push_str("<ul class=\"fm-kids\">");
                for k in kids {
                    s.push_str(&format!(
                        "<li><a href=\"{}\"{} title=\"{}\">{}</a></li>",
                        href(from, k.path),
                        current(from, k),
                        k.hook,
                        k.label
                    ));
                }
                s.push_str("</ul>");
            }
            s.push_str("</li>\n");
        }
        s.push_str("</ul></div>\n");
    }
    s.push_str(&format!(
        "</nav>\n<a class=\"sitenav__gh\" href=\"{GITHUB}\">{GH_MARK}<span>GitHub</span></a>\n</div>\n</header>\n"
    ));
    s
}

/// The page after `from` in its group (among its siblings for a page under
/// another), wrapping round; none for a group of one.
fn next(from: &str) -> Option<&'static Page> {
    let me = PAGES.iter().find(|e| e.path == from)?;
    let run: Vec<&Page> = match me.parent {
        Some(par) => children(par).collect(),
        None => top_level(me.group).collect(),
    };
    if run.len() < 2 {
        return None;
    }
    let i = run.iter().position(|e| e.path == from)?;
    Some(run[(i + 1) % run.len()])
}

/// The footer for the page at `from`: the next page in its group, and a
/// sitemap of every page.
pub fn render_foot(from: &str) -> String {
    let mut s = String::from("\n<footer class=\"fm-foot\">\n");
    if let Some(n) = next(from) {
        let g = PAGES.iter().find(|e| e.path == from).map_or("", group_of);
        let title = GROUPS.iter().find(|(k, _)| *k == g).map_or("", |(_, t)| t);
        s.push_str(&format!(
            "<p class=\"fm-next\">Next in {title}: <a href=\"{}\">{}</a> <span>{}</span></p>\n",
            href(from, n.path),
            n.label,
            n.hook
        ));
    }
    s.push_str("<nav class=\"fm-map\" aria-label=\"Every page\">\n");
    s.push_str(&format!(
        "<div><a class=\"fm-lockup\" href=\"{}\">{}</a><ul><li><a href=\"{}\"{}>Home</a></li><li><a href=\"{GITHUB}\">GitHub</a></li></ul></div>\n",
        href(from, "index.html"),
        lockup(from, "fm-foot-mark"),
        href(from, "index.html"),
        home_current(from)
    ));
    for (key, title) in GROUPS {
        let entries: Vec<&Page> = top_level(key).collect();
        if entries.is_empty() {
            continue;
        }
        s.push_str(&format!("<div><h2>{title}</h2><ul>"));
        for e in entries {
            s.push_str(&format!(
                "<li><a href=\"{}\"{}>{}</a>",
                href(from, e.path),
                current(from, e),
                e.label
            ));
            let kids: Vec<&Page> = children(e.path).collect();
            if !kids.is_empty() {
                s.push_str("<ul>");
                for k in kids {
                    s.push_str(&format!(
                        "<li><a href=\"{}\"{}>{}</a></li>",
                        href(from, k.path),
                        current(from, k),
                        k.label
                    ));
                }
                s.push_str("</ul>");
            }
            s.push_str("</li>");
        }
        s.push_str("</ul></div>\n");
    }
    s.push_str("</nav>\n</footer>\n");
    s
}

/// Pages a reader is sent to by a link of their own. They stand alone: no
/// header, footer or menu of the site, and no page lists them.
const ALONE: &[&str] = &["start/index.html"];

/// Every `.html` file under `site`, as paths under it, leaving out the
/// site's tools, vendored libraries and the starter folder a reader downloads.
pub fn html_files(site: &Path) -> Vec<String> {
    fn walk(dir: &Path, site: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if !matches!(
                    name.as_str(),
                    "tools" | "vendor" | "node_modules" | "starter"
                ) {
                    walk(&p, site, out);
                }
            } else if name.ends_with(".html")
                && let Ok(rel) = p.strip_prefix(site)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(site, site, &mut out);
    out.sort();
    out
}

/// Every `href="..."` in `html`.
fn hrefs(html: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("href=\"") {
        rest = &rest[i + 6..];
        let Some(q) = rest.find('"') else { break };
        out.push(&rest[..q]);
        rest = &rest[q..];
    }
    out
}

/// Resolve a relative link from the page at `from` to a path under `site`.
fn resolve(from: &str, link: &str) -> PathBuf {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    let link = link.split(['#', '?']).next().unwrap_or("");
    for seg in link.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    let mut p = PathBuf::new();
    for s in parts {
        p.push(s);
    }
    p
}

/// What is wrong with the nav across `site`; empty when nothing is.
pub fn problems(site: &Path) -> Vec<String> {
    let mut bad = Vec::new();
    for f in &html_files(site) {
        if !ALONE.contains(&f.as_str()) && !PAGES.iter().any(|e| is_page(e) && e.path == f) {
            bad.push(format!(
                "site/{f}: not in the nav; add it to PAGES in site/tools/src/nav.rs"
            ));
        }
    }
    for e in PAGES {
        if !site.join(file(e.path)).is_file() {
            bad.push(format!(
                "site/tools/src/nav.rs: the nav lists {}, which does not exist",
                e.path
            ));
        }
    }
    let mut stale = false;
    for e in PAGES.iter().filter(|e| is_page(e)) {
        let Ok(html) = fs::read_to_string(site.join(e.path)) else {
            continue;
        };
        for (name, want) in [(HEAD, render(e.path)), (FOOT, render_foot(e.path))] {
            let open = format!("<!-- {name}:start -->");
            if html.matches(&open).count() > 1 {
                bad.push(format!("site/{}: more than one {name} block", e.path));
            }
            match crate::page::between(&html, name) {
                None => {
                    stale = true;
                    bad.push(format!("site/{}: no <!-- {name}:start --> block", e.path));
                }
                Some(b) if b != want => {
                    stale = true;
                    bad.push(format!("site/{}: the {name} block is out of date", e.path));
                }
                Some(b) => {
                    for h in hrefs(b) {
                        if !h.starts_with("https://")
                            && !h.starts_with('#')
                            && !site.join(resolve(e.path, h)).is_file()
                        {
                            bad.push(format!("site/{}: link {h} does not resolve", e.path));
                        }
                    }
                }
            }
        }
    }
    for (page, secs) in SECTIONS {
        let html = fs::read_to_string(site.join(page)).unwrap_or_default();
        if secs.len() > 6 {
            bad.push(format!(
                "site/tools/src/nav.rs: {page} lists {} sections; the header holds six",
                secs.len()
            ));
        }
        for (id, _) in *secs {
            if !html.contains(&format!("id=\"{id}\"")) {
                bad.push(format!(
                    "site/tools/src/nav.rs: {page} has no id=\"{id}\" for its section link"
                ));
            }
        }
    }
    let home = fs::read_to_string(site.join("index.html")).unwrap_or_default();
    match crate::page::between(&home, SHOW) {
        None => bad.push("site/index.html: no <!-- showcase:start --> block".into()),
        Some(b) if b != render_showcase() => {
            stale = true;
            bad.push("site/index.html: the showcase block is out of date".into());
        }
        Some(_) => {}
    }
    for e in PAGES.iter().filter(|e| e.tile && e.path != "index.html") {
        for img in [tile_image(e), tile_image_dark(e)] {
            if !site.join(&img).is_file() {
                bad.push(format!(
                    "site/{img}: the tile picture for {} is missing",
                    e.path
                ));
            }
        }
    }
    if stale {
        bad.push(
            "fix: cargo run --manifest-path site/tools/Cargo.toml -- nav --write \
             (a page with no blocks needs <!-- nav:start --><!-- nav:end --> after <body> \
             and <!-- foot:start --><!-- foot:end --> before </body> first)"
                .into(),
        );
    }
    bad
}

/// Write the header and footer into every listed page that has the markers.
pub fn write(site: &Path) -> Result<usize, String> {
    let mut n = 0;
    for e in PAGES.iter().filter(|e| is_page(e)) {
        let path = site.join(e.path);
        let Ok(html) = fs::read_to_string(&path) else {
            continue;
        };
        let mut new = html.clone();
        for (name, body) in [(HEAD, render(e.path)), (FOOT, render_foot(e.path))] {
            if crate::page::between(&new, name).is_some() {
                new = crate::page::replace_between(&new, name, &body)?;
            }
        }
        if e.path == "index.html" && crate::page::between(&new, SHOW).is_some() {
            new = crate::page::replace_between(&new, SHOW, &render_showcase())?;
        }
        if new != html {
            fs::write(&path, new).map_err(|err| format!("site/{}: {err}", e.path))?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fm-nav-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for e in PAGES.iter().filter(|e| is_page(e)) {
            let f = d.join(e.path);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            let ids: String = sections(e.path)
                .iter()
                .map(|(id, _)| format!("<section id=\"{id}\"></section>"))
                .collect();
            fs::write(
                &f,
                format!("<body>\n<!-- nav:start --><!-- nav:end -->\n{ids}<!-- foot:start --><!-- foot:end -->\n</body>"),
            )
            .unwrap();
        }
        fs::create_dir_all(d.join("assets/tiles")).unwrap();
        fs::write(d.join("assets/nav.css"), "").unwrap();
        fs::write(d.join("assets/sitenav.css"), "").unwrap();
        for e in PAGES.iter().filter(|e| e.tile) {
            fs::write(d.join(tile_image(e)), "").unwrap();
            fs::write(d.join(tile_image_dark(e)), "").unwrap();
        }
        let home = d.join("index.html");
        let h = fs::read_to_string(&home).unwrap();
        fs::write(
            &home,
            h.replace(
                "<body>",
                "<body><!-- showcase:start --><!-- showcase:end -->",
            ),
        )
        .unwrap();
        write(&d).unwrap();
        d
    }

    #[test]
    fn links_are_relative_to_the_page() {
        assert_eq!(href("index.html", "audit/index.html"), "audit/index.html");
        assert_eq!(
            href("inchworm/why/index.html", "index.html"),
            "../../index.html"
        );
        assert_eq!(
            resolve("inchworm/why/index.html", "../../audit/index.html"),
            PathBuf::from("audit/index.html")
        );
    }

    #[test]
    fn every_page_links_to_every_page_and_marks_itself_once() {
        for e in PAGES.iter().filter(|e| is_page(e)) {
            for (b, name) in [(render(e.path), "header"), (render_foot(e.path), "footer")] {
                for q in PAGES {
                    assert!(
                        b.contains(&format!("href=\"{}\"", href(e.path, q.path))),
                        "{} {name} lacks {}",
                        e.path,
                        q.path
                    );
                }
                assert!(b.contains(GITHUB));
                assert_eq!(
                    b.matches("aria-current=\"page\"").count(),
                    1,
                    "{} {name}",
                    e.path
                );
            }
        }
    }

    #[test]
    fn every_entry_has_a_group_and_a_hook() {
        for e in PAGES.iter().filter(|e| e.path != "index.html") {
            assert!(GROUPS.iter().any(|(k, _)| *k == group_of(e)), "{}", e.path);
            assert!(!e.hook.is_empty(), "{}", e.path);
        }
    }

    #[test]
    fn a_written_site_passes() {
        let d = site("ok");
        assert_eq!(problems(&d), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_page_missing_from_the_nav_fails() {
        let d = site("missing");
        fs::create_dir_all(d.join("extra")).unwrap();
        fs::write(d.join("extra/index.html"), "<body></body>").unwrap();
        assert!(
            problems(&d)
                .iter()
                .any(|b| b.contains("site/extra/index.html: not in the nav"))
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_stale_or_missing_block_fails() {
        let d = site("stale");
        fs::write(d.join("wip/index.html"), "<body></body>").unwrap();
        let f = d.join("audit/index.html");
        let html = fs::read_to_string(&f)
            .unwrap()
            .replace("Home</a>", "Home!</a>");
        fs::write(&f, html).unwrap();
        let bad = problems(&d);
        assert!(
            bad.iter()
                .any(|b| b.contains("site/wip/index.html: no <!-- nav"))
        );
        assert!(
            bad.iter()
                .any(|b| b.contains("site/wip/index.html: no <!-- foot"))
        );
        assert!(
            bad.iter()
                .any(|b| b.contains("site/audit/index.html: the foot block is out of date"))
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_entry_with_no_page_fails() {
        let d = site("dead");
        fs::remove_file(d.join("audit/index.html")).unwrap();
        let bad = problems(&d);
        assert!(
            bad.iter()
                .any(|b| b.contains("lists audit/index.html, which does not exist"))
        );
        assert!(
            bad.iter()
                .any(|b| b.contains("audit/index.html does not resolve"))
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missing_tile_picture_fails() {
        let d = site("tile");
        fs::remove_file(d.join("assets/tiles/audit.jpg")).unwrap();
        assert!(
            problems(&d)
                .iter()
                .any(|b| b.contains("the tile picture for audit/index.html is missing"))
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn vendored_files_are_not_pages() {
        let d = site("vendor");
        fs::create_dir_all(d.join("x/vendor/y")).unwrap();
        fs::write(d.join("x/vendor/y/demo.html"), "").unwrap();
        assert_eq!(problems(&d), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }
}
