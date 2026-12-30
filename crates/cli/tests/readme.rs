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

/// The switch for the phone's log is gone, so nothing may name it. The sources are searched by observer's `front_log`.
#[test]
#[cfg_attr(no_readme, ignore = "NOT CHECKED HERE: README.md is not on this machine")]
fn the_setting_that_was_is_not_in_readme_or_docs() {
    fn search(at: &std::path::Path) {
        if at.is_dir() {
            for e in std::fs::read_dir(at).unwrap().flatten() {
                search(&e.path());
            }
        } else if at.extension().is_some_and(|x| x == "md" || x == "txt" || x == "json") {
            assert!(!String::from_utf8_lossy(&std::fs::read(at).unwrap()).contains("FRONT_LOG"), "{}", at.display());
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    search(&root.join("README.md"));
    let docs = root.join("docs");
    if docs.is_dir() {
        search(&docs);
    } else {
        eprintln!("NOT CHECKED HERE: docs is not on this machine");
    }
}
