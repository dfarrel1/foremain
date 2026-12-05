//! The fun page (`site/fun/`): its deck, its wall of cards and its two terminal captures, all from the
//! real `foremain fun`.
//!
//! `fun` deals every card of the built-in packs and `packs/examples/` with `foremain fun deal`, under
//! `script` so the binary sees a terminal and paints its colours, and records each face compactly in
//! `site/fun/deck.js`. The page's script redraws a face from that record; this module redraws every
//! one the same way and stops unless the result is byte for byte what the binary printed. It then
//! writes the first card, the wall, the example card and the captures between the `fun:<name>`
//! markers of `site/fun/index.html`. The captures run in a detached tmux pane, like `capture`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::{ansi, page, root};

/// The SGR codes `foremain fun` paints a face with, and their one-letter names in deck.js.
const CODES: [(&str, char); 5] = [
    ("2", 'd'),
    ("1;33", 't'),
    ("36", 'a'),
    ("35", 's'),
    ("2;3", 'f'),
];

/// The wall: a few quiet cards (who said them), a few of the mild tier (a phrase from each) and a few of the
/// agent-life pack (their names), interleaved. Each is a face at most 66 columns wide.
const QUIET: [&str; 6] = [
    "Grace Hopper",
    "Edsger W. Dijkstra",
    "Donald Knuth",
    "Claude Shannon",
    "Leslie Lamport",
    "Melvin Conway",
];
const MILD: [&str; 3] = [
    "Syntactic sugar causes cancer",
    "throwing away 1000 lines",
    "What is that, swearing?",
];
const AGENT_LIFE: [&str; 3] = ["Flaky Test", "Friday Force-Push", "It's Always DNS"];
const WALL_WIDTH: usize = 66;

/// One dealt face: its deck, its tier and the exact text the binary printed.
struct Face {
    deck: &'static str,
    tier: String,
    width: usize,
    rows: Vec<String>,
    caption: String,
    raw: String,
}

/// A terminal column count, the same rule as the page's `cols()` in fun.js: combining marks take
/// none, East Asian wide and emoji ranges take two.
fn cols(s: &str) -> usize {
    s.chars()
        .map(|ch| {
            let c = ch as u32;
            if (0x300..=0x36f).contains(&c) {
                0
            } else if (0x1100..=0x115f).contains(&c)
                || (0x2e80..=0xa4cf).contains(&c)
                || (0xac00..=0xd7a3).contains(&c)
                || (0xf900..=0xfaff).contains(&c)
                || (0xfe30..=0xfe4f).contains(&c)
                || (0xff00..=0xff60).contains(&c)
                || (0xffe0..=0xffe6).contains(&c)
                || (0x1f300..=0x1faff).contains(&c)
                || (0x20000..=0x3fffd).contains(&c)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

/// A line as runs of (SGR parameters, text); "" is no style.
fn runs(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut code, mut text) = (String::new(), String::new());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            let mut params = String::new();
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
                params.push(c);
            }
            if !text.is_empty() {
                out.push((code.clone(), std::mem::take(&mut text)));
            }
            code = if params == "0" { String::new() } else { params };
        } else {
            text.push(ch);
        }
    }
    if !text.is_empty() {
        out.push((code, text));
    }
    out
}

fn letter(code: &str) -> Option<char> {
    CODES.iter().find(|(c, _)| *c == code).map(|(_, l)| *l)
}

fn code(letter: char) -> &'static str {
    CODES
        .iter()
        .find(|(_, l)| *l == letter)
        .map_or("", |(c, _)| c)
}

fn paint(code: &str, s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("\u{1b}[{code}m{s}\u{1b}[0m")
    }
}

