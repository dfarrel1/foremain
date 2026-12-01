//! Embeds the repository's `skills/` tree in the binary, so
//! `foremain adapter install <harness>` writes exactly the skills of the
//! build that runs it, with nothing read from a working copy at run time.

use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let skills = manifest.join("../../skills");
    println!("cargo:rerun-if-changed={}", skills.display());
    let mut files = Vec::new();
    walk(&skills, &mut files);
    files.sort();
    let mut src = String::from(
        "/// Every file under `skills/`, as (path relative to `skills/`, contents).\n\
         pub const SKILL_FILES: &[(&str, &str)] = &[\n",
    );
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        let rel = f
            .strip_prefix(&skills)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let abs = std::fs::canonicalize(f).unwrap();
        src.push_str(&format!(
            "    ({rel:?}, include_str!({:?})),\n",
            abs.display().to_string()
        ));
    }
    src.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("skills_embedded.rs");
    std::fs::write(out, src).unwrap();
}
