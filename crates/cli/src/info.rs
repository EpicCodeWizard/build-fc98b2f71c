//! `config` and `doctor`: both only read.

use std::path::{Path, PathBuf};

use pipe::{Connection, Hello};
use proto::wire::Call;
use serde_json::json;
use setup::{apple, driver};

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "iphone-mcp.exe".into())
}

pub fn config() -> i32 {
    print!("{}", config_text(&exe()));
    0
}

fn config_text(exe: &str) -> String {
    let j = json!({ "mcpServers": { "iphone": { "command": exe } } });
    let j = serde_json::to_string_pretty(&j).unwrap_or_default();
    format!(
        "Claude Desktop: Settings > Developer > Edit Config, merge this in, then restart it:\n\n{j}\n\n\
         Claude Code:\n\nclaude mcp add --scope user iphone -- {}\n",
        winbase::elevate::quote_arg(exe)
    )
}

/// What an app package around us means for our files. `observer`: the package of the one that runs.
fn package_lines(own: Option<&str>, redirected: Option<&Path>, observer: Option<Option<&str>>, strays: &[PathBuf]) -> Vec<(bool, &'static str, String)> {
    let own = match (own, redirected) {
        (None, _) => (true, "App package", "none: files are shared by all MCP clients".into()),
        (Some(p), None) => (true, "App package", format!("started inside {p}, which doesn't keep files apart")),
        (Some(p), Some(d)) => (false, "App package", format!("started inside {p}: new files of this process go to {}. The background process has to run outside", d.display())),
    };
    let mut v = vec![own];
    if let Some(Some(p)) = observer {
        v.push((false, "Background process's package", format!("{p}: it may keep its files apart. Run `iphone-mcp.exe stop`; the next tool call starts it outside")));
    }
    v.extend(strays.iter().map(|d| (false, "Data in another app's storage", format!("{}, left by an earlier version and not used. `iphone-mcp.exe uninstall` deletes it", d.display()))));
    v
}