/// Read one face as the binary printed it.
fn record(deck: &'static str, raw: String) -> Result<Face, String> {
    let bad = |why: &str| format!("an unexpected face ({why}):\n{raw}");
    let lines: Vec<&str> = raw.split('\n').collect();
    if lines.len() < 4 {
        return Err(bad("too short"));
    }
    let top = runs(lines[0]);
    if top.len() != 1 || top[0].0 != "2" || lines[0] != lines[lines.len() - 2] {
        return Err(bad("frame"));
    }
    let width = top[0].1.chars().count() - 4;
    let mut rows = Vec::new();
    for l in &lines[1..lines.len() - 2] {
        let r = runs(l);
        if r.len() < 3
            || r[0] != ("2".into(), "┊ ".into())
            || r[r.len() - 1] != ("2".into(), " ┊".into())
        {
            return Err(bad("row edges"));
        }
        let mid = &r[1..r.len() - 1];
        let (l, text) = if mid.len() == 1 && mid[0].0.is_empty() {
            ('p', mid[0].1.trim_end_matches(' ').to_owned())
        } else if mid.len() <= 2
            && letter(&mid[0].0).is_some()
            && (mid.len() == 1 || (mid[1].0.is_empty() && mid[1].1.trim().is_empty()))
        {
            (letter(&mid[0].0).unwrap_or('p'), mid[0].1.clone())
        } else {
            return Err(bad("row runs"));
        };
        let body: usize = mid.iter().map(|(_, t)| t.chars().count()).sum();
        let pad = body - text.chars().count();
        let mut row = format!("{l}{text}");
        if pad != width.saturating_sub(cols(&text)) {
            let _ = write!(row, "\u{2}{pad}");
        }
        rows.push(row);
    }
    let cap = runs(lines[lines.len() - 1]);
    if cap.len() != 1 || cap[0].0 != "2;3" || !cap[0].1.starts_with("  ") {
        return Err(bad("caption"));
    }
    let caption = cap[0].1[2..].to_owned();
    let tier = if deck == "custom" {
        "custom".to_owned()
    } else {
        caption
            .strip_prefix("✦ for fun · ")
            .and_then(|rest| rest.split(" · ").next())
            .filter(|t| ["deep-cut", "unusual", "mild", "spicy", "scorching"].contains(t))
            .unwrap_or("classic")
            .to_owned()
    };
    Ok(Face {
        deck,
        tier,
        width,
        rows,
        caption,
        raw,
    })
}

/// (SGR code, text, padding) per row, as the page's script reads a record.
fn rows_of(f: &Face) -> Vec<(&'static str, String, usize)> {
    f.rows
        .iter()
        .map(|r| {
            let mut ch = r.chars();
            let l = ch.next().unwrap_or('p');
            let rest: String = ch.collect();
            let (text, pad) = match rest.split_once('\u{2}') {
                Some((t, p)) => (t.to_owned(), p.parse().unwrap_or(0)),
                None => {
                    let pad = f.width.saturating_sub(cols(&rest));
                    (rest, pad)
                }
            };
            (if l == 'p' { "" } else { code(l) }, text, pad)
        })
        .collect()
}

/// The face redrawn from its record, as ANSI text.
fn redraw(f: &Face) -> String {
    let edge = paint("2", &format!("·{}·", "┈".repeat(f.width + 2)));
    let mut out = vec![edge.clone()];
    for (c, text, pad) in rows_of(f) {
        let body = if c.is_empty() { text } else { paint(c, &text) };
        out.push(format!(
            "{}{body}{}{}",
            paint("2", "┊ "),
            " ".repeat(pad),
            paint("2", " ┊")
        ));
    }
    out.push(edge);
    out.push(paint("2;3", &format!("  {}", f.caption)));
    out.join("\n")
}

