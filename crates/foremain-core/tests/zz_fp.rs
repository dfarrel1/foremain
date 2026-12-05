#[test]
fn fp() {
    let mut changed = 0;
    let mut n = 0;
    for f in [
        "../../docs/design.md",
        "../../README.md",
        "../../docs/team-e2e.md",
        "../../CHANGELOG.md",
    ] {
        let t = std::fs::read_to_string(f).unwrap();
        for l in t.lines() {
            n += 1;
            let o = foremain_core::redact::secrets(l);
            if o != l {
                changed += 1;
                if changed <= 40 {
                    println!("FP {}", l.chars().take(200).collect::<String>());
                    println!("-> {}", o.chars().take(200).collect::<String>());
                }
            }
        }
    }
    println!("FPCOUNT {changed} of {n} lines");
}
