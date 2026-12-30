//! Entries of AI apps that still start this program under its name from before. That exe is gone after an update, and the app then
//! only says that a server doesn't start. The files are only read, and only the name of such an entry is ever told: they also hold
//! what other servers are given, keys among it.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// More than that nobody's settings are.
const MOST: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub app: &'static str,
    pub name: String,
    /// What the user has to do, ready to copy.
    pub change: String,
}

/// None on a PC where this program never had another name.
pub fn old() -> Vec<Entry> {
    let Some(before) = winbase::before::name() else { return Vec::new() };
    let exe = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_default();
    files().into_iter().filter_map(|(app, f)| Some((app, read(&f)?))).flat_map(|(app, t)| of(app, &t, before, &exe)).collect()
}

const DESKTOP: &str = "Claude Desktop";
const CODE: &str = "Claude Code";

fn files() -> Vec<(&'static str, PathBuf)> {
    use winbase::setup::sys::{app_data, local_app_data};
    let file = |d: PathBuf| d.join("Claude").join("claude_desktop_config.json");
    let mut v: Vec<_> = app_data().map(|d| (DESKTOP, file(d))).into_iter().collect();
    // some packaged versions keep it in their own storage
    let packages = local_app_data().and_then(|d| std::fs::read_dir(d.join("Packages")).ok()).into_iter().flatten().flatten();
    v.extend(packages.filter(|p| p.file_name().to_string_lossy().starts_with("Claude_")).map(|p| (DESKTOP, file(p.path().join("LocalCache").join("Roaming")))));
    v.extend(std::env::var_os("USERPROFILE").map(|h| (CODE, PathBuf::from(h).join(".claude.json"))));
    v
}

fn read(f: &Path) -> Option<Value> {
    if std::fs::metadata(f).ok()?.len() > MOST {
        return None;
    }
    serde_json::from_slice(&std::fs::read(f).ok()?).ok()
}

fn of(app: &'static str, v: &Value, before: &str, exe: &str) -> Vec<Entry> {
    let is_old = |s: &Value| s["command"].as_str().is_some_and(|c| c.rsplit(['\\', '/']).next().and_then(|f| f.split('.').next()).is_some_and(|f| f.trim_matches('"').eq_ignore_ascii_case(before)));
    let names = |v: &Value| v["mcpServers"].as_object().map(|m| m.iter().filter(|(_, s)| is_old(s)).map(|(n, _)| n.clone()).collect::<Vec<_>>()).unwrap_or_default();
    let quoted = winbase::elevate::quote_arg(exe);
    let new = winbase::before::NAME;
    let mut out: Vec<Entry> = names(v)
        .into_iter()
        .map(|name| Entry {
            app,
            change: if app == CODE { format!("claude mcp remove --scope user {name}; claude mcp add --scope user {new} -- {quoted}") } else { format!("Settings > Developer > Edit Config: change the `command` of \"{name}\" to {}, then quit and restart the app", Value::from(exe)) },
            name,
        })
        .collect();
    // of one project only: which one it is isn't told, as its folder can say a lot
    let projects = v["projects"].as_object().into_iter().flatten().flat_map(|(_, p)| names(p));
    for name in projects {
        let e = Entry { app, change: format!("in the folder of the project that has it: claude mcp remove {name}; claude mcp add {new} -- {quoted}"), name };
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_entries_of_the_old_program_are_found_and_nothing_else_is_told() {
        let exe = r"C:\U\Programs\new\new.exe";
        let v = json!({
            "mcpServers": {
                "phone": { "command": r"C:\U\Programs\was\WAS.exe" },
                "moved": { "command": "C:/x/was.old-1.exe", "env": { "KEY": "secret-4711" } },
                "fine": { "command": exe },
                "other": { "command": "npx", "args": ["was"], "env": { "TOKEN": "secret-4711" } },
                "remote": { "url": "https://example.com/was" }
            },
            "projects": { r"C:\secret-4711\work": { "mcpServers": { "here": { "command": "was" } } }, "b": { "mcpServers": {} } }
        });
        let found = of(CODE, &v, "was", exe);
        assert_eq!(found.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["moved", "phone", "here"], "{found:?}");
        assert!(!format!("{found:?}").contains("secret-4711"));
        let phone = found.iter().find(|e| e.name == "phone").unwrap();
        assert!(phone.change.starts_with("claude mcp remove --scope user phone; claude mcp add --scope user ") && phone.change.ends_with(r"-- C:\U\Programs\new\new.exe"), "{}", phone.change);
        // in a JSON file every backslash stands twice
        let d = of(DESKTOP, &v, "was", exe);
        assert!(d[1].change.contains(r#""C:\\U\\Programs\\new\\new.exe""#), "{}", d[1].change);
    }

    #[test]
    fn a_file_that_is_no_json_or_has_another_form_says_nothing() {
        for v in [json!(null), json!([]), json!({ "mcpServers": [] }), json!({ "mcpServers": { "a": 1 } }), json!({ "projects": 3 })] {
            assert!(of(CODE, &v, "was", "x").is_empty(), "{v}");
        }
        assert!(read(Path::new(r"C:\nowhere\x.json")).is_none());
    }
}