fn plain(s: &str) -> String {
    runs(s).into_iter().map(|(_, t)| t).collect()
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn deck_js(faces: &[Face]) -> String {
    let items: Vec<String> = faces
        .iter()
        .map(|f| {
            let rows: Vec<String> = f.rows.iter().map(|r| json_str(r)).collect();
            format!(
                "{{\"k\":{},\"t\":{},\"w\":{},\"r\":[{}],\"c\":{}}}",
                json_str(f.deck),
                json_str(&f.tier),
                f.width,
                rows.join(","),
                json_str(&f.caption)
            )
        })
        .collect();
    format!(
        "// Every face `foremain fun deal` prints, written by `site/tools fun`; do not edit.\nwindow.FUN_DECK = [{}];\n",
        items.join(",")
    )
}

/// `cmd` run with a terminal on stdout, through `script`, as its bytes.
fn in_terminal(bin: &Path, args: &[&str], env: &[(String, String)]) -> Result<String, String> {
    let mut cmd = Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.args(["-q", "/dev/null"]).arg(bin).args(args);
    } else {
        let line = std::iter::once(bin.display().to_string())
            .chain(args.iter().map(|a| (*a).to_owned()))
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        cmd.args(["-qec", &line, "/dev/null"]);
    }
    let o = cmd
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env_remove("NO_COLOR")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("script: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "foremain {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .replace('\r', "")
        .trim_end_matches('\n')
        .to_owned())
}

/// Every face of every card, dealing each deck until it would repeat.
fn deal_all(bin: &Path, dir: &Path) -> Result<Vec<Face>, String> {
    let conf = dir.join("config");
    fs::create_dir_all(conf.join("foremain")).map_err(|e| e.to_string())?;
    fs::write(
        conf.join("foremain/config.yaml"),
        "fun:\n  max_tier: scorching\n",
    )
    .map_err(|e| e.to_string())?;
    let env = vec![
        ("XDG_CONFIG_HOME".to_owned(), conf.display().to_string()),
        (
            "XDG_STATE_HOME".to_owned(),
            dir.join("state").display().to_string(),
        ),
        (
            "FUN_PACKS".to_owned(),
            root().join("packs/examples").display().to_string(),
        ),
    ];
    let stats = Command::new(bin)
        .args(["fun", "stats"])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .output()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let stats = String::from_utf8_lossy(&stats.stdout).into_owned();
    let size = |deck: &str| -> usize {
        stats
            .lines()
            .find_map(|l| {
                let mut w = l.split_whitespace();
                (w.next() == Some(deck)).then(|| w.next().and_then(|n| n.parse().ok()))?
            })
            .unwrap_or(0)
    };
    let mut faces = Vec::new();
    for deck in ["mind", "custom"] {
        let n = size(deck);
        if n == 0 {
            return Err(format!(
                "foremain fun stats shows no {deck} cards:\n{stats}"
            ));
        }
        for _ in 0..n {
            let raw = in_terminal(bin, &["fun", "deal", deck], &env)?;
            faces.push(record(deck, raw)?);
        }
    }
    Ok(faces)
}

fn tile(f: &Face) -> String {
    let tag = if f.deck == "custom" {
        "agent life"
    } else {
        &f.tier
    };
    format!(
        "<figure class=\"tile\" data-tier=\"{}\" data-box=\"output\"><span class=\"tag\">{tag}</span><div class=\"facebox\"><pre class=\"face\">{}</pre></div></figure>",
        f.tier,
        ansi::to_html(&f.raw)
    )
}

fn wall(faces: &[Face]) -> Result<Vec<&Face>, String> {
    let fits = |f: &Face| plain(&f.raw).lines().all(|l| cols(l) <= WALL_WIDTH);
    let text = |f: &Face| {
        rows_of(f)
            .into_iter()
            .map(|(_, t, _)| t)
            .collect::<Vec<_>>()
            .join(" ")
            .replace('“', "")
    };
    let has_art = |f: &Face| f.rows.iter().any(|r| r.starts_with('a'));
    let pick = |want: &dyn Fn(&Face) -> bool, what: &str| -> Result<&Face, String> {
        faces
            .iter()
            .find(|f| fits(f) && want(f))
            .ok_or_else(|| format!("no card on the wall for {what}"))
    };
    let mut quiet = Vec::new();
    for name in QUIET {
        let needle = format!("— {name},");
        quiet.push(pick(
            &|f: &Face| {
                f.deck == "mind"
                    && has_art(f)
                    && ["classic", "deep-cut", "unusual"].contains(&f.tier.as_str())
                    && text(f).contains(&needle)
            },
            name,
        )?);
    }
    // The wall mirrors the default deal: spicy and scorching wait for the page's Spicy only button.
    let mut loud = Vec::new();
    for phrase in MILD {
        loud.push(pick(
            &|f: &Face| f.deck == "mind" && f.tier == "mild" && text(f).contains(phrase),
            phrase,
        )?);
    }
    let mut life = Vec::new();
    for name in AGENT_LIFE {
        life.push(pick(
            &|f: &Face| f.deck == "custom" && f.rows.first().is_some_and(|r| r.contains(name)),
            name,
        )?);
    }
    let mut out = Vec::new();
    for i in 0..3 {
        out.extend([quiet[2 * i], loud[i], quiet[2 * i + 1], life[i]]);
    }
    Ok(out)
}

/// The art `foremain fun check` refuses on the page: double-line strokes that drift, Unicode arrows.
const BROKEN: &str = r#"{
 "schema_version": 1,
 "kind": "custom",
 "items": [
  {
   "name": "Zero-point pressure",
   "rarity": "rare",
   "type": "Physics · the Casimir effect",
   "art": [
    "  ~~~~~~~~~ ║ ~ ~ ║ ~~~~~~~~~",
    "  ~~~~~~~~~ ║ ~ ~ ║ ~~~~~~~~~",
    "   all modes ║fewer║ all modes",
    "         →→ ║     ║ ←←",
    "   vacuum pushes the plates together"
   ],
   "stats": { "strange": 8, "tiny": 9, "real": 10 }
  }
 ]
}
"#;