pub fn doctor() -> i32 {
    println!("iphone-mcp {} ({})", env!("CARGO_PKG_VERSION"), exe());
    let mut bad = false;
    let mut line = |ok: bool, what: &str, detail: String| {
        bad |= !ok;
        println!("{} {what}: {detail}", if ok { "ok  " } else { "look" });
    };
    // a missing copy is made with the first driver switch
    for i in setup::check().items.iter().filter(|i| !matches!(i.id, "phone" | "libusb0-bound" | "libusb0-dll")) {
        line(i.ok, &i.title, i.detail.clone());
    }
    let phones = driver::present_phones();
    line(!phones.is_empty(), "iPhones on USB", phones.len().to_string());
    for (d, _) in &phones {
        let ours = driver::bound(d);
        // never the whole id: it is the phone's serial
        let tail: String = d.instance_id.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        line(!driver::shared_with_wsl(d), &format!("iPhone ...{tail}"), format!("driver `{}`{}", d.service, if ours { " (screen mode: iTunes and Apple Devices don't see it; `iphone-mcp release` gives it back)" } else { " (Apple mode)" }));
    }
    match winbase::setup::net::through_phone() {
        Ok(None) => line(true, "Internet", "not through an iPhone".into()),
        Ok(Some(_)) => line(true, "Internet", "this PC uses the iPhone's internet connection. That is a Windows setting, which iphone-mcp doesn't change".into()),
        Err(e) => line(false, "Internet", e),
    }
    if winbase::setup::net::turned_off() {
        line(true, "iPhone's network adapter", winbase::setup::net::TURNED_OFF.into());
    }
    line(true, "Driver changes to undo", if driver::state_file().is_some() { "yes, by `iphone-mcp uninstall`" } else { "none" }.into());
    line(true, "Apple's usbmux", if apple::usbmux_running() { "running" } else { "not running" }.into());
    if let Some(name) = winbase::before::name() {
        let runs = pipe::observer_pipe_of(name).is_ok_and(|p| !matches!(Connection::open(&p, &Hello { client: "iphone-mcp doctor".into(), build: 0 }), Err(pipe::ConnectError::Missing)));
        line(!runs, "Version from before", if runs { format!("{name} still runs: `iphone-mcp start` takes over from it") } else { "not running".into() });
        let folder = winbase::setup::sys::local_app_data().map(|d| winbase::before::folders(&d)).and_then(|f| f.1).filter(|d| d.exists());
        let program = std::env::current_exe().ok().and_then(|e| winbase::before::install(&e));
        for d in folder.iter().chain(&program) {
            line(true, "Left by it", format!("{}: the background process moves or deletes what it can at each start; the rest is not used", d.display()));
        }
    }
    for e in observer::entries::old() {
        line(false, e.app, format!("the entry \"{}\" starts the version from before, which is gone. To change it: {}", e.name, e.change));
    }
    let hello = Hello { client: "iphone-mcp doctor".into(), build: 0 };
    let conn = pipe::observer_pipe().ok().and_then(|n| Connection::open(&n, &hello).ok());
    let held = usb::amds::listener_pid(usb::csmuxd::PORT, true) != 0;
    let package = conn.as_ref().map(|c| winbase::package::identity_of_pid(c.pid));
    let (own, redirected) = (winbase::package::identity(), winbase::package::redirected());
    for (ok, what, detail) in package_lines(own.as_deref(), redirected.as_deref(), package.as_ref().map(|p| p.as_deref()), &crate::uninstall::strays()) {
        line(ok, what, detail);
    }
    match conn {
        None => {
            line(!held, "Background process", if held { "not running, but another program is using the phone" } else { "not running; it starts with the first tool call" }.into());
        }
        Some(c) => {
            line(true, "Background process", format!("running, process {}", c.pid));
            match c.call(Call::Phones(Default::default())) {
                Ok(a) => {
                    for p in a.body.as_array().or_else(|| a.body["phones"].as_array()).into_iter().flatten() {
                        line(p["state"] == "ready", p["name"].as_str().unwrap_or("iPhone"), p["next_step"].as_str().or(p["state"].as_str()).unwrap_or_default().into());
                    }
                }
                Err(e) => line(false, "Phones", e.detail),
            }
        }
    }
    bad as i32
}

#[cfg(test)]
mod tests {
    use super::package_lines;
    use std::path::Path;

    #[test]
    fn packages_are_named_and_only_private_storage_is_a_problem() {
        let bad = |v: Vec<(bool, &str, String)>| v.iter().filter(|l| !l.0).map(|l| l.2.clone()).collect::<Vec<_>>();
        let private = Path::new(r"C:\P\Client\LocalCache\Local");
        assert!(bad(package_lines(None, None, None, &[])).is_empty());
        assert!(bad(package_lines(Some("Shell_1"), None, Some(None), &[])).is_empty());
        let b = bad(package_lines(Some("Client_1"), Some(private), Some(None), &[]));
        assert!(b.len() == 1 && b[0].contains("Client_1") && b[0].contains(r"C:\P\Client"));
        let b = bad(package_lines(None, None, Some(Some("Client_1")), &[private.join("iphone-mcp")]));
        assert!(b.len() == 2 && b[0].contains("stop") && b[1].contains("uninstall"));
    }

    #[test]
    fn config_is_valid_json_and_a_quoted_command() {
        let t = super::config_text(r"C:\Program Files\iphone-mcp\iphone-mcp.exe");
        let j = &t[t.find('{').unwrap()..=t.rfind('}').unwrap()];
        let v: serde_json::Value = serde_json::from_str(j).unwrap();
        assert_eq!(v["mcpServers"]["iphone"]["command"], r"C:\Program Files\iphone-mcp\iphone-mcp.exe");
        assert!(t.contains(r#"iphone -- "C:\Program Files\iphone-mcp\iphone-mcp.exe""#));
    }
}
