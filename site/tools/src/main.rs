//! The landing page's tools (`site/`).
//!
//! ```text
//! cargo run --manifest-path site/tools/Cargo.toml -- check            # numbers, captures, placeholders; then Chrome
//! cargo run --manifest-path site/tools/Cargo.toml -- measure [--write] # the four numbers; --write puts them on the page
//! cargo run --manifest-path site/tools/Cargo.toml -- capture [--bin P] # rebuild foremain, rerun the captures (needs tmux)
//! cargo run --manifest-path site/tools/Cargo.toml -- fun --bin P     # the fun page's deck, wall and captures from foremain fun (needs script, tmux)
//! cargo run --manifest-path site/tools/Cargo.toml -- nav [--write]     # the shared nav on every page; --write rewrites it
//! ```

mod ansi;
mod brand;
mod browser;
mod capture;
mod fun;
mod measure;
mod nav;
mod page;
mod quote;
mod style;

use std::path::PathBuf;
use std::process::ExitCode;

/// The repository root: two levels above this crate.
pub fn root() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.parent()
        .and_then(|p| p.parent())
        .map_or(here.clone(), std::path::Path::to_path_buf)
}

/// The page that shows the home page's `bus watch` capture again, between the same markers.
pub const WATCH_COPY: &str = "bus/index.html";

/// Write the home page's watch capture into [`WATCH_COPY`].
pub fn copy_watch(home: &str) -> Result<(), String> {
    let body = page::between(home, "capture:watch").ok_or("site/index.html: no capture:watch")?;
    let path = root().join("site").join(WATCH_COPY);
    let html = std::fs::read_to_string(&path).map_err(|e| format!("site/{WATCH_COPY}: {e}"))?;
    let new = page::replace_between(&html, "capture:watch", body)?;
    std::fs::write(&path, new).map_err(|e| format!("site/{WATCH_COPY}: {e}"))
}

/// The security page's "N of M controls met" count, which the home page and
/// the README repeat in a `data-security-count` span: all three must agree.
fn security_count_problems(site: &std::path::Path) -> Vec<String> {
    let page = std::fs::read_to_string(site.join("security/index.html")).unwrap_or_default();
    let Some(end) = page.find("</b><span>controls met") else {
        return vec!["site/security/index.html: no \"controls met\" count".into()];
    };
    let count = page[..end].rsplit("<b>").next().unwrap_or("").to_string();
    let mut bad = Vec::new();
    for (name, path) in [
        ("site/index.html", site.join("index.html")),
        ("README.md", root().join("README.md")),
    ] {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let marker = "data-security-count>";
        match text.find(marker) {
            None => bad.push(format!("{name}: no data-security-count span")),
            Some(i) => {
                let rest = &text[i + marker.len()..];
                let said = rest.split("</span>").next().unwrap_or("");
                if said != count {
                    bad.push(format!(
                        "{name}: says {said} controls met, the security page says {count}\nfix: copy {count} into the data-security-count span"
                    ));
                }
            }
        }
    }
    bad
}

const FIX_NUMBERS: &str = "cargo run --manifest-path site/tools/Cargo.toml -- measure --write";