fn run_ok(cmd: &mut Command) -> Result<String, String> {
    let o = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(format!(
            "{cmd:?}: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// The two captures: a new terminal whose start-up line deals a card, and `foremain fun check`
/// refusing a card with broken art. The fixture home is linked at /tmp/you so the paths the binary
/// prints name no person.
#[cfg(unix)]
fn captures(bin: &Path, dir: &Path) -> Result<(String, String), String> {
    let home = dir.join("home");
    let widgets = home.join("widgets");
    let bins = dir.join("bin");
    for d in [&widgets, &bins, &home.join(".config/fun/packs")] {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::os::unix::fs::symlink(bin, bins.join("foremain")).map_err(|e| e.to_string())?;
    let link = Path::new("/tmp/you");
    let _ = fs::remove_file(link);
    std::os::unix::fs::symlink(&home, link).map_err(|e| format!("/tmp/you: {e}"))?;
    fs::write(home.join("broken.json"), BROKEN).map_err(|e| e.to_string())?;
    fs::write(widgets.join("README.md"), "# widgets\n").map_err(|e| e.to_string())?;
    let git = |args: &[&str]| run_ok(Command::new("git").arg("-C").arg(&widgets).args(args));
    git(&["init", "-q", "-b", "main"])?;
    git(&["add", "."])?;
    git(&[
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@example.com",
        "commit",
        "-qm",
        "first commit",
    ])?;
    let rc = |extra: &str| -> Result<PathBuf, String> {
        let p = dir.join(format!("rc{}", extra.len()));
        let text = format!(
            "export PATH={}:$PATH HOME=/tmp/you XDG_CONFIG_HOME=/tmp/you/.config XDG_STATE_HOME=/tmp/you/.local/state\n\
             export PS1='\\[\\e[32m\\]you@host-a\\[\\e[0m\\]:\\[\\e[34m\\]~/widgets\\[\\e[0m\\]\\$ '\n\
             unset PROMPT_COMMAND\ncd /tmp/you/widgets\n{extra}",
            bins.display()
        );
        fs::write(&p, text).map_err(|e| e.to_string())?;
        Ok(p)
    };
    let socket = format!("foremain-site-fun-{}", std::process::id());
    let shot =
        |rc: &Path, size: (u16, u16), clear: bool, keys: &[&str]| -> Result<String, String> {
            let tmux = |a: &[&str]| {
                run_ok(
                    Command::new("tmux")
                        .args(["-L", &socket, "-f", "/dev/null"])
                        .args(a),
                )
            };
            let (x, y) = (size.0.to_string(), size.1.to_string());
            let shell = format!("bash --rcfile {} -i", rc.display());
            tmux(&["new-session", "-d", "-s", "fun", "-x", &x, "-y", &y, &shell])?;
            std::thread::sleep(Duration::from_millis(800));
            let mut keys: Vec<&str> = keys.to_vec();
            if clear {
                keys.insert(0, "clear");
            }
            for k in keys {
                tmux(&["send-keys", "-t", "fun", k, "Enter"])?;
                std::thread::sleep(Duration::from_millis(1500));
            }
            let out = tmux(&["capture-pane", "-p", "-e", "-t", "fun"]);
            let _ = tmux(&["kill-server"]);
            out
        };
    let start = shot(
        &rc("foremain fun deal mind --at-most 2h --seed 3\n")?,
        (100, 26),
        false,
        &["git log --oneline"],
    );
    let check = shot(
        &rc("")?,
        (104, 27),
        true,
        &[
            "cp ~/broken.json ~/.config/fun/packs/my-cards.json",
            "foremain fun check",
        ],
    );
    let _ = fs::remove_file(link);
    Ok((start?, check?))
}

#[cfg(not(unix))]
fn captures(_: &Path, _: &Path) -> Result<(String, String), String> {
    Err("the fun captures need a Unix shell and tmux".into())
}

pub fn run(bin: &Path) -> Result<(), String> {
    let bin = fs::canonicalize(bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let dir = std::env::temp_dir().join(format!("foremain-site-fun-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let result = build(&bin, &dir);
    let _ = fs::remove_dir_all(&dir);
    result
}

fn build(bin: &Path, dir: &Path) -> Result<(), String> {
    let mut faces = deal_all(bin, &dir.join("deal"))?;
    for f in &faces {
        if redraw(f) != f.raw {
            return Err(format!(
                "a face redrawn from its record differs from foremain fun deal:\n{}",
                f.raw
            ));
        }
    }
    faces.sort_by(|a, b| (a.deck, a.rows.first()).cmp(&(b.deck, b.rows.first())));
    let site = root().join("site/fun");
    fs::write(site.join("deck.js"), deck_js(&faces))
        .map_err(|e| format!("site/fun/deck.js: {e}"))?;
    let named = |name: &str| -> Result<&Face, String> {
        faces
            .iter()
            .find(|f| f.deck == "custom" && f.rows.first().is_some_and(|r| r.contains(name)))
            .ok_or_else(|| format!("no agent-life card named {name}"))
    };
    let tiles: Vec<String> = wall(&faces)?.into_iter().map(tile).collect();
    let (start, check) = captures(bin, &dir.join("cap"))?;
    let path = site.join("index.html");
    let mut html = fs::read_to_string(&path).map_err(|e| format!("site/fun/index.html: {e}"))?;
    let face =
        |f: &Face, id: &str| format!("<pre{id} class=\"face\">{}</pre>", ansi::to_html(&f.raw));
    for (name, body) in [
        (
            "fun:first",
            face(named("The Agent Who Said Done")?, " id=\"face\""),
        ),
        ("fun:duck", face(named("Rubber Duck")?, "")),
        ("fun:wall", tiles.join("\n")),
        (
            "fun:start",
            format!("<pre class=\"term-lines\">{}</pre>", ansi::to_html(&start)),
        ),
        (
            "fun:check",
            format!("<pre class=\"term-lines\">{}</pre>", ansi::to_html(&check)),
        ),
    ] {
        html = page::replace_between(&html, name, &format!("\n{body}\n"))?;
    }
    fs::write(&path, html).map_err(|e| format!("site/fun/index.html: {e}"))?;
    println!(
        "fun: {} faces, each redrawn byte for byte, in site/fun/deck.js; a wall of {}; both captures",
        faces.len(),
        tiles.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACE: &str = "\u{1b}[2m·┈┈┈┈┈┈┈┈·\u{1b}[0m\n\u{1b}[2m┊ \u{1b}[0m\u{1b}[36mab\u{1b}[0m    \u{1b}[2m ┊\u{1b}[0m\n\u{1b}[2m┊ \u{1b}[0m“日”  \u{1b}[2m ┊\u{1b}[0m\n\u{1b}[2m·┈┈┈┈┈┈┈┈·\u{1b}[0m\n\u{1b}[2;3m  ✦ for fun · spicy · x · /nofun stops these\u{1b}[0m";

    #[test]
    fn a_face_round_trips_through_its_record() {
        let f = record("mind", FACE.to_owned()).unwrap();
        assert_eq!(f.width, 6);
        assert_eq!(f.tier, "spicy");
        assert_eq!(f.rows, vec!["aab".to_owned(), "p“日”".to_owned()]);
        assert_eq!(redraw(&f), FACE);
    }

    #[test]
    fn json_strings_escape_controls() {
        assert_eq!(json_str("a\"\u{2}3\\"), "\"a\\\"\\u00023\\\\\"");
    }
}
