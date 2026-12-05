#[test]
fn measure() {
    for path in ["/tmp/np-sel.json"] {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut n, mut m) = (0, 0);
        for x in v.as_array().unwrap() {
            n += 1;
            if foremain_core::redact::text(x["text"].as_str().unwrap())
                .contains(x["secret"].as_str().unwrap())
            {
                m += 1;
            }
        }
        println!("MEASURE {path}: {m} missed of {n}");
    }
}
