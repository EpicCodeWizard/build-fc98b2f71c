//! What the installer's script must keep to. It is only read here: no test may run a setup. That it compiles, scripts\installer.ps1 shows.

fn script() -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer");
    let file = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "iss")).unwrap();
    std::fs::read_to_string(file).unwrap().replace("\r\n", "\n")
}

/// From this line to the end of the procedure.
fn part<'a>(s: &'a str, from: &str) -> &'a str {
    let a = s.find(from).unwrap_or_else(|| panic!("{from} is gone"));
    &s[a..a + s[a..].find("\nend;").unwrap()]
}

/// `what` in this order.
fn in_order(s: &str, what: &[&str]) {
    what.iter().fold(0, |at, w| at + s[at..].find(w).unwrap_or_else(|| panic!("{w} is not where it should be in\n{s}")) + w.len());
}

#[test]
#[cfg_attr(no_installer, ignore = "NOT RUN: the installer folder is not on this machine")]
fn an_exe_that_was_moved_aside_is_not_deleted_before_there_is_another() {
    let s = script();
    in_order(part(&s, "function PrepareToInstall"), &["TakeBack;", "if not FileExists(Exe) then\n    Exit;", "DeleteAside;", "RenameFile(Exe, Aside)"]);
}

#[test]
#[cfg_attr(no_installer, ignore = "NOT RUN: the installer folder is not on this machine")]
fn without_the_exe_the_uninstall_ends_before_it_says_that_all_is_gone() {
    let s = script();
    let u = part(&s, "procedure CurUninstallStepChanged");
    in_order(u, &["TakeBack;", "if not FileExists(Exe) then begin", "if Undone then", "Log(", "if not UninstallSilent then", "MsgBox(", "Abort;", "uninstall --yes --left"]);
    // the driver, the certificate and what is known of the iPhone, under both names
    let left = part(&s, "function Undone");
    assert!(["{commonappdata}", r"{localappdata}\{#App}", r"{localappdata}\{#Before}"].iter().all(|w| left.contains(w)), "{left}");
}

#[test]
#[cfg_attr(no_installer, ignore = "NOT RUN: the installer folder is not on this machine")]
fn the_uninstaller_waits_for_an_unplugged_phone_and_a_silent_one_shows_nothing() {
    let s = script();
    let u = part(&s, "procedure CurUninstallStepChanged");
    in_order(u, &["if UninstallSilent then begin", "if Code = Unplug then", "Log(", "Abort;", "if Code = Unplug then begin", "unplug the iPhone", "Continue;", "Abort;"]);
    // who cancels must know what is off by then, and how it comes back
    assert_eq!((u.matches("+ AfterCancel('is')").count(), u.matches("+ AfterCancel('may be')").count()), (2, 2), "{u}");
    let after = part(&s, "function AfterCancel");
    assert!(after.contains("starts again by itself") && after.contains(r#"'" remote on'"#), "{after}");
    assert!(s.contains("Unplug = 5;"), "the program's exit code, see uninstall.rs");
    assert!(!s.contains("nothing was removed. In a terminal"), "after the driver that would not be true");
}
