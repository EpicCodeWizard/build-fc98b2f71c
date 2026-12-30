//! `config`, and what an app package around us means.

use std::path::{Path, PathBuf};

use serde_json::json;

pub fn exe() -> String {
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
pub fn package_lines(own: Option<&str>, redirected: Option<&Path>, observer: Option<Option<&str>>, strays: &[PathBuf]) -> Vec<(bool, &'static str, String)> {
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
