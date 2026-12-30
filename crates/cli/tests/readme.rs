//! README and `doctor --tested` say the same about what was tested.

/// To renew the table: IPHONE_MCP_WRITE_README=1.
#[test]
#[cfg_attr(no_readme, ignore = "NOT CHECKED HERE: README.md is not on this machine")]
fn readme_says_the_same() {
    const FROM: &str = "<!-- tested: from crates/proto/src/tested.txt -->\n";
    const TO: &str = "\n<!-- /tested -->";
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../README.md");
    let t = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
    let a = t.find(FROM).expect("the mark before the table") + FROM.len();
    let b = a + t[a..].find(TO).expect("the mark after it");
    let table = proto::tested::markdown();
    if std::env::var_os("IPHONE_MCP_WRITE_README").is_some() {
        std::fs::write(&file, format!("{}{table}{}", &t[..a], &t[b..])).unwrap();
    } else {
        assert!(t[a..b] == table, "README and tested.txt differ: run this test with IPHONE_MCP_WRITE_README=1");
    }
}