/// The checks that need no browser.
fn check_text() -> Result<(), String> {
    let html = page::read()?;
    let mut bad = Vec::new();
    let stated = page::stated(&html);
    let measured = measure::all()?;
    for (key, value) in &measured {
        let on_page: Vec<&String> = stated
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v)
            .collect();
        if on_page.is_empty() {
            bad.push(format!("site/index.html: no data-measure=\"{key}\""));
        }
        for v in on_page {
            if v != value {
                bad.push(format!(
                    "site/index.html: {key} says {v}, the tree gives {value}"
                ));
            }
        }
    }
    for (key, _) in &stated {
        if !measured.iter().any(|(k, _)| k == key) {
            bad.push(format!(
                "site/index.html: data-measure=\"{key}\" is not measured by site/tools"
            ));
        }
    }
    for name in ["top", "watch"] {
        match page::between(&html, &format!("capture:{name}")) {
            Some(body) if body.contains("<span") => {}
            _ => bad.push(format!(
                "site/index.html: the {name} capture is missing; run: cargo run --manifest-path site/tools/Cargo.toml -- capture"
            )),
        }
    }
    let site = root().join("site");
    bad.extend(nav::problems(&site));
    bad.extend(brand::problems(&site));
    let (off_system, pending) = style::problems(&site);
    bad.extend(off_system);
    if !pending.is_empty() {
        println!(
            "site: {} design-system problems on pages still being rebuilt ({}); they fail once a page leaves style::PENDING",
            pending.len(),
            style::PENDING.join(", ")
        );
    }
    bad.extend(quote::problems(&site));
    bad.extend(security_count_problems(&site));
    let copy = std::fs::read_to_string(site.join(WATCH_COPY)).unwrap_or_default();
    if page::between(&copy, "capture:watch") != page::between(&html, "capture:watch") {
        bad.push(format!(
            "site/{WATCH_COPY}: its bus watch capture differs from site/index.html's; run: cargo run --manifest-path site/tools/Cargo.toml -- capture"
        ));
    }
    let mut served = vec![site.join("index.html")];
    if let Ok(rd) = std::fs::read_dir(site.join("assets")) {
        served.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
    }
    for p in served {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        for (n, line) in text.lines().enumerate() {
            if line.contains("REPLACE") || line.contains("{{") {
                bad.push(format!(
                    "{}:{}: placeholder left",
                    p.strip_prefix(root()).unwrap_or(&p).display(),
                    n + 1
                ));
            }
        }
    }
    if bad.is_empty() {
        let list: Vec<String> = measured.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!("site: numbers match the tree: {}", list.join(", "));
        println!(
            "site: the nav is on all {} pages, every link resolves",
            nav::PAGES.len()
        );
        Ok(())
    } else {
        if bad
            .iter()
            .any(|b| b.contains("the tree gives") || b.contains("no data-measure"))
        {
            bad.push(format!("fix: {FIX_NUMBERS}"));
        }
        Err(bad.join("\n"))
    }
}

fn measure(write: bool) -> Result<(), String> {
    let measured = measure::all()?;
    for (k, v) in &measured {
        println!("{k}\t{v}");
    }
    if write {
        let mut html = page::read()?;
        for (k, v) in &measured {
            html = page::set_measure(&html, k, v);
        }
        page::write(&html)?;
        println!("measure: wrote the numbers into site/index.html");
    }
    Ok(())
}

fn nav_cmd(write: bool) -> Result<(), String> {
    let site = root().join("site");
    if write {
        let n = nav::write(&site)?;
        println!("nav: rewrote the block in {n} pages");
    }
    let bad = nav::problems(&site);
    if bad.is_empty() {
        println!("nav: {} pages, each with the whole nav", nav::PAGES.len());
        Ok(())
    } else {
        Err(bad.join("\n"))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("check") => check_text().and_then(|()| browser::check(&root().join("site"))),
        Some("check-text") => check_text(),
        Some("nav") => nav_cmd(args.iter().any(|a| a == "--write")),
        Some("measure") => measure(args.iter().any(|a| a == "--write")),
        Some("fun") => match args.iter().position(|a| a == "--bin").and_then(|i| args.get(i + 1)) {
            Some(b) => fun::run(std::path::Path::new(b)),
            None => Err("usage: foremain-site fun --bin PATH (a foremain built from this tree)".into()),
        },
        Some("capture") => {
            let bin = args
                .iter()
                .position(|a| a == "--bin")
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from);
            capture::run(bin)
        }
        _ => Err(
            "usage: foremain-site check | check-text | nav [--write] | measure [--write] | capture [--bin PATH] | fun --bin PATH"
                .into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
