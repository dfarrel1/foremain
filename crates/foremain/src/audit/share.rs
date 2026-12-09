//! `foremain audit --share` (design 35.8): write both images, copy one to
//! the clipboard, and open a post-composition page with the text filled
//! in. foremAIn uploads nothing; the person attaches the image and posts.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::image::{self, Size};
use super::render::Receipt;

/// Percent-encode for a URL query value.
pub fn encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(char::from(b));
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// X's post-composition URL with the text filled in.
pub fn x_url(text: &str) -> String {
    format!("https://x.com/intent/post?text={}", encode(text)) // no-personal: allow (a URL the image or the post page needs)
}

/// The `LinkedIn` post-composition URL with the text filled in.
pub fn linkedin_url(text: &str) -> String {
    format!(
        "https://www.linkedin.com/feed/?shareActive=true&text={}", // no-personal: allow (a URL the image or the post page needs)
        encode(text)
    )
}

fn run_quiet(cmd: &mut Command) -> bool {
    cmd.stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Copy a PNG to the clipboard; false when no clipboard tool is present.
fn copy_png(path: &Path) -> bool {
    if cfg!(target_os = "macos") {
        let script = format!(
            "set the clipboard to (read (POSIX file \"{}\") as «class PNGf»)",
            path.display().to_string().replace('"', "\\\"")
        );
        return run_quiet(Command::new("osascript").args(["-e", &script]));
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    if let Ok(f2) = file.try_clone()
        && run_quiet(
            Command::new("wl-copy")
                .args(["--type", "image/png"])
                .stdin(f2),
        )
    {
        return true;
    }
    run_quiet(
        Command::new("xclip")
            .args(["-selection", "clipboard", "-t", "image/png", "-i"])
            .arg(path),
    )
}

fn open_url(url: &str) -> bool {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    run_quiet(Command::new(opener).arg(url))
}

/// Write the images, copy one, open the post page, and say what happened.
pub fn share(
    r: &Receipt,
    size: Size,
    character: &str,
    err: &mut dyn std::io::Write,
) -> Result<(), String> {
    let dir: PathBuf = std::env::temp_dir().join(format!("foremain-audit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut chosen = PathBuf::new();
    for (s, name) in [
        (Size::Landscape, "foremain-audit.png"),
        (Size::Portrait, "foremain-audit-portrait.png"),
    ] {
        let path = dir.join(name);
        let bytes = image::png(&image::svg(r, s, character))?;
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if s == size {
            chosen.clone_from(&path);
        }
    }
    let text = image::post_text(r);
    let copied = copy_png(&chosen);
    let opened = open_url(&x_url(&text));
    crate::say!(err, "");
    if copied {
        crate::say!(
            err,
            "  Image copied to the clipboard: paste it into the post."
        );
    }
    crate::say!(err, "  Images: {}", dir.display());
    if opened {
        crate::say!(
            err,
            "  Opened a post on X with the text filled in. Nothing was uploaded."
        );
    } else {
        crate::say!(err, "  Post on X:        {}", x_url(&text));
    }
    crate::say!(err, "  Post on LinkedIn: {}", linkedin_url(&text));
    crate::say!(err, "");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_encode_the_text() {
        assert_eq!(encode("a b&c\n"), "a%20b%26c%0A");
        assert!(x_url("hi there").ends_with("text=hi%20there"));
    }
}
