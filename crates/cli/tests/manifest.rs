//! What the loader reads before our own code runs.

#[test]
fn the_exe_carries_its_manifest() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_iphone-mcp")).unwrap();
    let has = |what: &[u8]| exe.windows(what.len()).any(|w| w == what);
    // joined here, so that the words stand in no program that only tests for them
    assert!(has(["requestedExecution", "Level"].concat().as_bytes()), "no manifest is embedded");
}
