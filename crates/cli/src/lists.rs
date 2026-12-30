//! `iphone-mcp apps` and `iphone-mcp notes`: what only the user changes. Letting an app through takes a person at a
//! terminal; blocking one only takes away, so it takes nothing.

use observer::blocked::{Blocked, from_the_start};
use observer::knowledge::Notes;

use crate::person;

fn failed(e: &str) -> i32 {
    eprintln!("iphone-mcp: {e}");
    1
}

pub fn blocked() -> i32 {
    // or a list from before would be missing here, and a new one in its way
    if let Err(e) = crate::takeover::settled() {
        return failed(&e);
    }
    println!("Blocked from the start: {}.", from_the_start());
    let l = match Blocked::ours().list() {
        Ok(l) => l,
        Err(e) => return failed(&format!("{e}. Until then no app is used. Correct the file or delete it")),
    };
    let shown = |v: &[String]| if v.is_empty() { "none".into() } else { v.join(", ") };
    println!("Blocked by you: {}.", shown(&l.block));
    println!("Let through by you: {}.", shown(&l.allow));
    let list = Blocked::ours();
    let Some(found) = list.found() else {
        println!("\nWhich apps of your iPhone that hits isn't known yet: connect it and let an AI run `setup` once.");
        return 0;
    };
    println!("\nOn your iPhone, when its apps were last read:");
    for (id, name) in &found {
        if let Some(why) = list.why(id, name) {
            let state = if list.holds(id, name) { "blocked" } else { "let through by you" };
            println!("  {name} ({id}): {state}; {why}");
        }
    }
    println!("Let one through with `iphone-mcp apps allow <name or bundle ID>`. A bank or password app that is missing here: `apps block <name>`.");
    0
}

pub fn set(app: &str, block: bool) -> i32 {
    // or a list from before would be missing here, and a new one in its way
    if let Err(e) = crate::takeover::settled() {
        return failed(&e);
    }
    if !block
        && let Err(e) = person::allows(&format!("let agents use '{app}'"), &format!("apps allow {app}"))
    {
        return failed(&e);
    }
    match Blocked::ours().set(app, block) {
        Ok(()) => {
            println!("{app}: {}. It counts from the next step on{}.", if block { "blocked" } else { "no longer blocked" }, if block { ", and a yes that was running is over" } else { "" });
            0
        }
        Err(e) => failed(&e),
    }
}

pub fn notes() -> i32 {
    // or a list from before would be missing here, and a new one in its way
    if let Err(e) = crate::takeover::settled() {
        return failed(&e);
    }
    let mut v = match Notes::ours().all() {
        Ok(v) => v,
        Err(e) => return failed(&e),
    };
    if v.is_empty() {
        println!("No notes.");
    }
    // the numbers are those that `notes delete` takes
    v.sort_by(|a, b| a.name.cmp(&b.name).then(a.app.cmp(&b.app)));
    let (mut app, mut n) = (String::new(), 0);
    for note in v {
        if note.app != app {
            (app, n) = (note.app.clone(), 0);
            println!("{} ({})", note.name, note.app);
        }
        n += 1;
        println!("  {n}. {}  (by {})", note.text, note.by);
    }
    0
}

/// `<app>` or `<app> <number>`.
pub fn delete(rest: &[&str]) -> i32 {
    // or a list from before would be missing here, and a new one in its way
    if let Err(e) = crate::takeover::settled() {
        return failed(&e);
    }
    let (app, nth) = match rest.split_last() {
        Some((last, app)) if !app.is_empty() && last.parse::<usize>().is_ok() => (app.join(" "), last.parse().ok()),
        _ => (rest.join(" "), None),
    };
    match Notes::ours().delete(&app, nth) {
        Ok(n) => {
            println!("{n} note{} deleted.", if n == 1 { "" } else { "s" });
            0
        }
        Err(e) => failed(&e),
    }
}
